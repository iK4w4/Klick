//! System tray icon + menu.
//!
//! The tray is the app's "home" when the window is hidden. The
//! menu is deliberately minimal — Show/Hide + separator + Exit
//! only. There is no Start item: starting lives on the trigger.
//! Live status rides in the tooltip and the icon's status dot
//! instead of a menu line.
//!
//! All actions are returned to the UI as a small [`TrayCommand`]
//! list instead of callbacks. Window/config/engine mutation stays in
//! one place (the `App`), which is what keeps the hidden-state path
//! honest.
//!
//! The tray has to work while the window is hidden: the
//! tray-icon/muda handlers forward every event into a channel AND
//! wake the loop with `request_repaint()`, and `App::logic()` polls
//! on every frame (visible or hidden). See the `imp` module docs.
//!
//! Icon + menu are state-driven. Text, check marks, tooltip and
//! the active-state icon are refreshed only when the state
//! actually flips (not every frame), so a hidden, idle app does no
//! per-frame UI work.

/// One user action chosen in the tray menu or by clicking the icon.
/// `App::handle_tray_command` is the only place that acts on these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))] // constructed by the Windows imp only
pub enum TrayCommand {
    ShowWindow,
    HideWindow,
    Exit,
}

/// May a failed tray push (icon/tooltip) be retried now?
/// A state change attempts at once; a retry of the SAME
/// state that already failed waits out the throttle, so a
/// persistently failing Shell call is not hammered every
/// frame, but is never recorded as shown either.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn tray_retry_due(
    last_attempt: Option<std::time::Instant>,
    attempted_running: Option<bool>,
    running: bool,
    now: std::time::Instant,
) -> bool {
    if attempted_running != Some(running) {
        return true;
    }
    last_attempt.is_none_or(|at| now.duration_since(at) >= std::time::Duration::from_millis(500))
}

#[cfg(windows)]
mod imp {
    use super::TrayCommand;
    use crate::icon;
    use crate::state::SharedState;
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, OnceLock};
    use tray_icon::{
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
        MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    /// Tray events, forwarded by the tray-icon/muda event handlers
    /// (see `Tray::new`).
    ///
    /// Why the handlers below both forward and wake:
    /// 1. eframe only calls `App::ui()` while the window is VISIBLE.
    ///    When the window is hidden to the tray — the normal state,
    ///    since close-to-tray is ON by default — eframe calls
    ///    `App::logic()` instead. The tray is therefore polled from
    ///    `logic()`, which runs whether the window is visible or
    ///    hidden, so the menu is pumped in the hidden state too.
    /// 2. A pump alone is not enough: when hidden, nothing re-arms
    ///    a repaint, so the event loop can sleep indefinitely and no
    ///    frame would ever drain the event. A tray click must WAKE
    ///    the loop.
    ///
    /// So the tray-icon/muda event handlers forward every event
    /// into this channel AND call `ctx.request_repaint()`, which
    /// wakes eframe's event loop so a frame runs promptly after
    /// any tray click, visible or hidden. Setting a handler in
    /// tray-icon/muda REPLACES channel delivery, so the handler
    /// must forward the event itself.
    enum TrayUiEvent {
        Menu(MenuEvent),
        Icon(TrayIconEvent),
    }

    static TRAY_EVENTS: OnceLock<(
        mpsc::Sender<TrayUiEvent>,
        Mutex<mpsc::Receiver<TrayUiEvent>>,
    )> = OnceLock::new();

    fn tray_events() -> &'static (
        mpsc::Sender<TrayUiEvent>,
        Mutex<mpsc::Receiver<TrayUiEvent>>,
    ) {
        TRAY_EVENTS.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            (tx, Mutex::new(rx))
        })
    }

    /// The egui context the tray handlers wake with
    /// `request_repaint()` after forwarding an event.
    // A Mutex, not a OnceLock: the context is replaced on every
    // Tray::new — a set-once cell could keep waking a dead context
    // after any future app recreation.
    static TRAY_WAKE_CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

    pub struct Tray {
        icon: TrayIcon,
        show_item: MenuItem,
        exit_item: MenuItem,
        /// Last values SUCCESSFULLY pushed into the menu/icon.
        /// `None` means "never set", so the first poll always
        /// refreshes. A failed push leaves these untouched,
        /// so a later poll retries instead of believing a
        /// state the OS never received.
        shown_running: Cell<Option<bool>>,
        shown_visible: Cell<Option<bool>>,
        /// Running state last successfully painted into the
        /// tooltip, and the CPS label painted with it.
        shown_tip_running: Cell<Option<bool>>,
        shown_cps: RefCell<Option<String>>,
        /// When the tooltip was last pushed to the OS
        /// (the ~2/sec throttle in `refresh`), and the last
        /// icon/tooltip attempts for the failure-retry
        /// throttle (`tray_retry_due`).
        last_tip_push: Cell<Option<std::time::Instant>>,
        last_icon_attempt: Cell<Option<std::time::Instant>>,
        icon_attempted_running: Cell<Option<bool>>,
        last_tip_attempt: Cell<Option<std::time::Instant>>,
        tip_attempted_running: Cell<Option<bool>>,
    }

    fn tray_icon(active: bool) -> Option<tray_icon::Icon> {
        // 32px is the size Windows asks for; the generator
        // supersamples, so the rounded tile stays smooth.
        tray_icon::Icon::from_rgba(icon::tray_rgba(32, active), 32, 32).ok()
    }

    impl Tray {
        /// Re-add the icon after a failed push. tray-icon
        /// swallows a failed initial registration (its build
        /// still returns Ok, waiting for a TaskbarCreated
        /// broadcast that may already have happened), and a
        /// lost icon is never re-added by the NIM_MODIFY
        /// pushes below: they fail, retry, and fail forever
        /// while the app believes the tray exists — worst at
        /// a start-in-tray sign-in, where the missing icon
        /// strands the hidden window. `set_visible(true)`
        /// re-runs the registration (NIM_ADD with the stored
        /// icon/tooltip); when the icon is in fact present
        /// the duplicate add is refused by the shell and
        /// changes nothing. The next throttled retry then
        /// pushes the current state into the re-added icon.
        fn readd(&self) {
            let _ = self.icon.set_visible(true);
        }

        pub fn new(ctx: &egui::Context) -> Option<Tray> {
            // The tray handlers wake the egui event loop after
            // forwarding an event (see the module docs): without
            // this, a tray click while the window is hidden wakes
            // nothing and no frame ever runs to drain the event.
            if let Ok(mut slot) = TRAY_WAKE_CTX.lock() {
                *slot = Some(ctx.clone());
            }
            // Send FIRST, then wake: waking first lets the UI
            // frame run and drain an empty channel, after which
            // the queued event sits unseen until some unrelated
            // repaint (a lost wake, worst while hidden). The
            // context is cloned out and the lock dropped before
            // request_repaint, so foreign code never runs under
            // the lock.
            fn forward_and_wake(ev: TrayUiEvent) {
                let _ = tray_events().0.send(ev);
                let ctx = TRAY_WAKE_CTX.lock().ok().and_then(|slot| slot.clone());
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }
            MenuEvent::set_event_handler(Some(|ev| forward_and_wake(TrayUiEvent::Menu(ev))));
            // Clicks only: Enter/Move/Leave fire for every
            // mouse move across the icon, and forwarding them
            // woke the whole UI loop each time for events the
            // poll discards anyway.
            TrayIconEvent::set_event_handler(Some(|ev| {
                if matches!(
                    ev,
                    TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. }
                ) {
                    forward_and_wake(TrayUiEvent::Icon(ev));
                }
            }));

            let show_item = MenuItem::new("Show window", true, None);
            let exit_item = MenuItem::new("Exit", true, None);

            let menu = Menu::new();
            // A menu that could not be built is a tray that
            // could not be created: showing an icon whose
            // menu lacks Show/Exit would strand a hidden
            // window with no way back. Fail creation so the
            // app warns and keeps the window reachable.
            menu.append(&show_item).ok()?;
            menu.append(&PredefinedMenuItem::separator()).ok()?;
            menu.append(&exit_item).ok()?;

            let icon = tray_icon(false)?;
            let tray_icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                // tray-icon's menu_on_left_click defaults to TRUE:
                // without this, every left click popped the menu up
                // AND ran our show handler at the same time. The menu
                // belongs to the right click only.
                .with_menu_on_left_click(false)
                .with_icon(icon)
                .with_tooltip("Klick — Stopped")
                .build()
                .ok()?;

            Some(Tray {
                icon: tray_icon,
                show_item,
                exit_item,
                shown_running: Cell::new(None),
                shown_visible: Cell::new(None),
                shown_tip_running: Cell::new(None),
                shown_cps: RefCell::new(None),
                last_tip_push: Cell::new(None),
                last_icon_attempt: Cell::new(None),
                icon_attempted_running: Cell::new(None),
                last_tip_attempt: Cell::new(None),
                tip_attempted_running: Cell::new(None),
            })
        }

        /// Push only the values that changed into the OS menu/icon.
        /// A hidden, idle app normally does nothing here every frame.
        fn refresh(&self, running: bool, window_visible: bool, cps: f64) {
            // Same three-significant-figure ladder as the
            // window: rounding to a whole number read every
            // running rate under 0.5 CPS as a false "0/s".
            let cps_label = running.then(|| crate::stats::fmt_cps(cps));
            let now = std::time::Instant::now();

            if self.shown_running.get() != Some(running)
                && super::tray_retry_due(
                    self.last_icon_attempt.get(),
                    self.icon_attempted_running.get(),
                    running,
                    now,
                )
            {
                self.last_icon_attempt.set(Some(now));
                self.icon_attempted_running.set(Some(running));
                // Record the state as shown ONLY on success:
                // a failed set_icon (or an icon that could
                // not even be built — pushing None would
                // REMOVE the tray icon) leaves the old state
                // recorded, so a later poll retries.
                if let Some(icon) = tray_icon(running) {
                    if self.icon.set_icon(Some(icon)).is_ok() {
                        self.shown_running.set(Some(running));
                    } else {
                        self.readd();
                    }
                }
            }
            if self.shown_visible.get() != Some(window_visible) {
                self.show_item.set_text(if window_visible {
                    "Hide window"
                } else {
                    "Show window"
                });
                self.shown_visible.set(Some(window_visible));
            }

            let tooltip_dirty = self.shown_tip_running.get() != Some(running)
                || (running && self.shown_cps.borrow().as_deref() != cps_label.as_deref());
            if tooltip_dirty {
                // Throttle the OS tooltip call to ~2/sec while
                // running: at high CPS the painted value
                // changes several times a second, and every push
                // is a Shell_NotifyIcon call from the UI thread.
                // State changes (start/stop) push at once; a
                // failed push retries on a later poll, throttled
                // to the same ~2/sec for the same state.
                let state_changed = self.shown_tip_running.get() != Some(running);
                let cps_throttled = running
                    && !state_changed
                    && self.last_tip_push.get().is_some_and(|t| {
                        now.duration_since(t) < std::time::Duration::from_millis(500)
                    });
                let retry_throttled = !super::tray_retry_due(
                    self.last_tip_attempt.get(),
                    self.tip_attempted_running.get(),
                    running,
                    now,
                );
                if !cps_throttled && !retry_throttled {
                    let status = if running {
                        format!(
                            "Klick — Clicking · {}/s",
                            cps_label.as_deref().unwrap_or("0")
                        )
                    } else {
                        "Klick — Stopped".to_string()
                    };
                    self.last_tip_attempt.set(Some(now));
                    self.tip_attempted_running.set(Some(running));
                    if self.icon.set_tooltip(Some(status)).is_err() {
                        self.readd();
                    } else {
                        self.last_tip_push.set(Some(now));
                        // Record as shown ONLY when the push
                        // actually succeeded: marking a failed
                        // or skipped value as shown would
                        // freeze the tooltip on a stale state
                        // for the rest of a steady run.
                        self.shown_tip_running.set(Some(running));
                        *self.shown_cps.borrow_mut() = cps_label;
                    }
                }
            }
        }

        /// Drain forwarded tray events and return the user's choices.
        /// The app applies them; the tray never mutates app state.
        pub fn poll(&self, shared: &Arc<SharedState>, window_visible: bool) -> Vec<TrayCommand> {
            let running = shared.is_running();
            let cps = crate::state::lock_mutex(&shared.stats).cps();
            self.refresh(running, window_visible, cps);

            let mut commands = Vec::new();
            // Local copy of visibility, kept current as events in
            // this drain show/hide the window — deciding every event
            // from the value passed in would mishandle two tray
            // actions arriving in the same batch.
            let mut visible = window_visible;

            if let Ok(rx) = tray_events().1.lock() {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        TrayUiEvent::Menu(ev) => {
                            if ev.id == self.show_item.id() {
                                commands.push(if visible {
                                    TrayCommand::HideWindow
                                } else {
                                    TrayCommand::ShowWindow
                                });
                                visible = !visible;
                            } else if ev.id == self.exit_item.id() {
                                commands.push(TrayCommand::Exit);
                            }
                        }
                        TrayUiEvent::Icon(ev) => match ev {
                            // A Click event is delivered TWICE per
                            // physical click — once on button DOWN
                            // and once on UP (tray-icon 0.21.3
                            // Windows source). Act on UP only.
                            // Left click SHOWS the window — only ever
                            // shows. Hiding lives in the menu
                            // and on the window's own X. Right-click
                            // opens the menu (the builder disables the
                            // menu on left click) and is ignored here.
                            TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            }
                            | TrayIconEvent::DoubleClick {
                                button: MouseButton::Left,
                                ..
                            } => {
                                commands.push(TrayCommand::ShowWindow);
                                visible = true;
                            }
                            _ => {}
                        },
                    }
                }
            }
            // Keep the Show/Hide text honest as soon as the choice
            // is made, even if no further frame runs before the
            // user opens the menu again.
            if self.shown_visible.get() != Some(visible) {
                self.show_item.set_text(if visible {
                    "Hide window"
                } else {
                    "Show window"
                });
                self.shown_visible.set(Some(visible));
            }
            commands
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::TrayCommand;
    use crate::state::SharedState;
    use std::sync::Arc;

    pub struct Tray;

    impl Tray {
        pub fn new(_ctx: &egui::Context) -> Option<Tray> {
            None
        }
        pub fn poll(&self, _shared: &Arc<SharedState>, _window_visible: bool) -> Vec<TrayCommand> {
            Vec::new()
        }
    }
}

pub use imp::Tray;

#[cfg(test)]
mod tests {
    use super::tray_retry_due;
    use crate::stats::fmt_cps as tray_cps_label;
    use std::time::{Duration, Instant};

    #[test]
    fn failed_tray_push_retries_throttled_not_never() {
        let t0 = Instant::now();
        // First attempt and state changes go at once.
        assert!(tray_retry_due(None, None, true, t0));
        assert!(tray_retry_due(Some(t0), Some(false), true, t0));
        // Same state that just failed: wait out the throttle,
        // then retry (never recorded as shown, never dropped).
        assert!(!tray_retry_due(
            Some(t0),
            Some(true),
            true,
            t0 + Duration::from_millis(100)
        ));
        assert!(tray_retry_due(
            Some(t0),
            Some(true),
            true,
            t0 + Duration::from_millis(500)
        ));
    }

    #[test]
    fn tooltip_cps_never_rounds_a_running_rate_to_zero() {
        // Whole-number rounding read these as "0/s" / "1/s".
        assert_eq!(tray_cps_label(0.4), "0.400");
        assert_eq!(tray_cps_label(1000.0 / 3_600_000.0), "0.000278");
        assert_eq!(tray_cps_label(0.6), "0.600");
        assert_eq!(tray_cps_label(12.34), "12.3");
        assert_eq!(tray_cps_label(100.0), "100");
    }
}
