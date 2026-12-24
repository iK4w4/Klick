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
    // Saturating throughout: edge tick values must pin the
    // deadline at i64::MAX, never panic (debug) or wrap to
    // a deadline in the distant past (release).
    if now_ticks > deadline_ticks.saturating_add(4i64.saturating_mul(interval)) {
        now_ticks.saturating_add(interval)
    } else {
        deadline_ticks.saturating_add(interval)
    }
}

/// When a burst rest ends: the pause is the exact silence
/// after the last click COMPLETED (its release landed), not
/// after the click was scheduled to start. Anchoring to the
/// scheduled deadline shaved the press hold (and any lateness)
/// off the silence the user asked for.
pub fn burst_rest_until(last_completion_ticks: i64, pause_ticks: i64) -> i64 {
    last_completion_ticks.saturating_add(pause_ticks.max(0))
}

/// How many burst rests a delivered-click count has earned,
/// and the carry left over. A double cycle delivers 2 presses
/// at once, so with "rest after 1 click" it earns TWO rests;
/// subtracting the burst size only once per cycle left the
/// count permanently >= 1 and rested half as often as set.
/// Dividing keeps rests averaging exactly one per N presses
/// for every N, including N=1 with Double.
pub fn burst_rests_due(count: u32, burst: u32) -> (u32, u32) {
    match count.checked_div(burst) {
        Some(rests) => (rests, count % burst),
        None => (0, count),
    }
}

/// The next click's deadline after a burst rest. The rest
/// ends at `now_ticks`, but a pause shorter than the normal
/// interval must not make the next click come sooner than
/// one interval after the previous cycle started — a short
/// "rest" would otherwise speed the clicker up.
pub fn burst_resume_deadline(
    now_ticks: i64,
    last_cycle_start_ticks: i64,
    interval_ticks: i64,
) -> i64 {
    now_ticks.max(last_cycle_start_ticks.saturating_add(interval_ticks.max(1)))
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
    fn burst_rest_is_exact_silence_after_completion() {
        // Cycle starts at 0, press completes (release) at 80,
        // pause 250: silence runs 80..330 exactly, even though
        // the click was scheduled at 0.
        assert_eq!(burst_rest_until(80, 250), 330);
        // A late click (started 5_000, completed 5_080) rests
        // from its real completion, not its deadline.
        assert_eq!(burst_rest_until(5_080, 250), 5_330);
        assert_eq!(burst_rest_until(80, 0), 80);
        assert_eq!(burst_rest_until(80, -5), 80);
    }

    #[test]
    fn burst_rests_average_one_per_n_presses() {
        // N=1 with Double: each 2-press cycle earns two rests,
        // none carried — one rest per press, not one per pair.
        let mut count = 0;
        for _ in 0..10 {
            count += 2;
            let (rests, carry) = burst_rests_due(count, 1);
            assert_eq!((rests, carry), (2, 0));
            count = carry;
        }
        // N=3 with Double: rests land 0,1,1,0,1,1… — 2 rests
        // per 6 presses, exactly one per 3.
        let mut count = 0;
        let mut total = 0;
        for _ in 0..3 {
            count += 2;
            let (rests, carry) = burst_rests_due(count, 3);
            total += rests;
            count = carry;
        }
        assert_eq!((total, count), (2, 0));
        // Single presses, burst off, and nothing delivered.
        assert_eq!(burst_rests_due(5, 5), (1, 0));
        assert_eq!(burst_rests_due(4, 5), (0, 4));
        assert_eq!(burst_rests_due(7, 0), (0, 7));
        assert_eq!(burst_rests_due(0, 1), (0, 0));
    }

    #[test]
    fn burst_resume_never_shortens_the_interval() {
        // Interval 1_000, pause 250, completion at 80: the
        // rest ends at 330 but the next click still waits
        // until one full interval after the cycle start.
        let rest_end = burst_rest_until(80, 250);
        assert_eq!(burst_resume_deadline(rest_end, 0, 1_000), 1_000);
        // Pause longer than the interval: the next click
        // fires as the exact silence ends.
        let rest_end = burst_rest_until(80, 2_000);
        assert_eq!(burst_resume_deadline(rest_end, 0, 1_000), 2_080);
        // Pause exactly the interval: silence is exact and
        // the interval is honoured at the same tick.
        let rest_end = burst_rest_until(0, 1_000);
        assert_eq!(burst_resume_deadline(rest_end, 0, 1_000), 1_000);
    }

    #[test]
    fn deadline_arithmetic_saturates_at_the_i64_edge() {
        // QPC ticks never get near i64::MAX in practice, but
        // the pure helpers must not panic (debug) or wrap to
        // a deadline in the distant past (release) if a
        // caller hands them edge values.
        assert_eq!(advance_deadline(i64::MAX, i64::MAX, 1_000), i64::MAX);
        assert_eq!(advance_deadline(0, i64::MAX - 10, 1_000), i64::MAX);
        assert_eq!(burst_rest_until(i64::MAX - 10, 1_000), i64::MAX);
        assert_eq!(burst_resume_deadline(0, i64::MAX - 10, 1_000), i64::MAX);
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
