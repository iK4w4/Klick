//! Klick — a precise, human-like auto clicker for Windows.
//! Entry point only: wires config, engine, hotkeys, the tray and the
//! egui app together.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod diag;
mod engine;
mod hotkey;
mod icon;
mod obf;
mod random;
mod scheduler;
mod startup;
mod state;
mod stats;
mod system;
mod tray;
mod ui;

use std::sync::atomic::Ordering;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    // A show-request listener that could not start is routed
    // to the startup warning once the shared state exists
    // (below), never left as a log line only.
    #[cfg(windows)]
    let mut show_listener_warning: Option<String>;
    // Single instance: a second launch would double the click rate and
    // race the config file. A second launch asks the running copy to
    // show its window, then exits. A copy relaunched as admin
    // (`--restarted`) waits up to ~30 s for the previous copy to close
    // first: that copy exits by design (it launched this one), so the
    // wait must outlast a slow shutdown — giving up early would
    // leave no Klick running at all.
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;
        let restarted = std::env::args().skip(1).any(|a| a == "--restarted");
        let mut attempts = if restarted { 300 } else { 1 };
        loop {
            // SAFETY: CreateMutexW with a static wide name; the handle is
            // intentionally leaked so the mutex stays held for the process.
            let outcome = unsafe {
                match CreateMutexW(None, true, windows::core::w!("Klick-SingleInstance")) {
                    Ok(handle) => {
                        if GetLastError() == ERROR_ALREADY_EXISTS {
                            let _ = CloseHandle(handle);
                            Some(false)
                        } else {
                            Some(true)
                        }
                    }
                    Err(_) => None,
                }
            };
            match outcome {
                Some(true) => break,
                None => {
                    diag::log("Klick: single-instance guard failed; running unguarded");
                    break;
                }
                Some(false) => {
                    attempts -= 1;
                    if attempts == 0 {
                        system::signal_running_copy();
                        diag::log(if restarted {
                            "Klick: the previous copy did not close in time; admin restart given up"
                        } else {
                            "Klick: already running; showed the running copy"
                        });
                        return Ok(());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
        show_listener_warning = system::listen_for_show_requests();
        system::disable_power_throttling();
    }

    // Per-monitor DPI awareness before any window exists, so fixed
    // screen coordinates land on the right pixel on mixed-DPI setups.
    #[cfg(windows)]
    // SAFETY: no pointers are passed; must run before any window exists.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    let cfg = config::load_config();
    // `--tray` is passed by the Start-with-Windows entry.
    let launched_to_tray = std::env::args()
        .skip(1)
        .any(|a| a.eq_ignore_ascii_case("--tray"));
    ui::LAUNCH_TO_TRAY.store(launched_to_tray, Ordering::SeqCst);
    let start_minimized = cfg.app.start_minimized || launched_to_tray;
    // Fixed frame: exactly 960x660, not resizable, no maximize or
    // fullscreen. Saved sizes are ignored. The only smaller size
    // possible is the monitor-work-area clamp, so a small display
    // or high scaling gets a fixed window that still fits whole.
    let fixed_size = ui::fixed_window_size(system::window_work_area_capacity());
    ui::set_initial_window(fixed_size);

    let shared = Arc::new(state::SharedState::new(cfg));
    #[cfg(windows)]
    if let Some(warning) = show_listener_warning.take() {
        shared.set_startup_warning(warning);
    }

    engine::spawn_engine(shared.clone());
    hotkey::spawn_hotkeys(shared.clone());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([fixed_size.0, fixed_size.1])
            .with_min_inner_size([fixed_size.0, fixed_size.1])
            .with_max_inner_size([fixed_size.0, fixed_size.1])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_maximized(false)
            .with_fullscreen(false)
            .with_visible(!start_minimized)
            .with_icon(icon::egui_icon(256)),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Klick",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, shared)) as Box<dyn eframe::App>)),
    );
    if let Err(e) = &result {
        diag::log(&format!("Klick: window failed to start: {e}"));
    }
    result
}
