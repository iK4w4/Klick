//! Human-like randomization: interval and hold-time jitter.
//! Gaussian and LogNormal are the defaults — a perfectly flat
//! Uniform histogram is itself a detectable signature, because
//! real timing varies around a centre rather than filling a
//! band evenly.

use rand::Rng;
use rand_distr::{Distribution, LogNormal, Normal, Uniform};

use crate::config::JitterDist;

/// Sample the next inter-click interval (ms) around `mean_ms`.
/// `jitter_pct` is the spread as a percentage of the mean:
/// - Gaussian/LogNormal: std-dev (LogNormal is parameterized so its *mean*
///   equals `mean_ms`, giving the right-skewed long tail humans have).
/// - Uniform: half-width of the band.
///
/// Truncation (never let jitter make an interval <= 0, and never let
/// one wild sample wreck the cadence): Gaussian is truncated to
/// mean * (1 +/- max(30%, 3 sigma)) with below-floor draws
/// resampled; LogNormal keeps its long tail inside its +/-3-sigma
/// log-space quantiles; Uniform stays inside its band. Result is
/// clamped to [1 ms, 3 600 000 ms] — the same range the
/// config allows.
pub fn sample_interval<R: Rng + ?Sized>(
    mean_ms: f64,
    dist: JitterDist,
    jitter_pct: f64,
    rng: &mut R,
) -> f64 {
    // Non-finite inputs stay inside the stated bounds: NaN
    // mean floors to 1 ms, infinite mean caps, and non-finite
    // or over-range jitter is treated as the config's range
    // (infinite LogNormal jitter panicked in clamp on a NaN
    // bound). Config sanitizes today; the sampler's own
    // contract must not depend on that.
    let mean = if mean_ms.is_nan() {
        1.0
    } else {
        mean_ms.clamp(1.0, 3_600_000.0)
    };
    let jitter_pct = if jitter_pct.is_finite() {
        jitter_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    // 0% means "no spread" for EVERY distribution, so it returns
    // early here: any sigma floor in the samplers below would
    // leak jitter into a 0% setting. The number the user asked
    // for must come out exactly.
    if jitter_pct <= 0.0 || dist == JitterDist::Off {
        return mean.clamp(1.0, 3_600_000.0);
    }
    let v = match dist {
        JitterDist::Off => mean,
        JitterDist::Uniform => {
            let half = mean * (jitter_pct / 100.0);
            // Truncate the band at the interval bounds: at the
            // 1 ms floor (or the 3 600 000 ms cap) with wide
            // jitter the raw band crosses the bound, and the
            // final clamp would pile every out-of-range draw
            // onto exactly the bound — the spike the Gaussian
            // path resamples to avoid. Jitter > 0 here, so the
            // truncated band is never empty.
            Uniform::new((mean - half).max(1.0), (mean + half).min(3_600_000.0))
                .map(|d| d.sample(rng))
                .unwrap_or(mean)
        }
        JitterDist::Gaussian => {
            // The sigma floor is a validity-only epsilon: a
            // larger floor would override the requested spread
            // at small scales (a 1 ms interval at 10% jitter
            // asks for sigma 0.1, and a 0.5 ms floor would pull
            // the realised mean off target). The 0% case returns
            // early above, so sigma > 0 is guaranteed for any
            // jitter > 0.
            let sigma = (mean * (jitter_pct / 100.0)).max(1e-6);
            let d = Normal::new(mean, sigma).ok();
            // Truncated Gaussian: the band follows the spread —
            // +/- max(30%, 3 sigma), so at most ~0.3% of samples
            // ever touch an edge. A fixed +/-30% band would make
            // every jitter above 30% pile up at the two edges and
            // saturate instead of spreading.
            let band = (3.0 * jitter_pct / 100.0).max(0.30);
            // The band's lower edge goes NEGATIVE past ~34%
            // jitter, where it stops truncating anything: draws
            // below 1 ms would then fall to the final clamp and
            // pile onto exactly 1 ms (~16% of intervals at
            // 100 ms / 100% jitter). Below-floor draws are
            // RESAMPLED instead, like the hold sampler — a floor
            // with no spike on it.
            let lo = (mean * (1.0 - band)).max(1.0);
            // The cap truncates the band the same way: at a
            // 3 600 000 ms mean half the draws sit above it,
            // and the final clamp would pile them onto exactly
            // the cap. Resample above the truncated edge too.
            let hi = (mean * (1.0 + band)).min(3_600_000.0);
            let mut v = d.map(|d| d.sample(rng)).unwrap_or(mean);
            let mut tries = 0;
            while (v < lo || v > hi) && tries < 64 {
                v = d.map(|d| d.sample(rng)).unwrap_or(mean);
                tries += 1;
            }
            v.clamp(lo, hi)
        }
        JitterDist::LogNormal => {
            // LogNormal with mean == mean_ms: mu = ln(mean) - sigma^2/2.
            // As in the Gaussian path, the sigma floor is a
            // validity-only epsilon: a larger floor would make
            // every jitter in (0%, 1%) deliver an identical 1%
            // spread.
            let sigma = (jitter_pct / 100.0).max(1e-6);
            let mu = mean.ln() - sigma * sigma / 2.0;
            let d = LogNormal::new(mu, sigma).ok();
            // Keep the right-skewed tail, bounded by the
            // +/-3-sigma quantiles of the log space instead of
            // a fixed [mean/2, mean*2]: at 100% jitter a fixed
            // band would pile ~42% of samples onto exactly
            // mean/2 — a stronger fingerprint than the Uniform
            // this module criticizes. The interval bounds
            // truncate that band too, by resampling: at the
            // 1 ms floor / 100% jitter ~69% of draws fall below
            // 1 ms, and the final clamp piled them all onto
            // exactly 1 ms (same at the cap).
            let lo = (mu - 3.0 * sigma).exp().max(1.0);
            let hi = (mu + 3.0 * sigma).exp().min(3_600_000.0);
            let mut v = d.map(|d| d.sample(rng)).unwrap_or(mean);
            let mut tries = 0;
            while (v < lo || v > hi) && tries < 64 {
                v = d.map(|d| d.sample(rng)).unwrap_or(mean);
                tries += 1;
            }
            v.clamp(lo, hi)
        }
    };
    v.clamp(1.0, 3_600_000.0)
}

/// Sample a press (down -> up) duration in ms, in [1, 500].
/// LogNormal with the requested mean and standard deviation:
/// a plain Normal cannot express a wide jitter on a short
/// press — Normal(8, 15) would pile ~32% of presses onto
/// exactly 1 ms and realize a mean of ~11 ms, not 8. The
/// log-normal lives on positive values, matches the mean at
/// any spread in the mid-range, and its skew (most presses
/// short, a few long) is what hands actually do. Out-of-range
/// samples are resampled, never clamped, so no value grows a
/// spike. Near the [1, 500] bounds the truncation pulls the
/// realized mean ~15% toward the middle (Press 8 / Varies 15
/// realizes ~9.2) — accepted: the presses still vary
/// plausibly and no spike forms.
pub fn sample_hold_ms<R: Rng + ?Sized>(mean_ms: f64, jitter_ms: f64, rng: &mut R) -> f64 {
    // clamp passes NaN through, so a NaN mean returned NaN
    // despite the stated [1, 500] bound; floor it explicitly.
    // Non-finite jitter means no spread, like 0.
    let mean_ms = if mean_ms.is_nan() {
        1.0
    } else {
        mean_ms.clamp(1.0, 500.0)
    };
    let jitter_ms = if jitter_ms.is_finite() {
        jitter_ms.clamp(0.0, 100.0)
    } else {
        0.0
    };
    if jitter_ms <= 0.0 {
        return mean_ms;
    }
    let sigma2 = (1.0 + (jitter_ms / mean_ms).powi(2)).ln();
    let mu = mean_ms.ln() - sigma2 / 2.0;
    let Ok(d) = LogNormal::new(mu, sigma2.sqrt()) else {
        return mean_ms.clamp(1.0, 500.0);
    };
    // Resample until a draw lands in range. At the widest
    // corner (mean 1 ms, jitter 100 ms) the log-normal puts
    // ~94% of its mass below 1 ms, so a small fixed try count
    // falls through far too often — and falling through to
    // the clamped mean piles those presses onto exactly the
    // mean, the spike this sampler exists to avoid. The cap
    // is a formality: the expected draw count is small even
    // at the corner, and the clamped last draw below is
    // practically unreachable.
    let mut v = d.sample(rng);
    for _ in 0..10_000 {
        if (1.0..=500.0).contains(&v) {
            return v;
        }
        v = d.sample(rng);
    }
    v.clamp(1.0, 500.0)
}

/// Sample a random pause length (ms) around `base_ms`, ±25% uniform.
/// The base is capped at the config's 60 s maximum, so the
/// result never exceeds 75 s — a huge finite base used to
/// return a pause of ~1e308 ms.
pub fn sample_pause_ms<R: Rng + ?Sized>(base_ms: f64, rng: &mut R) -> f64 {
    if !base_ms.is_finite() || base_ms <= 0.0 {
        return 0.0;
    }
    let base_ms = base_ms.min(60_000.0);
    Uniform::new(base_ms * 0.75, base_ms * 1.25)
        .map(|d| d.sample(rng))
        .unwrap_or(base_ms)
        .max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    fn rng() -> StdRng {
        StdRng::seed_from_u64(42)
    }

    #[test]
    fn interval_stays_in_bounds() {
        let mut r = rng();
        for dist in [
            JitterDist::Off,
            JitterDist::Uniform,
            JitterDist::Gaussian,
            JitterDist::LogNormal,
        ] {
            for _ in 0..1000 {
                let v = sample_interval(100.0, dist, 10.0, &mut r);
                assert!((1.0..=60_000.0).contains(&v), "{dist:?} gave {v}");
            }
        }
    }

    #[test]
    fn gaussian_mean_is_about_right() {
        let mut r = rng();
        let n = 20_000;
        let sum: f64 = (0..n)
            .map(|_| sample_interval(100.0, JitterDist::Gaussian, 10.0, &mut r))
            .sum();
        let mean = sum / n as f64;
        assert!((mean - 100.0).abs() < 2.0, "mean {mean}");
    }

    #[test]
    fn lognormal_mean_is_about_right() {
        let mut r = rng();
        let n = 20_000;
        let sum: f64 = (0..n)
            .map(|_| sample_interval(100.0, JitterDist::LogNormal, 10.0, &mut r))
            .sum();
        let mean = sum / n as f64;
        assert!((mean - 100.0).abs() < 2.0, "mean {mean}");
    }

    #[test]
    fn uniform_is_flat_band() {
        let mut r = rng();
        for _ in 0..1000 {
            let v = sample_interval(100.0, JitterDist::Uniform, 10.0, &mut r);
            assert!((90.0..=110.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn uniform_band_truncates_at_the_interval_bounds() {
        // At the 1 ms floor with 100% jitter the raw band is
        // 0..2 ms, so half the draws fell below the floor and
        // the final clamp piled them onto exactly 1 ms; at the
        // 3 600 000 ms cap the same pile formed on the cap.
        // The band itself must truncate, like the Gaussian
        // path's resampling, leaving no spike on either bound.
        let mut r = rng();
        let at_floor = (0..1000)
            .filter(|_| sample_interval(1.0, JitterDist::Uniform, 100.0, &mut r) == 1.0)
            .count();
        assert!(at_floor < 10, "{at_floor} of 1000 piled on the floor");
        let at_cap = (0..1000)
            .filter(|_| {
                sample_interval(3_600_000.0, JitterDist::Uniform, 100.0, &mut r) == 3_600_000.0
            })
            .count();
        assert!(at_cap < 10, "{at_cap} of 1000 piled on the cap");
    }

    #[test]
    fn uniform_zero_jitter_is_exact() {
        // `Uniform::new(x, x)` is invalid, so 0% jitter must
        // return the mean directly: a fallback range would make
        // a 100 ms clicker with Uniform and 0% jitter run at
        // the wrong rate.
        let mut r = rng();
        for _ in 0..1000 {
            let v = sample_interval(100.0, JitterDist::Uniform, 0.0, &mut r);
            assert!((v - 100.0).abs() < 1e-9, "got {v}");
        }
    }

    #[test]
    fn zero_jitter_is_exact_for_every_distribution() {
        // 0% must mean exactly the requested interval, whatever
        // the shape — no sigma floor in any sampler may leak
        // spread into a 0% setting.
        let mut r = rng();
        for dist in [
            JitterDist::Off,
            JitterDist::Uniform,
            JitterDist::Gaussian,
            JitterDist::LogNormal,
        ] {
            for _ in 0..1000 {
                let v = sample_interval(100.0, dist, 0.0, &mut r);
                assert!((v - 100.0).abs() < 1e-9, "{dist:?} gave {v}");
            }
        }
    }

    #[test]
    fn hold_sampler_does_not_pile_up_at_the_floor() {
        // Press 8 ms, Varies by 15 ms (the Natural preset's
        // shape): presses must not pile up at exactly 1 ms
        // (~32% would, without resampling) or average ~11 ms.
        let mut rng = StdRng::seed_from_u64(42);
        let n = 20_000;
        let mut at_floor = 0usize;
        let mut sum = 0.0;
        for _ in 0..n {
            let v = sample_hold_ms(8.0, 15.0, &mut rng);
            assert!((1.0..=500.0).contains(&v));
            if v == 1.0 {
                at_floor += 1;
            }
            sum += v;
        }
        assert!(
            at_floor * 20 < n,
            "floor pile-up: {at_floor}/{n} at exactly 1 ms"
        );
        let mean = sum / n as f64;
        assert!(
            (6.0..=10.0).contains(&mean),
            "realized mean {mean} drifted off 8"
        );
    }

    #[test]
    fn hold_sampler_extreme_corner_does_not_pile_up_on_the_mean() {
        // Press 1 ms, Varies by 100 ms — the widest corner
        // the config allows. The log-normal puts ~94% of its
        // mass below 1 ms, so a short resample loop falls
        // through to the clamped mean on ~a third of presses
        // and piles them onto exactly 1.0 ms. The resample
        // must keep going until a draw lands in range: no
        // press may come out at exactly the mean by fallback.
        let mut rng = StdRng::seed_from_u64(7);
        let n = 20_000;
        let mut at_mean = 0usize;
        for _ in 0..n {
            let v = sample_hold_ms(1.0, 100.0, &mut rng);
            assert!((1.0..=500.0).contains(&v));
            if v == 1.0 {
                at_mean += 1;
            }
        }
        assert_eq!(at_mean, 0, "fallback pile-up at exactly 1.0 ms");
    }

    #[test]
    fn lognormal_high_jitter_does_not_pile_up() {
        // At 100% jitter, samples must not pile up on the
        // [mean/2, mean*2] edges (~42% would, under a fixed band).
        let mut rng = StdRng::seed_from_u64(7);
        let n = 20_000;
        let mut at_edge = 0usize;
        for _ in 0..n {
            let v = sample_interval(100.0, JitterDist::LogNormal, 100.0, &mut rng);
            if (v - 50.0).abs() < 0.001 || (v - 200.0).abs() < 0.001 {
                at_edge += 1;
            }
        }
        assert!(
            at_edge * 20 < n,
            "edge pile-up: {at_edge}/{n} on a band edge"
        );
    }

    #[test]
    fn gaussian_high_jitter_does_not_pile_up_at_the_floor() {
        // At 100% jitter the band's lower edge is negative:
        // sub-1 ms draws are resampled, so they must not land
        // on exactly 1 ms via the final clamp (~16% of
        // intervals at a 100 ms mean would).
        let mut rng = StdRng::seed_from_u64(11);
        let n = 20_000;
        let mut at_floor = 0usize;
        for _ in 0..n {
            let v = sample_interval(100.0, JitterDist::Gaussian, 100.0, &mut rng);
            if v <= 1.0 {
                at_floor += 1;
            }
        }
        assert!(
            at_floor * 50 < n,
            "floor pile-up: {at_floor}/{n} at exactly 1 ms"
        );
    }

    #[test]
    fn gaussian_truncation_band_follows_the_spread() {
        // At a small jitter the band is the classic +/-30%...
        let mut r = rng();
        for _ in 0..20_000 {
            let v = sample_interval(100.0, JitterDist::Gaussian, 10.0, &mut r);
            assert!((70.0..=130.0).contains(&v), "{v}");
        }
        // ...but at 100% jitter the band widens to +/-3 sigma:
        // samples spread well past the +/-30% edges instead of
        // piling up on them, and never leave [floor, mean + 3 sigma].
        let mut wide = 0;
        for _ in 0..20_000 {
            let v = sample_interval(100.0, JitterDist::Gaussian, 100.0, &mut r);
            assert!((1.0..=400.0).contains(&v), "{v}");
            if v > 130.0 {
                wide += 1;
            }
        }
        assert!(wide > 1_000, "only {wide} samples spread past +30%");
    }

    #[test]
    fn lognormal_keeps_its_tail_but_bounded() {
        let mut r = rng();
        for _ in 0..20_000 {
            let v = sample_interval(100.0, JitterDist::LogNormal, 10.0, &mut r);
            assert!((50.0..=200.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn interval_bounds_do_not_pile_up_gaussian_or_lognormal() {
        // The Uniform band truncates at the interval bounds;
        // Gaussian/LogNormal must not fall to the final clamp
        // there. LogNormal at the 1 ms floor / 100%
        // jitter puts ~69% of draws below 1 ms, Gaussian at
        // the cap puts ~50% above it — all landing on exactly
        // the bound, the spike every other path resamples away.
        for (mean, dist, bound) in [
            (1.0, JitterDist::LogNormal, 1.0),
            (3_600_000.0, JitterDist::LogNormal, 3_600_000.0),
            (3_600_000.0, JitterDist::Gaussian, 3_600_000.0),
        ] {
            let mut rng = StdRng::seed_from_u64(13);
            let n = 20_000;
            let mut at_bound = 0usize;
            for _ in 0..n {
                let v = sample_interval(mean, dist, 100.0, &mut rng);
                assert!((1.0..=3_600_000.0).contains(&v), "{dist:?} gave {v}");
                if v == bound {
                    at_bound += 1;
                }
            }
            assert!(
                at_bound * 20 < n,
                "{dist:?} at mean {mean}: {at_bound}/{n} on exactly {bound}"
            );
        }
    }

    #[test]
    fn hold_jitter_bounds() {
        let mut r = rng();
        for _ in 0..1000 {
            let h = sample_hold_ms(8.0, 2.0, &mut r);
            assert!((1.0..=500.0).contains(&h));
        }
    }

    #[test]
    fn pause_sampler_stays_within_25_percent() {
        let mut r = rng();
        for _ in 0..1000 {
            let v = sample_pause_ms(2000.0, &mut r);
            assert!((1500.0..=2500.0).contains(&v), "{v}");
        }
        assert_eq!(sample_pause_ms(0.0, &mut r), 0.0);
        // The config caps a pause base at 60 s, so the sampler's
        // own bound is 75 s; a huge finite base must not escape
        // it (non-finite already returns 0).
        for _ in 0..100 {
            let v = sample_pause_ms(1e308, &mut r);
            assert!((45_000.0..=75_000.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn non_finite_inputs_stay_in_bounds() {
        // Config sanitizes these today, but the samplers state
        // hard output bounds — a NaN hold mean used to return
        // NaN (clamp passes it through), an infinite pause base
        // returned infinity, and infinite LogNormal jitter
        // panicked in clamp on a NaN bound.
        let mut r = rng();
        for dist in [
            JitterDist::Off,
            JitterDist::Uniform,
            JitterDist::Gaussian,
            JitterDist::LogNormal,
        ] {
            for (mean, jitter) in [
                (f64::NAN, 10.0),
                (f64::INFINITY, 10.0),
                (100.0, f64::NAN),
                (100.0, f64::INFINITY),
            ] {
                let v = sample_interval(mean, dist, jitter, &mut r);
                assert!(
                    (1.0..=3_600_000.0).contains(&v),
                    "{dist:?} {mean} {jitter} -> {v}"
                );
            }
        }
        for (mean, jitter) in [
            (f64::NAN, 2.0),
            (f64::INFINITY, 2.0),
            (8.0, f64::NAN),
            (8.0, f64::INFINITY),
        ] {
            let h = sample_hold_ms(mean, jitter, &mut r);
            assert!((1.0..=500.0).contains(&h), "{mean} {jitter} -> {h}");
        }
        assert_eq!(sample_pause_ms(f64::NAN, &mut r), 0.0);
        assert_eq!(sample_pause_ms(f64::INFINITY, &mut r), 0.0);
    }
}
