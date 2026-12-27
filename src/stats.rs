//! Click statistics: live CPS, counts, elapsed time, progress, timing
//! accuracy and a frozen summary of the previous run. Pure logic — no
//! platform calls, so every number here is unit-tested on any host.
//!
//! The live CPS is measured from the click timestamps themselves
//! ((n - 1) / span over the last second): counting how many clicks
//! landed in the last second would flicker between two integers at
//! any non-integer rate (2.5 CPS would read 2, 3, 2, 3 …). Timing
//! accuracy is tracked per click *cycle* (one single click, or one
//! double-click pair) with Welford's algorithm: mean interval, its
//! spread, and the error against the requested interval.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// CPS with three significant figures, half-step thresholds
/// below each boundary so rounding never crosses it: 99.96
/// reads "100", not "100.0", and 9.996 reads "10.0", not
/// "10.00". The ladder runs below 1 because intervals are
/// allowed to 3 600 000 ms (0.000278 CPS): stopping at two
/// decimals read that rate as a false "0.00". Shared by the
/// window and the tray tooltip, which used to round to a
/// whole number and read a running slow rate as "0/s".
pub(crate) fn fmt_cps(cps: f64) -> String {
    // A rate readout must never show inf/NaN/negative raw:
    // an unclamped interval or a near-zero measured span can
    // hand this a non-finite rate, and "inf CPS" in the
    // window or tray reads as a broken app, not a rate.
    let cps = if cps.is_finite() { cps.max(0.0) } else { 0.0 };
    if cps >= 99.95 {
        format!("{cps:.0}")
    } else if cps >= 9.995 {
        format!("{cps:.1}")
    } else if cps >= 0.9995 {
        format!("{cps:.2}")
    } else if cps >= 0.09995 {
        format!("{cps:.3}")
    } else if cps >= 0.009995 {
        format!("{cps:.4}")
    } else if cps >= 0.0009995 {
        format!("{cps:.5}")
    } else {
        format!("{cps:.6}")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RunSummary {
    pub clicks: u64,
    pub seconds: f64,
    pub avg_cps: f64,
    /// Mean measured cycle interval, ms (0 when too few samples).
    pub mean_interval_ms: f64,
    /// Standard deviation of the cycle interval, ms.
    pub spread_ms: f64,
    /// How many measured cycle intervals the mean/spread rest
    /// on. The idle accuracy line must use this, never a
    /// fabricated count.
    pub timing_n: u64,
    /// The interval the run was asked for, snapshotted at
    /// begin — not whatever the settings say now.
    pub target_interval_ms: f64,
    /// Whether jitter was on for this run (snapshotted too).
    pub jitter_on: bool,
}

/// Running mean / variance of the gap between click cycles.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Timing {
    pub n: u64,
    mean: f64,
    m2: f64,
}

impl Timing {
    pub fn push(&mut self, ms: f64) {
        if !ms.is_finite() || ms <= 0.0 {
            return;
        }
        self.n += 1;
        let delta = ms - self.mean;
        self.mean += delta / self.n as f64;
        self.m2 += delta * (ms - self.mean);
    }

    pub fn mean(&self) -> Option<f64> {
        (self.n >= 1).then_some(self.mean)
    }

    pub fn std_dev(&self) -> Option<f64> {
        (self.n >= 2).then(|| (self.m2 / (self.n - 1) as f64).sqrt())
    }
}

#[derive(Default)]
pub struct Stats {
    /// Total clicks across all runs in this session.
    pub clicks: u64,
    /// Clicks in the current / last run.
    pub run_clicks: u64,
    pub run_started: Option<Instant>,
    /// Run duration frozen at Stop.
    pub run_elapsed: Duration,
    /// Recent click cycles (start, presses actually delivered),
    /// for the live CPS readout. Delivered, not assumed: a
    /// double cycle cut short by a limit delivers one press.
    pub times: VecDeque<(Instant, u32)>,
    /// Clicks per cycle (1 single, 2 double) of the current run.
    pub per_cycle: u32,
    /// Start of the previous cycle, for the interval statistics.
    last_cycle: Option<Instant>,
    /// First cycle of the run and the number of cycles, for the
    /// run's average rate (measured click to click, so the start delay
    /// and the time after the last click don't dilute it).
    first_cycle: Option<Instant>,
    cycles: u64,
    /// Presses delivered across all recorded cycles, and in the
    /// most recent one (for the run average rate).
    cycle_presses: u64,
    last_delivered: u32,
    /// Interval statistics of the current / last run.
    pub timing: Timing,
    /// Summary of the most recent completed run.
    pub last_run: Option<RunSummary>,
    /// Settings snapshot of the live run, frozen into the
    /// summary at end (see `RunSummary`).
    run_target_interval_ms: f64,
    run_jitter_on: bool,
}

impl Stats {
    /// Measured clicks per second over the last second.
    pub fn cps(&self) -> f64 {
        self.cps_at(Instant::now())
    }

    fn cps_at(&self, now: Instant) -> f64 {
        // One pass, no allocation: this runs on every UI frame
        // and tray refresh, and at high rates the window holds
        // ~1000 cycles — collecting them into a Vec each read
        // was pure waste. Only the count, first/last cycle and
        // the presses before the last cycle are ever used.
        let mut count = 0usize;
        let mut first: Option<Instant> = None;
        let mut last: Option<Instant> = None;
        let mut presses_before_last: u32 = 0;
        let mut last_delivered: u32 = 0;
        for (t, delivered) in &self.times {
            if now.duration_since(*t).as_secs_f64() <= 1.0 {
                if first.is_none() {
                    first = Some(*t);
                }
                if count > 0 {
                    // Saturating: `delivered` is caller-supplied
                    // u32, and a plain sum overflowed (panic in
                    // debug, wrap in release) on absurd counts.
                    presses_before_last = presses_before_last.saturating_add(last_delivered);
                }
                last = Some(*t);
                last_delivered = *delivered;
                count += 1;
            }
        }
        let per = self.per_cycle.max(1) as f64;
        match count {
            0 => {
                // Slow rates (< 1 CPS): fall back to the last full gap,
                // as long as the next click is not overdue.
                if let (Some(m), Some((last, _))) = (self.timing.mean(), self.times.back()) {
                    if now.duration_since(*last).as_secs_f64() * 1000.0 <= m * 1.5 {
                        return per * 1000.0 / m;
                    }
                }
                0.0
            }
            1 => {
                // Same overdue guard as the 0 case: one click
                // left in the window at a fast mean means a
                // pause/rest already ate the rate — showing
                // the old mean would report clicks that are
                // not happening. Slow rates (mean > ~667 ms)
                // are never overdue inside the 1 s window.
                match self.timing.mean() {
                    Some(m)
                        if now.duration_since(first.unwrap()).as_secs_f64() * 1000.0 <= m * 1.5 =>
                    {
                        per * 1000.0 / m
                    }
                    _ => 0.0,
                }
            }
            _ => {
                let span = last.unwrap().duration_since(first.unwrap()).as_secs_f64();
                // Same stale-rate guard as the 0/1 cases, for a
                // pause that starts with clicks still in the
                // window: silence longer than the whole span
                // being measured (and overdue against the mean
                // interval, so one long jitter gap keeps its
                // rate) means those clicks are history, not a
                // live rate.
                let age_ms = now.duration_since(last.unwrap()).as_secs_f64() * 1000.0;
                // No timing mean yet (ramp/rest cycles are
                // non-contiguous): the window's own mean cycle
                // gap stands in, or the guard never fires and
                // a fast burst shows through a whole pause.
                let mean_ms = self
                    .timing
                    .mean()
                    .unwrap_or_else(|| span * 1000.0 / (count - 1) as f64);
                if age_ms > mean_ms * 1.5 && age_ms > span * 1000.0 {
                    return 0.0;
                }
                if span > 0.0 {
                    // Presses delivered between the first and
                    // last cycle starts in the window.
                    presses_before_last as f64 / span
                } else {
                    0.0
                }
            }
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.run_started
            .map(|s| s.elapsed())
            .unwrap_or(self.run_elapsed)
    }

    /// Average CPS across the current / last run.
    pub fn avg_cps(&self) -> f64 {
        if let (Some(first), Some(last), true) =
            (self.first_cycle, self.last_cycle, self.cycles >= 2)
        {
            let span = last.duration_since(first).as_secs_f64();
            if span > 0.0 {
                return (self.cycle_presses - self.last_delivered as u64) as f64 / span;
            }
        }
        let secs = self.elapsed().as_secs_f64();
        if secs > 0.05 {
            self.run_clicks as f64 / secs
        } else {
            0.0
        }
    }

    /// Record one landed click; returns the run's click count.
    pub fn record_click(&mut self) -> u64 {
        self.clicks += 1;
        self.run_clicks += 1;
        self.run_clicks
    }

    /// Record the start of a click cycle at `at`, with the
    /// presses it actually delivered (a double cycle cut
    /// short by a limit delivers one). `contiguous` is false
    /// for the first cycle after a rest, a pause or a ramp
    /// step, so a deliberate break never pollutes the
    /// accuracy numbers. The configured presses-per-cycle is
    /// snapshotted in `begin_run`, never overwritten here: a
    /// cut-short cycle would make the slow-rate CPS fallback
    /// read a double setup as single.
    pub fn record_cycle(&mut self, at: Instant, delivered: u32, contiguous: bool) {
        let delivered = delivered.max(1);
        // Clamp to monotonic: a cycle stamped before the
        // previous one (clock source jitter between callers)
        // made `duration_since` below panic, and would leave
        // `times` unsorted for every later read.
        let at = self.last_cycle.map_or(at, |prev| at.max(prev));
        if let Some(prev) = self.last_cycle {
            if contiguous {
                self.timing
                    .push(at.duration_since(prev).as_secs_f64() * 1000.0);
            }
        }
        self.last_cycle = Some(at);
        self.first_cycle.get_or_insert(at);
        self.cycles += 1;
        self.cycle_presses = self.cycle_presses.saturating_add(delivered as u64);
        self.last_delivered = delivered;
        self.times.push_back((at, delivered));
        while let Some((front, _)) = self.times.front() {
            if at.duration_since(*front).as_secs_f64() > 2.0 {
                self.times.pop_front();
            } else {
                break;
            }
        }
    }

    /// Begin a run, snapshotting the settings the accuracy
    /// summary will be judged against.
    pub fn begin_run(&mut self, target_interval_ms: f64, jitter_on: bool, per_cycle: u32) {
        self.run_target_interval_ms = target_interval_ms;
        self.run_jitter_on = jitter_on;
        self.run_clicks = 0;
        self.run_elapsed = Duration::ZERO;
        self.run_started = Some(Instant::now());
        self.times.clear();
        self.last_cycle = None;
        self.first_cycle = None;
        self.cycles = 0;
        self.cycle_presses = 0;
        self.last_delivered = 0;
        self.timing = Timing::default();
        self.per_cycle = per_cycle.max(1);
    }

    pub fn end_run(&mut self) {
        if let Some(started) = self.run_started.take() {
            self.run_elapsed = started.elapsed();
            let secs = self.run_elapsed.as_secs_f64();
            // Always replace: a short or zero-click run must
            // not leave the previous run's numbers on the hero.
            {
                self.last_run = Some(RunSummary {
                    clicks: self.run_clicks,
                    seconds: secs,
                    avg_cps: self.avg_cps(),
                    mean_interval_ms: self.timing.mean().unwrap_or(0.0),
                    spread_ms: self.timing.std_dev().unwrap_or(0.0),
                    timing_n: self.timing.n,
                    target_interval_ms: self.run_target_interval_ms,
                    jitter_on: self.run_jitter_on,
                });
            }
        }
        self.times.clear();
    }

    /// Progress 0..1 toward the closest active limit.
    pub fn repeat_progress(&self, r: &crate::config::RepeatSettings) -> Option<f64> {
        let mut best: Option<f64> = None;
        if r.limit_clicks {
            best = Some((self.run_clicks as f64 / r.count.max(1) as f64).clamp(0.0, 1.0));
        }
        if r.limit_time {
            let f = (self.elapsed().as_secs_f64() / r.duration_secs.max(0.001)).clamp(0.0, 1.0);
            best = Some(best.map_or(f, |b| b.max(f)));
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_run_has_no_live_cps() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        s.record_cycle(Instant::now(), 1, true);
        s.record_click();
        s.end_run();
        assert_eq!(s.cps(), 0.0);
        assert_eq!(s.run_clicks, 1);
    }

    #[test]
    fn elapsed_is_frozen_at_stop() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        std::thread::sleep(Duration::from_millis(10));
        s.end_run();
        let stopped = s.elapsed();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(s.elapsed(), stopped);
    }

    #[test]
    fn summary_is_recorded() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        for i in 0..10 {
            s.record_cycle(t0 + Duration::from_millis(10 * i), 1, true);
            s.record_click();
        }
        std::thread::sleep(Duration::from_millis(100));
        s.end_run();
        let run = s.last_run.expect("summary");
        assert_eq!(run.clicks, 10);
        assert!(run.avg_cps > 0.0);
        assert!((run.mean_interval_ms - 10.0).abs() < 1e-6);
        assert!(run.spread_ms < 1e-6);
    }

    #[test]
    fn summary_carries_the_runs_own_n_target_and_jitter() {
        // The idle accuracy line reads these from the summary:
        // a real sample count and the settings the run actually
        // used, not today's settings or an invented n.
        let mut s = Stats::default();
        s.begin_run(250.0, true, 1);
        let t0 = Instant::now();
        for i in 0..5 {
            s.record_cycle(t0 + Duration::from_millis(250 * i), 1, i > 0);
            s.record_click();
        }
        std::thread::sleep(Duration::from_millis(60));
        s.end_run();
        let run = s.last_run.expect("summary");
        assert_eq!(run.timing_n, 4, "four measured gaps between five cycles");
        assert_eq!(run.target_interval_ms, 250.0);
        assert!(run.jitter_on);
        // A later run with different settings replaces the
        // snapshot wholesale.
        s.begin_run(50.0, false, 1);
        s.record_cycle(Instant::now(), 1, false);
        s.record_click();
        std::thread::sleep(Duration::from_millis(60));
        s.end_run();
        let run = s.last_run.expect("summary");
        assert_eq!(run.timing_n, 0);
        assert_eq!(run.target_interval_ms, 50.0);
        assert!(!run.jitter_on);
    }

    #[test]
    fn live_cps_is_exact_at_fractional_rates() {
        // 2.5 CPS: a count-in-window readout would flicker 2 / 3.
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        for i in 0..6 {
            s.record_cycle(t0 + Duration::from_millis(400 * i), 1, true);
        }
        let now = t0 + Duration::from_millis(2_100);
        let cps = s.cps_at(now);
        assert!((cps - 2.5).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn live_cps_drops_when_the_last_click_is_overdue() {
        // 10 CPS run, then a pause: 900 ms after the last
        // click only it remains in the 1 s window, and the
        // readout must fall to 0, not keep showing the old
        // 10 CPS mean. A slow 0.5 CPS run is never overdue
        // inside the window and keeps its rate.
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        for i in 0..11 {
            s.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
        }
        assert_eq!(s.cps_at(t0 + Duration::from_millis(1_950)), 0.0);
        // Two fast clicks still inside the window: 980 ms of
        // silence after them must not keep showing 100 CPS.
        // A merely long gap (15 ms at a 10 ms mean) still does.
        let mut burst = Stats::default();
        burst.begin_run(10.0, false, 1);
        burst.record_cycle(t0, 1, false);
        burst.record_cycle(t0 + Duration::from_millis(10), 1, true);
        assert_eq!(burst.cps_at(t0 + Duration::from_millis(990)), 0.0);
        assert!((burst.cps_at(t0 + Duration::from_millis(25)) - 100.0).abs() < 1e-6);
        // Same, but with no timing samples at all: cycles
        // during a ramp (or right after rests) are recorded
        // non-contiguous, so the timing mean the guard keys
        // on does not exist yet — the window's own span must
        // stand in for it, or 100 CPS shows through a pause.
        let mut ramp = Stats::default();
        ramp.begin_run(10.0, false, 1);
        ramp.record_cycle(t0, 1, false);
        ramp.record_cycle(t0 + Duration::from_millis(10), 1, false);
        assert_eq!(ramp.timing.n, 0);
        assert_eq!(ramp.cps_at(t0 + Duration::from_millis(990)), 0.0);
        assert!((ramp.cps_at(t0 + Duration::from_millis(25)) - 100.0).abs() < 1e-6);
        let mut slow = Stats::default();
        slow.begin_run(2_000.0, false, 1);
        for i in 0..3 {
            slow.record_cycle(t0 + Duration::from_millis(2_000 * i), 1, i > 0);
        }
        let cps = slow.cps_at(t0 + Duration::from_millis(4_900));
        assert!((cps - 0.5).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn double_clicks_count_twice_in_cps() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 2);
        let t0 = Instant::now();
        for i in 0..11 {
            s.record_cycle(t0 + Duration::from_millis(100 * i), 2, true);
        }
        let cps = s.cps_at(t0 + Duration::from_millis(1_000));
        assert!((cps - 20.0).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn cut_short_double_cycle_keeps_the_double_rate() {
        // A double cycle cut short by a limit delivers one
        // press; the slow-rate fallback must still use the
        // configured two presses per cycle, not the delivered
        // one, or it reads the rate at half.
        let mut s = Stats::default();
        s.begin_run(2_000.0, false, 2);
        let t0 = Instant::now();
        s.record_cycle(t0, 1, false);
        s.record_cycle(t0 + Duration::from_millis(2_000), 1, true);
        let cps = s.cps_at(t0 + Duration::from_millis(2_100));
        assert!((cps - 1.0).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn run_average_is_measured_click_to_click() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        std::thread::sleep(Duration::from_millis(80)); // a start delay
        let t0 = Instant::now();
        for i in 0..11 {
            s.record_cycle(t0 + Duration::from_millis(50 * i), 1, i > 0);
            s.record_click();
        }
        s.end_run();
        let run = s.last_run.unwrap();
        assert!((run.avg_cps - 20.0).abs() < 1e-6, "avg {}", run.avg_cps);
    }

    #[test]
    fn rests_do_not_pollute_timing() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        s.record_cycle(t0, 1, true);
        s.record_cycle(t0 + Duration::from_millis(50), 1, true);
        // A 2 s rest, flagged non-contiguous.
        s.record_cycle(t0 + Duration::from_millis(2_050), 1, false);
        s.record_cycle(t0 + Duration::from_millis(2_100), 1, true);
        assert_eq!(s.timing.n, 2);
        assert!((s.timing.mean().unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn welford_matches_textbook() {
        let mut t = Timing::default();
        for v in [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0] {
            t.push(v);
        }
        assert!((t.mean().unwrap() - 5.0).abs() < 1e-12);
        // Sample std-dev of that set is sqrt(32/7).
        assert!((t.std_dev().unwrap() - (32.0f64 / 7.0).sqrt()).abs() < 1e-12);
    }

    #[test]
    fn short_run_replaces_last_run() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        for _ in 0..50 {
            s.record_click();
        }
        s.end_run();
        assert_eq!(s.last_run.unwrap().clicks, 50);
        // A zero-click run must not leave the old summary up.
        s.begin_run(100.0, false, 1);
        s.end_run();
        assert_eq!(s.last_run.unwrap().clicks, 0);
    }

    #[test]
    fn non_monotonic_cycle_stamps_do_not_panic() {
        // A cycle stamped before the previous one made
        // `duration_since` panic; it clamps to the previous
        // stamp instead, so the gap reads as zero (ignored
        // by Timing) and the window stays sorted.
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        s.record_cycle(t0 + Duration::from_millis(100), 1, false);
        s.record_cycle(t0, 1, true);
        s.record_cycle(t0 + Duration::from_millis(200), 1, true);
        assert_eq!(s.timing.n, 1);
        assert!((s.timing.mean().unwrap() - 100.0).abs() < 1e-9);
        assert!(s.cps_at(t0 + Duration::from_millis(200)).is_finite());
    }

    #[test]
    fn absurd_delivered_counts_saturate_in_cps() {
        // The delivered sum in cps_at overflowed u32 on
        // caller-supplied absurd counts (panic in debug).
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        let t0 = Instant::now();
        for i in 0..3 {
            s.record_cycle(t0 + Duration::from_millis(100 * i), u32::MAX, i > 0);
        }
        let cps = s.cps_at(t0 + Duration::from_millis(200));
        assert!(cps.is_finite() && cps > 0.0, "cps {cps}");
    }

    #[test]
    fn repeat_progress_math() {
        let mut s = Stats::default();
        s.begin_run(100.0, false, 1);
        for _ in 0..25 {
            s.record_click();
        }
        let r = crate::config::RepeatSettings {
            limit_clicks: true,
            count: 100,
            ..Default::default()
        };
        assert!((s.repeat_progress(&r).unwrap() - 0.25).abs() < 1e-9);
    }
}
