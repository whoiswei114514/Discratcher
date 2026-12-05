//! Angle correction: what the cubic pitch model leaves over, kept as a smooth curve.
//!
//! Some discs carry pitch ripples a cubic cannot follow. On CMC MAG. AM3 they sit about
//! 7 mm apart and reach ±0.5° (−1.3° at the inner edge of the measured span). Four
//! separate calibrations of that disc show the same ripples at the same radii, a RITEK
//! disc measured on the same drive shows none, and the lines of a burned chart photographed
//! afterwards bend by the same curve. So they are the disc's, and the ladder already
//! measures them: this keeps them instead of throwing them away with the residual.
//!
//! The curve is a weighted Gaussian average of the rungs' misses. It is kept only when it
//! predicts rungs it was not fitted to clearly better than the cubic alone (leave-one-out),
//! so a disc the cubic already fits gets no correction and no extra noise.

use crate::preset::DiscGeometryPreset;
use crate::spiral::Spiral;

/// The narrowest kernel: wide enough to average a few rungs (about 0.6 mm apart at the
/// default 56), narrow enough to follow a ripple 7 mm long. Fitting one calibration and testing on another, 0.8 mm left
/// 0.14–0.21° where the cubic left 0.33–0.45°; 2 mm left 0.21–0.30°.
pub const KERNEL_MM: f64 = 0.8;
/// Linear between knots this far apart misses a 7 mm ripple by about 0.015°, and keeps a
/// shared calibration short enough for the library's pre-filled issue link.
pub const KNOT_STEP_MM: f64 = 0.5;
/// What a correction may hold: a disc needing more than this is mismeasured, and a file
/// from elsewhere claiming more is not trusted.
const MAX_KNOTS: usize = 400;
const MAX_DEG: f64 = 10.0;
/// The share of the cubic's rms the curve must take off, on rungs it did not see.
const MIN_GAIN: f64 = 0.15;

#[derive(Clone, Debug)]
pub struct Fit {
    /// (radius mm, degrees to add to the model's angle), radius ascending.
    pub knots: Vec<[f64; 2]>,
    /// Leave-one-out rms of the rungs with the curve applied.
    pub rms_deg: f64,
}

/// One rung: radius mm, measured minus model angle in degrees (any constant offset), and
/// its standard error.
#[derive(Clone, Copy, Debug)]
pub struct Miss {
    pub radius_mm: f64,
    pub deg: f64,
    pub sigma_deg: f64,
}

fn weighted_mean(v: &[Miss], value: impl Fn(usize) -> f64) -> f64 {
    let (mut a, mut b) = (0.0, 0.0);
    for (i, m) in v.iter().enumerate() {
        let w = 1.0 / (m.sigma_deg * m.sigma_deg);
        a += w * value(i);
        b += w;
    }
    a / b
}

fn rms_about_mean(v: &[Miss], value: impl Fn(usize) -> f64) -> f64 {
    let mean = weighted_mean(v, &value);
    (v.iter().enumerate().map(|(i, _)| (value(i) - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

/// Fewer rungs sit further apart; the kernel widens so it still averages a few of them.
fn kernel_mm(v: &[Miss]) -> f64 {
    let mut r: Vec<f64> = v.iter().map(|m| m.radius_mm).collect();
    r.sort_by(f64::total_cmp);
    let mut gaps: Vec<f64> = r.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 0.05).collect();
    gaps.sort_by(f64::total_cmp);
    let median = gaps.get(gaps.len() / 2).copied().unwrap_or(0.0);
    KERNEL_MM.max(1.5 * median)
}

fn smooth(v: &[Miss], r: f64, skip: Option<usize>) -> Option<f64> {
    let kernel = kernel_mm(v);
    let (mut a, mut b) = (0.0, 0.0);
    for (i, m) in v.iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        let d = (m.radius_mm - r) / kernel;
        let w = (-0.5 * d * d).exp() / (m.sigma_deg * m.sigma_deg);
        a += w * m.deg;
        b += w;
    }
    (b > 1e-12).then(|| a / b)
}

/// The curve for these rungs, or None when the cubic needs no help.
pub fn fit(misses: &[Miss]) -> Option<Fit> {
    if misses.len() < 12 {
        return None;
    }
    let plain = rms_about_mean(misses, |i| misses[i].deg);
    let loo: Vec<f64> = (0..misses.len()).map(|i| smooth(misses, misses[i].radius_mm, Some(i)).map_or(f64::NAN, |s| misses[i].deg - s)).collect();
    if loo.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let corrected = rms_about_mean(misses, |i| loo[i]);
    if corrected > (1.0 - MIN_GAIN) * plain {
        return None;
    }
    let lo = misses.iter().map(|m| m.radius_mm).fold(f64::INFINITY, f64::min);
    let hi = misses.iter().map(|m| m.radius_mm).fold(f64::NEG_INFINITY, f64::max);
    let steps = ((hi - lo) / KNOT_STEP_MM).ceil() as usize;
    let mut knots: Vec<[f64; 2]> =
        (0..=steps).map(|k| lo + (hi - lo) * k as f64 / steps.max(1) as f64).map(|r| [r, smooth(misses, r, None).unwrap_or(0.0)]).collect();
    // A constant turns the whole picture, which nobody can see: keep the curve about zero.
    let mean = knots.iter().map(|k| k[1]).sum::<f64>() / knots.len() as f64;
    for k in &mut knots {
        // Rounded well below what can be seen, so a shared calibration stays short.
        k[0] = (k[0] * 100.0).round() / 100.0;
        k[1] = ((k[1] - mean) * 1000.0).round() / 1000.0;
    }
    Some(Fit { knots, rms_deg: corrected })
}

/// A correction read from a file or the library: radii rising, every value finite and small.
pub fn check(knots: &[[f64; 2]]) -> Result<(), String> {
    let sane = knots.len() <= MAX_KNOTS
        && knots.iter().all(|k| k[0].is_finite() && k[0] > 0.0 && k[1].is_finite() && k[1].abs() <= MAX_DEG)
        && knots.windows(2).all(|w| w[1][0] > w[0][0]);
    if sane { Ok(()) } else { Err("角度修正数据无效".into()) }
}

/// The correction at radius `r`, degrees: linear between knots, the end values beyond them.
pub fn at(knots: &[[f64; 2]], r: f64) -> f64 {
    match knots {
        [] => 0.0,
        [only] => only[1],
        _ => {
            let i = knots.partition_point(|k| k[0] <= r);
            if i == 0 {
                return knots[0][1];
            }
            if i == knots.len() {
                return knots[knots.len() - 1][1];
            }
            let (a, b) = (knots[i - 1], knots[i]);
            a[1] + (b[1] - a[1]) * (r - a[0]) / (b[0] - a[0])
        }
    }
}

/// One saved rung of a calibration: its LBA, the phase measured against the reference
/// (degrees, wrapped), and its standard error.
#[derive(Clone, Copy, Debug)]
pub struct SavedRung {
    pub lba: u32,
    pub phase_deg: f64,
    pub sigma_deg: f64,
}

/// Rebuilds the curve for a calibration made before corrections were kept, from the rungs
/// its record saved. The phases are wrapped, so each is unwrapped against the preset's own
/// prediction: fine for any preset that fits its rungs to well under half a turn.
pub fn from_saved(preset: &DiscGeometryPreset, rungs: &[SavedRung]) -> Option<Fit> {
    let spiral = Spiral::new(preset.spiral_params()).ok()?;
    let media = preset.media;
    let reference = media.align((preset.total_sectors as f64 * 0.49) as u32);
    let deg = |n: f64| spiral.theta_at_bit(n).to_degrees();
    let at_ref = deg(media.completion_bit(reference));
    let wrap = |d: f64| (d + 180.0).rem_euclid(360.0) - 180.0;
    let raw: Vec<(f64, f64, f64)> = rungs
        .iter()
        .map(|g| {
            let n = media.completion_bit(g.lba);
            (spiral.locate(n).0, wrap(g.phase_deg - (deg(n) - at_ref)), g.sigma_deg.max(1e-3))
        })
        .collect();
    // The reference's own offset, taken on the circle so a miss near ±180 cannot split it.
    let (s, c) = raw.iter().fold((0.0, 0.0), |(s, c), r| (s + r.1.to_radians().sin(), c + r.1.to_radians().cos()));
    let offset = s.atan2(c).to_degrees();
    let misses: Vec<Miss> = raw.iter().map(|&(r, d, sigma)| Miss { radius_mm: r, deg: wrap(d - offset), sigma_deg: sigma }).collect();
    if misses.iter().any(|m| m.deg.abs() > 30.0) {
        return None;
    }
    fit(&misses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ripple(r: f64) -> f64 {
        0.6 * (std::f64::consts::TAU * r / 7.0).sin()
    }

    fn rungs(f: impl Fn(f64) -> f64, noise: f64) -> Vec<Miss> {
        let mut rng = crate::rng::SplitMix64(7);
        (0..56)
            .map(|i| {
                let r = 25.3 + 31.6 * i as f64 / 55.0;
                Miss { radius_mm: r, deg: f(r) + noise * (rng.unit() - 0.5) * 3.4, sigma_deg: 0.2 }
            })
            .collect()
    }

    #[test]
    fn keeps_a_ripple_the_cubic_cannot_follow() {
        let fit = fit(&rungs(ripple, 0.2)).expect("a 0.6 degree ripple is worth keeping");
        let rs: Vec<f64> = (0..=60).map(|k| 26.0 + 30.0 * k as f64 / 60.0).collect();
        // The curve is free to sit at any constant; compare it about its mean.
        let d: Vec<f64> = rs.iter().map(|&r| at(&fit.knots, r) - ripple(r)).collect();
        let mean = d.iter().sum::<f64>() / d.len() as f64;
        let rms = (d.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / d.len() as f64).sqrt();
        // The ripple alone is 0.42 rms. The kernel flattens its peaks by about a quarter and
        // passes some rung noise, so about 0.16 is left.
        assert!(rms < 0.2, "{rms}");
        // The rung noise alone is about 0.2 rms, and leave-one-out cannot beat it.
        assert!(fit.rms_deg < 0.3, "{}", fit.rms_deg);
    }

    #[test]
    fn leaves_a_clean_disc_alone() {
        assert!(fit(&rungs(|_| 0.0, 0.2)).is_none());
    }

    /// The 56-rung run behind the reference preset, on CMC MAG. AM3: the cubic leaves 0.40°
    /// in ripples; the curve must keep them and leave about half.
    #[test]
    fn real_am3_run_keeps_its_ripples() {
        use crate::calib::solver::{completion_bit, fit_cubic, PhasePoint, CUBIC_LAMBDA};
        let Some(root) = crate::probe_root() else { return };
        let Ok(t) = std::fs::read_to_string(root.join("results/geo-disk8-20261106-211940/targets.csv")) else { return };
        let mut pts: Vec<PhasePoint> = t
            .lines()
            .skip(1)
            .map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                PhasePoint { lba: f[0].parse().unwrap(), n: f[1].parse().unwrap(), theta_deg: f[7].parse().unwrap(), sigma_deg: f[3].parse().unwrap() }
            })
            .collect();
        pts.sort_by(|a, b| a.n.total_cmp(&b.n));
        let p = crate::preset::reference_preset();
        let cubic = fit_cubic(&pts, completion_bit(1_124_544), p.inner_radius_mm, p.outer_radius_mm, 2_295_104, 38_688, 133.3e-6, CUBIC_LAMBDA).unwrap();
        let spiral = Spiral::new(cubic.params).unwrap();
        let misses: Vec<Miss> =
            pts.iter().zip(&cubic.residuals_deg).map(|(q, res)| Miss { radius_mm: spiral.locate(q.n).0, deg: -res, sigma_deg: q.sigma_deg }).collect();
        let fit = fit(&misses).expect("the AM3 ripples are kept");
        eprintln!("cubic {:.3} deg, with the curve {:.3} deg (leave-one-out)", cubic.rms_deg, fit.rms_deg);
        assert!(cubic.rms_deg > 0.35 && fit.rms_deg < 0.25, "{} {}", cubic.rms_deg, fit.rms_deg);
    }

    #[test]
    fn interpolates_and_holds_its_ends() {
        let k = [[30.0, 1.0], [40.0, 3.0]];
        assert_eq!(at(&k, 35.0), 2.0);
        assert_eq!(at(&k, 20.0), 1.0);
        assert_eq!(at(&k, 50.0), 3.0);
        assert_eq!(at(&[], 50.0), 0.0);
    }

    #[test]
    fn checks_corrections_from_elsewhere() {
        assert!(check(&[[30.0, 1.0], [40.0, 3.0]]).is_ok());
        assert!(check(&[]).is_ok());
        assert!(check(&[[40.0, 1.0], [30.0, 3.0]]).is_err(), "radii must rise");
        assert!(check(&[[30.0, 45.0]]).is_err(), "far too large");
        assert!(check(&[[30.0, f64::NAN]]).is_err());
    }
}
