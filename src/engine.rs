//! Click engine: a dedicated thread with absolute QPC deadlines,
//! hybrid sleep/yield/spin waiting and per-session timer resolution.
//!
//! Position targets (fixed point, area, point routes), speed
//! ramping, burst rests and an optional cursor return all run inside
//! the same drift-free scheduling loop. Injected events carry
//! `dwExtraInfo = 0`, the value physical events carry.

use crate::config::{ClickButton, PressTarget};

/// Is a screen point inside the safety corner (top-left
/// 11x11 px)?
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn in_corner_pos((x, y): (i32, i32)) -> bool {
    (0..=10).contains(&x) && (0..=10).contains(&y)
}

/// Must the engine stop BEFORE moving the pointer to the
/// click target? The corner watch samples throttled (~50 ms);
/// in Spot/Area/Route modes the user can move the pointer
/// into the corner between samples, and the engine then read
/// it there (`original`) and overwrote it with the target —
/// the watch never saw the corner, and holding the mouse
/// still never tripped it. Same guard as the watch's
/// immediate branch: safety on, pointer in the corner, and
/// the engine had parked it outside the corner. `ours` None
/// (return-cursor / cursor mode) keeps the 500 ms hold
/// timing, and a target inside the corner never self-stops.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn corner_stop_before_overwrite(
    safety_on: bool,
    original: Option<(i32, i32)>,
    ours: Option<(i32, i32)>,
) -> bool {
    safety_on && original.is_some_and(in_corner_pos) && ours.is_some_and(|p| !in_corner_pos(p))
}

/// Start beep decision, sampled at engine entry. A run that
/// was already stopped — or stopped and restarted, so this
/// entry belongs to the OLD run — must not beep: the new
/// run's own entry beeps once, and beeping here too made a
/// stop -> restart inside a wait sound like a double start.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn start_beep(
    play_sounds: bool,
    hold_started: bool,
    running: bool,
    superseded: bool,
) -> bool {
    play_sounds && !hold_started && running && !superseded
}

/// Stop beep decision at engine exit. Only a run whose
/// entry actually ran beeps on the way out (an entry that
/// found the run already stopped never started, so its
/// exit is not a stop), and a superseded entry stays
/// silent: the live run is a newer one and its start beep
/// is the only sound that stop -> restart should make.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn stop_beep(
    play_sounds: bool,
    hold_started: bool,
    entry_ran: bool,
    superseded: bool,
) -> bool {
    play_sounds && !hold_started && entry_ran && !superseded
}

/// Which injected press the poll fallbacks must treat as
/// the app's own right now. `GetAsyncKeyState` cannot tell
/// injected from physical, so while an injected press is
/// outstanding — and for a short grace after its release,
/// while the async table catches up — an edge on that
/// button/key is the clicker itself, even when the run has
/// already stopped. After the grace, a physical press of
/// the same button/key is seen normally again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InjectedSuppression {
    pub button: Option<ClickButton>,
    pub key: Option<u32>,
}

impl InjectedSuppression {
    pub fn contains(&self, target: &PressTarget) -> bool {
        match target {
            PressTarget::Mouse(b) => self.button == Some(*b),
            PressTarget::Key { key } => self.key == Some(*key),
        }
    }
}

/// Grace after an injected release during which poll
/// fallbacks still treat the target's async state as the
/// app's own. Long enough for the async table to reflect
/// the release (polls run every 2 ms), short enough that a
/// physical press right after a normal stop is not eaten.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const INJECT_SUPPRESS_GRACE_MS: u64 = 30;

/// Is suppression active for one latch? Set while the press
/// is arming/outstanding, then until the grace deadline.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn suppression_active(latch_set: bool, suppress_until_ms: u64, now_ms: u64) -> bool {
    latch_set || now_ms < suppress_until_ms
}

/// Injected-button latch encoding: 0..=4 = press
/// outstanding (release may be claimed), 5..=9 = arming
/// (latch set before `SendInput`, press not landed yet —
/// a safe-release must not claim it and send an up before
/// the down), 10..=14 = claimed (one sender owns the up
/// and has not sent it yet — the latch must stay visible
/// until it lands, or a concurrent press can arm over the
/// claim and the claimed up then releases the NEW press,
/// whose own up later fires unpressed; a concurrent
/// safe-release likewise returned while the up was still
/// unsent), `u8::MAX` = none.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const LATCH_NONE: u8 = u8::MAX;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_arming(index: u8) -> u8 {
    index + 5
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_claimed(index: u8) -> u8 {
    index + 10
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_button_index(latch: u8) -> Option<u8> {
    match latch {
        0..=4 => Some(latch),
        5..=9 => Some(latch - 5),
        10..=14 => Some(latch - 10),
        _ => None,
    }
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_is_outstanding(latch: u8) -> bool {
    latch <= 4
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_is_arming(latch: u8) -> bool {
    (5..=9).contains(&latch)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn latch_is_claimed(latch: u8) -> bool {
    (10..=14).contains(&latch)
}

/// Injected-key latch encoding: the VK itself (<= 0xFF) =
/// outstanding, VK | 0x100 = arming, VK | 0x200 = claimed
/// (see the button latch), 0 = none.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_arming(vk: u32) -> u32 {
    vk | 0x100
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_claimed(vk: u32) -> u32 {
    vk | 0x200
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_vk(latch: u32) -> Option<u32> {
    match latch {
        0 => None,
        v => Some(v & 0xFF),
    }
}
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_is_outstanding(latch: u32) -> bool {
    latch != 0 && latch & 0x300 == 0
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_is_arming(latch: u32) -> bool {
    latch & 0x100 != 0
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn key_latch_is_claimed(latch: u32) -> bool {
    latch & 0x200 != 0
}

/// May a press arm right now? Rechecked immediately before
/// arming in `do_click`: the wait that scheduled the press
/// can return, and then the admin check / cursor move /
/// stuck-release runs before the down is sent — an
/// emergency stop, safety-corner trip, hold release,
/// stop/restart or the run's time limit expiring in that
/// gap must not let one more press through. The cap was
/// only checked against the scheduled deadline, so a gap
/// that ran past it (a stuck-release can wait ~100 ms)
/// still pressed after the limit.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn press_may_arm(
    running: bool,
    emergency: bool,
    superseded: bool,
    abort: bool,
    past_cap: bool,
) -> bool {
    running && !emergency && !superseded && !abort && !past_cap
}

/// Is either injected latch still owed its up (outstanding,
/// or claimed by a sender whose up has not landed)? Either
/// latch blocks a new press, whatever the current target is:
/// checking only the target's own latch let a run switch
/// from a stuck key to mouse clicks (or the reverse) and
/// press over the input that was still held down.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn any_latch_stuck(button_latch: u8, key_latch: u32) -> bool {
    latch_is_outstanding(button_latch)
        || latch_is_claimed(button_latch)
        || key_latch_is_outstanding(key_latch)
        || key_latch_is_claimed(key_latch)
}

/// Split a `MAPVK_VK_TO_VSC_EX` result into the scan code to
/// send and whether `KEYEVENTF_EXTENDEDKEY` must ride along.
/// The EX mapping reports an extended scan code with 0xE0 in
/// the high byte (media/browser/sleep/launch keys, Win/Menu,
/// Break): sending the low byte alone presses whatever plain
/// key shares it (Volume Up's 0x30 is B). The navigation
/// cluster and friends return NO prefix from the mapping yet
/// still need the flag — their scan codes are the numpad's —
/// so the known list stays as the second source. Two keys
/// are NOT in that list on purpose. PrintScreen (0x2C) maps
/// to the plain scan code 0x54, which the layout table
/// already names SNAPSHOT; adding the flag sent E0 54, a
/// code no layout names, so a PrintScreen target pressed
/// nothing. (A layout mapping it to E0 37 still gets the
/// flag from the high byte.) Pause (0x13) has no scan-code
/// form `SendInput` can express — its E1 1D 45 sequence
/// collapses to plain 0x45 (NumLock) or 0x1D (Left Ctrl)
/// here — so it returns scan 0, which `key_input` sends by
/// virtual key instead.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn scan_code_parts(vk: u32, mapped: u32) -> (u16, bool) {
    if vk == 0x13 {
        return (0, false);
    }
    let extended = mapped >> 8 == 0xE0
        || matches!(
            vk,
            0x03 | 0x21..=0x2B | 0x2D..=0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5
        );
    ((mapped & 0xFF) as u16, extended)
}

#[cfg(windows)]
mod imp {
    use crate::config::{ClickButton, ClickMode, ClickType, PointOrder, PositionMode, PressTarget};
    use crate::hotkey::{trigger_held, INJECT_STAMP};
    use crate::random::{sample_hold_ms, sample_interval, sample_pause_ms};
    use crate::scheduler::{
        advance_deadline, burst_rest_until, burst_rests_due, fit_press_timing, ping_pong_next,
        rest_resume_deadline,
    };
    use crate::state::SharedState;
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HANDLE, POINT};
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{
        CreateWaitableTimerExW, GetCurrentThread, SetThreadPriority, SetWaitableTimer, Sleep,
        SwitchToThread, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
        THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL, TIMER_ALL_ACCESS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC_EX,
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
        MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SetCursorPos, MB_OK, XBUTTON1, XBUTTON2,
    };

    fn qpc() -> i64 {
        let mut v = 0i64;
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe {
            let _ = QueryPerformanceCounter(&mut v);
        }
        v
    }

    fn qpc_freq() -> i64 {
        let mut f = 0i64;
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        if f <= 0 {
            10_000_000
        } else {
            f
        }
    }

    fn ms_to_ticks(ms: f64, freq: i64) -> i64 {
        (ms * freq as f64 / 1000.0) as i64
    }

    /// True when the run this engine entry belongs to was
    /// stopped and a NEW run begun while the engine was still
    /// inside the old run's wait. The old run's locals must be
    /// dropped, and nothing from the old run may stop the new
    /// one.
    fn superseded(shared: &SharedState, generation: u64) -> bool {
        shared.run_generation() != generation
    }

    /// Hybrid wait until an absolute QPC deadline. Returns false when
    /// the run stopped, was superseded by a newer run, or `abort`
    /// became true while waiting.
    fn wait_until(
        shared: &SharedState,
        generation: u64,
        deadline: i64,
        freq: i64,
        timer: Option<HANDLE>,
        abort: &dyn Fn() -> bool,
    ) -> bool {
        loop {
            if !shared.running.load(Ordering::SeqCst)
                || shared.emergency.load(Ordering::SeqCst)
                || superseded(shared, generation)
                || abort()
            {
                return false;
            }
            let remaining_ms = (deadline - qpc()) as f64 * 1000.0 / freq as f64;
            if remaining_ms <= 0.0 {
                return true;
            }
            // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
            unsafe {
                if remaining_ms > 2.0 {
                    coarse_wait(timer, remaining_ms);
                } else if remaining_ms > 0.35 {
                    let _ = SwitchToThread();
                } else {
                    std::hint::spin_loop();
                }
            }
        }
    }

    fn coarse_wait(timer: Option<HANDLE>, remaining_ms: f64) {
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe {
            if let Some(h) = timer {
                let block_ms = remaining_ms.min(8.0);
                let due: i64 = -(((block_ms - 0.5).max(0.5)) * 10_000.0) as i64;
                if SetWaitableTimer(h, &due, 0, None, None, false).is_ok() {
                    let _ = WaitForSingleObject(h, block_ms as u32 + 5);
                    return;
                }
            }
            Sleep(1);
        }
    }

    fn send_input(inputs: &[INPUT]) -> usize {
        static SEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = crate::state::lock_mutex(&SEND_LOCK);
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) as usize }
    }

    fn mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INJECT_STAMP,
                },
            },
        }
    }

    fn button_down_flag(b: ClickButton) -> (MOUSE_EVENT_FLAGS, u32) {
        match b {
            ClickButton::Left => (MOUSEEVENTF_LEFTDOWN, 0),
            ClickButton::Right => (MOUSEEVENTF_RIGHTDOWN, 0),
            ClickButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, 0),
            ClickButton::X1 => (MOUSEEVENTF_XDOWN, XBUTTON1 as u32),
            ClickButton::X2 => (MOUSEEVENTF_XDOWN, XBUTTON2 as u32),
        }
    }

    fn button_up_flag(b: ClickButton) -> (MOUSE_EVENT_FLAGS, u32) {
        match b {
            ClickButton::Left => (MOUSEEVENTF_LEFTUP, 0),
            ClickButton::Right => (MOUSEEVENTF_RIGHTUP, 0),
            ClickButton::Middle => (MOUSEEVENTF_MIDDLEUP, 0),
            ClickButton::X1 => (MOUSEEVENTF_XUP, XBUTTON1 as u32),
            ClickButton::X2 => (MOUSEEVENTF_XUP, XBUTTON2 as u32),
        }
    }

    fn hold_released(shared: &SharedState, profile: &crate::config::Profile) -> bool {
        crate::state::hold_release_stop(
            profile.click.mode,
            shared.start_mode(),
            shared.is_hold_started(),
            trigger_held(&profile.click.trigger, &profile.click.target),
        )
    }

    fn stop_for_hold_release(
        shared: &SharedState,
        profile: &crate::config::Profile,
        generation: u64,
    ) -> bool {
        if profile.click.mode != ClickMode::Hold {
            return false;
        }
        if hold_released(shared, profile) {
            shared.stop_if_current(generation, Some("Hold released"));
            true
        } else {
            false
        }
    }

    fn stop_for_abort(
        shared: &SharedState,
        profile: &crate::config::Profile,
        corner: &CornerWatch,
        move_watch: &MoveWatch,
        generation: u64,
    ) {
        // A superseded run stops nothing: the live run is a
        // newer one and this abort belongs to the old locals.
        if superseded(shared, generation) {
            return;
        }
        if stop_for_hold_release(shared, profile, generation) {
            return;
        }
        if corner.tripped(shared) {
            shared.stop_if_current(
                generation,
                Some("Safety corner stop — move the mouse away from the top-left corner"),
            );
            return;
        }
        if move_watch.tripped() {
            shared.stop_if_current(generation, Some("You moved the mouse"));
        }
    }

    /// Stop-on-move watch: where the engine last parked the
    /// pointer, checked throttled from inside waits (not only
    /// at click time, so a long interval or rest still stops
    /// promptly when the user grabs the mouse).
    struct MoveWatch {
        parked: std::cell::Cell<Option<(i32, i32)>>,
        last_sample: std::cell::Cell<Option<Instant>>,
        tripped: std::cell::Cell<bool>,
    }

    impl MoveWatch {
        fn new() -> Self {
            Self {
                parked: std::cell::Cell::new(None),
                last_sample: std::cell::Cell::new(None),
                tripped: std::cell::Cell::new(false),
            }
        }

        fn set_parked(&self, parked: Option<(i32, i32)>) {
            self.parked.set(parked);
            if parked.is_none() {
                self.tripped.set(false);
            }
        }

        fn tripped(&self) -> bool {
            self.tripped.get()
        }

        /// Throttled (~50 ms, like the corner watch) parked
        /// check for the abort closure. Cheap: one cursor read
        /// per throttle window, none when the feature is off.
        fn check(&self, profile: &crate::config::Profile) -> bool {
            if self.tripped.get() {
                return true;
            }
            if profile.position.mode == PositionMode::Cursor
                || !profile.position.stop_on_move
                || !matches!(profile.click.target, PressTarget::Mouse(_))
            {
                return false;
            }
            let Some(left) = self.parked.get() else {
                return false;
            };
            let now = Instant::now();
            if matches!(self.last_sample.get(), Some(t) if now.duration_since(t) < Duration::from_millis(50))
            {
                return false;
            }
            self.last_sample.set(Some(now));
            if let Some(at) = get_cursor_pos() {
                let (dx, dy) = (at.0 - left.0, at.1 - left.1);
                if (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64) > 24 * 24 {
                    self.tripped.set(true);
                    return true;
                }
            }
            false
        }
    }

    /// Injected press latches (encoding: see the pure helpers
    /// at the top of this file). Set to ARMING before
    /// `SendInput` for the down, so a poll fallback that sees
    /// the async edge after a stop still knows it is ours;
    /// claimed by whoever sends the up; cleared on failure
    /// only by compare-exchange, so a latch another path
    /// already claimed or replaced is never clobbered.
    static INJECTED_BUTTON: AtomicU8 = AtomicU8::new(super::LATCH_NONE);
    static INJECTED_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    /// Grace deadlines (monotonic ms) after each release.
    static BUTTON_SUPPRESS_UNTIL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static KEY_SUPPRESS_UNTIL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    fn arm_button_suppression() {
        BUTTON_SUPPRESS_UNTIL_MS.store(
            crate::hotkey::monotonic_ms() + super::INJECT_SUPPRESS_GRACE_MS,
            Ordering::SeqCst,
        );
    }

    fn arm_key_suppression() {
        KEY_SUPPRESS_UNTIL_MS.store(
            crate::hotkey::monotonic_ms() + super::INJECT_SUPPRESS_GRACE_MS,
            Ordering::SeqCst,
        );
    }

    /// The injected press poll fallbacks must treat as our
    /// own right now (see `InjectedSuppression`).
    pub fn injected_suppression() -> super::InjectedSuppression {
        let now = crate::hotkey::monotonic_ms();
        let button_latch = INJECTED_BUTTON.load(Ordering::SeqCst);
        let button = if super::suppression_active(
            button_latch != super::LATCH_NONE,
            BUTTON_SUPPRESS_UNTIL_MS.load(Ordering::SeqCst),
            now,
        ) {
            // During the grace the latch is already cleared;
            // remember which button it was.
            super::latch_button_index(button_latch)
                .and_then(button_from_index)
                .or_else(|| button_from_index(LAST_BUTTON.load(Ordering::SeqCst)))
        } else {
            None
        };
        let key_latch = INJECTED_KEY.load(Ordering::SeqCst);
        let key = if super::suppression_active(
            key_latch != 0,
            KEY_SUPPRESS_UNTIL_MS.load(Ordering::SeqCst),
            now,
        ) {
            super::key_latch_vk(key_latch).or_else(|| {
                let last = LAST_KEY.load(Ordering::SeqCst);
                (last != 0).then_some(last)
            })
        } else {
            None
        };
        super::InjectedSuppression { button, key }
    }

    /// Last injected button/key, for the post-release grace
    /// (the latch itself is cleared when the up is claimed).
    static LAST_BUTTON: AtomicU8 = AtomicU8::new(super::LATCH_NONE);
    static LAST_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn button_index(b: ClickButton) -> u8 {
        match b {
            ClickButton::Left => 0,
            ClickButton::Right => 1,
            ClickButton::Middle => 2,
            ClickButton::X1 => 3,
            ClickButton::X2 => 4,
        }
    }

    fn button_from_index(i: u8) -> Option<ClickButton> {
        match i {
            0 => Some(ClickButton::Left),
            1 => Some(ClickButton::Right),
            2 => Some(ClickButton::Middle),
            3 => Some(ClickButton::X1),
            4 => Some(ClickButton::X2),
            _ => None,
        }
    }

    /// Release exactly the button/key this engine injected
    /// (safe-release). Only an OUTSTANDING press is claimed,
    /// into the distinct CLAIMED state: clearing the latch
    /// at claim time hid the unsent up — a concurrent press
    /// could arm over it (the claimed up then released the
    /// new press, whose own up fired unpressed) and a
    /// concurrent safe-release returned while the up was
    /// still unsent. Claimed resolves to none only after
    /// the up lands, or back to outstanding when it fails.
    /// An arming press has not landed yet, and sending its
    /// up first would leave the down that follows stuck.
    /// But an exit that merely skips an arming (or claimed)
    /// press strands it the same way — the down lands, the
    /// process dies before the up — so wait for it to
    /// resolve and claim it then, up to ~100 ms. A failed
    /// up is not retried here: the latch stays outstanding
    /// for the next call. The grace suppression is armed
    /// before each claim so poll fallbacks never see a gap.
    pub fn release_all_buttons(shared: &SharedState) {
        let mut button_tried = false;
        let mut key_tried = false;
        for _ in 0..=100 {
            let latch = INJECTED_BUTTON.load(Ordering::SeqCst);
            if super::latch_is_outstanding(latch) && !button_tried {
                arm_button_suppression();
                if INJECTED_BUTTON
                    .compare_exchange(
                        latch,
                        super::latch_claimed(latch),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    button_tried = true;
                    if let Some(button) = button_from_index(latch) {
                        let (flag, data) = button_up_flag(button);
                        let inputs = [mouse_input(0, 0, data, flag)];
                        if send_input(&inputs) == inputs.len()
                            || send_input(&inputs) == inputs.len()
                        {
                            let _ = INJECTED_BUTTON.compare_exchange(
                                super::latch_claimed(latch),
                                super::LATCH_NONE,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            );
                        } else {
                            shared.send_failures.fetch_add(1, Ordering::SeqCst);
                            // Restore only if nobody claimed or
                            // replaced the latch meanwhile.
                            let _ = INJECTED_BUTTON.compare_exchange(
                                super::latch_claimed(latch),
                                latch,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            );
                        }
                    }
                }
                // A lost claim race: the winner owns the up;
                // the wait below rides out its resolution,
                // and a restored outstanding latch is then
                // claimed here (button_tried is still false).
            }
            let latch = INJECTED_KEY.load(Ordering::SeqCst);
            if super::key_latch_is_outstanding(latch) && !key_tried {
                arm_key_suppression();
                if INJECTED_KEY
                    .compare_exchange(
                        latch,
                        super::key_latch_claimed(latch),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    key_tried = true;
                    let inputs = [key_input(latch, true)];
                    if send_input(&inputs) == inputs.len() || send_input(&inputs) == inputs.len() {
                        let _ = INJECTED_KEY.compare_exchange(
                            super::key_latch_claimed(latch),
                            0,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    } else {
                        shared.send_failures.fetch_add(1, Ordering::SeqCst);
                        let _ = INJECTED_KEY.compare_exchange(
                            super::key_latch_claimed(latch),
                            latch,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    }
                }
            }
            let button = INJECTED_BUTTON.load(Ordering::SeqCst);
            let key = INJECTED_KEY.load(Ordering::SeqCst);
            // Wait out an arming press (down not landed) and
            // another sender's claimed up. An outstanding
            // latch we already tried and failed on is left
            // for the next call, as before.
            let button_pending = super::latch_is_arming(button)
                || super::latch_is_claimed(button)
                || (super::latch_is_outstanding(button) && !button_tried);
            let key_pending = super::key_latch_is_arming(key)
                || super::key_latch_is_claimed(key)
                || (super::key_latch_is_outstanding(key) && !key_tried);
            if !button_pending && !key_pending {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn key_input(vk: u32, up: bool) -> INPUT {
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        let mapped = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
        let (scan, extended) = super::scan_code_parts(vk, mapped);
        let mut flags = KEYEVENTF_SCANCODE;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let (w_vk, w_scan, flags) = if scan == 0 {
            (
                VIRTUAL_KEY(vk as u16),
                0,
                flags & !(KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY),
            )
        } else {
            (VIRTUAL_KEY(0), scan, flags)
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: w_vk,
                    wScan: w_scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INJECT_STAMP,
                },
            },
        }
    }

    fn get_cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe { GetCursorPos(&mut p).ok() }.map(|()| (p.x, p.y))
    }

    fn set_cursor_pos(x: i32, y: i32) {
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe {
            let _ = SetCursorPos(x, y);
        }
    }

    struct CornerWatch {
        since: std::cell::Cell<Option<Instant>>,
        last_sample: std::cell::Cell<Option<Instant>>,
        last_pos: std::cell::Cell<Option<(i32, i32)>>,
        /// Where the engine itself last parked the pointer for a click
        /// (Spot / Area / Route without return), if it is still there.
        ours: std::cell::Cell<Option<(i32, i32)>>,
    }

    fn in_corner(p: (i32, i32)) -> bool {
        super::in_corner_pos(p)
    }

    impl CornerWatch {
        fn new() -> Self {
            Self {
                since: std::cell::Cell::new(None),
                last_sample: std::cell::Cell::new(None),
                last_pos: std::cell::Cell::new(None),
                ours: std::cell::Cell::new(None),
            }
        }

        fn tripped(&self, shared: &SharedState) -> bool {
            if !shared.safety_corner_stop.load(Ordering::SeqCst) {
                self.since.set(None);
                return false;
            }
            let now = Instant::now();
            let fresh = !matches!(
                self.last_sample.get(),
                Some(t) if now.duration_since(t) < Duration::from_millis(50)
            );
            if fresh {
                self.last_sample.set(Some(now));
                self.last_pos.set(get_cursor_pos());
            }
            let held_long = |since: Option<Instant>| {
                since.is_some_and(|t| now.duration_since(t) >= Duration::from_millis(500))
            };
            match self.last_pos.get() {
                // The engine's own placement neither trips nor resets
                // the timer: in Spot/Area/Route modes every click
                // moves the pointer out of the corner, so holding it
                // there must still be able to stop the run.
                Some(p) if Some(p) == self.ours.get() => held_long(self.since.get()),
                // We parked the pointer elsewhere and the user moved
                // it into the corner: that is deliberate, stop now.
                Some(p) if in_corner(p) && self.ours.get().is_some_and(|o| !in_corner(o)) => true,
                Some(p) if in_corner(p) => match self.since.get() {
                    None => {
                        self.since.set(Some(now));
                        false
                    }
                    since => held_long(since),
                },
                _ => {
                    self.since.set(None);
                    false
                }
            }
        }
    }

    #[derive(Clone, Copy)]
    struct Env {
        freq: i64,
        timer: Option<HANDLE>,
    }

    /// Cursor route bookkeeping for Points mode.
    struct Route {
        index: usize,
        forward: bool,
    }

    impl Route {
        fn new() -> Self {
            Self {
                index: 0,
                forward: true,
            }
        }
    }

    fn pick_point<R: Rng + ?Sized>(
        profile: &crate::config::Profile,
        route: &mut Route,
        rng: &mut R,
    ) -> Option<(i32, i32)> {
        let pos = &profile.position;
        let base = match pos.mode {
            PositionMode::Cursor => return None,
            PositionMode::Area => {
                let w = pos.area_w.max(1);
                let h = pos.area_h.max(1);
                // Half-open ranges: a W-pixel-wide box covers exactly W
                // columns.
                (
                    pos.area_x + rng.random_range(0..w),
                    pos.area_y + rng.random_range(0..h),
                )
            }
            PositionMode::Fixed => {
                let p = pos.fixed?;
                (p.x, p.y)
            }
            PositionMode::Points => {
                let n = pos.points.len();
                if n == 0 {
                    return None;
                }
                let idx = match pos.order {
                    PointOrder::Random => rng.random_range(0..n),
                    PointOrder::Cycle => {
                        let i = route.index % n;
                        route.index = route.index.wrapping_add(1);
                        i
                    }
                    PointOrder::PingPong => ping_pong_next(&mut route.index, &mut route.forward, n),
                };
                let p = &pos.points[idx];
                (p.x, p.y)
            }
        };

        // Optional random offset around the chosen point (uniform disk).
        let jitter = pos.jitter_px;
        if jitter > 0.0 {
            let angle = rng.random_range(0.0..std::f64::consts::TAU);
            let radius = jitter * rng.random::<f64>().sqrt();
            return Some((
                base.0 + (angle.cos() * radius).round() as i32,
                base.1 + (angle.sin() * radius).round() as i32,
            ));
        }
        Some(base)
    }

    pub fn spawn_engine(shared: Arc<SharedState>) {
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("klick-engine".to_string())
            .spawn(move || {
                let shared = thread_shared;
                let freq = qpc_freq();
                // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
                let hr_timer = unsafe {
                    CreateWaitableTimerExW(
                        None,
                        None,
                        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                        TIMER_ALL_ACCESS.0,
                    )
                    .ok()
                };
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x9E37_79B9_7F4A_7C15)
                    ^ ((std::process::id() as u64) << 32);
                let mut rng = StdRng::seed_from_u64(seed);

                loop {
                    if !shared.is_running() {
                        // A press whose up failed (blocked input)
                        // left its latch outstanding and the
                        // button/key physically down. The exit
                        // release already tried; keep retrying
                        // on this wake (wait_for_run times out
                        // every 500 ms) instead of parking
                        // forever with a stuck input.
                        if super::any_latch_stuck(
                            INJECTED_BUTTON.load(Ordering::SeqCst),
                            INJECTED_KEY.load(Ordering::SeqCst),
                        ) {
                            release_all_buttons(&shared);
                        }
                        shared.wait_for_run();
                        continue;
                    }
                    // This entry's epoch: every wait and loop top
                    // below checks it, so a stop -> restart that
                    // lands mid-wait drops these locals instead
                    // of leaking them into the new run.
                    let generation = shared.run_generation();

                    // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
                    unsafe {
                        let _ = timeBeginPeriod(1);
                        let _ =
                            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                    }
                    // Did this entry actually run? Sampled
                    // once, here: a run already stopped (or
                    // superseded by a restart) never started,
                    // so neither its start nor its exit beeps.
                    let entry_ran = shared.is_running() && !superseded(&shared, generation);
                    if super::start_beep(
                        shared.play_sounds.load(Ordering::SeqCst),
                        shared.is_hold_started(),
                        shared.is_running(),
                        superseded(&shared, generation),
                    ) {
                        beep();
                    }
                    let env = Env {
                        freq,
                        timer: hr_timer,
                    };
                    let mut cached: Option<(u64, crate::config::Profile)> = None;
                    let mut next_deadline = qpc();
                    // Ramp and pause clocks start at the FIRST click,
                    // not when Start was pressed.
                    let mut first_click_at: Option<Instant> = None;
                    let mut last_pause_check = Instant::now();
                    let corner = CornerWatch::new();
                    let mut route = Route::new();
                    let mut first_click = true;
                    // After a rest the timeline restarts: the next click
                    // fires as the rest ends instead of firing a catch-up
                    // burst for the intervals the rest "missed".
                    let mut resume_after_rest = false;
                    // Cycle-start tick of the last cycle
                    // before a rest: after a rest (burst or
                    // random pause) shorter than the interval,
                    // the next click still waits one full
                    // interval from here.
                    let mut rest_last_cycle_start: Option<i64> = None;
                    let mut last_cycle_start: Option<i64> = None;
                    let mut burst_count = 0u32;
                    crate::hotkey::set_click_target(
                        &crate::state::lock_read(&shared.profile).click.target,
                    );
                    let move_watch = MoveWatch::new();
                    let mut duration_deadline: Option<i64> = None;
                    let mut duration_for_version: Option<u64> = None;
                    let mut last_admin_check = Instant::now() - Duration::from_secs(2);

                    loop {
                        if !shared.is_running()
                            || shared.emergency.load(Ordering::SeqCst)
                            || superseded(&shared, generation)
                        {
                            break;
                        }
                        let version = shared.profile_version();
                        if cached.as_ref().map(|(v, _)| *v) != Some(version) {
                            cached =
                                Some((version, crate::state::lock_read(&shared.profile).clone()));
                        }
                        let profile = &cached.as_ref().unwrap().1;

                        let abort = || {
                            // Evaluate all three: each watch keeps
                            // its own throttle/timer state current.
                            let hold = hold_released(&shared, profile);
                            let corner_tripped = corner.tripped(&shared);
                            let moved = move_watch.check(profile);
                            hold || corner_tripped || moved
                        };
                        if abort() {
                            stop_for_abort(&shared, profile, &corner, &move_watch, generation);
                            break;
                        }

                        let (run_clicks, run_elapsed) = {
                            let s = crate::state::lock_mutex(&shared.stats);
                            (
                                s.run_clicks,
                                s.run_started.map(|t| t.elapsed()).unwrap_or_default(),
                            )
                        };
                        if profile.repeat.limit_clicks && run_clicks >= profile.repeat.count {
                            shared.stop_if_current(generation, Some("Click limit reached"));
                            break;
                        }
                        if profile.repeat.limit_time
                            && run_elapsed.as_secs_f64() >= profile.repeat.duration_secs
                        {
                            shared.stop_if_current(generation, Some("Time limit reached"));
                            break;
                        }

                        // The shared duration deadline is computed
                        // ONCE per profile version (run entry, or a
                        // settings edit mid-run), not recomputed
                        // every cycle from a fresh elapsed sample.
                        if duration_for_version != Some(version) {
                            duration_for_version = Some(version);
                            duration_deadline = if profile.repeat.limit_time {
                                let remaining =
                                    profile.repeat.duration_secs - run_elapsed.as_secs_f64();
                                Some(qpc() + ms_to_ticks((remaining * 1000.0).max(0.0), freq))
                            } else {
                                None
                            };
                        }
                        let duration_deadline = duration_deadline;

                        // Long randomized rest after N seconds of clicking.
                        if !first_click
                            && profile.random.pause_every_secs > 0.0
                            && profile.random.pause_for_ms > 0.0
                            && last_pause_check.elapsed().as_secs_f64()
                                >= profile.random.pause_every_secs
                        {
                            let pause_ms = sample_pause_ms(profile.random.pause_for_ms, &mut rng);
                            let mut until = qpc() + ms_to_ticks(pause_ms, freq);
                            if let Some(cap) = duration_deadline {
                                until = until.min(cap);
                            }
                            if !wait_until(&shared, generation, until, freq, hr_timer, &abort) {
                                stop_for_abort(&shared, profile, &corner, &move_watch, generation);
                                break;
                            }
                            last_pause_check = Instant::now();
                            // A pause shorter than the
                            // interval must not shorten the
                            // interval: the pause check runs
                            // at the loop top, before the
                            // interval wait, so resuming
                            // straight to a click made every
                            // pause-due cycle fire one pause
                            // after the previous click instead
                            // of one interval after it (a 1 ms
                            // pause at a 10 s interval clicked
                            // twice 1 ms apart). Anchor the
                            // resume like a burst rest.
                            rest_last_cycle_start = last_cycle_start;
                            resume_after_rest = true;
                            continue; // re-check limits before the next click
                        }

                        // Speed ramp: start at ramp_start_pct and ease to full
                        // speed over ramp_secs. A longer interval = slower.
                        let ramp_factor = match first_click_at {
                            Some(t0) if profile.random.ramp_secs > 0.0 => {
                                let start =
                                    (profile.random.ramp_start_pct / 100.0).clamp(0.01, 1.0);
                                let t = (t0.elapsed().as_secs_f64() / profile.random.ramp_secs)
                                    .clamp(0.0, 1.0);
                                start + (1.0 - start) * t
                            }
                            None if profile.random.ramp_secs > 0.0 => {
                                (profile.random.ramp_start_pct / 100.0).clamp(0.01, 1.0)
                            }
                            _ => 1.0,
                        };
                        let cycle_ms = sample_interval(
                            profile.click.interval_ms / ramp_factor,
                            profile.random.distribution,
                            profile.random.jitter_percent,
                            &mut rng,
                        );
                        let mut contiguous = ramp_factor >= 0.999;
                        if first_click {
                            next_deadline = qpc();
                            first_click = false;
                            contiguous = false;
                            last_pause_check = Instant::now();
                        } else if resume_after_rest {
                            next_deadline = match rest_last_cycle_start.take() {
                                // Rest over, but a rest shorter
                                // than the interval must not
                                // shorten the interval.
                                Some(last_start) => rest_resume_deadline(
                                    qpc(),
                                    last_start,
                                    ms_to_ticks(cycle_ms, freq),
                                ),
                                None => qpc(),
                            };
                            resume_after_rest = false;
                            contiguous = false;
                        } else {
                            let before = next_deadline;
                            next_deadline =
                                advance_deadline(qpc(), next_deadline, ms_to_ticks(cycle_ms, freq));
                            // A stall re-anchor is not a measured interval.
                            if next_deadline != before + ms_to_ticks(cycle_ms, freq).max(1) {
                                contiguous = false;
                            }
                        }
                        let mut wait_deadline = next_deadline;
                        if let Some(cap) = duration_deadline {
                            if cap < wait_deadline {
                                wait_deadline = cap;
                            }
                        }
                        if !wait_until(&shared, generation, wait_deadline, freq, hr_timer, &abort) {
                            stop_for_abort(&shared, profile, &corner, &move_watch, generation);
                            break;
                        }
                        if duration_deadline.is_some_and(|cap| cap <= next_deadline) {
                            // The time limit ran out before (or
                            // exactly when) this click was due.
                            shared.stop_if_current(generation, Some("Time limit reached"));
                            break;
                        }

                        // Is the app in front elevated (and we are not)?
                        // Windows then drops every click; the UI offers
                        // a restart as administrator.
                        if last_admin_check.elapsed() >= Duration::from_secs(1) {
                            last_admin_check = Instant::now();
                            // Sticky until the next run starts, so the
                            // warning is still there when you come back.
                            if crate::system::foreground_blocks_input()
                                && !shared.admin_blocked.swap(true, Ordering::SeqCst)
                            {
                                crate::diag::log("Klick: the app in front runs as administrator");
                                crate::state::wake_ui();
                            }
                        }

                        // Move to the chosen position (mouse targets only).
                        let mut restore_to: Option<(i32, i32)> = None;
                        if matches!(profile.click.target, PressTarget::Mouse(_)) {
                            let original = get_cursor_pos();
                            // Catch a corner visit the throttled
                            // watch has not sampled yet, before
                            // this click overwrites the pointer
                            // position and erases the evidence.
                            if super::corner_stop_before_overwrite(
                                shared.safety_corner_stop.load(Ordering::SeqCst),
                                original,
                                corner.ours.get(),
                            ) {
                                shared.stop_if_current(
                                    generation,
                                    Some(
                                        "Safety corner stop — move the mouse away from the top-left corner",
                                    ),
                                );
                                break;
                            }
                            // Stop when the user grabs the mouse:
                            // in Spot / Area / Route modes the pointer
                            // is otherwise yanked back on every click.
                            if profile.position.mode != PositionMode::Cursor
                                && profile.position.stop_on_move
                            {
                                if let (Some(left), Some(now)) = (move_watch.parked.get(), original)
                                {
                                    let (dx, dy) = (now.0 - left.0, now.1 - left.1);
                                    if (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64)
                                        > 24 * 24
                                    {
                                        shared.stop_if_current(generation, Some("You moved the mouse"));
                                        break;
                                    }
                                }
                            }
                            if let Some((x, y)) = pick_point(profile, &mut route, &mut rng) {
                                restore_to = original;
                                set_cursor_pos(x, y);
                                // Read back where the pointer
                                // ACTUALLY landed: SetCursorPos
                                // clamps to the virtual screen, so
                                // storing the requested point would
                                // make stop-on-move and the corner
                                // watch compare against a place the
                                // pointer never was (false stops).
                                let actual = get_cursor_pos().unwrap_or((x, y));
                                corner.ours.set(Some(actual));
                                move_watch.set_parked(Some(actual));
                            } else {
                                corner.ours.set(None);
                                move_watch.set_parked(None);
                            }
                        }

                        let double = profile.click.click_type == ClickType::Double;
                        let presses: u32 = if double { 2 } else { 1 };
                        // Fit press + gap inside the cycle so the requested
                        // rate is met even at very high CPS.
                        let (hold_fit, gap_ms) = fit_press_timing(
                            profile.click.interval_ms,
                            profile.click.hold_ms,
                            profile.click.double_gap_ms,
                            double,
                        );
                        let hold_scale = if profile.click.hold_ms > 0.0 {
                            (hold_fit / profile.click.hold_ms).min(1.0)
                        } else {
                            1.0
                        };
                        let hold_cap = (profile.click.interval_ms * 0.6 / presses as f64
                            - if double { gap_ms / 2.0 } else { 0.0 })
                        .max(0.5);

                        let mut run_clicks = run_clicks;
                        let mut delivered = 0u32;
                        let mut first_down_at = None;
                        let mut first_down_tick: Option<i64> = None;
                        for i in 0..presses {
                            if !shared.is_running() || superseded(&shared, generation) {
                                break;
                            }
                            if i > 0
                                && profile.repeat.limit_clicks
                                && run_clicks >= profile.repeat.count
                            {
                                break;
                            }
                            if i > 0 {
                                let gap_target = qpc() + ms_to_ticks(gap_ms, freq);
                                let mut gap = gap_target;
                                if let Some(d) = duration_deadline {
                                    gap = gap.min(d);
                                }
                                if !wait_until(&shared, generation, gap, freq, hr_timer, &abort) {
                                    stop_for_abort(
                                        &shared,
                                        profile,
                                        &corner,
                                        &move_watch,
                                        generation,
                                    );
                                    break;
                                }
                                if duration_deadline.is_some_and(|d| d <= gap_target) {
                                    // The time limit ran out during
                                    // (or exactly at the end of) the
                                    // gap: no second press.
                                    shared.stop_if_current(generation, Some("Time limit reached"));
                                    break;
                                }
                            }
                            let hold = (sample_hold_ms(
                                profile.click.hold_ms,
                                profile.click.hold_jitter_ms,
                                &mut rng,
                            ) * hold_scale)
                                .clamp(0.5, hold_cap.max(0.5));
                            if let Some((down_at, down_tick)) = do_click(
                                &shared,
                                generation,
                                profile,
                                hold,
                                &env,
                                duration_deadline,
                                &corner,
                                &move_watch,
                                &abort,
                            ) {
                                if first_down_at.is_none() {
                                    first_down_at = Some(down_at);
                                    first_down_tick = Some(down_tick);
                                }
                                // A click that landed across a
                                // stop -> restart belongs to the
                                // old run; the generation is
                                // re-checked under the stats
                                // lock so it cannot count into
                                // the new run's fresh stats.
                                if let Some(count) = shared.record_click_if_current(generation) {
                                    run_clicks = count;
                                }
                                delivered += 1;
                            }
                        }
                        // When the last press actually completed
                        // (release landed): the burst rest's
                        // silence is anchored here.
                        let completed_tick = qpc();
                        if delivered > 0 {
                            last_cycle_start = first_down_tick;
                        }

                        // Record the cycle with the presses that
                        // actually landed: assuming `presses`
                        // overcounted a double cycle cut short
                        // by a limit, and a failed first press
                        // lost the cycle entirely. Same
                        // under-lock generation re-check.
                        if delivered > 0 {
                            if let Some(down_at) = first_down_at {
                                shared.record_cycle_if_current(
                                    generation, down_at, delivered, contiguous,
                                );
                            }
                        }

                        // Put the cursor back where it was, if asked.
                        if profile.position.return_cursor {
                            if let Some((x, y)) = restore_to {
                                set_cursor_pos(x, y);
                                corner.ours.set(None);
                                // Parked = where we left the
                                // pointer, so stop-on-move still
                                // fires if the user grabs it
                                // between clicks.
                                move_watch.set_parked(get_cursor_pos().or(Some((x, y))));
                            }
                        }
                        if first_click_at.is_none() && delivered > 0 {
                            // Warm-up clock starts on the first
                            // click that actually landed, not the
                            // first attempt input blocking ate.
                            first_click_at = Some(Instant::now());
                        }

                        // Burst rest: after every N delivered clicks.
                        let burst = profile.random.burst_clicks;
                        if burst > 0 {
                            burst_count += delivered;
                        }
                        // Carry the excess (a double press can
                        // overshoot an odd N) so rests average
                        // out to every N presses. A double cycle
                        // with N=1 earns two rests at once; they
                        // are taken as one rest of double length,
                        // since the pair cannot be split.
                        let (rests, carry) = burst_rests_due(burst_count, burst);
                        if rests > 0 {
                            burst_count = carry;
                            // A run that just reached its click
                            // limit stops at the top of the loop
                            // instead of resting first: resting
                            // would keep it "running" for the
                            // whole pause after its last allowed
                            // click.
                            let limit_hit =
                                profile.repeat.limit_clicks && run_clicks >= profile.repeat.count;
                            if profile.random.burst_pause_ms > 0.0 && !limit_hit {
                                // Rest = the burst pause as the
                                // exact silent gap after the
                                // last click completed — not
                                // after it was scheduled, which
                                // shaved the hold and any
                                // lateness off the silence.
                                let mut until = burst_rest_until(
                                    completed_tick,
                                    ms_to_ticks(profile.random.burst_pause_ms * rests as f64, freq),
                                );
                                if let Some(cap) = duration_deadline {
                                    until = until.min(cap);
                                }
                                if !wait_until(&shared, generation, until, freq, hr_timer, &abort) {
                                    stop_for_abort(
                                        &shared,
                                        profile,
                                        &corner,
                                        &move_watch,
                                        generation,
                                    );
                                    break;
                                }
                                rest_last_cycle_start = first_down_tick;
                                resume_after_rest = true;
                            }
                        }
                    }

                    // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
                    unsafe {
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
                        let _ = timeEndPeriod(1);
                    }
                    release_all_buttons(&shared);
                    if super::stop_beep(
                        shared.play_sounds.load(Ordering::SeqCst),
                        shared.is_hold_started(),
                        entry_ran,
                        superseded(&shared, generation),
                    ) {
                        beep();
                    }
                }
            });
        if let Err(e) = spawned {
            crate::diag::log(&format!(
                "Klick: failed to spawn the click engine thread: {e}"
            ));
            shared.set_startup_warning(
                "The click engine could not start — clicking will not work. Restart Klick."
                    .to_string(),
            );
        }
    }

    fn beep() {
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        unsafe {
            let _ = MessageBeep(MB_OK);
        }
    }

    /// Press and release once, holding for `hold_ms`. The hold
    /// never runs past `cap` (the run's duration deadline) and
    /// ends early when `abort` trips; the release is sent either
    /// way. Returns the instant and QPC tick the press went
    /// down, or None when it did not land.
    ///
    /// The injected latch is set (ARMING) BEFORE `SendInput`
    /// for the down: setting it after left a window where a
    /// stop landed first and the poll fallbacks then saw our
    /// own injected edge as a physical press. On a failed
    /// down the latch is cleared by compare-exchange only,
    /// so a latch claimed or replaced meanwhile survives.
    /// The up is claimed the same way (whoever claims sends
    /// it; a failed up restores the latch for a later
    /// safe-release), with the poll-suppression grace armed
    /// before the claim so there is never a gap.
    #[allow(clippy::too_many_arguments)]
    fn do_click(
        shared: &SharedState,
        generation: u64,
        profile: &crate::config::Profile,
        hold_ms: f64,
        env: &Env,
        cap: Option<i64>,
        corner: &CornerWatch,
        move_watch: &MoveWatch,
        abort: &dyn Fn() -> bool,
    ) -> Option<(Instant, i64)> {
        let freq = env.freq;
        // A previous press whose up failed (blocked input)
        // left its latch outstanding for safe-release.
        // Arming over it would forget the stuck button/key
        // for good, so release first — and if the up still
        // fails, skip this press with the latch intact
        // instead of pressing over a stuck input.
        if super::any_latch_stuck(
            INJECTED_BUTTON.load(Ordering::SeqCst),
            INJECTED_KEY.load(Ordering::SeqCst),
        ) {
            release_all_buttons(shared);
            // Either latch still stuck blocks the press, even
            // when it is not this run's target type: the held
            // input is still down either way.
            if super::any_latch_stuck(
                INJECTED_BUTTON.load(Ordering::SeqCst),
                INJECTED_KEY.load(Ordering::SeqCst),
            ) {
                return None;
            }
        }
        // Recheck immediately before arming (see
        // `press_may_arm`): everything since the scheduling
        // wait returned — admin check, cursor move, the
        // stuck-release above — is time for an emergency /
        // corner / hold-release / stop-restart to land, and
        // none of them may let this press through. An abort
        // reason stops the run with its reason, exactly as
        // a wait that saw it would.
        let aborted = abort();
        if aborted {
            stop_for_abort(shared, profile, corner, move_watch, generation);
        }
        if !super::press_may_arm(
            shared.is_running(),
            shared.emergency.load(Ordering::SeqCst),
            superseded(shared, generation),
            aborted,
            cap.is_some_and(|cap| qpc() >= cap),
        ) {
            return None;
        }
        if let PressTarget::Key { key } = profile.click.target {
            LAST_KEY.store(key, Ordering::SeqCst);
            INJECTED_KEY.store(super::key_latch_arming(key), Ordering::SeqCst);
            let down_at = Instant::now();
            let down_tick = qpc();
            if send_input(&[key_input(key, false)]) != 1 {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                let _ = INJECTED_KEY.compare_exchange(
                    super::key_latch_arming(key),
                    0,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
                return None;
            }
            // Landed: arming -> outstanding. If the latch was
            // somehow replaced, leave the replacement alone.
            let _ = INJECTED_KEY.compare_exchange(
                super::key_latch_arming(key),
                key,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            let mut up_at = qpc() + ms_to_ticks(hold_ms, freq);
            if let Some(cap) = cap {
                up_at = up_at.min(cap);
            }
            let _ = wait_until(shared, generation, up_at, freq, env.timer, abort);
            arm_key_suppression();
            if INJECTED_KEY
                .compare_exchange(
                    key,
                    super::key_latch_claimed(key),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                if send_input(&[key_input(key, true)]) == 1 {
                    let _ = INJECTED_KEY.compare_exchange(
                        super::key_latch_claimed(key),
                        0,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                } else {
                    shared.send_failures.fetch_add(1, Ordering::SeqCst);
                    let _ = INJECTED_KEY.compare_exchange(
                        super::key_latch_claimed(key),
                        key,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                }
            }
            return Some((down_at, down_tick));
        }
        let PressTarget::Mouse(click_button) = profile.click.target else {
            return None;
        };
        let (down_flag, down_data) = button_down_flag(click_button);
        let (up_flag, up_data) = button_up_flag(click_button);
        let idx = button_index(click_button);

        LAST_BUTTON.store(idx, Ordering::SeqCst);
        INJECTED_BUTTON.store(super::latch_arming(idx), Ordering::SeqCst);
        let down_at = Instant::now();
        let down_tick = qpc();
        if send_input(&[mouse_input(0, 0, down_data, down_flag)]) != 1 {
            shared.send_failures.fetch_add(1, Ordering::SeqCst);
            let _ = INJECTED_BUTTON.compare_exchange(
                super::latch_arming(idx),
                super::LATCH_NONE,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            return None;
        }
        let _ = INJECTED_BUTTON.compare_exchange(
            super::latch_arming(idx),
            idx,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );

        let mut up_at = qpc() + ms_to_ticks(hold_ms, freq);
        if let Some(cap) = cap {
            up_at = up_at.min(cap);
        }
        let _ = wait_until(shared, generation, up_at, freq, env.timer, abort);

        arm_button_suppression();
        if INJECTED_BUTTON
            .compare_exchange(
                idx,
                super::latch_claimed(idx),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
        {
            if send_input(&[mouse_input(0, 0, up_data, up_flag)]) == 1 {
                let _ = INJECTED_BUTTON.compare_exchange(
                    super::latch_claimed(idx),
                    super::LATCH_NONE,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            } else {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                let _ = INJECTED_BUTTON.compare_exchange(
                    super::latch_claimed(idx),
                    idx,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            }
        }
        Some((down_at, down_tick))
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::state::SharedState;
    use std::sync::Arc;

    pub fn spawn_engine(_shared: Arc<SharedState>) {}
    pub fn release_all_buttons(_shared: &SharedState) {}
    pub fn injected_suppression() -> super::InjectedSuppression {
        super::InjectedSuppression::default()
    }
}

#[cfg_attr(not(windows), allow(unused_imports))]
pub use imp::{injected_suppression, release_all_buttons, spawn_engine};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_visit_between_watch_samples_still_stops() {
        let corner = Some((0, 0));
        let outside = Some((100, 100));
        assert!(corner_stop_before_overwrite(true, corner, outside));
        assert!(corner_stop_before_overwrite(true, Some((10, 10)), outside));
        // Safety off, return-cursor timing, target in corner,
        // pointer outside, and unknown pointer never stop here.
        assert!(!corner_stop_before_overwrite(false, corner, outside));
        assert!(!corner_stop_before_overwrite(true, corner, None));
        assert!(!corner_stop_before_overwrite(true, corner, Some((10, 10))));
        assert!(!corner_stop_before_overwrite(true, Some((11, 0)), outside));
        assert!(!corner_stop_before_overwrite(true, None, outside));
    }

    #[test]
    fn beeps_never_double_on_stop_restart_inside_a_wait() {
        // Normal start, normal stop: one beep each.
        assert!(start_beep(true, false, true, false));
        assert!(stop_beep(true, false, true, false));
        // Stop -> restart inside the old run's wait: the old
        // entry's exit stays silent, the new entry beeps once.
        assert!(!stop_beep(true, false, true, true));
        assert!(start_beep(true, false, true, false));
        // An entry superseded before it beeped stays silent
        // at both ends; the new run's entry is the one beep.
        assert!(!start_beep(true, false, true, true));
        assert!(!stop_beep(true, false, false, true));
    }

    #[test]
    fn no_stop_beep_when_the_entry_never_ran() {
        // Stopped before the engine entry ran: no start beep,
        // and the exit must not invent a stop beep.
        assert!(!start_beep(true, false, false, false));
        assert!(!stop_beep(true, false, false, false));
        // Hold-started runs and sounds-off stay silent either way.
        assert!(!start_beep(true, true, true, false));
        assert!(!stop_beep(true, true, true, false));
        assert!(!start_beep(false, false, true, false));
        assert!(!stop_beep(false, false, true, false));
    }

    #[test]
    fn latch_encodings_round_trip() {
        for idx in 0..=4u8 {
            assert!(latch_is_outstanding(idx));
            assert!(!latch_is_outstanding(latch_arming(idx)));
            assert_eq!(latch_button_index(idx), Some(idx));
            assert_eq!(latch_button_index(latch_arming(idx)), Some(idx));
        }
        assert_eq!(latch_button_index(LATCH_NONE), None);
        assert!(!latch_is_outstanding(LATCH_NONE));
        for vk in [0x41u32, 0x7B, 0xFF] {
            assert!(key_latch_is_outstanding(vk));
            assert!(!key_latch_is_outstanding(key_latch_arming(vk)));
            assert_eq!(key_latch_vk(vk), Some(vk));
            assert_eq!(key_latch_vk(key_latch_arming(vk)), Some(vk));
        }
        assert_eq!(key_latch_vk(0), None);
        assert!(!key_latch_is_outstanding(0));
        // Arming is its own state, neither outstanding (a
        // safe-release must not claim it yet) nor none (an
        // exit must wait it out, not skip it).
        for idx in 0..=4u8 {
            assert!(latch_is_arming(latch_arming(idx)));
            assert!(!latch_is_arming(idx));
        }
        assert!(!latch_is_arming(LATCH_NONE));
        assert!(key_latch_is_arming(key_latch_arming(0x41)));
        assert!(!key_latch_is_arming(0x41));
        assert!(!key_latch_is_arming(0));
    }

    #[test]
    fn claimed_latch_is_distinct_from_outstanding_and_arming() {
        for idx in 0..=4u8 {
            let claimed = latch_claimed(idx);
            // Claimed still names the button (suppression and
            // safe-release must see it) but is neither
            // outstanding (nobody else may claim the up) nor
            // arming (the down already landed).
            assert_eq!(latch_button_index(claimed), Some(idx));
            assert!(latch_is_claimed(claimed));
            assert!(!latch_is_outstanding(claimed));
            assert!(!latch_is_arming(claimed));
            assert!(!latch_is_claimed(idx));
            assert!(!latch_is_claimed(latch_arming(idx)));
        }
        assert!(!latch_is_claimed(LATCH_NONE));
        for vk in [0x41u32, 0x7B, 0xFF] {
            let claimed = key_latch_claimed(vk);
            assert_eq!(key_latch_vk(claimed), Some(vk));
            assert!(key_latch_is_claimed(claimed));
            assert!(!key_latch_is_outstanding(claimed));
            assert!(!key_latch_is_arming(claimed));
            assert!(!key_latch_is_claimed(vk));
            assert!(!key_latch_is_claimed(key_latch_arming(vk)));
        }
        assert!(!key_latch_is_claimed(0));
    }

    #[test]
    fn either_stuck_latch_blocks_a_press_of_the_other_kind() {
        // Nothing owed: clear. Arming is not stuck (the down
        // has not landed; safe-release waits it out).
        assert!(!any_latch_stuck(LATCH_NONE, 0));
        assert!(!any_latch_stuck(latch_arming(0), key_latch_arming(0x41)));
        // A stuck key blocks mouse clicks and a stuck button
        // blocks key presses: the target type must not matter.
        assert!(any_latch_stuck(LATCH_NONE, 0x41));
        assert!(any_latch_stuck(LATCH_NONE, key_latch_claimed(0x41)));
        assert!(any_latch_stuck(0, 0));
        assert!(any_latch_stuck(latch_claimed(0), 0));
    }

    #[test]
    fn press_arms_only_while_the_run_is_still_live_and_unaborted() {
        assert!(press_may_arm(true, false, false, false, false));
        // Each trip in the gap before arming blocks the press,
        // including the time limit expiring in that gap: the
        // scheduled deadline was before the cap, but the
        // admin check / cursor move / stuck-release ran past
        // it, and the press must not land after the limit.
        assert!(!press_may_arm(false, false, false, false, false));
        assert!(!press_may_arm(true, true, false, false, false));
        assert!(!press_may_arm(true, false, true, false, false));
        assert!(!press_may_arm(true, false, false, true, false));
        assert!(!press_may_arm(true, false, false, false, true));
    }

    #[test]
    fn suppression_covers_the_press_and_a_short_grace_only() {
        // Latch set (arming or outstanding): always ours.
        assert!(suppression_active(true, 0, 1_000));
        // Released at 1_000 with a 30 ms grace: ours until
        // 1_030, then a physical press is seen again.
        assert!(suppression_active(false, 1_030, 1_029));
        assert!(!suppression_active(false, 1_030, 1_030));
        assert!(!suppression_active(false, 0, 1_000));
        let s = InjectedSuppression {
            button: Some(ClickButton::Left),
            key: Some(0x41),
        };
        assert!(s.contains(&PressTarget::Mouse(ClickButton::Left)));
        assert!(!s.contains(&PressTarget::Mouse(ClickButton::Right)));
        assert!(s.contains(&PressTarget::Key { key: 0x41 }));
        assert!(!s.contains(&PressTarget::Key { key: 0x42 }));
        assert!(!InjectedSuppression::default().contains(&PressTarget::Mouse(ClickButton::Left)));
    }

    #[test]
    fn extended_scan_codes_keep_their_flag() {
        // Volume Up maps to E0 30; the low byte alone is B.
        assert_eq!(scan_code_parts(0xAF, 0xE030), (0x30, true));
        // Browser Back / Sleep / LaunchApp1: same E0 shape.
        assert_eq!(scan_code_parts(0xA6, 0xE06A), (0x6A, true));
        assert_eq!(scan_code_parts(0x5F, 0xE05F), (0x5F, true));
        // Down maps to a bare 0x50 (the numpad's scan code)
        // yet still needs the flag, as does Break (0x03).
        assert_eq!(scan_code_parts(0x28, 0x50), (0x50, true));
        assert_eq!(scan_code_parts(0x03, 0x46), (0x46, true));
        // Plain keys stay plain; no mapping stays zero.
        assert_eq!(scan_code_parts(0x41, 0x1E), (0x1E, false));
        assert_eq!(scan_code_parts(0x41, 0), (0, false));
        // PrintScreen maps to plain 0x54, which the layout
        // already names SNAPSHOT: the flag must NOT ride
        // along (E0 54 names nothing). A layout that maps it
        // to E0 37 still gets the flag from the high byte.
        assert_eq!(scan_code_parts(0x2C, 0x54), (0x54, false));
        assert_eq!(scan_code_parts(0x2C, 0xE037), (0x37, true));
        // Pause has no expressible scan-code form: whatever
        // the mapping returns, scan 0 sends it by virtual
        // key instead of pressing NumLock (plain 0x45) or
        // Left Ctrl (plain 0x1D).
        assert_eq!(scan_code_parts(0x13, 0xE145), (0, false));
        assert_eq!(scan_code_parts(0x13, 0xE11D), (0, false));
        assert_eq!(scan_code_parts(0x13, 0x45), (0, false));
        assert_eq!(scan_code_parts(0x13, 0), (0, false));
    }
}
