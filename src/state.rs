//! Shared state between the UI thread, the click engine and the input
//! threads. Every cross-thread transition goes through here, so there is
//! exactly one state machine for Start/Stop.

use crate::config::{ClickMode, ConfigFile, JitterDist, Profile};
use crate::stats::Stats;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Poison-tolerant lock helpers: a panic elsewhere must never cascade
/// into the hook callbacks (unwinding across FFI aborts the process).
pub fn lock_read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

pub fn lock_write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

pub fn lock_mutex<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// UI wake hook: an egui repaint request registered once at startup.
/// A run started from the hotkey while the window sits idle needs
/// it, or the UI shows stale status until the next input event.
static WAKE: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

pub fn set_wake(f: impl Fn() + Send + Sync + 'static) {
    *lock_mutex(&WAKE) = Some(std::sync::Arc::new(f));
}

pub fn wake_ui() {
    let f = lock_mutex(&WAKE).clone();
    if let Some(f) = f {
        f();
    }
}

/// Timed UI wake watchdog. egui's `request_repaint_after` is a
/// single-shot delayed request that can be dropped inside
/// egui/eframe (min-delay callback suppression, pass-number
/// discard, a withheld redraw running logic only) — after
/// which time-based text froze until the next mouse move.
/// This thread is the independent guarantee: the UI publishes
/// the next tick deadline, the thread parks until it, then
/// wakes the UI through the proven immediate path. A frame
/// that publishes nothing leaves the thread parked, so an
/// idle window still costs zero wakeups.
static UI_TICK: (Mutex<Option<std::time::Instant>>, Condvar) = (Mutex::new(None), Condvar::new());
static UI_TICK_THREAD: std::sync::Once = std::sync::Once::new();
static UI_TICK_SPAWN_FAILED: AtomicBool = AtomicBool::new(false);
static UI_TICK_FAILURE_REPORTED: AtomicBool = AtomicBool::new(false);

/// Publish (or clear, with `None`) the next timed UI wake.
/// A watchdog that could not spawn is a startup warning, not
/// a log line: without it time-based text can freeze until
/// the next input event, and the user must be told.
pub fn arm_ui_tick(after: Option<std::time::Duration>, shared: &SharedState) {
    UI_TICK_THREAD.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("klick-ui-tick".into())
            .spawn(|| loop {
                let (lock, cvar) = &UI_TICK;
                let mut deadline = lock_mutex(lock);
                loop {
                    match *deadline {
                        None => {
                            deadline = cvar.wait(deadline).unwrap_or_else(|e| e.into_inner());
                        }
                        Some(at) => {
                            let now = std::time::Instant::now();
                            if now >= at {
                                *deadline = None;
                                drop(deadline);
                                wake_ui();
                                break;
                            }
                            let (guard, _) = cvar
                                .wait_timeout(deadline, at - now)
                                .unwrap_or_else(|e| e.into_inner());
                            deadline = guard;
                        }
                    }
                }
            });
        if spawned.is_err() {
            crate::diag::log("Klick: UI tick watchdog failed to start");
            UI_TICK_SPAWN_FAILED.store(true, Ordering::SeqCst);
        }
    });
    if UI_TICK_SPAWN_FAILED.load(Ordering::SeqCst)
        && !UI_TICK_FAILURE_REPORTED.swap(true, Ordering::SeqCst)
    {
        shared.set_startup_warning(
            "A background timer could not start — on-screen times may not update on their own. Restart Klick."
                .to_string(),
        );
    }
    let (lock, cvar) = &UI_TICK;
    *lock_mutex(lock) = after.map(|d| std::time::Instant::now() + d);
    cvar.notify_all();
}

pub struct SharedState {
    /// The whole config file.
    pub config: RwLock<ConfigFile>,
    /// The live profile the engine reads.
    pub profile: RwLock<Profile>,
    pub running: AtomicBool,
    /// Run epoch, bumped on every successful `begin` under the
    /// transition lock. The engine captures it at run entry; a
    /// mismatch means this run was stopped and a new one begun
    /// while the engine was still inside the old run's wait, so
    /// the old run's locals (route, burst, ramp, corner,
    /// deadline) must be dropped instead of leaking into the
    /// new run.
    pub run_generation: AtomicU64,
    /// This run was started by holding the trigger.
    pub hold_started: AtomicBool,
    /// Mode the live run started in (0 = Toggle, 1 = Hold).
    pub start_mode: AtomicU8,
    /// Emergency stop latch (sticky until the next deliberate start).
    pub emergency: AtomicBool,
    /// Set when the engine stops itself (limit, corner stop).
    pub auto_stop_reason: RwLock<Option<String>>,
    /// A real quit was requested; no close path may be swallowed.
    pub exit_requested: AtomicBool,
    /// Emergency-hotkey registration failure (another app owns it).
    pub hotkey_conflict: RwLock<Option<String>>,
    /// A background thread failed to spawn (engine, trigger
    /// reader, reconcile, hooks): part of the app is degraded
    /// and the user must be told, not just the log.
    pub startup_warning: RwLock<Option<String>>,
    /// SendInput calls that inserted fewer events than requested.
    pub send_failures: AtomicU64,
    /// The app in front runs as administrator and we don't: Windows
    /// drops our clicks (set by the engine while running).
    pub admin_blocked: AtomicBool,
    /// Settings changed; the UI saves them.
    pub dirty: AtomicBool,
    /// Bumped on every profile write-back; the engine re-reads only then.
    pub profile_version: AtomicU64,
    /// Run signal the engine parks on while idle.
    pub run_signal: (Mutex<bool>, Condvar),
    pub play_sounds: AtomicBool,
    pub safety_corner_stop: AtomicBool,
    pub stats: Mutex<Stats>,
    /// Serialises every run-state transition.
    transition: Mutex<()>,
}

impl SharedState {
    pub fn new(cfg: ConfigFile) -> Self {
        let profile = cfg.active_profile();
        let play_sounds = cfg.app.play_sounds;
        let safety_corner_stop = cfg.app.safety_corner_stop;
        Self {
            config: RwLock::new(cfg),
            profile: RwLock::new(profile),
            running: AtomicBool::new(false),
            run_generation: AtomicU64::new(0),
            hold_started: AtomicBool::new(false),
            start_mode: AtomicU8::new(0),
            emergency: AtomicBool::new(false),
            exit_requested: AtomicBool::new(false),
            auto_stop_reason: RwLock::new(None),
            hotkey_conflict: RwLock::new(None),
            startup_warning: RwLock::new(None),
            send_failures: AtomicU64::new(0),
            admin_blocked: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            profile_version: AtomicU64::new(0),
            run_signal: (Mutex::new(false), Condvar::new()),
            play_sounds: AtomicBool::new(play_sounds),
            safety_corner_stop: AtomicBool::new(safety_corner_stop),
            stats: Mutex::new(Stats::default()),
            transition: Mutex::new(()),
        }
    }

    /// Start a run if none is live. Returns true when a run
    /// actually flipped on (false: already running, or exiting).
    fn begin(&self, by_hold: bool) -> bool {
        let started = {
            let _transition = lock_mutex(&self.transition);
            if self.exit_requested() || self.is_running() {
                false
            } else {
                self.hold_started.store(by_hold, Ordering::SeqCst);
                // Fresh run, fresh warnings.
                self.admin_blocked.store(false, Ordering::SeqCst);
                self.send_failures.store(0, Ordering::SeqCst);
                let (mode_now, target_interval_ms, jitter_on) = {
                    let p = lock_read(&self.profile);
                    (
                        p.click.mode,
                        p.click.interval_ms,
                        p.random.distribution != JitterDist::Off && p.random.jitter_percent > 0.0,
                    )
                };
                self.start_mode.store(
                    match mode_now {
                        ClickMode::Toggle => 0,
                        ClickMode::Hold => 1,
                    },
                    Ordering::SeqCst,
                );
                self.emergency.store(false, Ordering::SeqCst);
                *lock_write(&self.auto_stop_reason) = None;
                // New epoch BEFORE the stats reset and before
                // the run goes live. The order against the
                // stats lock is load-bearing: the engine
                // re-checks the generation while holding that
                // lock before recording, so either it records
                // into the old run and this reset wipes it, or
                // it sees the new epoch and records nothing.
                // Bumping after the reset left a window where
                // an old click landed in the new run's stats.
                self.run_generation.fetch_add(1, Ordering::SeqCst);
                lock_mutex(&self.stats).begin_run(target_interval_ms, jitter_on);
                self.running.store(true, Ordering::SeqCst);
                let (lock, cvar) = &self.run_signal;
                *lock_mutex(lock) = true;
                cvar.notify_all();
                true
            }
        };
        // The wake callback runs only after the transition lock
        // is dropped: it is foreign code (a UI repaint hook
        // today, anything tomorrow) and must never run under a
        // lock it could re-enter.
        if started {
            wake_ui();
        }
        started
    }

    /// The current run epoch (see `run_generation`).
    pub fn run_generation(&self) -> u64 {
        self.run_generation.load(Ordering::SeqCst)
    }

    /// Record one landed click for run `generation`, or
    /// nothing when that run was superseded. The generation
    /// is re-checked WHILE HOLDING the stats lock: checking
    /// before the lock left a stop -> restart window where
    /// the old run's click landed in the new run's fresh
    /// stats. Returns the run's click count when recorded.
    pub fn record_click_if_current(&self, generation: u64) -> Option<u64> {
        let mut stats = lock_mutex(&self.stats);
        if self.run_generation() != generation {
            return None;
        }
        Some(stats.record_click())
    }

    /// Record a click cycle for run `generation`, with the
    /// same under-lock generation re-check as
    /// `record_click_if_current`.
    pub fn record_cycle_if_current(
        &self,
        generation: u64,
        at: std::time::Instant,
        delivered: u32,
        contiguous: bool,
    ) -> bool {
        let mut stats = lock_mutex(&self.stats);
        if self.run_generation() != generation {
            return false;
        }
        stats.record_cycle(at, delivered, contiguous);
        true
    }

    /// Record a background-thread spawn failure for the UI.
    /// First warning wins: the engine spawns before the tray and
    /// the other helpers, so the earliest failure is the most
    /// serious one (a dead engine must not be hidden behind a
    /// later tray warning in the single footer slot).
    pub fn set_startup_warning(&self, message: String) {
        let mut slot = lock_write(&self.startup_warning);
        if slot.is_none() {
            *slot = Some(message);
        }
        drop(slot);
        wake_ui();
    }

    /// Park until `begin` signals a run.
    pub fn wait_for_run(&self) {
        let (lock, cvar) = &self.run_signal;
        let mut signalled = lock_mutex(lock);
        if *signalled {
            *signalled = false;
            return;
        }
        let (guard, _) = cvar
            .wait_timeout(signalled, std::time::Duration::from_millis(500))
            .unwrap_or_else(|e| e.into_inner());
        let mut guard = guard;
        *guard = false;
    }

    /// Start from the START button or the tray menu. Returns
    /// true when a run actually flipped on.
    pub fn start(&self) -> bool {
        self.begin(false)
    }

    /// Start from a tap of the hotkey (Toggle mode).
    pub fn start_by_trigger(&self) -> bool {
        self.begin(false)
    }

    pub fn start_hold(&self) -> bool {
        self.begin(true)
    }

    pub fn is_hold_started(&self) -> bool {
        self.hold_started.load(Ordering::SeqCst)
    }

    pub fn start_mode(&self) -> ClickMode {
        match self.start_mode.load(Ordering::SeqCst) {
            1 => ClickMode::Hold,
            _ => ClickMode::Toggle,
        }
    }

    /// Stop the live run, if any. Returns true when a run
    /// actually flipped off.
    pub fn stop(&self, reason: Option<&str>) -> bool {
        let flipped = {
            let _transition = lock_mutex(&self.transition);
            self.stop_locked(reason)
        };
        if flipped {
            wake_ui();
        }
        flipped
    }

    /// Stop the run if one is live. Returns true when a run
    /// actually flipped (the caller wakes the UI after dropping
    /// the transition lock).
    fn stop_locked(&self, reason: Option<&str>) -> bool {
        if !self.running.swap(false, Ordering::SeqCst) {
            return false;
        }
        if let Some(r) = reason {
            *lock_write(&self.auto_stop_reason) = Some(r.to_string());
        }
        lock_mutex(&self.stats).end_run();
        true
    }

    /// Emergency stop: latch + stop. Returns true when a run
    /// actually flipped off (the latch is set either way).
    pub fn emergency_stop(&self) -> bool {
        let flipped = {
            let _transition = lock_mutex(&self.transition);
            self.emergency.store(true, Ordering::SeqCst);
            self.stop_locked(Some("Emergency stop"))
        };
        wake_ui();
        flipped
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Request exit and stop any live run. Returns true when a
    /// run actually flipped off.
    pub fn request_exit(&self) -> bool {
        let flipped = {
            let _transition = lock_mutex(&self.transition);
            self.exit_requested.store(true, Ordering::SeqCst);
            self.stop_locked(Some("Application exiting"))
        };
        if flipped {
            wake_ui();
        }
        flipped
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested.load(Ordering::SeqCst)
    }

    /// Copy the live profile into the config file (before saving).
    pub fn sync_profile_to_config(&self) {
        let profile = lock_read(&self.profile).clone();
        let mut cfg = lock_write(&self.config);
        cfg.setup = profile;
        cfg.setup.clamp();
    }

    pub fn bump_profile_version(&self) {
        self.profile_version.fetch_add(1, Ordering::SeqCst);
    }

    pub fn profile_version(&self) -> u64 {
        self.profile_version.load(Ordering::SeqCst)
    }
}

pub fn should_hide_on_close(exit_requested: bool, minimize_to_tray: bool) -> bool {
    !exit_requested && minimize_to_tray
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    Allow,
    CancelAndHide,
}

pub fn close_decision(exit_requested: bool, minimize_to_tray: bool) -> CloseDecision {
    if should_hide_on_close(exit_requested, minimize_to_tray) {
        CloseDecision::CancelAndHide
    } else {
        CloseDecision::Allow
    }
}

// ================= THE RUN LAW =================
// Every start/stop decision is one of these two pure functions.
//
// hold_release_stop(mode_now, start_mode, hold_started, trigger_down):
//   1. Toggle                          -> false
//   2. Hold + trigger held             -> false
//   3. Hold + trigger up, normal start -> true
//   4. EXEMPT: Hold run started without the trigger (UI/tray) -> false
//
// press_action(running, mode_now) — a fresh trigger press:
//   not running + Toggle -> Start
//   not running + Hold   -> StartHold
//   running     + Toggle -> Stop
//   running     + Hold   -> Ignore (the release stops it)

pub fn hold_release_stop(
    mode_now: ClickMode,
    start_mode: ClickMode,
    hold_started: bool,
    trigger_down: bool,
) -> bool {
    if mode_now != ClickMode::Hold || trigger_down {
        return false;
    }
    !(start_mode == ClickMode::Hold && !hold_started)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressAction {
    Start,
    StartHold,
    Stop,
    Ignore,
}

pub fn press_action(running: bool, mode_now: ClickMode) -> PressAction {
    match (running, mode_now) {
        (false, ClickMode::Toggle) => PressAction::Start,
        (false, ClickMode::Hold) => PressAction::StartHold,
        (true, ClickMode::Toggle) => PressAction::Stop,
        (true, ClickMode::Hold) => PressAction::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exiting_stops_a_live_run_and_rejects_restarts() {
        let shared = SharedState::new(ConfigFile::default());
        shared.start();
        shared.request_exit();
        shared.start();
        assert!(!shared.is_running());
        assert!(lock_mutex(&shared.stats).run_started.is_none());
    }

    #[test]
    fn first_startup_warning_wins() {
        // The engine spawns first; a later tray/helper failure
        // must not hide the dead-engine warning.
        let s = SharedState::new(ConfigFile::default());
        s.set_startup_warning("engine dead".to_string());
        s.set_startup_warning("tray failed".to_string());
        assert_eq!(
            lock_read(&s.startup_warning).as_deref(),
            Some("engine dead")
        );
    }

    #[test]
    fn hold_run_flag_matches_how_it_started() {
        // A Hold-mode run started from the UI is a normal run
        // (it must not stop instantly); only the hotkey-held
        // start is tied to the key being down.
        let s = SharedState::new(ConfigFile::default());
        s.start();
        assert!(!s.is_hold_started());
        s.stop(None);
        s.start_hold();
        assert!(s.is_hold_started());
        s.stop(None);
        s.start();
        assert!(
            !s.is_hold_started(),
            "a manual start must clear the hold latch"
        );
    }

    #[test]
    fn start_mode_is_snapshotted_at_begin() {
        let s = SharedState::new(ConfigFile::default());
        // Default profile is Toggle.
        s.start();
        assert_eq!(s.start_mode(), ClickMode::Toggle);
        s.stop(None);
        // Flip the profile to Hold: the next start snapshots it.
        lock_write(&s.profile).click.mode = ClickMode::Hold;
        s.start_hold();
        assert_eq!(s.start_mode(), ClickMode::Hold);
        s.stop(None);
    }

    #[test]
    fn tray_exit_is_never_swallowed() {
        // Exit is requested while minimize-to-tray is on — the
        // close handler must let the close through, never hide.
        let s = SharedState::new(ConfigFile::default());
        s.request_exit();
        assert_eq!(
            close_decision(s.exit_requested(), true),
            CloseDecision::Allow,
            "tray Exit with minimize-to-tray on must quit, not hide"
        );
    }

    #[test]
    fn concurrent_transitions_stay_consistent() {
        let shared = std::sync::Arc::new(SharedState::new(ConfigFile::default()));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let shared = shared.clone();
                scope.spawn(move || {
                    for _ in 0..1000 {
                        shared.start();
                        shared.stop(Some("race test"));
                    }
                });
            }
        });
        shared.stop(None);
        assert!(!shared.is_running());
        assert!(lock_mutex(&shared.stats).run_started.is_none());
    }

    #[test]
    fn generation_bumps_only_on_a_real_begin() {
        let s = SharedState::new(ConfigFile::default());
        let g0 = s.run_generation();
        assert!(s.start());
        let g1 = s.run_generation();
        assert_ne!(g0, g1, "a begin starts a new epoch");
        // A begin that flips nothing must not bump: the live
        // run's engine would read it as superseded and drop out.
        assert!(!s.start());
        assert!(!s.start_hold());
        assert_eq!(s.run_generation(), g1);
        // Stop alone is not a new epoch; the next begin is, so
        // stop -> restart inside an engine wait is detectable.
        assert!(s.stop(None));
        assert_eq!(s.run_generation(), g1);
        assert!(s.start_by_trigger());
        assert_ne!(s.run_generation(), g1);
        assert!(s.stop(None));
    }

    #[test]
    fn superseded_run_cannot_record_into_the_new_run() {
        // The stats race: a click from the old run that lands
        // across a stop -> restart must not count into the
        // new run, for clicks or cycles.
        let s = SharedState::new(ConfigFile::default());
        assert!(s.start());
        let old = s.run_generation();
        assert_eq!(s.record_click_if_current(old), Some(1));
        assert!(s.record_cycle_if_current(old, std::time::Instant::now(), 1, false));
        assert!(s.stop(None));
        assert!(s.start());
        let new = s.run_generation();
        assert_ne!(old, new);
        assert_eq!(s.record_click_if_current(old), None);
        assert!(!s.record_cycle_if_current(old, std::time::Instant::now(), 1, true));
        assert_eq!(lock_mutex(&s.stats).run_clicks, 0);
        assert_eq!(s.record_click_if_current(new), Some(1));
        assert!(s.stop(None));
    }

    #[test]
    fn transitions_report_whether_they_flipped() {
        let s = SharedState::new(ConfigFile::default());
        assert!(!s.stop(None), "nothing to stop");
        assert!(s.start());
        assert!(!s.start(), "already running");
        assert!(s.stop(None));
        assert!(!s.stop(None), "already stopped");
        assert!(s.start_hold());
        assert!(s.emergency_stop());
        assert!(!s.emergency_stop(), "latch set, no run to flip");
        assert!(s.start());
        assert!(s.request_exit());
        assert!(!s.start(), "exiting rejects restarts");
        assert!(!s.request_exit(), "no run left to flip");
    }

    #[test]
    fn run_law_tables() {
        use super::{hold_release_stop, press_action, ClickMode::*, PressAction::*};
        for start in [Toggle, Hold] {
            for hs in [false, true] {
                assert!(!hold_release_stop(Toggle, start, hs, false));
                assert!(!hold_release_stop(Toggle, start, hs, true));
                assert!(!hold_release_stop(Hold, start, hs, true));
            }
        }
        assert!(hold_release_stop(Hold, Toggle, false, false));
        assert!(hold_release_stop(Hold, Toggle, true, false));
        assert!(hold_release_stop(Hold, Hold, true, false));
        assert!(!hold_release_stop(Hold, Hold, false, false));

        assert_eq!(press_action(false, Toggle), Start);
        assert_eq!(press_action(false, Hold), StartHold);
        assert_eq!(press_action(true, Toggle), Stop);
        assert_eq!(press_action(true, Hold), Ignore);
    }

    #[test]
    fn close_decisions() {
        assert_eq!(close_decision(false, true), CloseDecision::CancelAndHide);
        assert_eq!(close_decision(false, false), CloseDecision::Allow);
        assert_eq!(close_decision(true, true), CloseDecision::Allow);
        assert_eq!(close_decision(true, false), CloseDecision::Allow);
    }
}
