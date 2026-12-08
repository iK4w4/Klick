//! Start with Windows via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Real registry writes — no placeholder. Windows only.

#[cfg(windows)]
mod imp {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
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
        // One query into a fixed generous buffer: a
        // size-then-read pair would race any process that
        // rewrites the value between the two queries (the
        // second query would fail with ERROR_MORE_DATA and the
        // checkbox would read OFF while a valid registration
        // exists). Run values are short exe paths; 1024 u16s
        // is ample.
        let mut ty = REG_SZ;
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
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
        // SAFETY: Registry FFI; handles and buffers follow the API contract at each call.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if rc != WIN32_ERROR(0) || ty != REG_SZ || size < 2 {
            return false;
        }
        let stored = String::from_utf16_lossy(&buf[..size as usize / 2]);
        let stored = stored.trim_end_matches('\0');
        let Some(cmd) = exe_command() else {
            return false;
        };
        let want = String::from_utf16_lossy(&cmd[..cmd.len() - 1]);
        // An entry missing the flag still counts as enabled;
        // the next toggle rewrites it in the full form.
        let no_flag = want.trim_end_matches(" --tray");
        stored.eq_ignore_ascii_case(&want) || stored.eq_ignore_ascii_case(no_flag)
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
