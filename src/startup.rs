//! Start with Windows via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Real registry writes — no placeholder. Windows only.

#[cfg(windows)]
mod imp {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ,
        REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ,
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

    /// Open the Run key, creating it when `create` (enabling:
    /// a profile where the Run key was never created or was
    /// deleted read as a permanent failure before, because
    /// `RegOpenKeyExW` cannot create it). The error code is
    /// kept so callers can tell "no key" (nothing registered)
    /// from a real failure.
    fn open_run_key(access: REG_SAM_FLAGS, create: bool) -> Result<HKEY, WIN32_ERROR> {
        let mut hkey = HKEY::default();
        let path = run_path();
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        let rc = unsafe {
            if create {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    Some(0),
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    access,
                    None,
                    &mut hkey,
                    None,
                )
            } else {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    Some(0),
                    access,
                    &mut hkey,
                )
            }
        };
        if rc == WIN32_ERROR(0) {
            Ok(hkey)
        } else {
            Err(rc)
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

    enum Stored {
        /// No value under our name.
        Absent,
        /// The stored command, wide units, `%VAR%` expanded
        /// for REG_EXPAND_SZ. Compared as units, never via
        /// `from_utf16_lossy`: distinct unpaired surrogates
        /// both collapse to U+FFFD there, so a command
        /// pointing at a different exe could read as ours.
        Value(Vec<u16>),
        /// Present but unreadable (wrong type, query error):
        /// it cannot be verified as ours.
        Unreadable,
    }

    fn read_stored(hkey: HKEY) -> Stored {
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
        // ERROR_FILE_NOT_FOUND (2): no value under our name.
        if rc == WIN32_ERROR(2) {
            return Stored::Absent;
        }
        // REG_EXPAND_SZ launches the same literal path; a
        // value stored that way (another tool, regedit)
        // read OFF forever even though Windows runs it.
        if rc != WIN32_ERROR(0) || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
            return Stored::Unreadable;
        }
        let mut stored = buf[..size as usize / 2].to_vec();
        while stored.last() == Some(&0) {
            stored.pop();
        }
        // REG_EXPAND_SZ is launched with %VAR% expanded;
        // compare the expanded form, not the literal one,
        // or a working registration reads OFF forever.
        if ty == REG_EXPAND_SZ {
            use std::os::windows::ffi::OsStrExt;
            stored = super::expand_env_vars_wide(&stored, |name| {
                std::env::var_os(name).map(|v| v.encode_wide().collect())
            });
        }
        Stored::Value(stored)
    }

    /// True when the stored command points at THIS exe.
    fn stored_is_ours(stored: &[u16]) -> bool {
        match exe_command() {
            // exe_command carries the trailing NUL for writing.
            Some(cmd) => super::stored_command_matches_wide(stored, &cmd[..cmd.len() - 1]),
            None => false,
        }
    }

    /// True only when the Run value points at THIS exe. If a
    /// portable app has moved since it was registered, the stored
    /// path points at a missing location, so the checkbox reads
    /// OFF and re-enabling it writes the current path.
    pub fn is_start_with_windows() -> bool {
        let Ok(hkey) = open_run_key(KEY_QUERY_VALUE, false) else {
            return false;
        };
        let stored = read_stored(hkey);
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        match stored {
            Stored::Value(units) => stored_is_ours(&units),
            _ => false,
        }
    }

    pub fn set_start_with_windows(enable: bool) -> bool {
        if enable {
            // Create the Run key if it does not exist yet.
            let Ok(hkey) = open_run_key(KEY_SET_VALUE, true) else {
                return false;
            };
            // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
            let ok = unsafe {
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
            };
            // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return ok;
        }
        // Disabling deletes only a value verified as this
        // exe's: the entry under our name may belong to
        // another copy (moved portable install), and deleting
        // it would unregister that copy, not this one.
        let hkey = match open_run_key(KEY_QUERY_VALUE | KEY_SET_VALUE, false) {
            Ok(hkey) => hkey,
            // ERROR_FILE_NOT_FOUND (2): no Run key at all, so
            // this exe is not registered — already off.
            Err(WIN32_ERROR(2)) => return true,
            Err(_) => return false,
        };
        let ok = match read_stored(hkey) {
            Stored::Absent => true,
            // Present but unverifiable: never delete blind.
            Stored::Unreadable => false,
            Stored::Value(units) if !stored_is_ours(&units) => {
                crate::diag::log(
                    "Klick: startup entry points at a different copy; leaving it registered",
                );
                // This exe is not registered, which is the
                // state disabling asks for.
                true
            }
            Stored::Value(_) => {
                let name = value_name();
                // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
                let rc = unsafe { RegDeleteValueW(hkey, PCWSTR(name.as_ptr())) };
                // ERROR_FILE_NOT_FOUND (2) means the value was
                // already absent — turning off succeeded.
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
/// Compared as wide units, never lossy-decoded: distinct
/// unpaired surrogates collapse to the same U+FFFD in a
/// lossy String, which read a different exe's command as ON.
#[cfg(any(windows, test))]
pub(crate) fn stored_command_matches_wide(stored: &[u16], want: &[u16]) -> bool {
    fn trim(units: &[u16]) -> &[u16] {
        let is_pad = |u: &u16| *u == 0 || matches!(u, 0x09..=0x0d | 0x20);
        let start = units.iter().position(|u| !is_pad(u)).unwrap_or(units.len());
        let end = units
            .iter()
            .rposition(|u| !is_pad(u))
            .map_or(start, |i| i + 1);
        &units[start..end]
    }
    fn eq_ascii_ci(a: &[u16], b: &[u16]) -> bool {
        fn lower(u: u16) -> u16 {
            if (0x41..=0x5a).contains(&u) {
                u + 0x20
            } else {
                u
            }
        }
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| lower(*x) == lower(*y))
    }
    let stored = trim(stored);
    let want = trim(want);
    eq_ascii_ci(stored, want)
        || want
            .strip_suffix(&" --tray".encode_utf16().collect::<Vec<_>>()[..])
            .is_some_and(|bare| eq_ascii_ci(stored, bare))
}

/// Expand `%NAME%` references the way Windows does for a
/// REG_EXPAND_SZ Run value. Unknown names (and a lone `%`
/// with no closing partner) stay literal, matching
/// ExpandEnvironmentStrings. Wide throughout, so a value
/// containing unpaired surrogates survives expansion
/// unchanged instead of collapsing through a lossy decode.
#[cfg(any(windows, test))]
pub(crate) fn expand_env_vars_wide(
    s: &[u16],
    lookup: impl Fn(&str) -> Option<Vec<u16>>,
) -> Vec<u16> {
    const PERCENT: u16 = 0x25;
    let mut out: Vec<u16> = Vec::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.iter().position(|u| *u == PERCENT) {
        let after = &rest[start + 1..];
        match after.iter().position(|u| *u == PERCENT) {
            // An empty %% names no variable: keep it literal
            // and keep scanning, or every real %VAR% after it
            // stayed unexpanded and the value read OFF.
            Some(0) => {
                out.extend_from_slice(&rest[..start + 2]);
                rest = &after[1..];
            }
            Some(end) => {
                out.extend_from_slice(&rest[..start]);
                // Variable names are plain text; the lossy
                // decode only ever feeds the lookup, never
                // the compared command itself.
                match lookup(&String::from_utf16_lossy(&after[..end])) {
                    Some(value) => out.extend_from_slice(&value),
                    None => out.extend_from_slice(&rest[start..start + end + 2]),
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out.extend_from_slice(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{expand_env_vars_wide, stored_command_matches_wide};

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn stored_command_matches_exact_forms_only() {
        let want = w("\"C:\\Apps\\Klick.exe\" --tray");
        assert!(stored_command_matches_wide(&want, &want));
        assert!(stored_command_matches_wide(
            &w("\"c:\\apps\\klick.exe\" --tray"),
            &want
        ));
        // Missing the flag still counts; padding is trimmed.
        assert!(stored_command_matches_wide(
            &w("\"C:\\Apps\\Klick.exe\""),
            &want
        ));
        assert!(stored_command_matches_wide(
            &w("  \"C:\\Apps\\Klick.exe\" --tray  "),
            &want
        ));
        // Anything else reads OFF, even spellings Windows
        // would launch: a canonicalized match once read a
        // command pointing at a different exe (through a
        // junction) as ON.
        assert!(!stored_command_matches_wide(
            &w("\"C:\\Apps\\Other.exe\" --tray"),
            &want
        ));
        assert!(!stored_command_matches_wide(
            &w("C:\\Apps\\Klick.exe --tray"),
            &want
        ));
        assert!(!stored_command_matches_wide(
            &w("\"C:\\Apps\\Sub\\..\\Klick.exe\" --tray"),
            &want
        ));
        assert!(!stored_command_matches_wide(
            &w("\"C:/Apps/Klick.exe\" --tray"),
            &want
        ));
        // Unpaired surrogates compare as units: two distinct
        // ones both lossy-decode to U+FFFD, so the old String
        // compare read a different exe's path as this one.
        let mut ours = w("\"C:\\Apps\\");
        ours.push(0xd800);
        ours.extend(w("\\Klick.exe\" --tray"));
        let mut theirs = w("\"C:\\Apps\\");
        theirs.push(0xd801);
        theirs.extend(w("\\Klick.exe\" --tray"));
        assert!(stored_command_matches_wide(&ours, &ours));
        assert!(!stored_command_matches_wide(&theirs, &ours));
    }

    #[test]
    fn expand_sz_values_expand_env_vars_before_matching() {
        // A REG_EXPAND_SZ Run value launches with %VAR%
        // expanded by Windows; comparing it literally read
        // OFF forever. Unknown names stay literal, as
        // ExpandEnvironmentStrings leaves them.
        let lookup = |name: &str| match name {
            "USERPROFILE" => Some(w("C:\\Users\\Test")),
            "ProgramFiles(x86)" => Some(w("C:\\Program Files (x86)")),
            _ => None,
        };
        assert_eq!(
            expand_env_vars_wide(&w("\"%USERPROFILE%\\Klick\\Klick.exe\" --tray"), lookup),
            w("\"C:\\Users\\Test\\Klick\\Klick.exe\" --tray")
        );
        assert_eq!(
            expand_env_vars_wide(&w("%ProgramFiles(x86)%\\Klick.exe"), lookup),
            w("C:\\Program Files (x86)\\Klick.exe")
        );
        assert_eq!(
            expand_env_vars_wide(&w("%NOPE%\\Klick.exe"), lookup),
            w("%NOPE%\\Klick.exe")
        );
        assert_eq!(
            expand_env_vars_wide(&w("100% done"), lookup),
            w("100% done")
        );
        // An empty %% is not a variable, but it must not
        // stop the rest of the value expanding: a folder
        // literally named 100% before %USERPROFILE% read
        // OFF forever because the scan broke at the pair.
        assert_eq!(
            expand_env_vars_wide(&w("C:\\100%%\\%USERPROFILE%\\Klick.exe"), lookup),
            w("C:\\100%%\\C:\\Users\\Test\\Klick.exe")
        );
        // Unpaired surrogates in the literal parts survive
        // expansion byte-for-byte.
        let mut stored = w("\"C:\\");
        stored.push(0xd800);
        stored.extend(w("\\%USERPROFILE%\\Klick.exe\""));
        let mut want = w("\"C:\\");
        want.push(0xd800);
        want.extend(w("\\C:\\Users\\Test\\Klick.exe\""));
        assert_eq!(expand_env_vars_wide(&stored, lookup), want);
    }
}
