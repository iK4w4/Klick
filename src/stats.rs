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
        let recent: Vec<&(Instant, u32)> = self
            .times
            .iter()
            .filter(|(t, _)| now.duration_since(*t).as_secs_f64() <= 1.0)
            .collect();
        let per = self.per_cycle.max(1) as f64;
        match recent.len() {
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
            1 => self.timing.mean().map(|m| per * 1000.0 / m).unwrap_or(0.0),
            n => {
                let span = recent[n - 1].0.duration_since(recent[0].0).as_secs_f64();
                if span > 0.0 {
                    // Presses delivered between the first and
                    // last cycle starts in the window.
                    let presses: u32 = recent[..n - 1].iter().map(|(_, d)| *d).sum();
                    presses as f64 / span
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

    /// Record the start of a click cycle at `at`. `contiguous` is false
    /// for the first cycle after a rest, a pause or a ramp step, so a
    /// deliberate break never pollutes the accuracy numbers.
    pub fn record_cycle(&mut self, at: Instant, per_cycle: u32, contiguous: bool) {
        self.per_cycle = per_cycle.max(1);
        if let Some(prev) = self.last_cycle {
            if contiguous {
                self.timing
                    .push(at.duration_since(prev).as_secs_f64() * 1000.0);
            }
        }
        self.last_cycle = Some(at);
        self.first_cycle.get_or_insert(at);
        self.cycles += 1;
        self.cycle_presses += per_cycle.max(1) as u64;
        self.last_delivered = per_cycle.max(1);
        self.times.push_back((at, per_cycle.max(1)));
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
    pub fn begin_run(&mut self, target_interval_ms: f64, jitter_on: bool) {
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
        self.per_cycle = 1;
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
        s.begin_run(100.0, false);
        s.record_cycle(Instant::now(), 1, true);
        s.record_click();
        s.end_run();
        assert_eq!(s.cps(), 0.0);
        assert_eq!(s.run_clicks, 1);
    }

    #[test]
    fn elapsed_is_frozen_at_stop() {
        let mut s = Stats::default();
        s.begin_run(100.0, false);
        std::thread::sleep(Duration::from_millis(10));
        s.end_run();
        let stopped = s.elapsed();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(s.elapsed(), stopped);
    }

    #[test]
    fn summary_is_recorded() {
        let mut s = Stats::default();
        s.begin_run(100.0, false);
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
        s.begin_run(250.0, true);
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
        s.begin_run(50.0, false);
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
        s.begin_run(100.0, false);
        let t0 = Instant::now();
        for i in 0..6 {
            s.record_cycle(t0 + Duration::from_millis(400 * i), 1, true);
        }
        let now = t0 + Duration::from_millis(2_100);
        let cps = s.cps_at(now);
        assert!((cps - 2.5).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn double_clicks_count_twice_in_cps() {
        let mut s = Stats::default();
        s.begin_run(100.0, false);
        let t0 = Instant::now();
        for i in 0..11 {
            s.record_cycle(t0 + Duration::from_millis(100 * i), 2, true);
        }
        let cps = s.cps_at(t0 + Duration::from_millis(1_000));
        assert!((cps - 20.0).abs() < 1e-6, "cps {cps}");
    }

    #[test]
    fn run_average_is_measured_click_to_click() {
        let mut s = Stats::default();
        s.begin_run(100.0, false);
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
        s.begin_run(100.0, false);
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
        s.begin_run(100.0, false);
        for _ in 0..50 {
            s.record_click();
        }
        s.end_run();
        assert_eq!(s.last_run.unwrap().clicks, 50);
        // A zero-click run must not leave the old summary up.
        s.begin_run(100.0, false);
        s.end_run();
        assert_eq!(s.last_run.unwrap().clicks, 0);
    }

    #[test]
    fn repeat_progress_math() {
        let mut s = Stats::default();
        s.begin_run(100.0, false);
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
