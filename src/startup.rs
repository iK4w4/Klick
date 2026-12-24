//! Start with Windows via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Real registry writes — no placeholder. Windows only.

#[cfg(windows)]
mod imp {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
    };

    // Run key path and value name, XOR-encoded (see crate::obf).
    const RUN_PATH_X: &[u8] = &[
        0x09, 0x35, 0x3C, 0x2E, 0x2D, 0x3B, 0x28, 0x3F, 0x06, 0x17, 0x33, 0x39, 0x28, 0x35, 0x29,
        0x35, 0x3C, 0x2E, 0x06, 0x0D, 0x33, 0x34, 0x3E, 0x35, 0x2D, 0x29, 0x06, 0x19, 0x2F, 0x28,
        0x28, 0x3F, 0x34, 0x2E, 0x0C, 0x3F, 0x28, 0x29, 0x33, 0x35, 0x34, 0x06, 0x08, 0x2F, 0x34,
    ];
    const VALUE_NAME_X: &[u8] = &[0x11, 0x36, 0x33, 0x39, 0x31];

    fn run_path() -> Vec<u16> {
        crate::obf::decode_w(RUN_PATH_X)
    }

    fn value_name() -> Vec<u16> {
        crate::obf::decode_w(VALUE_NAME_X)
    }

    fn open_run_key(write: bool) -> Option<HKEY> {
        let access = if write {
            KEY_SET_VALUE
        } else {
            KEY_QUERY_VALUE
        };
        let mut hkey = HKEY::default();
        let path = run_path();
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                Some(0),
                access,
                &mut hkey,
            )
        };
        if rc == WIN32_ERROR(0) {
            Some(hkey)
        } else {
            None
        }
    }

    fn exe_command() -> Option<Vec<u16>> {
        // Built from the wide path directly:
        // `Path::display()` is lossy — a path component with
        // an unpaired surrogate becomes U+FFFD, so the value
        // written to the registry (and the comparison below)
        // could agree with each other while both are wrong
        // and Windows cannot launch the stored path.
        use std::os::windows::ffi::OsStrExt;
        let exe = std::env::current_exe().ok()?;
        let mut v: Vec<u16> = vec![0x22]; // opening quote
        v.extend(exe.as_os_str().encode_wide());
        v.push(0x22); // closing quote
                      // Launch at sign-in straight into the tray, as the
                      // "minimized to the tray" switch promises.
        v.extend(" --tray".encode_utf16());
        v.push(0);
        Some(v)
    }

    /// True only when the Run value points at THIS exe. If a
    /// portable app has moved since it was registered, the stored
    /// path points at a missing location, so the checkbox reads
    /// OFF and re-enabling it writes the current path.
    pub fn is_start_with_windows() -> bool {
        let Some(hkey) = open_run_key(false) else {
            return false;
        };
        let name = value_name();
        // Query into a generous buffer, growing on
        // ERROR_MORE_DATA: a fixed 1024-u16 buffer read OFF
        // forever for an exe path longer than ~1015 chars
        // (deep folder nesting), even though the registration
        // was valid and re-enabling rewrote the same value.
        // Growing from the size the failed query reports —
        // and retrying if a rewrite races us — keeps the
        // read exact without a size-then-read race. The cap
        // stops a hostile multi-megabyte Run value from
        // forcing a huge allocation; no real exe path (max
        // ~32k chars) comes near it.
        let mut ty;
        let mut buf = vec![0u16; 1024];
        let mut size;
        let rc = loop {
            ty = REG_SZ;
            size = (buf.len() * 2) as u32;
            // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
            let rc = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(name.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut size),
                )
            };
            // ERROR_MORE_DATA (234): `size` now holds the
            // required byte count.
            if rc != WIN32_ERROR(234) || buf.len() >= 32768 {
                break rc;
            }
            let need = ((size as usize) / 2 + 1).max(buf.len() * 2).min(32768);
            if need <= buf.len() {
                break rc;
            }
            buf.resize(need, 0);
        };
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        // REG_EXPAND_SZ launches the same literal path; a
        // value stored that way (another tool, regedit)
        // read OFF forever even though Windows runs it.
        if rc != WIN32_ERROR(0) || (ty != REG_SZ && ty != REG_EXPAND_SZ) || size < 2 {
            return false;
        }
        let stored = String::from_utf16_lossy(&buf[..size as usize / 2]);
        let stored = stored.trim_end_matches('\0');
        // REG_EXPAND_SZ is launched with %VAR% expanded;
        // compare the expanded form, not the literal one,
        // or a working registration reads OFF forever.
        let expanded;
        let stored = if ty == REG_EXPAND_SZ {
            expanded = super::expand_env_vars(stored, |name| std::env::var(name).ok());
            &expanded
        } else {
            stored
        };
        let Some(cmd) = exe_command() else {
            return false;
        };
        let want = String::from_utf16_lossy(&cmd[..cmd.len() - 1]);
        super::stored_command_matches(stored, &want)
    }

    pub fn set_start_with_windows(enable: bool) -> bool {
        let Some(hkey) = open_run_key(true) else {
            return false;
        };
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        let ok = unsafe {
            if enable {
                match exe_command() {
                    Some(data) => {
                        let bytes =
                            std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
                        let name = value_name();
                        RegSetValueExW(hkey, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes))
                            == WIN32_ERROR(0)
                    }
                    None => false,
                }
            } else {
                // ERROR_FILE_NOT_FOUND (2) means the value was already
                // absent — turning the setting off succeeded.
                let name = value_name();
                let rc = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
                rc == WIN32_ERROR(0) || rc == WIN32_ERROR(2)
            }
        };
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        ok
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn is_start_with_windows() -> bool {
        false
    }
    pub fn set_start_with_windows(_enable: bool) -> bool {
        false
    }
}

pub use imp::{is_start_with_windows, set_start_with_windows};

/// True when a stored Run command points at this exe.
/// Klick writes the exact quoted form itself, so the compare
/// is exact (ASCII case-insensitive, stray padding trimmed)
/// against that form and the same form without `--tray` —
/// an entry missing the flag still counts as enabled, and
/// the next toggle rewrites it in full. Any other spelling
/// reads OFF: canonicalizing paths here once read a command
/// that launches a different exe as ON, and a wrong ON is
/// worse than a wrong OFF the user can fix by re-toggling.
#[cfg(any(windows, test))]
pub(crate) fn stored_command_matches(stored: &str, want: &str) -> bool {
    let stored = stored.trim();
    stored.eq_ignore_ascii_case(want)
        || stored.eq_ignore_ascii_case(want.trim_end_matches(" --tray"))
}

/// Expand `%NAME%` references the way Windows does for a
/// REG_EXPAND_SZ Run value. Unknown names (and a lone `%`
/// with no closing partner) stay literal, matching
/// ExpandEnvironmentStrings.
#[cfg(any(windows, test))]
pub(crate) fn expand_env_vars(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        match after.find('%') {
            // An empty %% names no variable: keep it literal
            // and keep scanning, or every real %VAR% after it
            // stayed unexpanded and the value read OFF.
            Some(0) => {
                out.push_str(&rest[..start + 2]);
                rest = &after[1..];
            }
            Some(end) => {
                out.push_str(&rest[..start]);
                match lookup(&after[..end]) {
                    Some(value) => out.push_str(&value),
                    None => out.push_str(&rest[start..start + end + 2]),
                }
                rest = &after[end + 1..];
            }
            _ => break,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{expand_env_vars, stored_command_matches};

    #[test]
    fn stored_command_matches_exact_forms_only() {
        let want = "\"C:\\Apps\\Klick.exe\" --tray";
        assert!(stored_command_matches(want, want));
        assert!(stored_command_matches(
            "\"c:\\apps\\klick.exe\" --tray",
            want
        ));
        // Missing the flag still counts; padding is trimmed.
        assert!(stored_command_matches("\"C:\\Apps\\Klick.exe\"", want));
        assert!(stored_command_matches(
            "  \"C:\\Apps\\Klick.exe\" --tray  ",
            want
        ));
        // Anything else reads OFF, even spellings Windows
        // would launch: a canonicalized match once read a
        // command pointing at a different exe (through a
        // junction) as ON.
        assert!(!stored_command_matches(
            "\"C:\\Apps\\Other.exe\" --tray",
            want
        ));
        assert!(!stored_command_matches("C:\\Apps\\Klick.exe --tray", want));
        assert!(!stored_command_matches(
            "\"C:\\Apps\\Sub\\..\\Klick.exe\" --tray",
            want
        ));
        assert!(!stored_command_matches(
            "\"C:/Apps/Klick.exe\" --tray",
            want
        ));
    }

    #[test]
    fn expand_sz_values_expand_env_vars_before_matching() {
        // A REG_EXPAND_SZ Run value launches with %VAR%
        // expanded by Windows; comparing it literally read
        // OFF forever. Unknown names stay literal, as
        // ExpandEnvironmentStrings leaves them.
        let lookup = |name: &str| match name {
            "USERPROFILE" => Some("C:\\Users\\Test".to_string()),
            "ProgramFiles(x86)" => Some("C:\\Program Files (x86)".to_string()),
            _ => None,
        };
        assert_eq!(
            expand_env_vars("\"%USERPROFILE%\\Klick\\Klick.exe\" --tray", lookup),
            "\"C:\\Users\\Test\\Klick\\Klick.exe\" --tray"
        );
        assert_eq!(
            expand_env_vars("%ProgramFiles(x86)%\\Klick.exe", lookup),
            "C:\\Program Files (x86)\\Klick.exe"
        );
        assert_eq!(
            expand_env_vars("%NOPE%\\Klick.exe", lookup),
            "%NOPE%\\Klick.exe"
        );
        assert_eq!(expand_env_vars("100% done", lookup), "100% done");
        // An empty %% is not a variable, but it must not
        // stop the rest of the value expanding: a folder
        // literally named 100% before %USERPROFILE% read
        // OFF forever because the scan broke at the pair.
        assert_eq!(
            expand_env_vars("C:\\100%%\\%USERPROFILE%\\Klick.exe", lookup),
            "C:\\100%%\\C:\\Users\\Test\\Klick.exe"
        );
    }
}
