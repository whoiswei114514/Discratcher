//! Calibration ladder: measure phases near the reference, then walk outward, each rung's
//! whole-turn count resolved from the model the previous rungs built.
//!
//! Rewritten in Rust from `geo.py` (GPL-3.0-or-later): the measurement flow, settling and
//! most thresholds follow it. Point selection and the cubic fit are our own.
//! - <https://github.com/Ashley-QwQ/disc-probe/blob/main/discprobe/geo.py>
//! - <https://github.com/NaiveTomcat/discprobe-macos/blob/main/discprobe/geo.py>

use super::rayleigh::{circular_stats, estimate_period, phase_deg, refine_period, CircularStats, PeriodFit};
use super::correction::Miss;
use super::solver::*;
use crate::drive::TimedDrive;
use crate::media::{LadderShape, Media};
use crate::preset::DiscGeometryPreset;
use crate::rng::SplitMix64;
use crate::spiral::Spiral;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MIN_COHERENCE: f64 = 0.98;
/// A model cannot pick a turn count if its prediction is this unsure.
const SAFE_SIGMA_DEG: f64 = 25.0;
/// The constant-pitch model misses a real disc by a degree or two.
const MODEL_FLOOR_DEG: f64 = 3.0;
const RETRIES: usize = 4;
/// Reads in one settling round; about 1.5 s.
const SETTLE_READS: usize = 16;
/// A cold start took three rounds on the GUD1N, so this leaves plenty of room.
const SETTLE_ROUNDS: usize = 30;
const SETTLED_COHERENCE: f64 = 0.99;
/// Two rounds this close mean the spindle stopped changing.
const PERIOD_TOLERANCE: f64 = 2e-3;
/// Fit rms above this many read-noise units is treated as a misfit.
const MISFIT_FACTOR: f64 = 2.5;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibRungEvent {
    pub rung_index: usize,
    pub total_rungs: usize,
    pub lba: u32,
    pub radius_mm: f64,
    pub phase_deg: f64,
    pub sigma_deg: f64,
    pub unwrapped_turns: i64,
    pub const_pitch_residual_deg: f64,
    pub cubic_pitch_residual_deg: Option<f64>,
    pub spindle_period_ms: f64,
    pub chi2_per_dof: f64,
}

#[derive(Clone, Debug)]
pub struct LadderConfig {
    pub max_targets: usize,
    pub reps: usize,
    pub range_pct: (f64, f64),
    pub seed: u64,
    pub media: Media,
    /// Sectors the calibration image holds, when known: a CD reports a few more than
    /// were written, and the next disc is carved to this size.
    pub image_sectors: Option<u32>,
}

impl Default for LadderConfig {
    fn default() -> Self {
        Self { max_targets: 56, reps: 40, range_pct: (0.02, 0.96), seed: 0x1234, media: Media::Dvd, image_sectors: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationResult {
    pub preset: DiscGeometryPreset,
    /// Final table sorted by radius, with both residuals filled in.
    pub rungs: Vec<CalibRungEvent>,
    pub constant_rms_deg: f64,
    pub cubic_rms_deg: f64,
    pub spindle_period_ms: f64,
    /// The fit stayed well above read noise: a rung may be a turn out. Do not carve with
    /// this geometry; re-measure.
    pub suspect: bool,
    /// The geometry is outside what this kind of disc can be; why, in words.
    pub spec_problem: Option<String>,
}

struct Session<'a> {
    drive: &'a mut dyn TimedDrive,
    cancel: &'a AtomicBool,
    rng: SplitMix64,
    period_ns: f64,
    total: u32,
    far_lba: u32,
    shape: LadderShape,
}

/// One measured target: wrapped phase relative to the reference.
pub struct Measurement {
    pub stats: CircularStats,
    pub period_ns: f64,
}

impl Session<'_> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("已取消".into())
        } else {
            Ok(())
        }
    }

    /// Reads finish a fixed whole number of turns apart, which would hide the phase, so
    /// every read starts after a random fraction of a turn.
    fn read(&mut self, lba: u32) -> Result<f64, String> {
        let wait = (self.rng.unit() * self.period_ns) as u64;
        self.drive.host_wait(wait);
        let fua = self.drive.supports_fua();
        if !fua {
            let far = if lba > self.total / 2 { self.far_lba / 4 } else { self.far_lba };
            self.drive.read_timed(far, false)?;
        }
        Ok(self.drive.read_timed(lba, fua)?.t_end_ns)
    }

    fn measure(&mut self, reference: u32, target: u32, reps: usize) -> Result<Measurement, String> {
        for _ in 0..RETRIES {
            self.check()?;
            let (mut refs, mut tgts) = (Vec::with_capacity(reps), Vec::with_capacity(reps));
            for _ in 0..reps {
                self.check()?;
                refs.push(self.read(reference)?);
                tgts.push(self.read(target)?);
            }
            let fit = refine_period(&refs, self.period_ns, 0.05);
            if fit.coherence < MIN_COHERENCE {
                self.settle(reference)?;
                continue;
            }
            self.period_ns = fit.period_ns;
            let phases: Vec<f64> = tgts.iter().map(|t| phase_deg(*t, &fit)).collect();
            return Ok(Measurement { stats: circular_stats(&phases), period_ns: fit.period_ns });
        }
        Err("这个位置读取不稳定，已跳过".into())
    }

    fn probe_period(&mut self, lba: u32) -> Result<PeriodFit, String> {
        let mut ts = Vec::with_capacity(SETTLE_READS);
        for _ in 0..SETTLE_READS {
            self.check()?;
            ts.push(self.read(lba)?);
        }
        Ok(estimate_period(&ts, self.shape.rpm.0, self.shape.rpm.1))
    }

    /// Whether the drive turns at another speed near the hub than at `mid_period_ns`, as
    /// a drive in CLV does. A probe that cannot read says no: only a cancel stops the run.
    fn is_clv(&mut self, mid_period_ns: f64, probe_lba: u32) -> Result<bool, String> {
        match self.probe_period(probe_lba) {
            Ok(fit) => Ok(fit.coherence < 0.90 || (fit.period_ns / mid_period_ns - 1.0).abs() > 0.05),
            Err(e) if e == "已取消" => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// Asks the drive to leave CLV, then waits for its new speed. The wait runs either way:
    /// a drive that did not reach CAV was still stopped and started again.
    fn wake_cav(&mut self, reference: u32, on_status: &mut dyn FnMut(&str)) -> Result<bool, String> {
        let woke = self.drive.wake_cav(self.shape.read_speed_kbps, self.total, self.cancel)?;
        on_status("等待光驱转速稳定");
        self.settle(reference)?;
        Ok(woke)
    }

    /// Waits for the spindle by reading, never by idling: the GUD1N slows down after
    /// 30–60 s without a read, so a quiet wait ends with the speed it was meant to avoid.
    fn settle(&mut self, lba: u32) -> Result<(), String> {
        // No period known yet: draw waits from one slowest-plausible turn.
        self.period_ns = self.shape.slowest_turn_ns;
        let mut previous: Option<f64> = None;
        for _ in 0..SETTLE_ROUNDS {
            let fit = self.probe_period(lba)?;
            if fit.coherence <= SETTLED_COHERENCE {
                previous = None;
                continue;
            }
            if previous.is_some_and(|p| (fit.period_ns / p - 1.0).abs() < PERIOD_TOLERANCE) {
                self.period_ns = fit.period_ns;
                return Ok(());
            }
            previous = Some(fit.period_ns);
        }
        Err("光驱转速一直不稳定，无法标定。请重试，或换一台光驱。".into())
    }
}

fn nominal_uv(media: Media) -> (f64, f64) {
    let s = media.ladder();
    (s.nominal_ri_mm / media.bit_mm(), s.nominal_pitch_mm / media.bit_mm())
}

fn priors(media: Media) -> (Prior, Prior) {
    let (u, v) = nominal_uv(media);
    let s = media.ladder();
    (Prior { value: u, sigma: s.sigma_ri_mm / media.bit_mm() }, Prior { value: v, sigma: s.sigma_pitch_mm / media.bit_mm() })
}

/// Sectors per turn at the reference on a nominal disc.
fn sectors_per_turn_near(media: Media, lba: u32) -> f64 {
    let (u, v) = nominal_uv(media);
    let n = media.completion_bit(lba);
    let r_bits = (u * u + v * n / PI).sqrt();
    2.0 * PI * r_bits / media.sector_bits() as f64
}

pub fn run_ladder(
    drive: &mut dyn TimedDrive,
    cfg: &LadderConfig,
    cancel: &AtomicBool,
    on_rung: &mut dyn FnMut(&CalibRungEvent),
    on_status: &mut dyn FnMut(&str),
) -> Result<CalibrationResult, String> {
    let media = cfg.media;
    let shape = media.ladder();
    let align = |lba: u32| media.align(lba);
    let completion_bit = |lba: u32| media.completion_bit(lba);
    let bit_mm = media.bit_mm();
    let capacity = drive.capacity()?;
    let total = cfg.image_sectors.map_or(capacity, |s| s.min(capacity));
    if total < shape.min_sectors {
        return Err(format!("这张光盘只有 {total} 个扇区，无法标定，先刻入校准镜像"));
    }
    let lo = align((total as f64 * cfg.range_pct.0) as u32);
    let hi = align((total as f64 * cfg.range_pct.1) as u32);
    let reference = align((total as f64 * 0.49) as u32);
    let n_ref = completion_bit(reference);

    on_status("等待光驱转速稳定");
    // Auto speed changes ruin the timing, so a refused speed has to be visible.
    if let Err(e) = drive.set_read_speed(shape.read_speed_kbps) {
        on_status(&format!("读速没有设上，测量可能不稳定：{e}"));
    }
    let mut s = Session { drive, cancel, rng: SplitMix64(cfg.seed), period_ns: 25e6, total, far_lba: align(total - 2048), shape: media.ladder() };
    for lba in [0, total / 4, total / 2, total / 2 + total / 4] {
        s.check()?;
        s.drive.read_timed(align(lba), false)?;
    }
    s.settle(reference)?;

    let inner_probe = align((total as f64 * 0.08) as u32).max(lo);
    let can_probe_clv = inner_probe.abs_diff(reference) >= total / 5;
    if can_probe_clv && s.is_clv(s.period_ns, inner_probe)? {
        on_status("检测到恒定线速度，正在切换至恒定转速模式");
        s.wake_cav(reference, on_status)?;
    }
    let mut cav_period_ns = s.period_ns;
    let mut cav_wakeups = 0usize;

    let turn = sectors_per_turn_near(media, reference);
    let near: Vec<u32> = shape
        .near_turns
        .iter()
        .map(|t| align((reference as f64 + t * turn).round() as u32 + media.block() / 2))
        .filter(|l| (lo..hi).contains(l) && l.abs_diff(reference) >= shape.near_min_sectors)
        .collect();

    let mut points: Vec<PhasePoint> = Vec::new();
    let mut rows: Vec<CalibRungEvent> = Vec::new();
    let (mut u, mut v) = nominal_uv(media);
    let n_grid = (cfg.max_targets * 2).max(40);
    let grid: Vec<u32> = (0..n_grid)
        .map(|i| align(lo + ((hi - media.block() - lo) as u64 * i as u64 / (n_grid as u64 - 1)) as u32))
        .collect();
    let mut model: Option<ConstFit> = None;
    let mut rejected: Vec<u32> = Vec::new();

    while rows.len() < cfg.max_targets {
        let lba = if rows.len() < near.len() {
            near[rows.len()]
        } else {
            let Some(l) = pick_next(&grid, &points, &rejected, model.as_ref(), reference, media) else { break };
            l
        };
        if rejected.is_empty() {
            on_status(&format!("第 {} / {} 阶", rows.len() + 1, cfg.max_targets));
        } else {
            on_status(&format!(
                "第 {} / {} 阶（已跳过 {} / {} 处）",
                rows.len() + 1,
                cfg.max_targets,
                rejected.len(),
                cfg.max_targets,
            ));
        }
        let m = match s.measure(reference, lba, cfg.reps) {
            Ok(m) => m,
            Err(e) if e == "已取消" => return Err(e),
            Err(e) => {
                if can_probe_clv && cav_wakeups < 2 {
                    let slipped = (s.period_ns / cav_period_ns - 1.0).abs() > 0.15
                        || s.is_clv(cav_period_ns, inner_probe)?;
                    if slipped {
                        cav_wakeups += 1;
                        on_status("光驱降速，正在重新切换恒定转速模式");
                        let woke = s.wake_cav(reference, on_status)?;
                        cav_period_ns = s.period_ns;
                        if woke {
                            continue;
                        }
                    }
                }
                on_status(&e);
                rejected.push(lba);
                if rejected.len() > cfg.max_targets {
                    return Err("被放弃的阶梯太多，光驱对这张光盘读取不稳定".into());
                }
                continue;
            }
        };
        let n = completion_bit(lba);
        let predicted = match &model {
            Some(f) => f.predict_deg(n) + local_correction(f, &points, n),
            None => theta_const_deg(n, u, v) - theta_const_deg(n_ref, u, v),
        };
        let turns = ((predicted - m.stats.mean_deg) / 360.0).round() as i64;
        let unwrapped = m.stats.mean_deg + 360.0 * turns as f64;
        let point = PhasePoint { lba, n, theta_deg: unwrapped, sigma_deg: m.stats.sigma_deg };

        // Trial fit: a point the model cannot absorb means the turn count is wrong, and
        // keeping it would poison every later rung.
        points.push(point);
        let enough = points.len() >= 8;
        let pri = if enough { None } else { Some(priors(media)) };
        let fit = fit_constant(&points, n_ref, (u, v), pri)?;
        let residual = fit.predict_deg(n) - unwrapped;
        if residual.abs() > 45.0 && points.len() > 4 {
            points.pop();
            rejected.push(lba);
            on_status("跳过一个不可靠的测量点");
            if rejected.len() > cfg.max_targets {
                return Err("被放弃的阶梯太多，光驱对这张光盘读取不稳定".into());
            }
            continue;
        }
        u = fit.u;
        v = fit.v;
        let radius_mm = bit_mm * (fit.u * fit.u + fit.v * n / PI).sqrt();
        let row = CalibRungEvent {
            rung_index: rows.len(),
            total_rungs: cfg.max_targets,
            lba,
            radius_mm,
            phase_deg: m.stats.mean_deg,
            sigma_deg: m.stats.sigma_deg,
            unwrapped_turns: turns,
            const_pitch_residual_deg: residual,
            cubic_pitch_residual_deg: None,
            spindle_period_ms: m.period_ns / 1e6,
            chi2_per_dof: fit.chi2_per_dof,
        };
        on_rung(&row);
        rows.push(row);
        model = Some(fit);
    }

    if points.len() < 12 {
        return Err(format!("只测到 {} 阶，不足以拟合", points.len()));
    }
    on_status("拟合三次轨距");
    let fin = finish_fit(&mut points, n_ref, (u, v), total, media)?;
    let (c, cubic) = (&fin.constant, &fin.cubic);
    let noise = fin.noise_deg;

    rows.sort_by(|a, b| a.radius_mm.total_cmp(&b.radius_mm));
    for (row, (p, res)) in rows.iter_mut().zip(points.iter().zip(&cubic.residuals_deg)) {
        row.const_pitch_residual_deg = c.predict_deg(p.n) - p.theta_deg;
        row.cubic_pitch_residual_deg = Some(*res);
    }
    let spiral = Spiral::new(cubic.params)?;
    let span = (rows[0].radius_mm, rows[rows.len() - 1].radius_mm);
    let p = cubic.params;
    // What the cubic leaves is kept when it is the disc's and not noise (`correction::fit`).
    let misses: Vec<Miss> = points
        .iter()
        .zip(&cubic.residuals_deg)
        .map(|(q, res)| Miss { radius_mm: spiral.locate(q.n).0, deg: -res, sigma_deg: q.sigma_deg })
        .collect();
    let correction = super::correction::fit(&misses);
    let preset = DiscGeometryPreset {
        id: String::new(),
        drive_model: String::new(),
        media_id: String::new(),
        stamper_code: String::new(),
        brand: String::new(),
        color: String::new(),
        burned_at: String::new(),
        media,
        along_track_frames: None,
        total_sectors: total,
        channel_bit_length_nm: bit_mm * 1e6,
        inner_radius_mm: p.ri,
        outer_radius_mm: p.ro,
        pitch_linear: p.c1,
        pitch_quadratic: p.c2,
        pitch_cubic: p.c3,
        base_pitch_um: spiral.p0 * 1000.0,
        rms_residual_deg: correction.as_ref().map_or(cubic.rms_deg, |f| f.rms_deg),
        measured_span_mm: span,
        created_at: String::new(),
        angle_correction: correction.map(|f| f.knots).unwrap_or_default(),
    };
    let suspect = is_suspect(cubic.rms_deg, noise);
    Ok(CalibrationResult {
        suspect,
        spec_problem: super::disc_check::spec_problem(&preset),
        preset,
        rungs: rows,
        constant_rms_deg: c.rms_deg,
        cubic_rms_deg: cubic.rms_deg,
        spindle_period_ms: s.period_ns / 1e6,
    })
}

pub fn is_suspect(rms_deg: f64, noise_deg: f64) -> bool {
    rms_deg > 3.0 * noise_deg.max(0.5)
}

pub struct FinalFit {
    pub constant: ConstFit,
    pub cubic: CubicFit,
    pub noise_deg: f64,
    pub turn_repairs: usize,
}

/// Fit the finished rung table. `points` are sorted here and may have turns repaired.
pub fn finish_fit(
    points: &mut Vec<PhasePoint>,
    n_ref: f64,
    init: (f64, f64),
    total: u32,
    media: Media,
) -> Result<FinalFit, String> {
    let (bit_mm, sector_bits) = (media.bit_mm(), media.sector_bits());
    points.sort_by(|a, b| a.n.total_cmp(&b.n));
    let c = fit_constant(points, n_ref, init, None)?;
    let ri = c.u * bit_mm;
    let bits = total as f64 * sector_bits as f64;
    let ro0 = bit_mm * (c.u * c.u + c.v * bits / PI).sqrt();
    let mut cubic = fit_cubic(points, n_ref, ri, ro0, total, sector_bits, bit_mm, CUBIC_LAMBDA)?;
    // Real rungs carry a little more than their floored standard error, so the bar sits
    // well clear of a healthy disc: only a plain misfit may move ri or touch a turn count.
    let noise = points.iter().map(|p| p.sigma_deg).sum::<f64>() / points.len() as f64;
    let bar = MISFIT_FACTOR * noise.max(0.25);
    let free = |pts: &[PhasePoint], from: &CubicFit| {
        fit_cubic_scan_ri(pts, n_ref, from.params.ri, from.params.ro, total, sector_bits, bit_mm, CUBIC_LAMBDA)
    };
    if cubic.rms_deg > bar {
        let f = free(points, &cubic)?;
        if f.rms_deg < cubic.rms_deg {
            cubic = f;
        }
    }
    // The fit absorbs a rung that is a full turn out and spreads the error over its
    // neighbours, so the culprit need not even be the largest residual. Try the worst few
    // rungs one turn either way and keep what helps most.
    let mut turn_repairs = 0;
    for _ in 0..8 {
        if cubic.rms_deg <= bar {
            break;
        }
        let mut order: Vec<usize> = (0..points.len()).collect();
        order.sort_by(|a, b| cubic.residuals_deg[*b].abs().total_cmp(&cubic.residuals_deg[*a].abs()));
        let mut best: Option<(usize, f64, CubicFit)> = None;
        for &i in order.iter().take(6) {
            for k in [360.0, -360.0] {
                let mut trial = points.clone();
                trial[i].theta_deg += k;
                let f = free(&trial, &cubic)?;
                if f.rms_deg < 0.7 * cubic.rms_deg && best.as_ref().map_or(true, |b| f.rms_deg < b.2.rms_deg) {
                    best = Some((i, k, f));
                }
            }
        }
        let Some((i, k, f)) = best else { break };
        points[i].theta_deg += k;
        turn_repairs += 1;
        cubic = f;
    }
    Ok(FinalFit { constant: c, cubic, noise_deg: noise, turn_repairs })
}

/// What the constant-pitch model is getting wrong near `n`, read off the two closest
/// rungs. The misfit curve is smooth, so this stays good where the fit itself has drifted
/// by more than half a turn, which is what would miscount a rung on a curved disc.
fn local_correction(fit: &ConstFit, points: &[PhasePoint], n: f64) -> f64 {
    if points.len() < 12 {
        return 0.0;
    }
    let miss = |p: &PhasePoint| p.theta_deg - fit.predict_deg(p.n);
    let left = points.iter().filter(|p| p.n <= n).max_by(|a, b| a.n.total_cmp(&b.n));
    let right = points.iter().filter(|p| p.n >= n).min_by(|a, b| a.n.total_cmp(&b.n));
    let line = |a: &PhasePoint, b: &PhasePoint| miss(a) + (miss(b) - miss(a)) * (n - a.n) / (b.n - a.n);
    match (left, right) {
        (Some(a), Some(b)) if a.n != b.n => line(a, b),
        (Some(a), Some(_)) => miss(a),
        (Some(a), None) | (None, Some(a)) => {
            // Extrapolating: only trust a slope over a baseline as long as the step, or
            // the noise of two close rungs gets multiplied.
            let reach = (n - a.n).abs();
            let side = if n > a.n { -1.0 } else { 1.0 };
            points
                .iter()
                .filter(|p| (p.n - a.n) * side >= reach)
                .min_by(|x, y| (x.n - a.n).abs().total_cmp(&(y.n - a.n).abs()))
                .map_or_else(|| miss(a), |b| line(a, b))
        }
        (None, None) => 0.0,
    }
}

/// Farthest candidate the model can still count turns to; once the whole span is safe,
/// fill the widest remaining gap so rungs end up evenly spread.
fn pick_next(
    grid: &[u32],
    points: &[PhasePoint],
    rejected: &[u32],
    model: Option<&ConstFit>,
    reference: u32,
    media: Media,
) -> Option<u32> {
    let spacing = media.ladder().min_spacing_sectors;
    let model = model?;
    let free: Vec<u32> = grid
        .iter()
        .copied()
        .filter(|l| {
            points.iter().all(|p| p.lba.abs_diff(*l) >= spacing) && !rejected.contains(l)
        })
        .collect();
    let scale = model.chi2_per_dof.sqrt().max(1.0);
    let sigma = |l: u32| model.predict_sigma_deg(media.completion_bit(l)) * scale + MODEL_FLOOR_DEG;
    // Walk into uncertain territory from its edge, in steps that double as the coverage
    // grows, rather than saving the hardest region for one long jump at the end.
    let nearest = |l: u32| points.iter().map(|p| p.lba.abs_diff(l)).min().unwrap_or(u32::MAX);
    let unsure = free.iter().copied().filter(|l| sigma(*l) > SAFE_SIGMA_DEG).min_by_key(|l| nearest(*l));
    if let Some(edge) = unsure {
        let side = |l: u32| (l > reference) == (edge > reference);
        let reach = points.iter().filter(|p| side(p.lba)).map(|p| p.lba.abs_diff(reference)).max().unwrap_or(0);
        let step = nearest(edge).max(reach / 3);
        let target = free
            .iter()
            .copied()
            .filter(|l| side(*l) && l.abs_diff(reference) > reach && l.abs_diff(reference) <= reach + step)
            .max_by_key(|l| l.abs_diff(reference));
        return target.or(Some(edge));
    }
    free.into_iter().max_by_key(|l| points.iter().map(|p| p.lba.abs_diff(*l)).min().unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::sim::SimDrive;
    use crate::preset::reference_preset;
    use crate::spiral::SpiralParams;

    fn run(mut d: SimDrive) -> Result<(CalibrationResult, Spiral), String> {
        let truth = Spiral::new(reference_preset().spiral_params()).unwrap();
        let cfg = LadderConfig::default();
        let r = run_ladder(&mut d, &cfg, &AtomicBool::new(false), &mut |_| {}, &mut |_| {})?;
        Ok((r, truth))
    }

    /// Error of a recovered geometry against the true one, as angle relative to the
    /// reference over the measured span. That is what decides whether lines stay straight.
    fn worst_error(truth: &Spiral, m: &Spiral) -> f64 {
        let bits = truth.total_bits();
        let nref = completion_bit(1_124_592);
        let (a, b) = (truth.theta_at_bit(nref), m.theta_at_bit(nref));
        (0..=300)
            .map(|k| {
                let n = bits * (0.02 + 0.94 * k as f64 / 300.0);
                ((m.theta_at_bit(n) - b) - (truth.theta_at_bit(n) - a)).to_degrees().abs()
            })
            .fold(0.0, f64::max)
    }

    /// A disc whose pitch ripples about 7 mm apart, as CMC MAG. AM3 does: the cubic alone
    /// misses by the ripple, the kept correction must take most of it out.
    #[test]
    fn keeps_pitch_ripples_the_cubic_cannot_follow() {
        let ripple = |r: f64| 0.6 * (std::f64::consts::TAU * r / 7.0).sin();
        let params = reference_preset().spiral_params();
        let truth = Spiral::new(params).unwrap().corrected(ripple);
        let mut d = SimDrive::new(params, 7).rippled(ripple);
        let r = run_ladder(&mut d, &LadderConfig::default(), &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
        assert!(!r.suspect);
        assert!(!r.preset.angle_correction.is_empty(), "the ripple is kept");
        let cubic = worst_error(&truth, &Spiral::new(r.preset.spiral_params()).unwrap());
        let kept = worst_error(&truth, &r.preset.spiral().unwrap());
        eprintln!("worst angle error: cubic {cubic:.3} deg, with the correction {kept:.3} deg");
        assert!(kept < 0.6 * cubic, "{kept} vs {cubic}");
    }

    /// A disc the cubic fits keeps no correction: nothing is added that the rungs do not show.
    #[test]
    fn a_smooth_disc_keeps_no_correction() {
        let (r, _) = run(SimDrive::new(reference_preset().spiral_params(), 7)).unwrap();
        assert!(r.preset.angle_correction.is_empty());
    }

    #[test]
    fn recovers_geometry_on_simulated_disc() {
        let d = SimDrive::new(reference_preset().spiral_params(), 7);
        let (r, truth) = run(d).unwrap();
        assert_eq!(r.rungs.len(), 56);
        let span = r.preset.measured_span_mm;
        assert!(span.0 < 26.0 && span.1 > 56.0, "{span:?}");
        let err = worst_error(&truth, &r.preset.spiral().unwrap());
        eprintln!("rms {:.3}, worst {:.3} deg, period {:.3}", r.cubic_rms_deg, err, r.spindle_period_ms);
        assert!(r.cubic_rms_deg < 0.5, "{}", r.cubic_rms_deg);
        assert!(err < 1.0, "{err}");
        assert!((r.spindle_period_ms - 25.474).abs() < 0.01);
    }

    #[test]
    fn recovers_geometry_on_simulated_mini_dvd() {
        let p = SpiralParams {
            total_sectors: 713_936,
            sector_bits: 38_688,
            bit_mm: 133.3e-6,
            ri: 24.12,
            ro: 38.06,
            c1: 0.0,
            c2: 1e-4,
            c3: 0.0,
        };
        let truth = Spiral::new(p).unwrap();
        let mut d = SimDrive::new(p, 19);
        let cfg = LadderConfig::default();
        let r = run_ladder(&mut d, &cfg, &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(r.preset.total_sectors, 713_936);
        assert!(!r.suspect && r.spec_problem.is_none(), "{:?}", r.spec_problem);
        assert_eq!(r.rungs.len(), 56);
        let span = r.preset.measured_span_mm;
        assert!(span.0 < 25.5 && span.1 > 37.0, "{span:?}");
        let fitted = Spiral::new(r.preset.spiral_params()).unwrap();
        let nref = completion_bit(Media::Dvd.align((713_936f64 * 0.49) as u32));
        let (a, b) = (truth.theta_at_bit(nref), fitted.theta_at_bit(nref));
        let err = (0..=300)
            .map(|k| {
                let n = truth.total_bits() * (0.02 + 0.94 * k as f64 / 300.0);
                ((fitted.theta_at_bit(n) - b) - (truth.theta_at_bit(n) - a)).to_degrees().abs()
            })
            .fold(0.0, f64::max);
        eprintln!("mini dvd: rms {:.3}, worst {err:.3} deg, ro {:.4}", r.cubic_rms_deg, r.preset.outer_radius_mm);
        assert!(r.cubic_rms_deg < 0.5, "{}", r.cubic_rms_deg);
        assert!(err < 1.0, "{err}");
    }

    /// Unwrapping is the fragile step: a wrong prior must not silently miscount turns.
    #[test]
    fn survives_discs_far_from_nominal() {
        // Up to about twice the measured curvature. At three times a sweep of seeds got
        // 2 of 24 right, and 6 of the misses were a whole turn off with a clean-looking
        // fit: a turn error spread over the outer rungs fits as curvature, so no residual
        // test catches it.
        for (seed, ri, ro, c2) in [(1, 23.95, 58.4, 0.0), (2, 24.25, 57.7, 2e-4), (3, 24.05, 58.1, -2e-4)] {
            let p = SpiralParams { total_sectors: 2_295_104, sector_bits: 38_688, bit_mm: 133.3e-6, ri, ro, c1: 0.0, c2, c3: 0.0 };
            let (r, _) = run(SimDrive::new(p, seed)).unwrap();
            let truth = Spiral::new(p).unwrap();
            let err = worst_error(&truth, &r.preset.spiral().unwrap());
            eprintln!("seed {seed}: worst {err:.3} deg, rms {:.3}", r.cubic_rms_deg);
            assert!(err < 1.5, "seed {seed}: {err}");
        }
    }

    #[test]
    fn works_without_fua_via_distant_eviction() {
        let mut d = SimDrive::new(reference_preset().spiral_params(), 11);
        d.fua = false;
        let (r, truth) = run(d).unwrap();
        assert!(worst_error(&truth, &r.preset.spiral().unwrap()) < 1.0);
    }

    /// Hardware will run this code path, so it must leave a healthy real disc alone: the
    /// measured table may not move ri, repair a turn or read as suspect.
    #[test]
    fn finishing_stage_leaves_real_run_alone() {
        let Some(root) = crate::probe_root() else { return };
        let Ok(t) = std::fs::read_to_string(root.join("results/geo-disk8-20261106-211940/targets.csv")) else { return };
        let mut pts: Vec<PhasePoint> = t
            .lines()
            .skip(1)
            .map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                PhasePoint {
                    lba: f[0].parse().unwrap(),
                    n: f[1].parse().unwrap(),
                    theta_deg: f[7].parse().unwrap(),
                    sigma_deg: f[3].parse().unwrap(),
                }
            })
            .collect();
        let n_ref = completion_bit(1_124_544);
        let f = finish_fit(&mut pts, n_ref, (24.17 / 133.3e-6, 0.734e-3 / 133.3e-6), 2_295_104, Media::Dvd).unwrap();
        eprintln!("noise {:.3}, rms {:.3}, repairs {}, ri {:.6}", f.noise_deg, f.cubic.rms_deg, f.turn_repairs, f.cubic.params.ri);
        assert_eq!(f.turn_repairs, 0);
        assert!((f.cubic.params.ri - 24.173325).abs() < 1e-5, "{}", f.cubic.params.ri);
        assert!(!is_suspect(f.cubic.rms_deg, f.noise_deg));
        let truth = Spiral::new(reference_preset().spiral_params()).unwrap();
        let err = worst_error(&truth, &Spiral::new(f.cubic.params).unwrap());
        eprintln!("worst angle error to golden {err:.3}");
        assert!(err < 0.1, "{err}");
    }

    /// A CD, read by a drive that reports 206 frames late. The ladder must recover the
    /// angle map of where reads really end, which is the true spiral that far along.
    #[test]
    fn recovers_cd_geometry_and_cannot_see_the_late_frames() {
        let truth_preset = crate::preset::cd_test_preset();
        let truth = Spiral::new(truth_preset.spiral_params()).unwrap();
        for (seed, late) in [(5u64, 0.0), (6, 206.0)] {
            let mut d = SimDrive::new(truth_preset.spiral_params(), seed);
            d.late_frames = late;
            let cfg = LadderConfig { max_targets: 36, reps: 32, media: Media::Cd, image_sectors: Some(359_779), ..Default::default() };
            let r = run_ladder(&mut d, &cfg, &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
            assert_eq!((r.preset.media, r.preset.total_sectors), (Media::Cd, 359_779));
            assert!(!r.suspect && r.spec_problem.is_none(), "{:?}", r.spec_problem);
            assert!((r.spindle_period_ms - 48.34).abs() < 0.02, "{}", r.spindle_period_ms);
            let fitted = Spiral::new(r.preset.spiral_params()).unwrap();
            let shift = late * 588.0;
            let n_ref = Media::Cd.completion_bit(176_291);
            let worst = (0..=200)
                .map(|k| {
                    let n = truth.total_bits() * (0.03 + 0.92 * k as f64 / 200.0);
                    let want = truth.theta_at_bit(n + shift) - truth.theta_at_bit(n_ref + shift);
                    ((fitted.theta_at_bit(n) - fitted.theta_at_bit(n_ref)) - want).to_degrees().abs()
                })
                .fold(0.0, f64::max);
            eprintln!("cd late {late}: rms {:.3}, worst {worst:.3} deg, ri {:.4}, pitch {:.4}", r.cubic_rms_deg, r.preset.inner_radius_mm, r.preset.base_pitch_um);
            assert!(worst < 1.5, "late {late}: {worst}");
            assert!((r.preset.base_pitch_um - 1.5003).abs() < 0.003, "{}", r.preset.base_pitch_um);
        }
    }

    #[test]
    fn cancels_promptly() {
        let mut d = SimDrive::new(reference_preset().spiral_params(), 1);
        let cfg = LadderConfig::default();
        let e = run_ladder(&mut d, &cfg, &AtomicBool::new(true), &mut |_| {}, &mut |_| {}).unwrap_err();
        assert_eq!(e, "已取消");
    }

    struct ClvUntilWakeDrive {
        inner: SimDrive,
        spiral: Spiral,
        r_mid: f64,
        clv_until_wake: bool,
        wake_calls: usize,
    }

    impl ClvUntilWakeDrive {
        fn new(seed: u64, clv_until_wake: bool) -> Self {
            let params = reference_preset().spiral_params();
            let spiral = Spiral::new(params).unwrap();
            let ref_lba = Media::Dvd.align((params.total_sectors as f64 * 0.49) as u32);
            let (r_mid, _) = spiral.locate(Media::Dvd.completion_bit(ref_lba));
            Self {
                inner: SimDrive::new(params, seed),
                spiral,
                r_mid,
                clv_until_wake,
                wake_calls: 0,
            }
        }
    }

    impl TimedDrive for ClvUntilWakeDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            if self.clv_until_wake && self.wake_calls == 0 {
                let (r, _) = self.spiral.locate(Media::Dvd.completion_bit(lba));
                self.inner.period_ns = 39.39e6 * (r / self.r_mid);
            }
            self.inner.read_timed(lba, fua)
        }
        fn capacity(&mut self) -> Result<u32, String> {
            self.inner.capacity()
        }
        fn read_sector(&mut self, lba: u32, buf: &mut [u8; 2048]) -> Result<(), String> {
            self.inner.read_sector(lba, buf)
        }
        fn supports_fua(&self) -> bool {
            self.inner.supports_fua()
        }
        fn set_read_speed(&mut self, kbps: u16) -> Result<(), String> {
            self.inner.set_read_speed(kbps)
        }
        fn wake_cav(&mut self, _target_kbps: u16, _total_sectors: u32, _cancel: &AtomicBool) -> Result<bool, String> {
            self.wake_calls += 1;
            self.inner.period_ns = 25.44e6;
            Ok(true)
        }
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns);
        }
    }

    #[test]
    fn recovers_from_clv_cold_start_via_wake_cav() {
        let mut d = ClvUntilWakeDrive::new(23, true);
        let cfg = LadderConfig::default();
        let r = run_ladder(&mut d, &cfg, &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(d.wake_calls, 1);
        assert_eq!(r.rungs.len(), 56);
        assert!(!r.suspect && r.spec_problem.is_none(), "{:?}", r.spec_problem);
        assert!(r.cubic_rms_deg < 0.5, "{}", r.cubic_rms_deg);
        let truth = Spiral::new(reference_preset().spiral_params()).unwrap();
        assert!(worst_error(&truth, &r.preset.spiral().unwrap()) < 1.0);
        assert!((r.spindle_period_ms - 25.44).abs() < 0.02, "{}", r.spindle_period_ms);
    }

    #[test]
    fn cav_drive_does_not_trigger_wake_cav() {
        let mut d = ClvUntilWakeDrive::new(23, false);
        let cfg = LadderConfig::default();
        let r = run_ladder(&mut d, &cfg, &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(d.wake_calls, 0);
        assert_eq!(r.rungs.len(), 56);
    }
}
