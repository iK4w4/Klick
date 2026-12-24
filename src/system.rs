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
//! * **Safe frame.** The monitor work area is converted to the
//!   largest logical inner size whose whole window frame still fits,
//!   so the UI minimum can stay at the clean default size normally
//!   without becoming unusable on a small/high-scaling display.
//!   Size alone is not enough: after a taskbar/monitor change
//!   while hidden or minimized, the origin can sit partly
//!   outside the work area, so the frame's position is clamped
//!   into the work area on size change and on show/restore.

/// A physical-pixel rect: (left, top, right, bottom).
pub type PxRect = (i32, i32, i32, i32);

/// The origin `rect` must move to so the whole rect sits
/// inside `work`, or `None` when it already does. A rect
/// larger than the work area on an axis aligns to the work
/// area's start on that axis (it cannot fit whole; the
/// title bar / top-left staying reachable is the best
/// placement). Pure math, unit-tested on any host.
pub fn clamp_origin_into_work(rect: PxRect, work: PxRect) -> Option<(i32, i32)> {
    let axis = |start: i32, end: i32, work_start: i32, work_end: i32| {
        // Saturating throughout: edge coordinates must pin
        // to the work start, never panic (debug) or wrap to
        // a bogus size (release).
        // An inverted rect/work area has zero size, never
        // negative: a negative size would widen the clamp
        // range past the work end.
        let size = end.saturating_sub(start).max(0);
        let span = work_end.saturating_sub(work_start).max(0);
        if size >= span {
            work_start
        } else {
            start.clamp(work_start, work_end.saturating_sub(size))
        }
    };
    let x = axis(rect.0, rect.2, work.0, work.2);
    let y = axis(rect.1, rect.3, work.1, work.3);
    if (x, y) == (rect.0, rect.1) {
        None
    } else {
        Some((x, y))
    }
}

/// Buffer capacity (UTF-16 units, incl. the NUL) for a
/// foreground title of `reported_len` units, or `None` for
/// an empty/failed length query. Capped at 4096 units: the
/// auto-switch name is at most 128 chars, so a longer title
/// only needs its first 4096 units searched, and a hostile
/// length cannot force a huge allocation. Pure math,
/// unit-tested on any host.
pub fn title_capacity(reported_len: i32) -> Option<usize> {
    if reported_len <= 0 {
        None
    } else {
        Some((reported_len as usize).min(4096) + 1)
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use windows::core::{w, BOOL};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    };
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
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
        SetWindowPos, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYCAPTION, SM_CYSIZEFRAME,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNORMAL,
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
    /// Returns a startup warning when the listener could not
    /// start: launching Klick again then cannot bring this
    /// copy's window back, which the user must be told, not
    /// just the log. (`main` routes it to the shared warning
    /// slot once that exists.)
    pub fn listen_for_show_requests() -> Option<String> {
        // SAFETY: Win32 FFI; the event handle lives for the process.
        let Ok(event) = (unsafe { CreateEventW(None, false, false, w!("Klick-ShowWindow")) })
        else {
            crate::diag::log("Klick: show-window event could not be created");
            return Some(
                "Launching Klick again will not bring this window back. Restart Klick.".to_string(),
            );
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
            return Some(
                "Launching Klick again will not bring this window back. Restart Klick.".to_string(),
            );
        }
        None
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

    /// Cached main-window handle for work-area checks. The title
    /// changes while clicking, so rediscovering it by title every
    /// frame would be fragile; the cached handle is revalidated by
    /// process id before every use.
    static MAIN_WINDOW: AtomicUsize = AtomicUsize::new(0);

    fn own_main_window() -> Option<HWND> {
        let cached = MAIN_WINDOW.load(Ordering::SeqCst);
        if cached != 0 {
            let hwnd = HWND(cached as *mut core::ffi::c_void);
            // SAFETY: querying a possibly stale handle is safe; the
            // process-id check rejects a recycled handle.
            let ours = unsafe {
                if !IsWindow(Some(hwnd)).as_bool() {
                    false
                } else {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    pid == std::process::id()
                }
            };
            if ours {
                return Some(hwnd);
            }
            MAIN_WINDOW.store(0, Ordering::SeqCst);
        }

        // Enumerate top-level windows instead of FindWindowW(title):
        // another app may also have a window titled "Klick", and
        // FindWindowW could return that one first. The exact title
        // plus this process id identifies our main window even
        // while it is hidden in the tray.
        struct Search {
            pid: u32,
            found: usize,
        }
        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: lparam points to the Search owned by
            // own_main_window for the whole EnumWindows call.
            let search = unsafe { &mut *(lparam.0 as *mut Search) };
            let mut pid = 0u32;
            // SAFETY: hwnd is a top-level window from EnumWindows.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid != search.pid {
                return BOOL(1);
            }
            let mut title = [0u16; 32];
            // SAFETY: writable title buffer.
            let len = unsafe { GetWindowTextW(hwnd, &mut title) };
            if len <= 0 {
                return BOOL(1);
            }
            let title = String::from_utf16_lossy(&title[..len as usize]);
            if title == "Klick" || title == "Klick \u{b7} Clicking" {
                search.found = hwnd.0 as usize;
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut search = Search {
            pid: std::process::id(),
            found: 0,
        };
        // SAFETY: callback and Search outlive the synchronous call.
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize)) };
        if search.found == 0 {
            return None;
        }
        MAIN_WINDOW.store(search.found, Ordering::SeqCst);
        Some(HWND(search.found as *mut core::ffi::c_void))
    }

    fn monitor_capacity(monitor: HMONITOR, frame_px: Option<(i32, i32)>) -> Option<(f32, f32)> {
        if monitor.0.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: MONITORINFO is correctly sized and writable.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return None;
        }
        let work_w = info.rcWork.right - info.rcWork.left;
        let work_h = info.rcWork.bottom - info.rcWork.top;
        if work_w <= 0 || work_h <= 0 {
            return None;
        }

        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        // SAFETY: valid monitor handle and writable DPI outputs.
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
        let dpi_x = dpi_x.max(1);
        let dpi_y = dpi_y.max(1);

        // The fixed size is an INNER size, while the work area has
        // to contain the title bar and frame too. Reserve the frame
        // explicitly; otherwise a nominally fitting fixed size
        // still parks part of the window under the taskbar/off-screen.
        let (frame_w, frame_h) = frame_px.unwrap_or_else(|| {
            // SAFETY: metric queries have no pointer arguments.
            unsafe {
                let border_x = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi_x)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_x);
                let border_y = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi_y)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_y);
                (
                    2 * border_x.max(0),
                    GetSystemMetricsForDpi(SM_CYCAPTION, dpi_y).max(0) + 2 * border_y.max(0),
                )
            }
        });
        let inner_w = (work_w - frame_w.max(0)).max(1) as f32 * 96.0 / dpi_x as f32;
        let inner_h = (work_h - frame_h.max(0)).max(1) as f32 * 96.0 / dpi_y as f32;
        // Floor to whole logical points: rounding up could recreate
        // the one-point overflow this calculation exists to prevent.
        Some((inner_w.floor().max(1.0), inner_h.floor().max(1.0)))
    }

    /// Largest logical inner size that fits the relevant monitor
    /// work area including the window frame. Before the window
    /// exists this uses the cursor's monitor (where the user just
    /// launched from); afterwards it follows Klick's own window
    /// across monitors and scaling/taskbar changes.
    pub fn window_work_area_capacity() -> Option<(f32, f32)> {
        if let Some(hwnd) = own_main_window() {
            let mut outer = RECT::default();
            let mut client = RECT::default();
            // A minimized window reports a placeholder rect, not
            // its restored frame; deriving frame thickness from it
            // would shrink the fixed size while minimized. Use the
            // metric estimate then, and exact rects only for a
            // normal/hidden window with plausible frame sizes.
            // SAFETY: valid own window handle and writable rects.
            let frame = unsafe {
                if IsIconic(hwnd).as_bool() {
                    None
                } else if GetWindowRect(hwnd, &mut outer).is_ok()
                    && GetClientRect(hwnd, &mut client).is_ok()
                {
                    let frame_w = (outer.right - outer.left) - (client.right - client.left);
                    let frame_h = (outer.bottom - outer.top) - (client.bottom - client.top);
                    if (0..=200).contains(&frame_w) && (0..=300).contains(&frame_h) {
                        Some((frame_w, frame_h))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            // SAFETY: valid own window handle.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            return monitor_capacity(monitor, frame);
        }

        let mut cursor = POINT { x: 0, y: 0 };
        // SAFETY: writable point; failure leaves the primary-monitor
        // origin, which MonitorFromPoint still resolves sensibly.
        let _ = unsafe { GetCursorPos(&mut cursor) };
        // SAFETY: point query only.
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        monitor_capacity(monitor, None)
    }

    /// Move Klick's own window wholly inside its monitor's
    /// work area (`rcWork`, physical pixels) when its origin
    /// sits partly outside — after a taskbar/monitor change
    /// while hidden or minimized, or a first placement the OS
    /// parked half off-screen. Size is untouched (the fixed
    /// frame logic owns it) and the window is not activated.
    /// Returns true when the window was found and checked
    /// (moved or already inside); false when there is no
    /// usable window rect yet (not created, minimized
    /// placeholder), so the caller keeps the correction
    /// pending instead of dropping it.
    pub fn clamp_own_window_into_work_area() -> bool {
        let Some(hwnd) = own_main_window() else {
            return false;
        };
        let mut outer = RECT::default();
        // SAFETY: valid own window handle and writable rect.
        let usable =
            unsafe { !IsIconic(hwnd).as_bool() && GetWindowRect(hwnd, &mut outer).is_ok() };
        if !usable || outer.right <= outer.left || outer.bottom <= outer.top {
            return false;
        }
        // SAFETY: valid own window handle.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if monitor.0.is_null() {
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: MONITORINFO is correctly sized and writable.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return false;
        }
        let rect = (outer.left, outer.top, outer.right, outer.bottom);
        let work = (
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        );
        if let Some((x, y)) = super::clamp_origin_into_work(rect, work) {
            // SAFETY: valid own window handle; size, z-order
            // and activation are explicitly left alone. A
            // failed move keeps the correction pending for
            // the watchdog retry instead of dropping it.
            return unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            }
            .is_ok();
        }
        true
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

    /// Title of the window in front, if any. One GetWindowTextW
    /// per call; the auto-switch watcher polls this at 500 ms,
    /// which is nothing next to the trigger thread's 2 ms loop.
    pub fn foreground_title() -> Option<String> {
        // SAFETY: Win32 FFI with valid arguments; the buffer is local.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            // Size the buffer from the reported length: a
            // fixed 256-unit buffer truncated long titles
            // (browser/document windows), so an auto-switch
            // name past char 255 never matched.
            let capacity = super::title_capacity(GetWindowTextLengthW(hwnd))?;
            let mut title = vec![0u16; capacity];
            let len = GetWindowTextW(hwnd, &mut title);
            if len <= 0 {
                return None;
            }
            let s = String::from_utf16_lossy(&title[..len as usize]);
            if s.trim().is_empty() {
                None
            } else {
                Some(s)
            }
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
    pub fn listen_for_show_requests() -> Option<String> {
        None
    }
    pub fn signal_running_copy() {}
    pub fn disable_power_throttling() {}
    pub fn window_work_area_capacity() -> Option<(f32, f32)> {
        None
    }
    pub fn clamp_own_window_into_work_area() -> bool {
        // No window to clamp on this host; report "checked"
        // so a pending correction does not retry forever.
        true
    }
    pub fn foreground_title() -> Option<String> {
        None
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::{clamp_origin_into_work, title_capacity};

    #[test]
    fn title_buffer_fits_long_titles() {
        // The auto-switch match reads the foreground title:
        // a fixed 256-unit buffer truncated long titles
        // (browser/document windows), so a configured name
        // past char 255 never matched. Capacity follows the
        // reported length (+1 for the NUL), capped so a
        // hostile length cannot force a huge allocation.
        assert_eq!(title_capacity(0), None);
        assert_eq!(title_capacity(-1), None);
        assert_eq!(title_capacity(10), Some(11));
        assert_eq!(title_capacity(300), Some(301));
        assert_eq!(title_capacity(i32::MAX), Some(4097));
    }

    #[test]
    fn origin_inside_work_area_is_left_alone() {
        // 960x660-ish frame well inside a 1920x1040 work area.
        assert_eq!(
            clamp_origin_into_work((100, 80, 1060, 740), (0, 0, 1920, 1040)),
            None
        );
        // Flush with the edges is inside, not outside.
        assert_eq!(
            clamp_origin_into_work((960, 380, 1920, 1040), (0, 0, 1920, 1040)),
            None
        );
    }

    #[test]
    fn origin_partly_outside_is_clamped_in() {
        let work = (0, 0, 1920, 1040);
        // Taskbar grew: bottom hangs 60 px under the work area.
        assert_eq!(
            clamp_origin_into_work((100, 440, 1060, 1100), work),
            Some((100, 380))
        );
        // Monitor removed: origin past the right edge.
        assert_eq!(
            clamp_origin_into_work((1500, 80, 2460, 740), work),
            Some((960, 80))
        );
        // Negative origin (left/top taskbar, second monitor gone).
        assert_eq!(
            clamp_origin_into_work((-200, -50, 760, 610), work),
            Some((0, 0))
        );
        // Work area not at the origin (left taskbar / offset monitor).
        assert_eq!(
            clamp_origin_into_work((0, 0, 960, 660), (80, 0, 2000, 1040)),
            Some((80, 0))
        );
    }

    #[test]
    fn oversized_frame_aligns_to_work_start() {
        // Wider/taller than the work area: cannot fit whole,
        // so the top-left (title bar) stays reachable.
        assert_eq!(
            clamp_origin_into_work((50, 50, 2050, 1150), (0, 0, 1920, 1040)),
            Some((0, 0))
        );
        // Oversized on one axis only: the other still clamps.
        assert_eq!(
            clamp_origin_into_work((50, 900, 2050, 1200), (0, 0, 1920, 1040)),
            Some((0, 740))
        );
    }

    #[test]
    fn extreme_rects_do_not_overflow() {
        // Plain i32 subtraction panics (debug) / wraps
        // (release) on edge coordinates; the pure helper
        // must pin to the work start instead.
        assert_eq!(
            clamp_origin_into_work((i32::MIN, i32::MIN, i32::MAX, i32::MAX), (0, 0, 1920, 1040)),
            Some((0, 0))
        );
        assert_eq!(
            clamp_origin_into_work(
                (100, 80, 1060, 740),
                (i32::MIN, i32::MIN, i32::MAX, i32::MAX)
            ),
            None
        );
        // An inverted rect (end before start) has no size;
        // treating it as negative widened the clamp range
        // past the work area and placed the origin outside.
        assert_eq!(
            clamp_origin_into_work((5000, 5000, 4000, 4000), (0, 0, 1920, 1040)),
            Some((1920, 1040))
        );
    }
}
