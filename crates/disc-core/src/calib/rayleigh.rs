//! Spindle period from completion timestamps, and robust circular statistics.
//! The 0.2° floor and the general timing approach follow the sources credited in NOTICE.

use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, Default)]
pub struct PeriodFit {
    pub period_ns: f64,
    pub coherence: f64,
    /// A completion instant of the reference: phases are measured from here.
    pub t0_ns: f64,
    /// Reads that survived the outlier cut and were used for the coherence.
    pub used_reads: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CircularStats {
    pub mean_deg: f64,
    pub std_deg: f64,
    /// Standard error, floored at `SIGMA_FLOOR_DEG`.
    pub sigma_deg: f64,
    pub used: usize,
}

pub const SIGMA_FLOOR_DEG: f64 = 0.20;
/// A period fit needs enough reads to tell a spindle from a coincidence.
const MIN_READS: usize = 5;
/// Residual cut in robust sigmas: loose enough for smooth wander tails and normal
/// jitter, tight enough to drop a retried read that landed on another phase.
const CUT_SIGMAS: f64 = 4.0;
/// Frequency-scan samples per coherence lobe.
const GRID_PER_LOBE: f64 = 8.0;
/// A lower-frequency peak is taken as the fundamental when it keeps this share of
/// the best coherence. A whole-turn train makes its integer harmonics nearly equal;
/// unrelated frequencies stay near the noise floor, far below this share.
const HARMONIC_SHARE: f64 = 0.80;

fn resultant(ts: &[f64], f_per_ns: f64) -> (f64, f64) {
    if ts.is_empty() {
        return (0.0, 0.0);
    }
    let (mut re, mut im) = (0.0, 0.0);
    let origin = ts[0];
    for t in ts {
        let (s, c) = (TAU * f_per_ns * (t - origin)).sin_cos();
        re += c;
        im += s;
    }
    ((re * re + im * im).sqrt() / ts.len() as f64, im.atan2(re))
}

fn span_of(ts: &[f64]) -> f64 {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &t in ts {
        if t < lo {
            lo = t;
        }
        if t > hi {
            hi = t;
        }
    }
    if lo.is_finite() && hi.is_finite() {
        (hi - lo).max(1.0)
    } else {
        1.0
    }
}

fn peak(ts: &[f64], lo: f64, hi: f64, step: f64) -> (f64, f64) {
    let mut best = (lo, -1.0);
    let n = ((hi - lo) / step).ceil() as usize;
    for i in 0..=n {
        let f = lo + i as f64 * step;
        let c = resultant(ts, f).0;
        if c > best.1 {
            best = (f, c);
        }
    }
    best
}

fn fine_peak(ts: &[f64], centre: f64, step: f64, lo: f64, hi: f64) -> f64 {
    let a = (centre - step).max(lo);
    let b = (centre + step).min(hi);
    if b > a {
        peak(ts, a, b, step / 16.0).0
    } else {
        centre
    }
}

fn spectral_peak(ts: &[f64], lo: f64, hi: f64) -> f64 {
    let step = 1.0 / (GRID_PER_LOBE * span_of(ts));
    let (coarse, _) = peak(ts, lo, hi, step);
    fine_peak(ts, coarse, step, lo, hi)
}

fn low_confidence(period_ns: f64, ts: &[f64]) -> PeriodFit {
    PeriodFit {
        period_ns: if period_ns.is_finite() && period_ns > 0.0 { period_ns } else { 0.0 },
        coherence: 0.0,
        t0_ns: ts.first().copied().filter(|t| t.is_finite()).unwrap_or(0.0),
        used_reads: ts.len(),
    }
}

fn least_squares(ts: &[f64], idx: &[f64], kept: &[usize], origin: f64, fallback: f64) -> (f64, f64) {
    if kept.is_empty() {
        return (fallback, 0.0);
    }
    let inv = 1.0 / kept.len() as f64;
    let (mut mean_n, mut mean_y) = (0.0, 0.0);
    for &i in kept {
        mean_n += idx[i];
        mean_y += ts[i] - origin;
    }
    mean_n *= inv;
    mean_y *= inv;
    let (mut cov, mut var) = (0.0, 0.0);
    for &i in kept {
        let dn = idx[i] - mean_n;
        cov += dn * ((ts[i] - origin) - mean_y);
        var += dn * dn;
    }
    let period = if var > 0.0 { cov / var } else { fallback };
    let period = if period.is_finite() && period > 0.0 { period } else { fallback };
    (period, mean_y - period * mean_n)
}

/// Whole-turn indices from `candidate_ns`, a least-squares line through the kept reads,
/// and iterative median/MAD trimming of reads that miss the line.
fn fit_from_period(ts: &[f64], candidate_ns: f64) -> PeriodFit {
    if ts.len() < MIN_READS || !(candidate_ns.is_finite() && candidate_ns > 0.0) {
        return low_confidence(candidate_ns, ts);
    }
    let min_t = ts.iter().copied().fold(f64::INFINITY, f64::min);
    let origin = if min_t.is_finite() { min_t } else { ts[0] };
    let mut period = candidate_ns;
    let mut kept: Vec<usize> = (0..ts.len()).collect();
    for _ in 0..6 {
        let idx: Vec<f64> = ts.iter().map(|t| ((t - origin) / period).round()).collect();
        let (line_period, intercept) = least_squares(ts, &idx, &kept, origin, period);
        period = line_period;
        let residuals: Vec<f64> = (0..ts.len())
            .map(|i| (ts[i] - origin) - (intercept + line_period * idx[i]))
            .collect();
        let mut values: Vec<f64> = kept.iter().map(|&i| residuals[i]).collect();
        let med = median(&mut values);
        let mut devs: Vec<f64> = kept.iter().map(|&i| (residuals[i] - med).abs()).collect();
        let mad = median(&mut devs);
        let scale = (1.4826 * mad).max(period * 1e-7).max(1e-6);
        let limit = CUT_SIGMAS * scale;
        let next: Vec<usize> = (0..ts.len())
            .filter(|&i| (residuals[i] - med).abs() <= limit)
            .collect();
        if next == kept {
            break;
        }
        if next.len() < MIN_READS {
            break;
        }
        kept = next;
    }
    let idx: Vec<f64> = ts.iter().map(|t| ((t - origin) / period).round()).collect();
    let (final_period, _) = least_squares(ts, &idx, &kept, origin, period);
    let used: Vec<f64> = kept.iter().map(|&i| ts[i]).collect();
    let f = 1.0 / final_period;
    let (coherence, mean) = resultant(&used, f);
    let t0_ns = used[0] + mean / (TAU * f);
    PeriodFit { period_ns: final_period, coherence, t0_ns, used_reads: used.len() }
}

/// Narrow frequency search around a known period, then a robust least-squares polish.
pub fn refine_period(ts: &[f64], prior_ns: f64, window: f64) -> PeriodFit {
    if ts.len() < MIN_READS || !(prior_ns.is_finite() && prior_ns > 0.0) {
        return low_confidence(prior_ns, ts);
    }
    let f0 = 1.0 / prior_ns;
    let w = if window.is_finite() { window.max(0.0) } else { 0.0 };
    let lo = (f0 * (1.0 - w)).max(f0 * 1e-6);
    let hi = f0 * (1.0 + w);
    let f = spectral_peak(ts, lo, hi);
    fit_from_period(ts, 1.0 / f)
}

/// Period with no prior. All integer multiples of the rotation frequency are coherent
/// for whole-turn reads, so the lowest peak that keeps most of the best coherence wins;
/// ambiguous ties can still come from evenly spaced subharmonics, as timestamp data
/// alone cannot distinguish those.
pub fn estimate_period(ts: &[f64], rpm_lo: f64, rpm_hi: f64) -> PeriodFit {
    let lo = rpm_lo / 60e9;
    let hi = rpm_hi / 60e9;
    let fallback = if lo.is_finite() && hi.is_finite() && lo > 0.0 && hi > lo {
        2.0 / (lo + hi)
    } else if lo.is_finite() && lo > 0.0 {
        1.0 / lo
    } else if hi.is_finite() && hi > 0.0 {
        1.0 / hi
    } else {
        0.0
    };
    if ts.len() < MIN_READS
        || !lo.is_finite()
        || !hi.is_finite()
        || !(lo > 0.0)
        || hi < lo
    {
        return low_confidence(fallback, ts);
    }
    let span = span_of(ts);
    let step = 1.0 / (GRID_PER_LOBE * span);
    let count = ((hi - lo) / step).ceil() as usize;
    let mut scan = Vec::with_capacity(count + 1);
    let mut best = -1.0f64;
    let mut best_i = 0usize;
    for i in 0..=count {
        let f = lo + i as f64 * step;
        let c = resultant(ts, f).0;
        scan.push(c);
        if c > best {
            best = c;
            best_i = i;
        }
    }
    if !(best > 0.0) {
        return low_confidence(fallback, ts);
    }
    let cut = best * HARMONIC_SHARE;
    let first = scan.iter().position(|&c| c >= cut).unwrap_or(best_i);
    let mut end = first;
    while end + 1 < scan.len() && scan[end + 1] >= cut {
        end += 1;
    }
    let peak_i = (first..=end)
        .max_by(|&a, &b| scan[a].total_cmp(&scan[b]))
        .unwrap_or(first);
    let coarse = lo + peak_i as f64 * step;
    let f = fine_peak(ts, coarse, step, lo, hi);
    fit_from_period(ts, 1.0 / f)
}

/// Wrap to (-180, 180].
#[inline]
pub fn wrap_deg(d: f64) -> f64 {
    let w = d.rem_euclid(360.0);
    if w > 180.0 {
        w - 360.0
    } else {
        w
    }
}

/// Phase of an instant in degrees, in [0, 360).
#[inline]
pub fn phase_deg(t_ns: f64, fit: &PeriodFit) -> f64 {
    ((t_ns - fit.t0_ns) / fit.period_ns).rem_euclid(1.0) * 360.0
}

/// Phases of target reads with the reference's slow period wander taken out: each
/// reference completion's offset from the fitted period grid is interpolated to the
/// target time and removed first. With no usable reference samples this is plain phase.
pub fn corrected_phases(reference_ts: &[f64], target_ts: &[f64], fit: &PeriodFit) -> Vec<f64> {
    let p = fit.period_ns;
    if reference_ts.is_empty() || !(p.is_finite() && p > 0.0) || !fit.t0_ns.is_finite() {
        return target_ts.iter().map(|t| phase_deg(*t, fit)).collect();
    }
    let residual = |t: f64| t - (fit.t0_ns + ((t - fit.t0_ns) / p).round() * p);
    let sorted = reference_ts.windows(2).all(|w| w[0] <= w[1]);
    let (times, residuals): (Vec<f64>, Vec<f64>) = if sorted {
        (reference_ts.to_vec(), reference_ts.iter().map(|&t| residual(t)).collect())
    } else {
        let mut pairs: Vec<(f64, f64)> =
            reference_ts.iter().map(|&t| (t, residual(t))).collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        (
            pairs.iter().map(|q| q.0).collect(),
            pairs.iter().map(|q| q.1).collect(),
        )
    };
    if target_ts.is_empty() {
        return Vec::new();
    }
    let last = times.len() - 1;
    target_ts
        .iter()
        .map(|&t| {
            let r = if last == 0 || t <= times[0] {
                residuals[0]
            } else if t >= times[last] {
                residuals[last]
            } else {
                let right = times.partition_point(|&x| x < t).clamp(1, last);
                let left = right - 1;
                let dt = times[right] - times[left];
                if dt > 0.0 {
                    let frac = (t - times[left]) / dt;
                    residuals[left] + (residuals[right] - residuals[left]) * frac
                } else {
                    residuals[right]
                }
            };
            phase_deg(t - r, fit)
        })
        .collect()
}

fn circular_mean(v: &[f64]) -> f64 {
    let (mut s, mut c) = (0.0, 0.0);
    for d in v {
        let (a, b) = d.to_radians().sin_cos();
        s += a;
        c += b;
    }
    s.atan2(c).to_degrees()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Mean angle after rejecting samples beyond three robust sigmas of the circular median.
pub fn circular_stats(phases: &[f64]) -> CircularStats {
    if phases.is_empty() {
        return CircularStats {
            mean_deg: 0.0,
            std_deg: 0.0,
            sigma_deg: SIGMA_FLOOR_DEG,
            used: 0,
        };
    }
    let anchor = circular_mean(phases);
    let mut offs: Vec<f64> = phases.iter().map(|p| wrap_deg(p - anchor)).collect();
    let centre = median(&mut offs.clone());
    for o in &mut offs {
        *o -= centre;
    }
    let mut abs: Vec<f64> = offs.iter().map(|o| o.abs()).collect();
    let sigma = (1.4826 * median(&mut abs)).max(0.05);
    let keep: Vec<f64> = offs.iter().copied().filter(|o| o.abs() <= 3.0 * sigma).collect();
    let n = keep.len().max(1) as f64;
    let m = keep.iter().sum::<f64>() / n;
    let var = keep.iter().map(|o| (o - m).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    let std_deg = var.sqrt();
    CircularStats {
        mean_deg: (anchor + centre + m).rem_euclid(360.0),
        std_deg,
        sigma_deg: (std_deg / n.sqrt()).max(SIGMA_FLOOR_DEG),
        used: keep.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::SplitMix64;
    use std::collections::BTreeMap;

    #[test]
    fn wraps() {
        assert_eq!(wrap_deg(190.0), -170.0);
        assert_eq!(wrap_deg(-190.0), 170.0);
        assert_eq!(wrap_deg(180.0), 180.0);
    }

    #[test]
    fn circular_mean_survives_the_zero_crossing_and_outliers() {
        let mut g = SplitMix64(4);
        let mut v: Vec<f64> = (0..40).map(|_| (359.5 + g.gauss() * 0.6).rem_euclid(360.0)).collect();
        v[3] = 170.0;
        v[9] = 45.0;
        let s = circular_stats(&v);
        assert!(wrap_deg(s.mean_deg - 359.5).abs() < 0.4, "{}", s.mean_deg);
        assert!((35..=38).contains(&s.used), "{}", s.used);
    }

    #[test]
    fn finds_fundamental_not_a_harmonic() {
        let period = 25.474e6;
        let mut g = SplitMix64(9);
        let mut t = 0.0;
        let ts: Vec<f64> = (0..60)
            .map(|_| {
                t += period * (2 + (g.unit() * 4.0) as u64) as f64;
                t + g.gauss() * 40_000.0
            })
            .collect();
        let fit = estimate_period(&ts, 1200.0, 12_000.0);
        assert!((fit.period_ns / period - 1.0).abs() < 1e-4, "{}", fit.period_ns);
        assert!(fit.coherence > 0.98);
    }

    #[test]
    fn corrected_phases_remove_slow_reference_drift() {
        let p = 20_000_000.0;
        let t0 = 1_000_000_000.0;
        let turns = 30usize;
        let drift = |base_turns: f64| 0.02 * p * (base_turns / turns as f64).powi(2);
        let observed = |base_turns: f64| t0 + base_turns * p + drift(base_turns);
        let reference_ts: Vec<f64> = (0..=turns).map(|k| observed(k as f64)).collect();
        let fit = PeriodFit {
            period_ns: p,
            coherence: 1.0,
            t0_ns: t0,
            used_reads: reference_ts.len(),
        };
        let target_ts: Vec<f64> =
            [3.0, 8.0, 14.0, 21.0, 27.0].iter().map(|m| observed(m + 0.25)).collect();
        let plain: Vec<f64> = target_ts.iter().map(|&t| phase_deg(t, &fit)).collect();
        let fixed = corrected_phases(&reference_ts, &target_ts, &fit);
        let (mut raw_err, mut fixed_err) = (0.0f64, 0.0f64);
        for i in 0..target_ts.len() {
            raw_err = raw_err.max(wrap_deg(plain[i] - 90.0).abs());
            fixed_err = fixed_err.max(wrap_deg(fixed[i] - 90.0).abs());
        }
        assert!(raw_err > 2.0, "drift should be visible without correction: {raw_err}");
        assert!(fixed_err < 0.3, "corrected error {fixed_err}, raw {raw_err}");
        assert!(fixed_err < raw_err * 0.1, "corrected {fixed_err}, raw {raw_err}");
    }

    #[test]
    fn corrected_phases_handle_short_unsorted_duplicate_and_edges() {
        let p = 10_000_000.0;
        let t0 = 1_000.0;
        let fit = PeriodFit { period_ns: p, coherence: 0.9, t0_ns: t0, used_reads: 4 };
        let targets = [t0 - 2.0 * p + 700.0, t0 + p + 300.0, t0 + 7.0 * p + 900.0];
        let plain: Vec<f64> = targets.iter().map(|&t| phase_deg(t, &fit)).collect();
        assert_eq!(corrected_phases(&[], &targets, &fit), plain);
        assert!(corrected_phases(&[t0 + 100.0], &[], &fit).is_empty());

        let one = [t0 + 2.0 * p + 1234.0];
        let got = corrected_phases(&one, &[t0 + 5.0 * p + 1234.0], &fit);
        assert!(wrap_deg(got[0]).abs() < 1e-6, "{}", got[0]);

        let refs = [t0 + 100.0, t0 + p + 300.0, t0 + p + 300.0, t0 + 4.0 * p + 500.0];
        let sorted = corrected_phases(&refs, &targets, &fit);
        for v in &sorted {
            assert!(v.is_finite() && (0.0..360.0).contains(v), "{v}");
        }
        let before = t0 - 3.0 * p + 200.0;
        let got = corrected_phases(&refs, &[before], &fit);
        assert!((got[0] - phase_deg(before - 100.0, &fit)).abs() < 1e-9);
        let at_dup = t0 + p + 300.0;
        let got = corrected_phases(&refs, &[at_dup], &fit);
        assert!(wrap_deg(got[0] - phase_deg(at_dup - 300.0, &fit)).abs() < 1e-9);
        let after = t0 + 9.0 * p + 800.0;
        let got = corrected_phases(&refs, &[after], &fit);
        assert!(wrap_deg(got[0] - phase_deg(after - 500.0, &fit)).abs() < 1e-9);

        let mut shuffled = refs;
        shuffled.swap(0, 3);
        let unsorted = corrected_phases(&shuffled, &targets, &fit);
        for (a, b) in sorted.iter().zip(unsorted.iter()) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
    }

    #[test]
    fn short_inputs_return_low_coherence_without_panicking() {
        let ts = [1.0e9, 1.02e9, 1.05e9, 1.09e9];
        for len in 0..=4 {
            let fit = estimate_period(&ts[..len], 1200.0, 12_000.0);
            assert_eq!(fit.coherence, 0.0);
            assert!(fit.period_ns.is_finite() && fit.period_ns >= 0.0);
            assert_eq!(fit.used_reads, len);
            let refit = refine_period(&ts[..len], 20_000_000.0, 0.05);
            assert_eq!(refit.coherence, 0.0);
            assert!(refit.period_ns.is_finite() && refit.period_ns > 0.0);
            assert_eq!(refit.used_reads, len);
        }
    }

    #[test]
    fn estimate_period_survives_outliers_and_strong_harmonics() {
        let period = 24_000_000.0;
        let mut g = SplitMix64(17);
        let mut t = 0.0;
        let mut ts = Vec::new();
        for _ in 0..72 {
            let turns = 1 + (g.unit() * 5.0) as u64;
            t += period * turns as f64;
            ts.push(t + g.gauss() * 25_000.0);
        }
        for (slot, shift) in [(5usize, 0.35), (19, -0.27), (33, 0.41), (50, -0.33), (65, 0.29)] {
            ts[slot] += period * shift;
        }
        let fit = estimate_period(&ts, 1200.0, 12_000.0);
        assert!((fit.period_ns / period - 1.0).abs() < 2e-5, "{}", fit.period_ns);
        assert!(fit.coherence > 0.99, "{}", fit.coherence);
        assert_eq!(fit.used_reads, ts.len() - 5);

        let mut exact = Vec::new();
        t = 0.0;
        for _ in 0..48 {
            let turns = 1 + (g.next_u64() % 5) as u64;
            t += period * turns as f64;
            exact.push(t);
        }
        let fit = estimate_period(&exact, 1200.0, 12_000.0);
        assert!((fit.period_ns / period - 1.0).abs() < 1e-5, "{}", fit.period_ns);
        assert!(resultant(&exact, 2.0 / period).0 > 0.99);
        assert!(resultant(&exact, 3.0 / period).0 > 0.99);
        assert_eq!(fit.used_reads, exact.len());
    }

    #[test]
    fn estimate_and_refine_round_trip_on_noisy_reads() {
        let period = 16_700_000.0;
        let mut g = SplitMix64(23);
        let mut t = 0.0;
        let mut ts = Vec::new();
        for _ in 0..64 {
            let turns = 1 + (g.next_u64() % 6) as u64;
            t += period * turns as f64;
            ts.push(t + g.gauss() * 120_000.0);
        }
        ts[12] += 0.2 * period;
        let est = estimate_period(&ts, 1200.0, 12_000.0);
        assert!((est.period_ns / period - 1.0).abs() < 5e-5, "{}", est.period_ns);
        assert!(est.coherence > 0.98, "{}", est.coherence);
        assert_eq!(est.used_reads, ts.len() - 1);
        let refit = refine_period(&ts, period * 1.02, 0.05);
        assert!((refit.period_ns / period - 1.0).abs() < 5e-5, "{}", refit.period_ns);
        assert!(refit.coherence > 0.98, "{}", refit.coherence);
        assert_eq!(refit.used_reads, ts.len() - 1);
    }

    /// Replays the 2240 real ref/target read pairs of the 56-rung run on the GUD1N and
    /// checks each rung's phase against the published table.
    #[test]
    fn real_run_phases_reproduce() {
        let Some(root) = crate::probe_root() else { return };
        let root = root.join("results/geo-disk8-20261106-211940");
        let Ok(events) = std::fs::read_to_string(root.join("events.csv")) else { return };
        let targets = std::fs::read_to_string(root.join("targets.csv")).unwrap();
        let mut by: BTreeMap<u32, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
        let mut last_ref = Vec::new();
        for l in events.lines().skip(1) {
            let f: Vec<&str> = l.split(',').collect();
            if f[1] == "ref" && f[8] == "0" {
                last_ref.push(f[6].parse::<f64>().unwrap());
            } else if f[1] == "target" && f[8] == "0" {
                let e = by.entry(f[2].parse().unwrap()).or_default();
                e.0.append(&mut last_ref);
                e.1.push(f[6].parse::<f64>().unwrap());
            }
        }
        let (mut worst, mut rungs, mut min_c) = (0.0f64, 0, 1.0f64);
        for l in targets.lines().skip(1) {
            let f: Vec<&str> = l.split(',').collect();
            let lba: u32 = f[0].parse().unwrap();
            let want: f64 = f[2].parse().unwrap();
            let want_period: f64 = f[10].parse().unwrap();
            let (refs, tgts) = by.get(&lba).unwrap();
            let fit = refine_period(refs, want_period * 1e6, 0.05);
            let s = circular_stats(&tgts.iter().map(|t| phase_deg(*t, &fit)).collect::<Vec<_>>());
            worst = worst.max(wrap_deg(s.mean_deg - want).abs());
            min_c = min_c.min(fit.coherence);
            rungs += 1;
        }
        eprintln!("rungs {rungs}, worst phase difference {worst:.3} deg, min coherence {min_c:.4}");
        assert_eq!(rungs, 56);
        assert!(worst < 1.5, "{worst}");
    }
}
