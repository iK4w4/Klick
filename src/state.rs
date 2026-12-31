//! Shared state between the UI thread, the click engine and the input
//! threads. Every cross-thread transition goes through here, so there is
//! exactly one state machine for Start/Stop.

use crate::config::{ClickMode, ClickType, ConfigFile, JitterDist, Profile};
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
    /// An update swap has claimed the exe: no run may start
    /// until it is released, so the exe is never swapped under
    /// a run that began in the check-to-swap window.
    update_installing: AtomicBool,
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
    /// The UI has completed at least one logic pass. The
    /// MSAA startup retry reads this: a window failure
    /// before it is a creation problem worth one retry
    /// without MSAA; a failure after it must never recreate
    /// (and reset) a running app.
    logic_ran: AtomicBool,
    /// Run signal the engine parks on while idle.
    pub run_signal: (Mutex<bool>, Condvar),
    pub play_sounds: AtomicBool,
    pub safety_corner_stop: AtomicBool,
    pub stats: Mutex<Stats>,
    /// The setup in effect before an auto-switch loaded the
    /// named profile, while that profile is active. Mirrored
    /// into the config file (`auto_restore_profile`) so an
    /// exit or crash mid-switch restores it instead of making
    /// the named setup permanent.
    pub auto_snapshot: RwLock<Option<Profile>>,
    /// Serialises every run-state transition.
    transition: Mutex<()>,
}

impl SharedState {
    pub fn new(mut cfg: ConfigFile) -> Self {
        // Crash/exit recovery: a persisted auto-switch snapshot
        // means the last session ended while the named profile
        // was active. The pre-switch setup comes back as the
        // live setup; the named one never becomes permanent.
        let recovered = cfg.app.auto_restore_profile.take();
        let profile = match &recovered {
            Some(snapshot) => {
                let mut snapshot = snapshot.clone();
                snapshot.clamp();
                cfg.setup = snapshot.clone();
                snapshot
            }
            None => cfg.active_profile(),
        };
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
            update_installing: AtomicBool::new(false),
            auto_stop_reason: RwLock::new(None),
            hotkey_conflict: RwLock::new(None),
            startup_warning: RwLock::new(None),
            send_failures: AtomicU64::new(0),
            admin_blocked: AtomicBool::new(false),
            dirty: AtomicBool::new(recovered.is_some()),
            profile_version: AtomicU64::new(0),
            logic_ran: AtomicBool::new(false),
            run_signal: (Mutex::new(false), Condvar::new()),
            play_sounds: AtomicBool::new(play_sounds),
            safety_corner_stop: AtomicBool::new(safety_corner_stop),
            stats: Mutex::new(Stats::default()),
            auto_snapshot: RwLock::new(None),
            transition: Mutex::new(()),
        }
    }

    /// Start a run if none is live. Returns true when a run
    /// actually flipped on (false: already running, or exiting).
    fn begin(&self, by_hold: bool) -> bool {
        let started = {
            let _transition = lock_mutex(&self.transition);
            if self.exit_requested()
                || self.is_running()
                || self.update_installing.load(Ordering::SeqCst)
            {
                false
            } else {
                self.hold_started.store(by_hold, Ordering::SeqCst);
                // Fresh run, fresh warnings.
                self.admin_blocked.store(false, Ordering::SeqCst);
                self.send_failures.store(0, Ordering::SeqCst);
                let (mode_now, target_interval_ms, jitter_on, per_cycle) = {
                    let p = lock_read(&self.profile);
                    (
                        p.click.mode,
                        p.click.interval_ms,
                        p.random.distribution != JitterDist::Off && p.random.jitter_percent > 0.0,
                        match p.click.click_type {
                            ClickType::Single => 1,
                            ClickType::Double => 2,
                        },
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
                lock_mutex(&self.stats).begin_run(target_interval_ms, jitter_on, per_cycle);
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
    /// nothing when that run was superseded or has stopped.
    /// The generation is re-checked WHILE HOLDING the stats
    /// lock: checking before the lock left a stop -> restart
    /// window where the old run's click landed in the new
    /// run's fresh stats. The live check closes the plain
    /// stop window: stop does not bump the generation, so a
    /// click recording after end_run/banking would count in
    /// run_clicks but never in the totals or summary. Both
    /// checks under the lock order against stop_locked,
    /// which flips `running` before taking the same lock —
    /// a record that passes here is banked, one after the
    /// flip is dropped. Returns the click count when recorded.
    pub fn record_click_if_current(&self, generation: u64) -> Option<u64> {
        let mut stats = lock_mutex(&self.stats);
        if self.run_generation() != generation || !self.is_running() {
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
        if self.run_generation() != generation || !self.is_running() {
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

    /// Stop the run only if it is still epoch `generation`.
    /// The generation check and the stop hold the transition
    /// lock together: checking `superseded` first and stopping
    /// after left a stop -> restart window where the old
    /// engine entry stopped the NEW run with its stale abort
    /// reason or limit. Begin bumps the generation under the
    /// same lock, so the two orders are the only ones.
    pub fn stop_if_current(&self, generation: u64, reason: Option<&str>) -> bool {
        let flipped = {
            let _transition = lock_mutex(&self.transition);
            if self.run_generation() != generation {
                false
            } else {
                self.stop_locked(reason)
            }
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
        let summary = {
            let mut stats = lock_mutex(&self.stats);
            stats.end_run();
            stats.last_run
        };
        // Bank the finished run into the all-time totals here,
        // at the one transition every stop path shares (button,
        // hotkey, tray, limits, emergency, exit): banking in
        // the UI missed runs that ended while it was hidden or
        // exiting. `dirty` makes the UI persist it.
        if let Some(run) = summary {
            let mut cfg = lock_write(&self.config);
            crate::config::bank_session(&mut cfg.app, run.clicks, run.seconds);
            drop(cfg);
            self.dirty.store(true, Ordering::SeqCst);
        }
        true
    }

    /// Swap the live profile, but only while no run is live.
    /// The check and the swap hold the transition lock, so a
    /// run cannot start between them (the manual-Load and
    /// auto-switch mid-run race). False when a run is live.
    /// A manual swap also cancels any owed auto-switch
    /// restore (like Reset all): it is the user's latest
    /// word, and the falling edge — or exit — must not write
    /// the pre-switch setup back over it.
    pub fn replace_profile_if_stopped(&self, profile: Profile) -> bool {
        let swapped = {
            let _transition = lock_mutex(&self.transition);
            if self.is_running() {
                false
            } else {
                *lock_write(&self.auto_snapshot) = None;
                lock_write(&self.config).app.auto_restore_profile = None;
                *lock_write(&self.profile) = profile;
                self.bump_profile_version();
                self.dirty.store(true, Ordering::SeqCst);
                true
            }
        };
        if swapped {
            wake_ui();
        }
        swapped
    }

    /// Auto-switch rising edge: snapshot the current setup
    /// (first time only — a name change mid-switch keeps the
    /// original), persist the snapshot, load the named
    /// profile. False while a run is live: the watcher keeps
    /// the edge pending and retries, nothing is consumed.
    pub fn auto_switch_to_named(&self, named: Profile) -> bool {
        let swapped = self.auto_switch_to_named_locked(named);
        if swapped {
            wake_ui();
        }
        swapped
    }

    fn auto_switch_to_named_locked(&self, named: Profile) -> bool {
        let _transition = lock_mutex(&self.transition);
        if self.is_running() {
            return false;
        }
        {
            let mut snapshot = lock_write(&self.auto_snapshot);
            if snapshot.is_none() {
                let current = lock_read(&self.profile).clone();
                lock_write(&self.config).app.auto_restore_profile = Some(current.clone());
                *snapshot = Some(current);
            }
        }
        *lock_write(&self.profile) = named;
        self.bump_profile_version();
        self.dirty.store(true, Ordering::SeqCst);
        true
    }

    /// Auto-switch falling edge (or disarm, or exit): put the
    /// pre-switch setup back and clear the persisted snapshot.
    /// True when nothing is owed; false while a run is live
    /// (the caller retries — the restore is never dropped).
    pub fn auto_restore(&self) -> bool {
        let done = self.auto_restore_locked();
        if done {
            wake_ui();
        }
        done
    }

    fn auto_restore_locked(&self) -> bool {
        let _transition = lock_mutex(&self.transition);
        if lock_read(&self.auto_snapshot).is_none() {
            return true;
        }
        if self.is_running() {
            return false;
        }
        let snapshot = lock_write(&self.auto_snapshot).take();
        if let Some(snapshot) = snapshot {
            *lock_write(&self.profile) = snapshot;
            self.bump_profile_version();
        }
        lock_write(&self.config).app.auto_restore_profile = None;
        self.dirty.store(true, Ordering::SeqCst);
        true
    }

    /// Is a named auto-switch profile currently active?
    pub fn auto_switch_active(&self) -> bool {
        lock_read(&self.auto_snapshot).is_some()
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

    /// Claim the exe for an update swap, under the same lock
    /// that starts runs: either a run is already live (claim
    /// refused) or no run can start until `release_update_install`.
    pub fn claim_update_install(&self) -> bool {
        let _transition = lock_mutex(&self.transition);
        if self.exit_requested()
            || self.is_running()
            || self.update_installing.load(Ordering::SeqCst)
        {
            return false;
        }
        self.update_installing.store(true, Ordering::SeqCst);
        true
    }

    pub fn release_update_install(&self) {
        self.update_installing.store(false, Ordering::SeqCst);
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

    pub fn mark_logic_ran(&self) {
        self.logic_ran.store(true, Ordering::SeqCst);
    }

    pub fn logic_ran(&self) -> bool {
        self.logic_ran.load(Ordering::SeqCst)
    }

    pub fn bump_profile_version(&self) {
        self.profile_version.fetch_add(1, Ordering::SeqCst);
    }

    pub fn profile_version(&self) -> u64 {
        self.profile_version.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    Allow,
    CancelAndHide,
}

pub fn close_decision(exit_requested: bool, minimize_to_tray: bool) -> CloseDecision {
    if !exit_requested && minimize_to_tray {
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
//   running     + Hold   -> Ignore, except a run the trigger
//     did not start (button/tray) stops on the press: it
//     never ends on a release (hotkey.rs applies this).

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
    fn update_install_claim_and_run_exclude_each_other() {
        // Claim first: no run may start during the swap.
        let s = SharedState::new(ConfigFile::default());
        assert!(s.claim_update_install());
        assert!(!s.claim_update_install());
        s.start();
        assert!(!s.is_running());
        s.release_update_install();
        s.start();
        assert!(s.is_running());
        // Run first: the claim is refused until it stops.
        assert!(!s.claim_update_install());
        s.stop(None);
        assert!(s.claim_update_install());
        s.release_update_install();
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
    fn superseded_run_cannot_stop_the_new_run() {
        // The stop race: the old engine entry checks its
        // generation, the user stops and restarts, then the
        // old entry's abort/limit stop lands on the new run.
        let s = SharedState::new(ConfigFile::default());
        assert!(s.start());
        let old = s.run_generation();
        assert!(s.stop(None));
        assert!(s.start());
        assert!(!s.stop_if_current(old, Some("Click limit reached")));
        assert!(s.is_running(), "the new run survives the stale stop");
        let new = s.run_generation();
        assert!(s.stop_if_current(new, Some("Click limit reached")));
        assert!(!s.is_running());
    }

    #[test]
    fn stopped_run_cannot_record_after_banking() {
        // A click that lands just before Stop but records just
        // after it: the generation is unchanged (only begin
        // bumps it), so the record must also require a live
        // run — otherwise it lands after end_run/banking and
        // the click is in run_clicks but never in the totals
        // or the last-run summary.
        let s = SharedState::new(ConfigFile::default());
        assert!(s.start());
        let gen = s.run_generation();
        assert_eq!(s.record_click_if_current(gen), Some(1));
        assert!(s.stop(None));
        assert_eq!(s.record_click_if_current(gen), None);
        assert!(!s.record_cycle_if_current(gen, std::time::Instant::now(), 1, true));
        assert_eq!(lock_mutex(&s.stats).run_clicks, 1);
        assert_eq!(lock_read(&s.config).app.session_clicks, 1);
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
    fn finished_runs_bank_all_time_totals_on_every_stop_path() {
        // Regression: totals were folded in the UI behind an
        // edge flag that was overwritten first, so they never
        // moved. Banking lives in the stop transition now.
        let s = SharedState::new(ConfigFile::default());
        // A short run: clicks bank exactly, sub-second time is
        // carried, not floored away.
        assert!(s.start());
        s.record_click_if_current(s.run_generation());
        s.record_click_if_current(s.run_generation());
        lock_mutex(&s.stats).run_started =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(400));
        assert!(s.stop(None));
        {
            let cfg = lock_read(&s.config);
            assert_eq!(cfg.app.session_clicks, 2);
            assert_eq!(cfg.app.session_seconds, 0);
            assert!(cfg.app.session_fraction_ms >= 350);
        }
        assert!(s.dirty.load(Ordering::SeqCst), "banking marks dirty");
        // Exit while running banks too (tray Exit path).
        assert!(s.start());
        s.record_click_if_current(s.run_generation());
        lock_mutex(&s.stats).run_started =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(700));
        assert!(s.request_exit());
        let cfg = lock_read(&s.config);
        assert_eq!(cfg.app.session_clicks, 3);
        assert_eq!(cfg.app.session_seconds, 1, "0.4 + 0.7 s carries to 1 s");
    }

    #[test]
    fn auto_switch_snapshots_restores_and_recovers() {
        let s = SharedState::new(ConfigFile::default());
        lock_write(&s.profile).click.interval_ms = 111.0;
        let mut named = Profile::default();
        named.click.interval_ms = 22.0;
        assert!(s.auto_switch_to_named(named));
        assert_eq!(lock_read(&s.profile).click.interval_ms, 22.0);
        assert!(s.auto_switch_active());
        // The snapshot is persisted for exit/crash recovery.
        assert_eq!(
            lock_read(&s.config)
                .app
                .auto_restore_profile
                .as_ref()
                .unwrap()
                .click
                .interval_ms,
            111.0
        );
        // A live run blocks the restore; it is owed, not lost.
        assert!(s.start());
        assert!(!s.auto_restore());
        assert!(s.auto_switch_active());
        assert!(s.stop(None));
        assert!(s.auto_restore());
        assert_eq!(lock_read(&s.profile).click.interval_ms, 111.0);
        assert!(!s.auto_switch_active());
        assert!(lock_read(&s.config).app.auto_restore_profile.is_none());
        // Nothing owed: restore is a no-op success.
        assert!(s.auto_restore());
        // Startup recovery: a config left mid-switch restores
        // the pre-switch setup as the live one.
        let mut cfg = ConfigFile::default();
        cfg.setup.click.interval_ms = 22.0;
        let mut snapshot = Profile::default();
        snapshot.click.interval_ms = 111.0;
        cfg.app.auto_restore_profile = Some(snapshot);
        let s2 = SharedState::new(cfg);
        assert_eq!(lock_read(&s2.profile).click.interval_ms, 111.0);
        assert!(lock_read(&s2.config).app.auto_restore_profile.is_none());
        assert!(s2.dirty.load(Ordering::SeqCst));
    }

    #[test]
    fn profile_swap_is_refused_while_running() {
        let s = SharedState::new(ConfigFile::default());
        assert!(s.start());
        let mut other = Profile::default();
        other.click.interval_ms = 22.0;
        assert!(!s.replace_profile_if_stopped(other.clone()));
        assert!(!s.auto_switch_to_named(other.clone()));
        assert!(s.stop(None));
        assert!(s.replace_profile_if_stopped(other));
        assert_eq!(lock_read(&s.profile).click.interval_ms, 22.0);
    }

    #[test]
    fn manual_load_cancels_an_owed_auto_restore() {
        // A manual Load is the user's latest word, like Reset
        // all: the owed auto-switch restore must not write the
        // pre-switch setup back over it on the falling edge
        // (or at exit).
        let s = SharedState::new(ConfigFile::default());
        lock_write(&s.profile).click.interval_ms = 111.0;
        let mut named = Profile::default();
        named.click.interval_ms = 22.0;
        assert!(s.auto_switch_to_named(named));
        let mut manual = Profile::default();
        manual.click.interval_ms = 33.0;
        assert!(s.replace_profile_if_stopped(manual));
        assert!(!s.auto_switch_active());
        assert!(lock_read(&s.config).app.auto_restore_profile.is_none());
        assert!(s.auto_restore());
        assert_eq!(lock_read(&s.profile).click.interval_ms, 33.0);
    }

    #[test]
    fn close_decisions() {
        assert_eq!(close_decision(false, true), CloseDecision::CancelAndHide);
        assert_eq!(close_decision(false, false), CloseDecision::Allow);
        assert_eq!(close_decision(true, true), CloseDecision::Allow);
        assert_eq!(close_decision(true, false), CloseDecision::Allow);
    }
}
