//! Process-level Windows glue:
//!
//! * **Elevation.** Windows blocks input from a normal app into an app
//!   that runs as administrator (UIPI). Many games and launchers do —
//!   the silent reason for "it doesn't click in my game". We detect
//!   it and offer a one-click restart as administrator.
//! * **Show the running copy.** A second launch asks the running copy
//!   to show its window, then exits.
//! * **Power throttling.** Windows 11 slows timers of apps whose window
//!   is minimized or hidden (the tray), which hurt timing precision
//!   exactly when the clicker runs in the background. We opt out.

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, OpenEventW, OpenProcess, OpenProcessToken,
        ProcessPowerThrottling, SetEvent, SetProcessInformation, WaitForSingleObject,
        EVENT_MODIFY_STATE, INFINITE, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SW_SHOWNORMAL,
    };

    /// Set when another launch asked this copy to show its window.
    pub static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

    fn token_elevated(process: HANDLE) -> Option<bool> {
        // SAFETY: Win32 FFI with valid out-pointers; the token handle is closed.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let mut elevation = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            let r = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            let _ = CloseHandle(token);
            r.ok()?;
            Some(elevation.TokenIsElevated != 0)
        }
    }

    /// Is this process running as administrator?
    pub fn is_elevated() -> bool {
        static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // SAFETY: the pseudo handle needs no closing.
        *CACHE.get_or_init(|| token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false))
    }

    /// Does the app in front run as administrator while we don't?
    /// (A token we may not even open is treated as elevated: that is
    /// what an elevated process looks like from a normal one.)
    pub fn foreground_blocks_input() -> bool {
        if is_elevated() {
            return false;
        }
        // SAFETY: Win32 FFI with valid arguments; handles are closed.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return false;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                // May not even open it: that is what an elevated
                // process looks like from a normal one.
                return true;
            };
            let elevated = token_elevated(process).unwrap_or(true);
            let _ = CloseHandle(process);
            elevated
        }
    }

    /// Relaunch this exe as administrator. Returns true when Windows
    /// started it (the user accepted the UAC prompt); the caller exits.
    pub fn restart_as_admin() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        use std::os::windows::ffi::OsStrExt;
        // encode_wide, not to_string_lossy: a path containing
        // an unpaired surrogate would come back with U+FFFD in
        // it and ShellExecuteW would launch a path that does
        // not exist (the same reason startup::exe_command
        // avoids the lossy conversion).
        let exe: Vec<u16> = exe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: Win32 FFI with NUL-terminated wide strings that outlive the call.
        let r = unsafe {
            ShellExecuteW(
                None,
                w!("runas"),
                windows::core::PCWSTR(exe.as_ptr()),
                w!("--restarted"),
                None,
                SW_SHOWNORMAL,
            )
        };
        r.0 as isize > 32
    }

    /// First copy: create the "show" event and wait on it in the
    /// background. A later launch signals it via `signal_running_copy`.
    pub fn listen_for_show_requests() {
        // SAFETY: Win32 FFI; the event handle lives for the process.
        let Ok(event) = (unsafe { CreateEventW(None, false, false, w!("Klick-ShowWindow")) })
        else {
            crate::diag::log("Klick: show-window event could not be created");
            return;
        };
        let raw = event.0 as usize;
        let spawned = std::thread::Builder::new()
            .name("klick-show".into())
            .spawn(move || loop {
                let event = HANDLE(raw as *mut core::ffi::c_void);
                // SAFETY: waiting on a valid event handle owned by this process.
                let r = unsafe { WaitForSingleObject(event, INFINITE) };
                if r.0 != 0 {
                    return;
                }
                SHOW_REQUESTED.store(true, Ordering::SeqCst);
                crate::state::wake_ui();
            });
        if spawned.is_err() {
            crate::diag::log("Klick: show-window listener failed to start");
        }
    }

    /// Second copy: ask the running one to show its window.
    pub fn signal_running_copy() {
        // SAFETY: Win32 FFI; the handle is closed.
        unsafe {
            if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Klick-ShowWindow")) {
                let _ = SetEvent(h);
                let _ = CloseHandle(h);
            }
        }
    }

    /// Keep full timer precision while minimized / in the tray.
    pub fn disable_power_throttling() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        // SAFETY: Win32 FFI with a pointer to a correctly sized struct.
        unsafe {
            let _ = SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                &state as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::atomic::AtomicBool;
    pub static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);
    pub fn is_elevated() -> bool {
        false
    }
    pub fn foreground_blocks_input() -> bool {
        false
    }
    pub fn restart_as_admin() -> bool {
        false
    }
    pub fn listen_for_show_requests() {}
    pub fn signal_running_copy() {}
    pub fn disable_power_throttling() {}
}

pub use imp::*;
