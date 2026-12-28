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
    let interval = interval_ticks.max(1) as i128;
    // Exact i128 arithmetic, clamped back to i64 at the
    // end: edge tick values must pin the deadline at
    // i64::MAX, never panic (debug) or wrap to a deadline
    // in the distant past (release). Staged saturating i64
    // ops got the stall test itself wrong at huge
    // intervals — 4*interval saturated first, so a deadline
    // near i64::MIN with an interval near i64::MAX read as
    // a stall and re-anchored when now was nowhere near
    // 4 intervals past it.
    let (now, deadline) = (now_ticks as i128, deadline_ticks as i128);
    let next = if now > deadline + 4 * interval {
        now + interval
    } else {
        deadline + interval
    };
    next.clamp(i64::MIN as i128, i64::MAX as i128) as i64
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

/// The next click's deadline after a rest (burst rest or
/// random pause). The rest ends at `now_ticks`, but a rest
/// shorter than the normal interval must not make the next
/// click come sooner than one interval after the previous
/// cycle started — a short "rest" would otherwise speed
/// the clicker up.
pub fn rest_resume_deadline(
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
    fn rest_resume_never_shortens_the_interval() {
        // Interval 1_000, pause 250, completion at 80: the
        // rest ends at 330 but the next click still waits
        // until one full interval after the cycle start.
        let rest_end = burst_rest_until(80, 250);
        assert_eq!(rest_resume_deadline(rest_end, 0, 1_000), 1_000);
        // Pause longer than the interval: the next click
        // fires as the exact silence ends.
        let rest_end = burst_rest_until(80, 2_000);
        assert_eq!(rest_resume_deadline(rest_end, 0, 1_000), 2_080);
        // Pause exactly the interval: silence is exact and
        // the interval is honoured at the same tick.
        let rest_end = burst_rest_until(0, 1_000);
        assert_eq!(rest_resume_deadline(rest_end, 0, 1_000), 1_000);
    }

    #[test]
    fn short_random_pause_resume_never_shortens_the_interval() {
        // Interval 10 s, random pause 1 ms due right after a
        // click: the pause check runs before the interval
        // wait, so an unanchored resume fired the next click
        // 1 ms after the previous one. Anchored to the last
        // cycle start, it still waits the full interval.
        let pause_end = 80 + 1; // click completed at 80, pause 1
        assert_eq!(rest_resume_deadline(pause_end, 0, 10_000), 10_000);
        // A pause longer than the interval: the next click
        // fires as the pause ends.
        assert_eq!(rest_resume_deadline(20_000, 0, 10_000), 20_000);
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
        assert_eq!(rest_resume_deadline(0, i64::MAX - 10, 1_000), i64::MAX);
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

    // --- Soak / property tests (deterministic xorshift) ---

    struct Soak(u64);

    impl Soak {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        /// Tick values across the whole range, edges included.
        fn ticks(&mut self) -> i64 {
            match self.below(6) {
                0 => i64::MAX - self.below(10_000) as i64,
                1 => i64::MIN + self.below(10_000) as i64,
                2 => self.below(20_000) as i64 - 10_000,
                3 => (self.next() % 2_000_000_000) as i64,
                _ => self.next() as i64,
            }
        }
    }

    #[test]
    fn deadline_math_soak() {
        let mut rng = Soak(0x5EED_5EED_5EED_5EED);
        for _ in 0..20_000 {
            let (now, deadline, interval) = (rng.ticks(), rng.ticks(), rng.ticks());
            let step = interval.max(1);
            let got = advance_deadline(now, deadline, interval);
            // Exact rule, in i128 so the check itself cannot
            // overflow: stall (> 4 intervals late) re-anchors
            // to now, otherwise the timeline accumulates.
            let stall = now as i128 > deadline as i128 + 4 * step as i128;
            let want = if stall {
                now.saturating_add(step)
            } else {
                deadline.saturating_add(step)
            };
            assert_eq!(
                got, want,
                "now={now} deadline={deadline} interval={interval}"
            );
            // Never a deadline in the past relative to both
            // anchors (saturation at i64::MAX excepted), and
            // monotone in `now`: a later wake never schedules
            // the next click earlier.
            assert!(got >= deadline || got == i64::MAX);
            if stall {
                assert!(got > now || got == i64::MAX);
            }
            let later = now.saturating_add(rng.below(1_000_000) as i64);
            assert!(advance_deadline(later, deadline, interval) >= got);

            // Rest helpers: exact saturating arithmetic.
            let pause = rng.ticks();
            assert_eq!(
                burst_rest_until(now, pause),
                now.saturating_add(pause.max(0))
            );
            let resume = rest_resume_deadline(now, deadline, interval);
            assert_eq!(resume, now.max(deadline.saturating_add(step)));
            assert!(resume >= now);

            // Burst rests conserve presses.
            let count = rng.next() as u32;
            let burst = rng.below(1_000) as u32;
            let (rests, carry) = burst_rests_due(count, burst);
            if burst == 0 {
                assert_eq!((rests, carry), (0, count));
            } else {
                assert_eq!(rests as u64 * burst as u64 + carry as u64, count as u64);
                assert!(carry < burst);
            }
        }
    }

    #[test]
    fn long_run_never_drifts_or_bursts_soak() {
        // 100k cycles with random lateness up to 3 intervals:
        // the deadline is exactly start + cycles * interval,
        // however late each wake was. A stall past 4
        // intervals re-anchors once, to now + interval, and
        // the next deadline is always in the future (no
        // catch-up burst).
        let mut rng = Soak(0xD21F_7D21_F7D2_1F7D);
        for interval in [1i64, 7, 1_000, 10_000, 333_333] {
            let mut deadline = 1_000_000i64;
            let start = deadline;
            for cycle in 1..=100_000i64 {
                let late = rng.below(3 * interval as u64 + 1) as i64;
                deadline = advance_deadline(deadline + late, deadline, interval);
                assert_eq!(deadline, start + cycle * interval);
            }
            for _ in 0..1_000 {
                let stall_by = 4 * interval + 1 + rng.below(1_000_000) as i64;
                let now = deadline + stall_by;
                deadline = advance_deadline(now, deadline, interval);
                assert_eq!(deadline, now + interval);
                assert!(deadline > now);
            }
        }
    }

    #[test]
    fn press_timing_soak() {
        let mut rng = Soak(0xABCD_EF01_2345_6789);
        let pool = [
            0.0,
            -1.0,
            0.1,
            0.5,
            1.0,
            5.0,
            8.0,
            50.0,
            100.0,
            500.0,
            3_600_000.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e308,
        ];
        for _ in 0..20_000 {
            let cycle = pool[rng.below(pool.len() as u64) as usize];
            let hold = pool[rng.below(pool.len() as u64) as usize];
            let gap = pool[rng.below(pool.len() as u64) as usize];
            let double = rng.below(2) == 0;
            let (h, g) = fit_press_timing(cycle, hold, gap, double);
            // Never NaN, never under the 0.5 ms press floor,
            // single clicks carry no gap.
            assert!(!h.is_nan() && !g.is_nan(), "{cycle} {hold} {gap} {double}");
            assert!(h >= 0.5, "{cycle} {hold} {gap} {double} -> {h}");
            if double {
                assert!(g >= 0.0);
            } else {
                assert_eq!(g, 0.0);
            }
            // Finite inputs: the press fits the 60% budget,
            // up to the documented 0.5 ms floors (at most
            // three of them in a double cycle).
            if cycle.is_finite() && hold.is_finite() && gap.is_finite() {
                let budget = (cycle * 0.6).max(0.0);
                let total = if double { 2.0 * h + g } else { h };
                assert!(
                    total <= budget.max(0.5) + 1.5,
                    "cycle={cycle} hold={hold} gap={gap} double={double} -> ({h}, {g})"
                );
                // A longer cycle never shrinks the press.
                let (h2, _) = fit_press_timing(cycle * 2.0 + 1.0, hold, gap, double);
                assert!(h2 >= h, "cycle={cycle} hold={hold} gap={gap}");
            }
        }
    }

    #[test]
    fn ping_pong_soak() {
        let mut rng = Soak(0x1111_2222_3333_4444);
        for _ in 0..2_000 {
            let n = 2 + rng.below(69) as usize;
            // Random start state, including a stale index
            // past the end (points deleted mid-route).
            let mut index = rng.below((n + 5) as u64) as usize;
            let mut forward = rng.below(2) == 0;
            let mut prev: Option<usize> = None;
            let mut seen = vec![false; n];
            for _ in 0..(4 * n) {
                let at = ping_pong_next(&mut index, &mut forward, n);
                assert!(at < n, "n={n} at={at}");
                assert!(index < n, "n={n} index={index}");
                if let Some(p) = prev {
                    // Steps are single, endpoints never repeat.
                    assert_eq!(at.abs_diff(p), 1, "n={n} {p} -> {at}");
                }
                seen[at] = true;
                prev = Some(at);
            }
            assert!(seen.iter().all(|s| *s), "n={n} not fully visited");
        }
        for n in [0usize, 1] {
            let (mut i, mut f) = (5usize, false);
            assert_eq!(ping_pong_next(&mut i, &mut f, n), 0);
            assert_eq!(i, 0);
        }
    }
}
