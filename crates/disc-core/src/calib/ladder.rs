//! Calibration ladder: measure phases near the reference, then walk outward, each rung's
//! whole-turn count resolved from the model the previous rungs built. The timing and
//! spindle behavior follow the approaches credited in NOTICE; point selection and the
//! cubic fit are this project's own.

use super::rayleigh::{circular_stats, corrected_phases, estimate_period, refine_period, CircularStats, PeriodFit};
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

/// A circular phase distribution whose scatter is σ radians has resultant
/// coherence exp(-σ²/2). Deriving the floor from a scatter budget keeps it tied
/// to how much phase noise the drive can carry rather than a fixed number.
fn coherence_for_scatter(scatter_deg: f64) -> f64 {
    let sigma = scatter_deg.to_radians();
    (-0.5 * sigma * sigma).exp()
}

/// Settling compares 16-read rounds; around 18° of circular scatter still lets
/// the mean phase be useful, while more means the spindle has not settled.
const SETTLE_SCATTER_BUDGET_DEG: f64 = 18.0;
/// One measurement block is slightly larger and may carry about 21° of scatter.
const BLOCK_SCATTER_BUDGET_DEG: f64 = 21.0;
/// The block's phase standard deviation may not exceed this multiple of its
/// scatter budget: beyond it the block is too smeared to place a rung.
const BLOCK_SPREAD_LIMIT_FACTOR: f64 = 1.4;

fn settle_coherence_floor() -> f64 {
    coherence_for_scatter(SETTLE_SCATTER_BUDGET_DEG)
}

fn block_coherence_floor() -> f64 {
    coherence_for_scatter(BLOCK_SCATTER_BUDGET_DEG)
}

fn block_spread_ceiling_deg() -> f64 {
    BLOCK_SPREAD_LIMIT_FACTOR * BLOCK_SCATTER_BUDGET_DEG
}

/// Two settled rounds, or a block period and the settled one, may differ by
/// 0.25%: well above timing jitter, tight enough to catch a still-slewing spindle.
const PERIOD_AGREE_FRACTION: f64 = 2.5e-3;
/// Reference fitting searches only a narrow band around the settled period;
/// leaving the band means the spindle moved and has to be settled again.
const PERIOD_SEARCH_FRACTION: f64 = 0.025;
/// A model cannot pick a turn count if its prediction is this unsure.
const SAFE_SIGMA_DEG: f64 = 25.0;
/// The constant-pitch model misses a real disc by a degree or two.
const MODEL_FLOOR_DEG: f64 = 3.0;
/// One measurement position gets an initial try and one retry after settling.
const MEASURE_ATTEMPTS: usize = 2;
/// Reads in one settling round; about 1.5 s.
const SETTLE_READS: usize = 16;
/// A time/patience budget: 20 rounds is roughly half a minute of probing before
/// the drive is declared unable to hold a speed.
const SETTLE_ROUNDS: usize = 20;
/// Failed reads in a row that mean a read burst rather than a one-off error.
const READ_FAILURE_STREAK: usize = 4;
/// Failed reads tolerated while filling one sampling block.
const READ_FAILURE_TOTAL: usize = 8;
/// Fewer usable samples than this make a block too thin to trust.
const MIN_BLOCK_SAMPLES: usize = 8;
/// A common host scheduler tick; a fitted period locked to it or a small
/// integer multiple is more likely timer aliasing than spindle rotation.
const HOST_TICK_HZ: f64 = 64.0;
const HOST_TICK_MAX_MULTIPLE: usize = 4;
const HOST_TICK_MATCH_FRACTION: f64 = 0.005;
/// Slack around the nominal radius ratio when separating constant-linear-speed
/// from constant-angular-speed spindles.
const SPEED_PROFILE_SLACK: f64 = 0.04;
/// Fit rms above this many read-noise units is treated as a misfit.
const MISFIT_FACTOR: f64 = 2.5;
/// Positions in a row that cannot be measured before the run stops: each costs about
/// half a minute, and a drive that could not measure once spent 40 minutes skipping
/// every rung before saying so (issue #100).
const GIVE_UP_AFTER_FAILURES: usize = 8;

fn host_tick_artifact(period_ns: f64) -> bool {
    if !(period_ns > 0.0) {
        return false;
    }
    let tick_ns = 1e9 / HOST_TICK_HZ;
    (1..=HOST_TICK_MAX_MULTIPLE).any(|k| {
        let target = tick_ns * k as f64;
        (period_ns / target - 1.0).abs() < HOST_TICK_MATCH_FRACTION
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockIssue {
    HostTick,
    LowCoherence,
    PeriodDrift,
    PhaseScatter,
    FewSamples,
}

impl BlockIssue {
    fn reason(self) -> &'static str {
        match self {
            Self::HostTick => "周期接近主机调度节拍",
            Self::LowCoherence => "参考周期相干度不足",
            Self::PeriodDrift => "周期偏离稳定值过多",
            Self::PhaseScatter => "目标相位散布过大",
            Self::FewSamples => "有效样本不足",
        }
    }
}

/// Why a measurement block is not fit to place a rung, if anything is wrong.
fn block_issue(fit: &PeriodFit, reference_period_ns: f64, stats: &CircularStats, min_samples: usize) -> Option<BlockIssue> {
    if host_tick_artifact(fit.period_ns) {
        Some(BlockIssue::HostTick)
    } else if fit.coherence < block_coherence_floor() {
        Some(BlockIssue::LowCoherence)
    } else if reference_period_ns <= 0.0 || (fit.period_ns / reference_period_ns - 1.0).abs() > PERIOD_AGREE_FRACTION {
        Some(BlockIssue::PeriodDrift)
    } else if stats.std_deg > block_spread_ceiling_deg() {
        Some(BlockIssue::PhaseScatter)
    } else if fit.used_reads < min_samples || stats.used < min_samples {
        Some(BlockIssue::FewSamples)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpeedProfile {
    ConstantAngular,
    ConstantLinear,
    Uncertain,
}

/// Compare the measured probe/reference period ratio with the ratio a spindle
/// at constant linear speed would show at the nominal spiral radii. A spindle
/// at constant angular speed keeps period 1; anything between stays uncertain.
fn classify_speed_profile(
    probe_period_ns: f64,
    reference_period_ns: f64,
    probe_radius_mm: f64,
    reference_radius_mm: f64,
) -> SpeedProfile {
    if !(probe_period_ns > 0.0 && reference_period_ns > 0.0 && probe_radius_mm > 0.0 && reference_radius_mm > 0.0) {
        return SpeedProfile::Uncertain;
    }
    let observed = probe_period_ns / reference_period_ns;
    let linear_ratio = probe_radius_mm / reference_radius_mm;
    let looks_angular = (observed - 1.0).abs() <= SPEED_PROFILE_SLACK;
    let looks_linear = (linear_ratio - 1.0).abs() > SPEED_PROFILE_SLACK
        && (observed / linear_ratio - 1.0).abs() <= SPEED_PROFILE_SLACK;
    match (looks_linear, looks_angular) {
        (true, false) => SpeedProfile::ConstantLinear,
        (false, true) => SpeedProfile::ConstantAngular,
        _ => SpeedProfile::Uncertain,
    }
}

#[derive(Default)]
struct ReadFailures {
    streak: usize,
    total: usize,
}

impl ReadFailures {
    fn succeeded(&mut self) {
        self.streak = 0;
    }

    fn failed(&mut self, context: &str, why: &str) -> Result<(), String> {
        self.streak += 1;
        self.total += 1;
        if self.streak >= READ_FAILURE_STREAK || self.total >= READ_FAILURE_TOTAL {
            return Err(format!("{context}时读取失败（连续 {} 次，累计 {} 次）：{why}", self.streak, self.total));
        }
        Ok(())
    }
}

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalibDiagKind {
    #[default]
    Start,
    ReadSpeed,
    SettleRound,
    SettleDone,
    SettleFailed,
    MeasureRetry,
    MeasureFailed,
    RungRejected,
    PointRejected,
    GiveUp,
    ClvProbe,
    WakeCavAttempt,
    WakeCavResult,
    Done,
    Failed,
}

/// One diagnostic step during calibration, for an issue report. Only the fields relevant
/// to `kind` are filled in; the rest are omitted from the JSON.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibDiagEvent {
    pub kind: CalibDiagKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_sectors: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_sectors: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_sectors: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_targets: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reps: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_pct: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lba: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coherence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_period_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_period_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid_period_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_reads: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_reads: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kbps: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woke: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clv: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failures_in_a_row: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clv_seen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rung_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rms_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constant_rms_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spindle_period_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CalibDiagEvent {
    fn new(kind: CalibDiagKind) -> Self {
        Self { kind, ..Default::default() }
    }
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
    diag: &'a mut dyn FnMut(&CalibDiagEvent),
    rng: SplitMix64,
    period_ns: f64,
    total: u32,
    far_lba: u32,
    media: Media,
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

    fn emit(&mut self, event: CalibDiagEvent) {
        (self.diag)(&event);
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

    /// One sampling read that tolerates an isolated drive error: a failed read is
    /// counted and dropped, cancellation is returned at once, and only a sustained
    /// burst ends the block with a readable error. A successful read does not clear
    /// the streak until the caller counts it as a useful sample.
    fn sampled_read(&mut self, lba: u32, failures: &mut ReadFailures, context: &str) -> Result<Option<f64>, String> {
        self.check()?;
        match self.read(lba) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e == "已取消" => Err(e),
            Err(e) => {
                failures.failed(context, &e)?;
                Ok(None)
            }
        }
    }

    fn measure(&mut self, reference: u32, target: u32, reps: usize) -> Result<Measurement, String> {
        let mut last_coherence = None;
        let mut last_fit_period_ns = None;
        let mut last_ref_period_ns = self.period_ns;
        let mut last_used_reads = None;
        let mut last_total_reads = None;
        for attempt in 1..=MEASURE_ATTEMPTS {
            self.check()?;
            let ref_period_ns = self.period_ns;
            last_ref_period_ns = ref_period_ns;
            let (mut refs, mut tgts) = (Vec::with_capacity(reps), Vec::with_capacity(reps));
            let mut failures = ReadFailures::default();
            let mut read_error = None;
            while refs.len() < reps {
                let r = match self.sampled_read(reference, &mut failures, "测量参考位置") {
                    Ok(Some(t)) => t,
                    Ok(None) => continue,
                    Err(e) => {
                        read_error = Some(e);
                        break;
                    }
                };
                let t = match self.sampled_read(target, &mut failures, "测量目标位置") {
                    Ok(Some(t)) => t,
                    Ok(None) => continue,
                    Err(e) => {
                        read_error = Some(e);
                        break;
                    }
                };
                refs.push(r);
                tgts.push(t);
                failures.succeeded();
            }
            if let Some(e) = read_error {
                let mut ev = CalibDiagEvent::new(CalibDiagKind::MeasureFailed);
                ev.lba = Some(target);
                ev.attempt = Some(attempt);
                ev.coherence = last_coherence;
                ev.period_ms = last_fit_period_ns.map(|p| p / 1e6);
                ev.ref_period_ms = Some(ref_period_ns / 1e6);
                ev.settled_period_ms = Some(self.period_ns / 1e6);
                ev.total_reads = Some(refs.len());
                ev.error = Some(e.clone());
                self.emit(ev);
                return Err(e);
            }
            let fit = refine_period(&refs, ref_period_ns, PERIOD_SEARCH_FRACTION);
            let phases = corrected_phases(&refs, &tgts, &fit);
            let stats = circular_stats(&phases);
            last_coherence = Some(fit.coherence);
            last_fit_period_ns = Some(fit.period_ns);
            last_used_reads = Some(fit.used_reads);
            last_total_reads = Some(refs.len());
            if let Some(issue) = block_issue(&fit, ref_period_ns, &stats, MIN_BLOCK_SAMPLES.min(reps)) {
                if attempt < MEASURE_ATTEMPTS {
                    self.settle(reference)?;
                }
                let mut ev = CalibDiagEvent::new(CalibDiagKind::MeasureRetry);
                ev.lba = Some(target);
                ev.attempt = Some(attempt);
                ev.coherence = Some(fit.coherence);
                ev.period_ms = Some(fit.period_ns / 1e6);
                ev.ref_period_ms = Some(ref_period_ns / 1e6);
                ev.settled_period_ms = Some(self.period_ns / 1e6);
                ev.drift_ms = Some((fit.period_ns - ref_period_ns).abs() / 1e6);
                ev.drift_pct = Some((fit.period_ns / ref_period_ns - 1.0) * 100.0);
                ev.used_reads = Some(fit.used_reads);
                ev.total_reads = Some(refs.len());
                ev.error = Some(issue.reason().into());
                self.emit(ev);
                continue;
            }
            self.period_ns = fit.period_ns;
            return Ok(Measurement { stats, period_ns: fit.period_ns });
        }
        let error = "该位置读取不稳定，已跳过".to_string();
        let mut ev = CalibDiagEvent::new(CalibDiagKind::MeasureFailed);
        ev.lba = Some(target);
        ev.attempt = Some(MEASURE_ATTEMPTS);
        ev.coherence = last_coherence;
        ev.period_ms = last_fit_period_ns.map(|p| p / 1e6);
        ev.ref_period_ms = Some(last_ref_period_ns / 1e6);
        ev.settled_period_ms = Some(self.period_ns / 1e6);
        ev.used_reads = last_used_reads;
        ev.total_reads = last_total_reads;
        ev.error = Some(error.clone());
        self.emit(ev);
        Err(error)
    }

    fn probe_period(&mut self, lba: u32) -> Result<PeriodFit, String> {
        let mut ts = Vec::with_capacity(SETTLE_READS);
        let mut failures = ReadFailures::default();
        while ts.len() < SETTLE_READS {
            if let Some(t) = self.sampled_read(lba, &mut failures, "探测转速")? {
                ts.push(t);
                failures.succeeded();
            }
        }
        let fit = estimate_period(&ts, self.shape.rpm.0, self.shape.rpm.1);
        if fit.coherence >= settle_coherence_floor() && host_tick_artifact(fit.period_ns) {
            return Err(format!(
                "探测到的周期 {:.2} ms 接近主机 64 Hz 调度节拍，判定为计时伪影",
                fit.period_ns / 1e6
            ));
        }
        Ok(fit)
    }

    /// How the spindle turns near the hub compared with `reference_period_ns`. Low
    /// coherence or a failed probe is uncertain and never wakes the drive; only a
    /// clear match to constant linear speed does.
    fn detect_speed_profile(&mut self, reference: u32, reference_period_ns: f64, probe_lba: u32) -> Result<SpeedProfile, String> {
        match self.probe_period(probe_lba) {
            Ok(fit) => {
                let (profile, reason) = if fit.coherence < settle_coherence_floor() {
                    (SpeedProfile::Uncertain, Some(format!("探测相干度 {:.3} 不足，无法判断转速模式", fit.coherence)))
                } else {
                    let probe_radius = nominal_radius_mm(self.media, probe_lba);
                    let reference_radius = nominal_radius_mm(self.media, reference);
                    let profile = classify_speed_profile(fit.period_ns, reference_period_ns, probe_radius, reference_radius);
                    let reason = match profile {
                        SpeedProfile::Uncertain => Some("探测周期比既不符合恒定角速度也不符合恒定线速度".to_string()),
                        _ => None,
                    };
                    (profile, reason)
                };
                let mut ev = CalibDiagEvent::new(CalibDiagKind::ClvProbe);
                ev.lba = Some(probe_lba);
                ev.coherence = Some(fit.coherence);
                ev.period_ms = Some(fit.period_ns / 1e6);
                ev.mid_period_ms = Some(reference_period_ns / 1e6);
                ev.clv = Some(profile == SpeedProfile::ConstantLinear);
                ev.error = reason;
                self.emit(ev);
                Ok(profile)
            }
            Err(e) if e == "已取消" => Err(e),
            Err(e) => {
                let mut ev = CalibDiagEvent::new(CalibDiagKind::ClvProbe);
                ev.lba = Some(probe_lba);
                ev.mid_period_ms = Some(reference_period_ns / 1e6);
                ev.clv = Some(false);
                ev.error = Some(e);
                self.emit(ev);
                Ok(SpeedProfile::Uncertain)
            }
        }
    }

    /// Asks the drive to leave CLV, then waits for its new speed. The wait runs either way:
    /// a drive that did not reach CAV was still stopped and started again.
    fn wake_cav(&mut self, reference: u32, attempt: usize, on_status: &mut dyn FnMut(&str)) -> Result<bool, String> {
        let mut ev = CalibDiagEvent::new(CalibDiagKind::WakeCavAttempt);
        ev.lba = Some(reference);
        ev.attempt = Some(attempt);
        ev.kbps = Some(self.shape.read_speed_kbps);
        self.emit(ev);
        let woke = match self.drive.wake_cav(self.shape.read_speed_kbps, self.total, self.cancel) {
            Ok(woke) => woke,
            Err(e) => {
                let mut ev = CalibDiagEvent::new(CalibDiagKind::WakeCavResult);
                ev.lba = Some(reference);
                ev.attempt = Some(attempt);
                ev.error = Some(e.clone());
                self.emit(ev);
                return Err(e);
            }
        };
        let mut ev = CalibDiagEvent::new(CalibDiagKind::WakeCavResult);
        ev.lba = Some(reference);
        ev.attempt = Some(attempt);
        ev.woke = Some(woke);
        self.emit(ev);
        on_status("等待光驱转速稳定");
        self.settle(reference)?;
        Ok(woke)
    }

    /// Waits for the spindle by reading, never by idling: the GUD1N slows down after
    /// 30–60 s without a read, so a quiet wait ends with the speed it was meant to avoid.
    fn settle(&mut self, lba: u32) -> Result<(), String> {
        // The period already known (the slowest plausible one at startup, then the
        // last measured speed) keeps host waits and future probes anchored.
        let mut previous: Option<f64> = None;
        let (mut last_coherence, mut last_period_ns, mut last_drift_ns, mut last_drift_pct) = (0.0, 0.0, None, None);
        let mut last_used_reads = 0usize;
        for round in 1..=SETTLE_ROUNDS {
            let fit = match self.probe_period(lba) {
                Ok(fit) => fit,
                Err(e) => {
                    let mut ev = CalibDiagEvent::new(CalibDiagKind::SettleFailed);
                    ev.lba = Some(lba);
                    ev.rounds = Some(round - 1);
                    if last_period_ns > 0.0 {
                        ev.coherence = Some(last_coherence);
                        ev.period_ms = Some(last_period_ns / 1e6);
                        ev.drift_ms = last_drift_ns.map(|d| d / 1e6);
                        ev.drift_pct = last_drift_pct;
                        ev.used_reads = Some(last_used_reads);
                        ev.total_reads = Some(SETTLE_READS);
                    }
                    ev.error = Some(e.clone());
                    self.emit(ev);
                    return Err(e);
                }
            };
            let accepted = fit.coherence >= settle_coherence_floor();
            // Relative drift is shown against the previous accepted round, or the last round
            // seen when no accepted one is available, so noise and real speed drift differ.
            let drift_ref = previous.or_else(|| (last_period_ns > 0.0).then_some(last_period_ns));
            let drift_ns = drift_ref.map(|p| (fit.period_ns - p).abs());
            let drift_pct = drift_ref.map(|p| (fit.period_ns / p - 1.0) * 100.0);
            let stable = accepted && previous.is_some_and(|p| (fit.period_ns / p - 1.0).abs() <= PERIOD_AGREE_FRACTION);
            let mut ev = CalibDiagEvent::new(CalibDiagKind::SettleRound);
            ev.lba = Some(lba);
            ev.round = Some(round);
            ev.coherence = Some(fit.coherence);
            ev.period_ms = Some(fit.period_ns / 1e6);
            ev.drift_ms = drift_ns.map(|d| d / 1e6);
            ev.drift_pct = drift_pct;
            ev.used_reads = Some(fit.used_reads);
            ev.total_reads = Some(SETTLE_READS);
            ev.accepted = Some(accepted);
            ev.stable = Some(stable);
            self.emit(ev);
            last_coherence = fit.coherence;
            last_period_ns = fit.period_ns;
            last_drift_ns = drift_ns;
            last_drift_pct = drift_pct;
            last_used_reads = fit.used_reads;
            if !accepted {
                previous = None;
                continue;
            }
            if stable {
                self.period_ns = fit.period_ns;
                let mut ev = CalibDiagEvent::new(CalibDiagKind::SettleDone);
                ev.lba = Some(lba);
                ev.rounds = Some(round);
                ev.period_ms = Some(fit.period_ns / 1e6);
                self.emit(ev);
                return Ok(());
            }
            previous = Some(fit.period_ns);
        }
        let mut ev = CalibDiagEvent::new(CalibDiagKind::SettleFailed);
        ev.lba = Some(lba);
        ev.rounds = Some(SETTLE_ROUNDS);
        ev.coherence = Some(last_coherence);
        ev.period_ms = Some(last_period_ns / 1e6);
        ev.drift_ms = last_drift_ns.map(|d| d / 1e6);
        ev.drift_pct = last_drift_pct;
        ev.used_reads = Some(last_used_reads);
        ev.total_reads = Some(SETTLE_READS);
        self.emit(ev);
        Err(format!(
            "光驱转速无法稳定（{SETTLE_ROUNDS} 轮，最后相干度 {last_coherence:.3}，周期 {:.2} ms），标定中止。可重试，或更换光驱。",
            last_period_ns / 1e6
        ))
    }
}

fn nominal_uv(media: Media) -> (f64, f64) {
    let s = media.ladder();
    (s.nominal_ri_mm / media.bit_mm(), s.nominal_pitch_mm / media.bit_mm())
}

/// Radius on a nominal disc at the completion point of `lba`.
fn nominal_radius_mm(media: Media, lba: u32) -> f64 {
    let (u, v) = nominal_uv(media);
    media.bit_mm() * (u * u + v * media.completion_bit(lba) / PI).sqrt()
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
    run_ladder_with_diag(drive, cfg, cancel, on_rung, on_status, &mut |_| {})
}

/// Same as `run_ladder`, also reporting diagnostic events for an issue report.
pub fn run_ladder_with_diag(
    drive: &mut dyn TimedDrive,
    cfg: &LadderConfig,
    cancel: &AtomicBool,
    on_rung: &mut dyn FnMut(&CalibRungEvent),
    on_status: &mut dyn FnMut(&str),
    on_diag: &mut dyn FnMut(&CalibDiagEvent),
) -> Result<CalibrationResult, String> {
    let result = run_ladder_inner(drive, cfg, cancel, on_rung, on_status, on_diag);
    match &result {
        Ok(r) => {
            let mut ev = CalibDiagEvent::new(CalibDiagKind::Done);
            ev.rung_count = Some(r.rungs.len());
            ev.rms_deg = Some(r.cubic_rms_deg);
            ev.constant_rms_deg = Some(r.constant_rms_deg);
            ev.spindle_period_ms = Some(r.spindle_period_ms);
            ev.suspect = Some(r.suspect);
            ev.spec_problem = r.spec_problem.clone();
            (on_diag)(&ev);
        }
        Err(e) => {
            let mut ev = CalibDiagEvent::new(CalibDiagKind::Failed);
            ev.error = Some(e.clone());
            (on_diag)(&ev);
        }
    }
    result
}

fn run_ladder_inner(
    drive: &mut dyn TimedDrive,
    cfg: &LadderConfig,
    cancel: &AtomicBool,
    on_rung: &mut dyn FnMut(&CalibRungEvent),
    on_status: &mut dyn FnMut(&str),
    on_diag: &mut dyn FnMut(&CalibDiagEvent),
) -> Result<CalibrationResult, String> {
    let media = cfg.media;
    let shape = media.ladder();
    let align = |lba: u32| media.align(lba);
    let completion_bit = |lba: u32| media.completion_bit(lba);
    let bit_mm = media.bit_mm();
    let capacity = drive.capacity()?;
    let total = cfg.image_sectors.map_or(capacity, |s| s.min(capacity));
    let mut start = CalibDiagEvent::new(CalibDiagKind::Start);
    start.media = Some(media);
    start.capacity_sectors = Some(capacity);
    start.total_sectors = Some(total);
    start.image_sectors = cfg.image_sectors;
    start.max_targets = Some(cfg.max_targets);
    start.reps = Some(cfg.reps);
    start.range_pct = Some(cfg.range_pct);
    (on_diag)(&start);
    if total < shape.min_sectors {
        return Err(format!("这张光盘只有 {total} 个扇区，无法标定，先刻入校准镜像"));
    }
    let lo = align((total as f64 * cfg.range_pct.0) as u32);
    let hi = align((total as f64 * cfg.range_pct.1) as u32);
    let reference = align((total as f64 * 0.49) as u32);
    let n_ref = completion_bit(reference);

    on_status("等待光驱转速稳定");
    // Auto speed changes ruin the timing, so a refused speed has to be visible.
    let mut speed_ev = CalibDiagEvent::new(CalibDiagKind::ReadSpeed);
    speed_ev.kbps = Some(shape.read_speed_kbps);
    match drive.set_read_speed(shape.read_speed_kbps) {
        Ok(()) => speed_ev.ok = Some(true),
        Err(e) => {
            on_status(&format!("读速没有设上，测量可能不稳定：{e}"));
            speed_ev.ok = Some(false);
            speed_ev.error = Some(e);
        }
    }
    (on_diag)(&speed_ev);
    let mut s = Session {
        drive,
        cancel,
        diag: on_diag,
        rng: SplitMix64(cfg.seed),
        // Until a speed is measured, draw random waits from the slowest plausible turn.
        period_ns: shape.slowest_turn_ns,
        total,
        far_lba: align(total - 2048),
        media,
        shape: media.ladder(),
    };
    let mut warmup_failures = ReadFailures::default();
    for lba in [0, total / 4, total / 2, total / 2 + total / 4] {
        loop {
            s.check()?;
            match s.drive.read_timed(align(lba), false) {
                Ok(_) => {
                    warmup_failures.succeeded();
                    break;
                }

                Err(e) if e == "已取消" => return Err(e),
                Err(e) => warmup_failures.failed("预热读取", &e)?,
            }
        }
    }
    s.settle(reference)?;

    let inner_probe = align((total as f64 * 0.08) as u32).max(lo);
    let can_probe_clv = inner_probe.abs_diff(reference) >= total / 5;
    // Whether the drive was seen turning at another speed near the hub, as in CLV: a drive
    // that stays there cannot be measured, and the user is told so by name.
    let mut clv_seen = false;
    if can_probe_clv && s.detect_speed_profile(reference, s.period_ns, inner_probe)? == SpeedProfile::ConstantLinear {
        clv_seen = true;
        on_status("检测到恒定线速度，正在切换为恒定转速");
        s.wake_cav(reference, 1, on_status)?;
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
    let mut failures_in_a_row = 0usize;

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
                        || s.detect_speed_profile(reference, cav_period_ns, inner_probe)? == SpeedProfile::ConstantLinear;
                    if slipped {
                        clv_seen = true;
                        cav_wakeups += 1;
                        on_status("光驱已降速，正在重新切换为恒定转速");
                        let woke = s.wake_cav(reference, cav_wakeups + 1, on_status)?;
                        cav_period_ns = s.period_ns;
                        if woke {
                            continue;
                        }
                    }
                }
                on_status(&e);
                let mut ev = CalibDiagEvent::new(CalibDiagKind::RungRejected);
                ev.lba = Some(lba);
                ev.rejected_count = Some(rejected.len() + 1);
                ev.error = Some(e.clone());
                s.emit(ev);
                rejected.push(lba);
                failures_in_a_row += 1;
                if failures_in_a_row >= GIVE_UP_AFTER_FAILURES {
                    let error = if clv_seen {
                        "此光驱以恒定线速度读盘，且无法切换为恒定转速，不能用于标定。请更换光驱。".to_string()
                    } else {
                        format!("连续 {GIVE_UP_AFTER_FAILURES} 处无法测量，光驱读取这张光盘不稳定，标定中止。可重试，或更换光驱。")
                    };
                    let mut ev = CalibDiagEvent::new(CalibDiagKind::GiveUp);
                    ev.lba = Some(lba);
                    ev.failures_in_a_row = Some(failures_in_a_row);
                    ev.rejected_count = Some(rejected.len());
                    ev.clv_seen = Some(clv_seen);
                    ev.error = Some(error.clone());
                    s.emit(ev);
                    return Err(error);
                }
                if rejected.len() > cfg.max_targets {
                    let error = "跳过的阶梯过多，光驱读取这张光盘不稳定，标定中止".to_string();
                    let mut ev = CalibDiagEvent::new(CalibDiagKind::GiveUp);
                    ev.lba = Some(lba);
                    ev.failures_in_a_row = Some(failures_in_a_row);
                    ev.rejected_count = Some(rejected.len());
                    ev.clv_seen = Some(clv_seen);
                    ev.error = Some(error.clone());
                    s.emit(ev);
                    return Err(error);
                }
                continue;
            }
        };
        failures_in_a_row = 0;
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
            let mut ev = CalibDiagEvent::new(CalibDiagKind::PointRejected);
            ev.lba = Some(lba);
            ev.residual_deg = Some(residual);
            ev.rejected_count = Some(rejected.len());
            s.emit(ev);
            if rejected.len() > cfg.max_targets {
                let error = "跳过的阶梯过多，光驱读取这张光盘不稳定，标定中止".to_string();
                let mut ev = CalibDiagEvent::new(CalibDiagKind::GiveUp);
                ev.lba = Some(lba);
                ev.failures_in_a_row = Some(failures_in_a_row);
                ev.rejected_count = Some(rejected.len());
                ev.clv_seen = Some(clv_seen);
                ev.error = Some(error.clone());
                s.emit(ev);
                return Err(error);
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
        /// Whether waking leaves CLV; a drive that ignores it stays there for good, and
        /// its spindle loses phase on every change of radius while it speeds up or down.
        wake_works: bool,
        last_r: f64,
        rng: crate::rng::SplitMix64,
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
                wake_works: true,
                last_r: 0.0,
                rng: crate::rng::SplitMix64(seed),
            }
        }
    }

    impl TimedDrive for ClvUntilWakeDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            let mut relock_ns = 0.0;
            if self.clv_until_wake && (self.wake_calls == 0 || !self.wake_works) {
                let (r, _) = self.spiral.locate(Media::Dvd.completion_bit(lba));
                self.inner.period_ns = 39.39e6 * (r / self.r_mid);
                if !self.wake_works && (r - self.last_r).abs() > 0.05 {
                    relock_ns = self.rng.unit() * self.inner.period_ns;
                }
                self.last_r = r;
            }
            let mut t = self.inner.read_timed(lba, fua)?;
            self.inner.host_wait(relock_ns as u64);
            t.t_end_ns += relock_ns;
            Ok(t)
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
            if !self.wake_works {
                return Ok(false);
            }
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

    #[test]
    fn a_drive_stuck_in_clv_gives_up_early_and_says_why() {
        let mut d = ClvUntilWakeDrive::new(23, true);
        d.wake_works = false;
        let mut skipped = 0;
        let e = run_ladder(&mut d, &LadderConfig::default(), &AtomicBool::new(false), &mut |_| {}, &mut |m| {
            skipped += usize::from(m == "该位置读取不稳定，已跳过");
        })
        .unwrap_err();
        assert!(e.contains("恒定线速度"), "{e}");
        assert_eq!(skipped, GIVE_UP_AFTER_FAILURES);
    }

    /// A drive whose read completions have random phase: it never settles.
    struct UnstableDrive {
        inner: SimDrive,
        rng: SplitMix64,
    }

    impl TimedDrive for UnstableDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            let mut t = self.inner.read_timed(lba, fua)?;
            t.t_end_ns += self.rng.unit() * 25.474e6;
            Ok(t)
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
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns);
        }
    }

    #[test]
    fn reports_diagnostic_events_for_a_successful_run() {
        let mut d = SimDrive::new(reference_preset().spiral_params(), 7);
        let mut diag = Vec::new();
        let r = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap();
        assert_eq!(r.rungs.len(), 56);
        assert!(diag.iter().any(|e| e.kind == CalibDiagKind::Start));
        assert!(diag.iter().any(|e| e.kind == CalibDiagKind::ReadSpeed && e.ok == Some(true)));
        let settle_round = diag.iter().find(|e| e.kind == CalibDiagKind::SettleRound).expect("settle round event");
        assert_eq!(settle_round.round, Some(1));
        assert!(settle_round.coherence.is_some());
        assert!(settle_round.period_ms.is_some());
        assert!(settle_round.used_reads.is_some_and(|u| u > 0 && u <= SETTLE_READS));
        assert_eq!(settle_round.total_reads, Some(SETTLE_READS));
        assert!(settle_round.accepted.is_some());
        assert!(settle_round.stable.is_some());
        assert!(diag.iter().any(|e| e.kind == CalibDiagKind::SettleDone && e.period_ms.is_some()));
        assert!(diag.iter().any(|e| e.kind == CalibDiagKind::ClvProbe));
        let done = diag.iter().find(|e| e.kind == CalibDiagKind::Done).expect("done event");
        assert_eq!(done.rung_count, Some(56));
        assert_eq!(done.suspect, Some(false));
        assert!(done.rms_deg.is_some());
    }

    #[test]
    fn settle_failure_reports_last_observation_and_improves_error_text() {
        let mut d = UnstableDrive {
            inner: SimDrive::new(reference_preset().spiral_params(), 7),
            rng: SplitMix64(3),
        };
        let mut diag = Vec::new();
        let err = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap_err();
        assert!(err.contains("光驱转速无法稳定"), "{err}");
        assert!(err.contains(&format!("{SETTLE_ROUNDS} 轮")), "{err}");
        assert!(err.contains("最后相干度"), "{err}");
        assert!(err.contains("周期"), "{err}");
        let failed = diag.iter().find(|e| e.kind == CalibDiagKind::SettleFailed).expect("settle failed event");
        assert_eq!(failed.rounds, Some(SETTLE_ROUNDS));
        assert!(failed.coherence.is_some());
        assert!(failed.period_ms.is_some());
        assert_eq!(failed.total_reads, Some(SETTLE_READS));
        assert!(failed.used_reads.is_some());
        assert_eq!(diag.iter().filter(|e| e.kind == CalibDiagKind::SettleRound).count(), SETTLE_ROUNDS);
        assert!(diag.iter().any(|e| e.kind == CalibDiagKind::Failed && e.error.as_deref() == Some(err.as_str())));
    }

    struct FlakyDrive {
        inner: SimDrive,
        every: usize,
        calls: usize,
        failed: usize,
    }

    impl TimedDrive for FlakyDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            self.calls += 1;
            if self.every > 0 && self.calls % self.every == 0 {
                self.failed += 1;
                return Err("临时读取错误".into());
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
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns)
        }
    }

    #[test]
    fn transient_read_errors_are_tolerated() {
        let params = reference_preset().spiral_params();
        let mut d = FlakyDrive {
            inner: SimDrive::new(params, 7),
            every: 17,
            calls: 0,
            failed: 0,
        };
        let r = run_ladder(&mut d, &LadderConfig::default(), &AtomicBool::new(false), &mut |_| {}, &mut |_| {}).unwrap();
        assert!(d.failed > 0, "the drive should have injected read errors");
        assert_eq!(r.rungs.len(), 56);
        let truth = Spiral::new(params).unwrap();
        assert!(worst_error(&truth, &r.preset.spiral().unwrap()) < 1.0);
    }

    struct BurstFailDrive {
        inner: SimDrive,
        start_after: usize,
        burst: usize,
        calls: usize,
    }

    impl TimedDrive for BurstFailDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            self.calls += 1;
            if self.calls > self.start_after && self.calls <= self.start_after + self.burst {
                return Err("读取突发错误".into());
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
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns)
        }
    }

    #[test]
    fn settle_read_burst_returns_a_clear_read_error() {
        let params = reference_preset().spiral_params();
        let mut d = BurstFailDrive {
            inner: SimDrive::new(params, 7),
            start_after: 4,
            burst: 8,
            calls: 0,
        };
        let mut diag = Vec::new();
        let err = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap_err();
        assert!(err.contains("读取失败") && err.contains("探测转速"), "{err}");
        let failed = diag.iter().find(|e| e.kind == CalibDiagKind::SettleFailed).expect("settle failed event");
        assert_eq!(failed.error.as_deref(), Some(err.as_str()));
    }

    #[test]
    fn measure_read_burst_reports_read_error_with_diagnostics() {
        let params = reference_preset().spiral_params();
        let total = params.total_sectors;
        let reference = Media::Dvd.align((total as f64 * 0.49) as u32);
        let target = Media::Dvd.align((total as f64 * 0.52) as u32);
        let period_ns = 25.474e6;
        let mut drive = BurstFailDrive { inner: SimDrive::new(params, 7), start_after: 0, burst: 100, calls: 0 };
        let cancel = AtomicBool::new(false);
        let mut diag = Vec::new();
        let err;
        {
            let mut emit = |e: &CalibDiagEvent| diag.push(e.clone());
            let mut s = Session {
                drive: &mut drive,
                cancel: &cancel,
                diag: &mut emit,
                rng: SplitMix64(1),
                period_ns,
                total,
                far_lba: Media::Dvd.align(total - 2048),
                media: Media::Dvd,
                shape: Media::Dvd.ladder(),
            };
            err = match s.measure(reference, target, 16) {
                Ok(_) => panic!("expected a read error"),
                Err(e) => e,
            };
        }
        assert!(err.contains("读取失败") && err.contains("测量参考位置"), "{err}");
        let failed = diag.iter().find(|e| e.kind == CalibDiagKind::MeasureFailed).expect("measure failed event");
        assert_eq!(failed.error.as_deref(), Some(err.as_str()));
        assert_eq!(failed.ref_period_ms, Some(period_ns / 1e6));
        assert_eq!(failed.settled_period_ms, Some(period_ns / 1e6));
        assert_eq!(failed.total_reads, Some(0));
        assert_eq!(failed.used_reads, None);
    }

    struct NoisyTargetDrive {
        inner: SimDrive,
        reference: u32,
        jitter_deg: f64,
        rng: SplitMix64,
    }

    impl TimedDrive for NoisyTargetDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            let period_ns = self.inner.period_ns;
            let mut t = self.inner.read_timed(lba, fua)?;
            if lba != self.reference {
                t.t_end_ns += self.rng.gauss() * self.jitter_deg / 360.0 * period_ns;
            }
            Ok(t)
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
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns)
        }
    }

    #[test]
    fn phase_scatter_gate_rejects_noisy_targets() {
        let params = reference_preset().spiral_params();
        let total = params.total_sectors;
        let reference = Media::Dvd.align((total as f64 * 0.49) as u32);
        let mut d = NoisyTargetDrive {
            inner: SimDrive::new(params, 7),
            reference,
            jitter_deg: 40.0,
            rng: SplitMix64(11),
        };
        let mut diag = Vec::new();
        let err = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap_err();
        assert!(err.contains("无法测量") || err.contains("不稳定"), "{err}");
        let retries: Vec<&CalibDiagEvent> = diag.iter().filter(|e| e.kind == CalibDiagKind::MeasureRetry).collect();
        assert!(!retries.is_empty());
        assert!(
            retries.iter().any(|e| e.error.as_deref() == Some("目标相位散布过大")),
            "{:?}",
            retries.iter().map(|e| e.error.clone()).collect::<Vec<_>>()
        );
        assert!(retries
            .iter()
            .all(|e| e.used_reads.is_some() && e.total_reads.is_some() && e.ref_period_ms.is_some() && e.settled_period_ms.is_some()));
    }

    #[test]
    fn quality_gate_names_each_block_fault() {
        let fit = |period_ns, coherence, used_reads| PeriodFit { period_ns, coherence, t0_ns: 0.0, used_reads };
        let stats = |std_deg, used| CircularStats { mean_deg: 0.0, std_deg, sigma_deg: 0.2, used };
        let reference = 25.474e6;
        assert_eq!(block_issue(&fit(reference, 0.99, 40), reference, &stats(1.0, 40), MIN_BLOCK_SAMPLES), None);
        assert_eq!(
            block_issue(&fit(25.6e6, 0.99, 40), reference, &stats(1.0, 40), MIN_BLOCK_SAMPLES),
            Some(BlockIssue::PeriodDrift)
        );
        assert_eq!(
            block_issue(&fit(reference, 0.99, 40), reference, &stats(block_spread_ceiling_deg() + 1.0, 40), MIN_BLOCK_SAMPLES),
            Some(BlockIssue::PhaseScatter)
        );
        assert_eq!(
            block_issue(&fit(reference, 0.5, 40), reference, &stats(1.0, 40), MIN_BLOCK_SAMPLES),
            Some(BlockIssue::LowCoherence)
        );
        assert_eq!(
            block_issue(&fit(1e9 / HOST_TICK_HZ, 0.99, 40), reference, &stats(1.0, 40), MIN_BLOCK_SAMPLES),
            Some(BlockIssue::HostTick)
        );
        assert_eq!(
            block_issue(&fit(reference, 0.99, 3), reference, &stats(1.0, 40), MIN_BLOCK_SAMPLES),
            Some(BlockIssue::FewSamples)
        );
    }

    #[test]
    fn host_tick_helper_is_narrow() {
        let tick = 1e9 / HOST_TICK_HZ;
        assert!(host_tick_artifact(tick));
        assert!(host_tick_artifact(tick * 2.0 * 1.003));
        assert!(host_tick_artifact(tick * 4.0 * 0.997));
        assert!(!host_tick_artifact(tick * 1.02));
        assert!(!host_tick_artifact(25.474e6));
        assert!(!host_tick_artifact(48.34e6));
    }

    struct TickDrive {
        total: u32,
        now_ns: f64,
    }

    impl TimedDrive for TickDrive {
        fn read_timed(&mut self, _lba: u32, _fua: bool) -> Result<crate::drive::TimedRead, String> {
            self.now_ns += 1e9 / HOST_TICK_HZ;
            Ok(crate::drive::TimedRead { t_end_ns: self.now_ns })
        }
        fn capacity(&mut self) -> Result<u32, String> {
            Ok(self.total)
        }
        fn read_sector(&mut self, _lba: u32, _buf: &mut [u8; 2048]) -> Result<(), String> {
            Ok(())
        }
        fn supports_fua(&self) -> bool {
            true
        }
        fn set_read_speed(&mut self, _kbps: u16) -> Result<(), String> {
            Ok(())
        }
        fn host_wait(&mut self, _ns: u64) {}
    }

    #[test]
    fn host_timer_tick_is_rejected_as_artifact() {
        let mut d = TickDrive { total: reference_preset().total_sectors, now_ns: 0.0 };
        let mut diag = Vec::new();
        let err = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap_err();
        assert!(err.contains("64 Hz"), "{err}");
        let failed = diag.iter().find(|e| e.kind == CalibDiagKind::SettleFailed).expect("settle failed event");
        assert!(failed.error.as_deref().is_some_and(|e| e.contains("64 Hz")));
    }

    struct NoisyProbeDrive {
        inner: SimDrive,
        probe_lba: u32,
        noisy_reads_left: usize,
        rng: SplitMix64,
        wake_calls: usize,
    }

    impl TimedDrive for NoisyProbeDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
            let period_ns = self.inner.period_ns;
            let mut t = self.inner.read_timed(lba, fua)?;
            if lba == self.probe_lba && self.noisy_reads_left > 0 {
                self.noisy_reads_left -= 1;
                let offset = (self.rng.unit() * period_ns) as u64;
                t.t_end_ns += offset as f64;
                self.inner.host_wait(offset);
            }
            Ok(t)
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
            Ok(true)
        }
        fn host_wait(&mut self, ns: u64) {
            self.inner.host_wait(ns)
        }
    }

    #[test]
    fn low_coherence_probe_is_uncertain_and_does_not_wake() {
        let params = reference_preset().spiral_params();
        let total = params.total_sectors;
        let lo = Media::Dvd.align((total as f64 * 0.02) as u32);
        let probe = Media::Dvd.align((total as f64 * 0.08) as u32).max(lo);
        let mut d = NoisyProbeDrive {
            inner: SimDrive::new(params, 7),
            probe_lba: probe,
            noisy_reads_left: SETTLE_READS,
            rng: SplitMix64(5),
            wake_calls: 0,
        };
        let mut diag = Vec::new();
        let r = run_ladder_with_diag(
            &mut d,
            &LadderConfig::default(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
            &mut |e| diag.push(e.clone()),
        )
        .unwrap();
        assert_eq!(d.wake_calls, 0);
        assert_eq!(r.rungs.len(), 56);
        let probe_ev = diag.iter().find(|e| e.kind == CalibDiagKind::ClvProbe && e.lba == Some(probe)).expect("clv probe event");
        assert_eq!(probe_ev.clv, Some(false));
        assert!(probe_ev.error.is_some(), "{:?}", probe_ev.error);
    }

    struct WaitRecordingDrive {
        inner: SimDrive,
        max_wait: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    impl TimedDrive for WaitRecordingDrive {
        fn read_timed(&mut self, lba: u32, fua: bool) -> Result<crate::drive::TimedRead, String> {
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
        fn host_wait(&mut self, ns: u64) {
            self.max_wait.fetch_max(ns, Ordering::Relaxed);
            self.inner.host_wait(ns)
        }
    }

    #[test]
    fn settle_keeps_the_measured_period_across_calls() {
        use std::sync::atomic::AtomicU64;
        let params = reference_preset().spiral_params();
        let total = params.total_sectors;
        let reference = Media::Dvd.align((total as f64 * 0.49) as u32);
        let max_wait = std::sync::Arc::new(AtomicU64::new(0));
        let mut drive = WaitRecordingDrive { inner: SimDrive::new(params, 7), max_wait: max_wait.clone() };
        let cancel = AtomicBool::new(false);
        let shape = Media::Dvd.ladder();
        let slowest = shape.slowest_turn_ns;
        let mut s = Session {
            drive: &mut drive,
            cancel: &cancel,
            diag: &mut |_| {},
            rng: SplitMix64(13),
            period_ns: slowest,
            total,
            far_lba: Media::Dvd.align(total - 2048),
            media: Media::Dvd,
            shape,
        };
        s.settle(reference).unwrap();
        let measured = s.period_ns;
        assert!((measured - 25.474e6).abs() < 1e5, "{measured}");
        assert!(measured < slowest);
        max_wait.store(0, Ordering::Relaxed);
        // The second call must draw waits from the measured turn, not the old slowest one.
        s.settle(reference).unwrap();
        let second_max = max_wait.load(Ordering::Relaxed);
        assert!(second_max > 0);
        assert!(second_max <= (measured * 1.001) as u64, "{second_max} vs {measured}");
    }

    #[test]
    fn diag_event_serializes_camel_case_and_round_trips() {
        let ev = CalibDiagEvent {
            kind: CalibDiagKind::SettleRound,
            lba: Some(123),
            round: Some(2),
            coherence: Some(0.95),
            period_ms: Some(25.4),
            drift_ms: Some(0.1),
            drift_pct: Some(0.4),
            used_reads: Some(15),
            total_reads: Some(16),
            accepted: Some(false),
            stable: Some(false),
            ..Default::default()
        };
        let json = serde_json::to_value(&ev).unwrap();
        assert_eq!(json["kind"], "settleRound");
        assert_eq!(json["periodMs"], 25.4);
        assert_eq!(json["usedReads"], 15);
        assert_eq!(json["totalReads"], 16);
        assert_eq!(json["driftPct"], 0.4);
        assert!(json.get("specProblem").is_none());
        let back: CalibDiagEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back.kind, CalibDiagKind::SettleRound);
        assert_eq!(back.period_ms, Some(25.4));
    }
}
