//! Pure scheduler arithmetic: absolute QPC deadlines with the 4x
//! re-anchor rule. No Windows calls here, so this is
//! unit-testable on any host behind fake tick values.
//!
//! The engine keeps ONE absolute deadline and advances it by one
//! interval per click. Chained relative sleeps (`click();
//! sleep(interval)`) accumulate oversleep + work time into drift;
//! absolute deadlines preserve the timeline.
//!
//! Stall rule: re-anchor ONLY when `now` is more than 4 intervals
//! past the deadline (`deadline = now + interval`). Never emit a
//! catch-up burst. Re-anchoring on any lateness would reset the
//! timeline on every hiccup and silently drop the long-term rate.

/// Advance an absolute deadline by one interval.
///
/// Returns `deadline + interval` in the normal case, or
/// `now + interval` after a stall (`now > deadline + 4*interval`).
/// `interval` is clamped to >= 1 tick; callers pass QPC ticks.
pub fn advance_deadline(now_ticks: i64, deadline_ticks: i64, interval_ticks: i64) -> i64 {
    let interval = interval_ticks.max(1);
    if now_ticks > deadline_ticks + 4 * interval {
        now_ticks + interval
    } else {
        deadline_ticks + interval
    }
}

/// Fit the press timing inside one click cycle.
///
/// A press holds the button down for `hold_ms`; a double click is
/// `hold + gap + hold`. When that is longer than the cycle itself the
/// engine can never meet its deadlines: at 200 CPS (5 ms) a default
/// 8 ms press alone already exceeds the cycle. The press part is
/// scaled down to fit inside 60% of the cycle, leaving the
/// rest as release time so every press stays a distinct click. The
/// result is never below 0.5 ms per press.
pub fn fit_press_timing(cycle_ms: f64, hold_ms: f64, gap_ms: f64, double: bool) -> (f64, f64) {
    let budget = (cycle_ms * 0.6).max(0.0);
    let hold = hold_ms.max(0.0);
    let gap = if double { gap_ms.max(0.0) } else { 0.0 };
    let need = if double { hold * 2.0 + gap } else { hold };
    if need <= budget || need <= 0.0 {
        return (hold.max(0.5), gap);
    }
    let k = budget / need;
    (
        (hold * k).max(0.5),
        if double { (gap * k).max(0.5) } else { 0.0 },
    )
}

/// Ping-pong route walker: returns the index to click now, then
/// advances the walker. With 4 points the order is
/// 0 1 2 3 2 1 0 1 2 …
pub fn ping_pong_next(index: &mut usize, forward: &mut bool, n: usize) -> usize {
    if n <= 1 {
        *index = 0;
        return 0;
    }
    let current = (*index).min(n - 1);
    if *forward {
        if current + 1 >= n {
            *forward = false;
            *index = current - 1;
        } else {
            *index = current + 1;
        }
    } else if current == 0 {
        *forward = true;
        *index = 1;
    } else {
        *index = current - 1;
    }
    // A direction flip at an end would visit the end twice; the
    // branches above step away from it immediately instead.
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_pong_visits_every_point_in_order() {
        let (mut i, mut f) = (0usize, true);
        let seq: Vec<usize> = (0..10).map(|_| ping_pong_next(&mut i, &mut f, 4)).collect();
        assert_eq!(seq, vec![0, 1, 2, 3, 2, 1, 0, 1, 2, 3]);
        let (mut i, mut f) = (0usize, true);
        let seq: Vec<usize> = (0..5).map(|_| ping_pong_next(&mut i, &mut f, 2)).collect();
        assert_eq!(seq, vec![0, 1, 0, 1, 0]);
        let (mut i, mut f) = (0usize, true);
        assert_eq!(ping_pong_next(&mut i, &mut f, 1), 0);
        assert_eq!(ping_pong_next(&mut i, &mut f, 1), 0);
    }

    #[test]
    fn press_timing_fits_the_cycle() {
        // Plenty of room: untouched.
        assert_eq!(fit_press_timing(100.0, 8.0, 50.0, false), (8.0, 0.0));
        // 200 CPS single click: an 8 ms press is squeezed to 3 ms.
        let (h, _) = fit_press_timing(5.0, 8.0, 50.0, false);
        assert!((h - 3.0).abs() < 1e-9);
        // 10 CPS double click with a 50 ms gap: 8+50+8 = 66 > 60.
        let (h, g) = fit_press_timing(100.0, 8.0, 50.0, true);
        assert!(h * 2.0 + g <= 60.0 + 1e-9);
        assert!(h >= 0.5 && g >= 0.5);
        // Never below the 0.5 ms floor.
        let (h, _) = fit_press_timing(0.1, 8.0, 0.0, false);
        assert_eq!(h, 0.5);
    }

    #[test]
    fn no_drift_over_10k_intervals() {
        // Perfect world: now tracks the deadline each step.
        let interval = 10_000i64; // 1 ms at 10 MHz QPC
        let mut deadline = 0i64;
        for _ in 0..10_000 {
            deadline = advance_deadline(deadline, deadline, interval);
        }
        assert_eq!(deadline, 10_000 * interval);
    }

    #[test]
    fn small_lateness_keeps_the_timeline() {
        // now is half an interval past the deadline: keep accumulating,
        // do NOT re-anchor (the long-term rate is preserved).
        assert_eq!(advance_deadline(1_500, 1_000, 1_000), 2_000);
        // Even 3 intervals late: still accumulate.
        assert_eq!(advance_deadline(4_000, 1_000, 1_000), 2_000);
        // Exactly 4 intervals late: still accumulate (rule is > 4x).
        assert_eq!(advance_deadline(5_000, 1_000, 1_000), 2_000);
    }

    #[test]
    fn stall_re_anchors_without_a_burst() {
        // now is 10 intervals past the deadline: re-anchor to now +
        // interval — one click next interval, no catch-up burst.
        assert_eq!(advance_deadline(11_000, 1_000, 1_000), 12_000);
        // And the following step continues from the new timeline.
        let d = advance_deadline(11_000, 1_000, 1_000);
        assert_eq!(advance_deadline(12_000, d, 1_000), 13_000);
    }

    #[test]
    fn interval_is_guarded() {
        assert_eq!(advance_deadline(0, 0, 0), 1);
        assert_eq!(advance_deadline(0, 0, -5), 1);
    }

    #[test]
    fn drift_stays_bounded_at_several_cps() {
        // At 10 CPS (100 ms), 50 CPS (20 ms) and 1000 CPS (1 ms):
        // 10k perfect steps land exactly on 10k intervals.
        for interval in [100_000i64, 20_000, 1_000] {
            let mut deadline = 0i64;
            for _ in 0..10_000 {
                let now = deadline;
                deadline = advance_deadline(now, deadline, interval);
            }
            assert_eq!(deadline, 10_000 * interval, "interval {interval}");
        }
    }
}
