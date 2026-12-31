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
mod profiles;
mod random;
mod scheduler;
mod startup;
mod state;
mod stats;
mod system;
mod tray;
mod ui;
mod update;

use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Is `flag` among the command-line arguments? Scans
/// `args_os`, never `args`: the latter panics on a
/// non-Unicode argument (an unpaired surrogate from a
/// shortcut), killing startup before any window. A lossy
/// conversion can never equal an ASCII flag, so such an
/// argument is simply not the flag.
fn has_flag(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    flag: &str,
    ignore_case: bool,
) -> bool {
    args.into_iter().any(|a| {
        let a = a.to_string_lossy();
        if ignore_case {
            a.eq_ignore_ascii_case(flag)
        } else {
            a == flag
        }
    })
}

/// May a failed window attempt retry with MSAA off? Only
/// the 4x attempt, and only when it failed before the app's
/// first logic pass — after that, recreating the app resets
/// live state and the failure was never about MSAA.
fn msaa_retry_allowed(multisampling: u16, logic_ran: bool) -> bool {
    multisampling != 0 && !logic_ran
}

fn main() -> eframe::Result<()> {
    // A show-request listener that could not start is routed
    // to the startup warning once the shared state exists
    // (below), never left as a log line only.
    #[cfg(windows)]
    let mut show_listener_warning: Option<String>;
    // False only when the single-instance guard itself failed:
    // this copy then runs unguarded and must touch no update
    // accounting (see update::set_claim_held).
    #[cfg(windows)]
    let mut claim_held = true;
    // Single instance: a second launch would double the click rate and
    // race the config file. A second launch asks the running copy to
    // show its window, then exits. A copy relaunched as admin
    // (`--restarted`) waits up to ~30 s for the previous copy to close
    // first: that copy exits by design (it launched this one), so the
    // wait must outlast a slow shutdown — giving up early would
    // leave no Klick running at all.
    #[cfg(windows)]
    {
        let restarted = has_flag(std::env::args_os().skip(1), "--restarted", false);
        // The copy an update just installed (or a rollback just
        // restored) spawns while the previous copy is still
        // closing: same wait as an admin restart, so the
        // handoff never ends with no Klick running.
        let updated = has_flag(std::env::args_os().skip(1), update::UPDATED_ARG, false);
        let mut attempts = if restarted || updated { 300 } else { 1 };
        claim_held = loop {
            match system::claim_single_instance() {
                system::SingleInstance::Claimed => break true,
                system::SingleInstance::Failed(code) => {
                    diag::log(&format!(
                        "Klick: single-instance guard failed (error {code}); running unguarded"
                    ));
                    break false;
                }
                // Occupied includes ACCESS_DENIED: a copy
                // running as administrator holds the mutex at
                // high integrity. That is a running copy,
                // never a licence to run beside it.
                system::SingleInstance::Occupied => {
                    attempts -= 1;
                    if attempts == 0 {
                        // The running copy claims the mutex a
                        // moment before its show event exists;
                        // a launch inside that gap signalled
                        // nothing and exited, leaving a
                        // tray-hidden copy hidden. Retry
                        // briefly: a genuinely denied signal
                        // (older admin copy) only delays this
                        // exit by the same second.
                        let mut signalled = system::signal_running_copy();
                        if !signalled && !restarted && !updated {
                            for _ in 0..20 {
                                std::thread::sleep(std::time::Duration::from_millis(50));
                                signalled = system::signal_running_copy();
                                if signalled {
                                    break;
                                }
                            }
                        }
                        diag::log(if restarted || updated {
                            "Klick: the previous copy did not close in time; restart given up"
                        } else if signalled {
                            "Klick: already running; showed the running copy"
                        } else {
                            "Klick: already running; could not ask it to show its window"
                        });
                        return Ok(());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        };
        update::set_claim_held(claim_held);
        show_listener_warning = system::listen_for_show_requests();
        system::disable_power_throttling();
        // With the single-instance claim held, count this start
        // against a pending update: a new exe that never
        // reaches its first logic pass rolls back to the
        // previous one after a few tries. A second launch
        // beside a running copy never reaches here, so it can
        // never trigger a rollback under it.
        // Without the claim another copy may be live: sweeping
        // its update litter or counting this start against a
        // pending update could roll back under it. Run
        // unguarded, but touch none of that accounting.
        if claim_held {
            if let Ok(exe) = std::env::current_exe() {
                // Claim held: no live copy can be mid-write, so
                // crash litter from marker/staging writes can go.
                update::sweep_update_litter(&exe);
                if update::update_launch_attempt(&exe, update::CURRENT_VERSION) {
                    diag::log("Klick: update did not start; rolled back to the previous version");
                    match update::relaunch_updated(&exe) {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            // The exe on disk is the restored copy;
                            // running this failed build instead would
                            // also misreport the rollback. Exit: the
                            // next manual open starts the old exe.
                            diag::log(&format!(
                            "Klick: rollback reopen failed ({e}); closing so the restored copy opens next"
                        ));
                            return Ok(());
                        }
                    }
                }
            }
        }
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

    let mut cfg = config::load_config();
    // A version that just rolled back is not offered again on
    // this start: dismiss it (Settings can still check by hand).
    // Unguarded copy: the notice is the live copy's to read,
    // and dismissing it would race its settings file.
    #[cfg(windows)]
    let rolled_back = if claim_held {
        std::env::current_exe()
            .ok()
            .and_then(|exe| update::take_rolled_back_notice(&exe, update::CURRENT_VERSION))
    } else {
        None
    };
    #[cfg(not(windows))]
    let rolled_back: Option<String> = None;
    if let Some(failed) = &rolled_back {
        cfg.app.update_dismissed = failed.clone();
        let _ = config::save_config(&cfg);
    }
    // `--tray` is passed by the Start-with-Windows entry.
    let launched_to_tray = has_flag(std::env::args_os().skip(1), "--tray", true);
    ui::LAUNCH_TO_TRAY.store(launched_to_tray, Ordering::SeqCst);
    let start_minimized = cfg.app.start_minimized || launched_to_tray;
    // Fixed frame: exactly 960x660, not resizable, no maximize or
    // fullscreen. Saved sizes are ignored. The only smaller size
    // possible is the monitor-work-area clamp, so a small display
    // or high scaling gets a fixed window that still fits whole.
    let fixed_size = ui::fixed_window_size(system::window_work_area_capacity());
    ui::set_initial_window(fixed_size);

    let shared = Arc::new(state::SharedState::new(cfg));
    // A rollback just restored this copy: say so plainly, once.
    // First warning wins, so this goes before the listener
    // warning: the notice is consumed by reading it and must
    // not be silently dropped.
    if let Some(failed) = &rolled_back {
        shared.set_startup_warning(format!(
            "Update {failed} did not start, so Klick went back to {}. Your settings and profiles were not changed.",
            update::CURRENT_VERSION
        ));
    }
    #[cfg(windows)]
    if let Some(warning) = show_listener_warning.take() {
        shared.set_startup_warning(warning);
    }

    engine::spawn_engine(shared.clone());
    hotkey::spawn_hotkeys(shared.clone());
    hotkey::spawn_auto_switch(shared.clone());

    // 4x MSAA: epaint's feathering anti-aliases paths/rects,
    // but raw meshes (gradient fills, sparkline) and diagonal
    // edges got a hard binary edge that stair-stepped visibly
    // at 125% scaling. The window is small and mostly static,
    // so the cost is negligible. Some GL stacks offer no 4x
    // config at all (window creation fails outright), so a
    // failed first attempt retries with
    // MSAA off — smoother edges where possible, never a
    // startup failure for them.
    let mut result = None;
    for multisampling in [4u16, 0] {
        let options = eframe::NativeOptions {
            multisampling,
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
        let app_shared = shared.clone();
        let attempt = eframe::run_native(
            "Klick",
            options,
            Box::new(move |cc| Ok(Box::new(ui::App::new(cc, app_shared)) as Box<dyn eframe::App>)),
        );
        let failed = attempt.is_err();
        result = Some(attempt);
        if !failed {
            break;
        }
        // Retry without MSAA only when the failure came
        // before the app ever ran a logic pass (window/GL
        // creation). A failure after the app ran is not an
        // MSAA problem, and recreating the whole app would
        // reset its state under the user.
        if !msaa_retry_allowed(multisampling, shared.logic_ran()) {
            if multisampling != 0 {
                diag::log("Klick: window failed after the app had started; not retrying");
            }
            break;
        }
        diag::log("Klick: 4x MSAA unavailable, retrying without it");
    }
    let result = result.expect("at least one window attempt");
    if let Err(e) = &result {
        diag::log(&format!("Klick: window failed to start: {e}"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{has_flag, msaa_retry_allowed};
    use std::ffi::OsString;

    fn invalid_unicode_arg() -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![0xFF])
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0xD800])
        }
        #[cfg(not(any(unix, windows)))]
        {
            OsString::from("\u{fffd}")
        }
    }

    #[test]
    fn flag_scan_survives_non_unicode_args() {
        // `std::env::args` panics on a non-Unicode argument,
        // so a shortcut carrying one killed startup before
        // any window. The scan must skip it and still find
        // a real flag after it.
        let args = vec![invalid_unicode_arg(), OsString::from("--tray")];
        assert!(has_flag(args, "--tray", true));
        assert!(has_flag(vec![OsString::from("--TRAY")], "--tray", true));
        assert!(!has_flag(vec![invalid_unicode_arg()], "--restarted", false));
        assert!(!has_flag(
            vec![OsString::from("--RESTARTED")],
            "--restarted",
            false
        ));
    }

    #[test]
    fn msaa_retry_only_before_first_logic_pass() {
        assert!(msaa_retry_allowed(4, false));
        // The app already ran: a late failure must not reset it.
        assert!(!msaa_retry_allowed(4, true));
        // The no-MSAA attempt never retries again.
        assert!(!msaa_retry_allowed(0, false));
    }
}
