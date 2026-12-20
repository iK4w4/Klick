//! Click engine: a dedicated thread with absolute QPC deadlines,
//! hybrid sleep/yield/spin waiting and per-session timer resolution.
//!
//! Position targets (fixed point, area, point routes), speed
//! ramping, burst rests and an optional cursor return all run inside
//! the same drift-free scheduling loop. Injected events carry
//! `dwExtraInfo = 0`, the value physical events carry.

#[cfg(windows)]
mod imp {
    use crate::config::{ClickButton, ClickMode, ClickType, PointOrder, PositionMode, PressTarget};
    use crate::hotkey::{trigger_held, INJECT_STAMP};
    use crate::random::{sample_hold_ms, sample_interval, sample_pause_ms};
    use crate::scheduler::{advance_deadline, fit_press_timing, ping_pong_next};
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
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC,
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

    fn stop_for_hold_release(shared: &SharedState, profile: &crate::config::Profile) -> bool {
        if profile.click.mode != ClickMode::Hold {
            return false;
        }
        if hold_released(shared, profile) {
            shared.stop(Some("Hold released"));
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
        if stop_for_hold_release(shared, profile) {
            return;
        }
        if corner.tripped(shared) {
            shared.stop(Some(
                "Safety corner stop — move the mouse away from the top-left corner",
            ));
            return;
        }
        if move_watch.tripped() {
            shared.stop(Some("You moved the mouse"));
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

    static INJECTED_BUTTON: AtomicU8 = AtomicU8::new(NO_BUTTON);
    const NO_BUTTON: u8 = u8::MAX;
    static INJECTED_KEY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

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

    /// Release exactly the button/key this engine injected (safe-release).
    pub fn release_all_buttons(shared: &SharedState) {
        if let Some(button) = button_from_index(INJECTED_BUTTON.swap(NO_BUTTON, Ordering::SeqCst)) {
            let idx = button_index(button);
            let (flag, data) = button_up_flag(button);
            let inputs = [mouse_input(0, 0, data, flag)];
            if send_input(&inputs) != inputs.len() && send_input(&inputs) != inputs.len() {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                INJECTED_BUTTON.store(idx, Ordering::SeqCst);
            }
        }
        let vk = INJECTED_KEY.swap(0, Ordering::SeqCst);
        if vk != 0 {
            let inputs = [key_input(vk, true)];
            if send_input(&inputs) != inputs.len() && send_input(&inputs) != inputs.len() {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                INJECTED_KEY.store(vk, Ordering::SeqCst);
            }
        }
    }

    fn key_input(vk: u32, up: bool) -> INPUT {
        // SAFETY: Win32 FFI with valid arguments; no references are held across the call.
        let scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) } as u16;
        let mut flags = KEYEVENTF_SCANCODE;
        if is_extended_key(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let (w_vk, w_scan, flags) = if scan == 0 {
            (VIRTUAL_KEY(vk as u16), 0, flags & !KEYEVENTF_SCANCODE)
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

    fn is_extended_key(vk: u32) -> bool {
        matches!(vk, 0x21..=0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5)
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

    fn in_corner((x, y): (i32, i32)) -> bool {
        (0..=10).contains(&x) && (0..=10).contains(&y)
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
                    if shared.play_sounds.load(Ordering::SeqCst)
                        && !shared.is_hold_started()
                        && shared.is_running()
                    {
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
                            shared.stop(Some("Click limit reached"));
                            break;
                        }
                        if profile.repeat.limit_time
                            && run_elapsed.as_secs_f64() >= profile.repeat.duration_secs
                        {
                            shared.stop(Some("Time limit reached"));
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
                            next_deadline = qpc();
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
                            shared.stop(Some("Time limit reached"));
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
                                        shared.stop(Some("You moved the mouse"));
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
                                    shared.stop(Some("Time limit reached"));
                                    break;
                                }
                            }
                            let hold = (sample_hold_ms(
                                profile.click.hold_ms,
                                profile.click.hold_jitter_ms,
                                &mut rng,
                            ) * hold_scale)
                                .clamp(0.5, hold_cap.max(0.5));
                            if let Some(down_at) = do_click(
                                &shared,
                                generation,
                                profile,
                                hold,
                                &env,
                                duration_deadline,
                                &abort,
                            ) {
                                // A click that landed across a
                                // stop -> restart belongs to the
                                // old run; do not count it into
                                // the new run's fresh stats.
                                if first_down_at.is_none() {
                                    first_down_at = Some(down_at);
                                }
                                if !superseded(&shared, generation) {
                                    let mut st = crate::state::lock_mutex(&shared.stats);
                                    run_clicks = st.record_click();
                                }
                                delivered += 1;
                            }
                        }

                        // Record the cycle with the presses that
                        // actually landed: assuming `presses`
                        // overcounted a double cycle cut short
                        // by a limit, and a failed first press
                        // lost the cycle entirely.
                        if delivered > 0 && !superseded(&shared, generation) {
                            if let Some(down_at) = first_down_at {
                                crate::state::lock_mutex(&shared.stats)
                                    .record_cycle(down_at, delivered, contiguous);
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
                        if burst > 0 && burst_count >= burst {
                            // Carry the excess (a double press can
                            // overshoot an odd N) so rests average
                            // out to every N presses.
                            burst_count -= burst;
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
                                // silent gap after the last click,
                                // same convention as Pause every.
                                let mut until = next_deadline
                                    + ms_to_ticks(profile.random.burst_pause_ms, freq);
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
                    if shared.play_sounds.load(Ordering::SeqCst) && !shared.is_hold_started() {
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
    /// way. Returns the instant the press went down, or None when
    /// it did not land.
    fn do_click(
        shared: &SharedState,
        generation: u64,
        profile: &crate::config::Profile,
        hold_ms: f64,
        env: &Env,
        cap: Option<i64>,
        abort: &dyn Fn() -> bool,
    ) -> Option<Instant> {
        let freq = env.freq;
        if let PressTarget::Key { key } = profile.click.target {
            let down_at = Instant::now();
            if send_input(&[key_input(key, false)]) != 1 {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                return None;
            }
            INJECTED_KEY.store(key, Ordering::SeqCst);
            let mut up_at = qpc() + ms_to_ticks(hold_ms, freq);
            if let Some(cap) = cap {
                up_at = up_at.min(cap);
            }
            let _ = wait_until(shared, generation, up_at, freq, env.timer, abort);
            if INJECTED_KEY.swap(0, Ordering::SeqCst) == key
                && send_input(&[key_input(key, true)]) != 1
            {
                shared.send_failures.fetch_add(1, Ordering::SeqCst);
                INJECTED_KEY.store(key, Ordering::SeqCst);
            }
            return Some(down_at);
        }
        let PressTarget::Mouse(click_button) = profile.click.target else {
            return None;
        };
        let (down_flag, down_data) = button_down_flag(click_button);
        let (up_flag, up_data) = button_up_flag(click_button);

        let down_at = Instant::now();
        if send_input(&[mouse_input(0, 0, down_data, down_flag)]) != 1 {
            shared.send_failures.fetch_add(1, Ordering::SeqCst);
            return None;
        }
        INJECTED_BUTTON.store(button_index(click_button), Ordering::SeqCst);

        let mut up_at = qpc() + ms_to_ticks(hold_ms, freq);
        if let Some(cap) = cap {
            up_at = up_at.min(cap);
        }
        let _ = wait_until(shared, generation, up_at, freq, env.timer, abort);

        if INJECTED_BUTTON.swap(NO_BUTTON, Ordering::SeqCst) == button_index(click_button)
            && send_input(&[mouse_input(0, 0, up_data, up_flag)]) != 1
        {
            shared.send_failures.fetch_add(1, Ordering::SeqCst);
            INJECTED_BUTTON.store(button_index(click_button), Ordering::SeqCst);
        }
        Some(down_at)
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::state::SharedState;
    use std::sync::Arc;

    pub fn spawn_engine(_shared: Arc<SharedState>) {}
    pub fn release_all_buttons(_shared: &SharedState) {}
}

pub use imp::{release_all_buttons, spawn_engine};
