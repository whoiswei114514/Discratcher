//! Direct SCSI MMC-5 DVD-R burning (`DAO` and `Incremental`) with OPC, WOPC busy backoff, and finalization.

use super::super::{burner, mmc, DvdrWriteMode};
use super::locking::{open_locked_for_burn, reload_tray_after_test_write, DaoTrayLock};
use super::sptd::{
    command_name, format_write_failure_with_diag, open_rw, query_max_transfer_sectors,
    AlignedBuffer, BurnThreadPriority, Failure, ScsiTransport, WinDrive, ERROR_SEM_TIMEOUT,
    FINALIZE_TIMEOUT_S, LEADIN_0X5C_GATE_SECTORS, SLOW_WRITE_LOG_MS,
    READ_DISC_INFORMATION, TEST_UNIT_READY, TIMEOUT_S, UNIT_ATTENTION, WRITE_TIMEOUT_S,
};
use super::trace::{
    env_cdb_trace_enabled, format_write10_trace, hex_preview, BurnTrace, CdbTraceGuard,
};
use super::{
    effective_opc_and_verify, effective_reserve_sectors, effective_write_sectors, map_wait_err,
    should_reload_tray_after_test_write, should_skip_sync_cache_after_write, BurnRequest,
    DaoBurnError,
};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

fn pick_dao_speed(
    d: &mut WinDrive,
    speed: u8,
    nominal_end_lba: u32,
) -> (u8, u32, u32, u32, Vec<mmc::WriteSpeedDescriptor>) {
    let mut buf = AlignedBuffer::new_zeroed(8 + 50 * 16);
    let listed = if d.exec(&mmc::get_performance_write_speeds(50), Some(buf.as_mut_slice())).is_ok() {
        mmc::parse_write_speed_descriptors(buf.as_slice())
    } else {
        Vec::new()
    };
    if listed.is_empty() {
        return (0, nominal_end_lba, 22_160, speed as u32 * 1385, listed);
    }
    let speeds_kbps: Vec<i64> = listed.iter().map(|x| x.write_kbps as i64).collect();
    let chosen_kbps = burner::pick_speed(speed as i64 * 1385, &speeds_kbps) as u32;
    let chosen = listed
        .iter()
        .find(|x| x.write_kbps == chosen_kbps)
        .map_or((0, nominal_end_lba, 22_160, chosen_kbps), |x| (x.wrc, x.end_lba, x.read_kbps, x.write_kbps));
    (chosen.0, chosen.1, chosen.2, chosen.3, listed)
}

pub(super) fn verify_written_spots(
    d: &mut WinDrive,
    iso: &str,
    file_len: u64,
    file_sectors: u32,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut reader = BufReader::with_capacity(64 * 1024, File::open(iso).map_err(|e| format!("打开镜像校验失败：{e}"))?);
    let total = file_sectors.max(1);
    let spots: Vec<u32> = if total <= 32 {
        (0..total).collect()
    } else {
        (0..32)
            .map(|i| ((i as u64 * (total - 1) as u64) / 31) as u32)
            .collect()
    };
    let mut expected = [0u8; 2048];
    let mut actual = [0u8; 2048];
    for lba in spots {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let offset = lba as u64 * 2048;
        reader.seek(SeekFrom::Start(offset)).map_err(|e| format!("读取镜像校验失败：{e}"))?;
        expected.fill(0);
        let want = (file_len.saturating_sub(offset)).min(2048) as usize;
        if want > 0 {
            reader.read_exact(&mut expected[..want]).map_err(|e| format!("读取镜像校验失败：{e}"))?;
        }
        d.exec(&mmc::read12(lba, 1, true), Some(&mut actual[..]))
            .map_err(|f| format!("校验读取 LBA {lba} 失败：{}", f.text(0xA8)))?;
        if actual != expected {
            return Err(format!("校验失败：LBA {lba} 数据与镜像不一致"));
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum OpcAction {
    WaitReady,
    RetryOnceAfterReady,
    DeferAfterReserve,
    UnsupportedSkip,
    Fatal(String),
}

pub(super) fn classify_opc_error(f: &Failure) -> OpcAction {
    if f.in_progress() {
        OpcAction::WaitReady
    } else if f.write_busy() {
        OpcAction::RetryOnceAfterReady
    } else if f.is_sequence_error() {
        OpcAction::DeferAfterReserve
    } else if f.is_invalid_command() || (f.win32.is_none() && f.sense_key == 0x05 && f.asc == 0x26) {
        OpcAction::UnsupportedSkip
    } else if f.win32.is_none() && f.sense_key == 0x03 && f.asc == 0x73 {
        OpcAction::Fatal(format!("光驱无法在这张盘上校准激光功率（{}）", f.text(0x54)))
    } else if f.win32.is_none() && f.sense_key == 0x03 && f.asc == 0x0C {
        OpcAction::Fatal(format!(
            "光驱在激光功率校准 (OPC) 时写入失败（{}；盘片染料可能不兼容或光驱 12V 供电不稳）",
            f.text(0x54)
        ))
    } else {
        OpcAction::Fatal(format!("激光功率校准 (OPC) 失败（{}）", f.text(0x54)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OpcOutcome {
    Done { elapsed_ms: u64 },
    Deferred,
    Unsupported,
    Disabled,
}

impl OpcOutcome {
    pub(super) fn summary(&self) -> String {
        match self {
            Self::Done { elapsed_ms } => {
                let secs = *elapsed_ms as f64 / 1000.0;
                if *elapsed_ms < 1000 {
                    format!("OPC {secs:.1}s(秒回)")
                } else {
                    format!("OPC {secs:.1}s")
                }
            }
            Self::Deferred => "OPC 延迟未执行".into(),
            Self::Unsupported => "OPC 不支持".into(),
            Self::Disabled => "OPC 已关闭".into(),
        }
    }
}

#[derive(Default, Debug, Clone)]
pub(super) struct WritePauseStats {
    count: u32,
    total_ms: u64,
    last_lba: Option<u32>,
    last_ms: u64,
    last_retries: u32,
    last_sense: Option<(u8, u8, u8)>,
}

impl WritePauseStats {
    pub(super) fn record(&mut self, lba: u32, elapsed_ms: u64, retries: u32, sense: (u8, u8, u8)) {
        self.count += 1;
        self.total_ms += elapsed_ms;
        self.last_lba = Some(lba);
        self.last_ms = elapsed_ms;
        self.last_retries = retries;
        self.last_sense = Some(sense);
    }

    pub(super) fn summary(&self) -> Option<String> {
        let lba = self.last_lba?;
        let last_s = self.last_ms as f64 / 1000.0;
        let total_s = self.total_ms as f64 / 1000.0;
        let sense_str = self
            .last_sense
            .map(|(sk, asc, ascq)| format!(" sense {sk:02X}/{asc:02X}/{ascq:02X}"))
            .unwrap_or_default();
        Some(format!(
            "WOPC/缓存停顿 {} 次(累计 {total_s:.1}s，最近 LBA {lba} 停 {last_s:.1}s/{}次{sense_str})",
            self.count, self.last_retries
        ))
    }
}

fn build_burn_diag(write_mode: DvdrWriteMode, opc: &OpcOutcome, pauses: &WritePauseStats) -> String {
    let pause_part = pauses.summary().map(|s| format!("；{s}")).unwrap_or_default();
    format!("模式 {}；{}{pause_part}", write_mode.label(), opc.summary())
}

pub(super) fn build_burn_diag_for_failure(
    write_mode: DvdrWriteMode,
    opc: &OpcOutcome,
    pauses: &WritePauseStats,
    lba: u32,
    f: &Failure,
) -> String {
    let mut diag = build_burn_diag(write_mode, opc, pauses);
    if write_mode == DvdrWriteMode::Incremental && (lba <= 1024 || f.win32 == Some(ERROR_SEM_TIMEOUT)) {
        diag.push_str("；该光驱可能不兼容增量模式，请在设置中关闭「DVD-R 增量写入模式」改用 DAO");
    }
    diag
}

pub(super) fn should_retry_opc_after_reserve(outcome: &OpcOutcome) -> bool {
    match outcome {
        OpcOutcome::Deferred => true,
        OpcOutcome::Done { elapsed_ms } => *elapsed_ms < 1000,
        OpcOutcome::Unsupported | OpcOutcome::Disabled => false,
    }
}

pub(super) fn dao_link_size_order(feature_0021_reply: Option<&[u8]>) -> [bool; 2] {
    if feature_0021_reply.is_some_and(mmc::feature_0021_has_link_size_16) {
        [true, false]
    } else {
        [false, true]
    }
}

pub(super) fn incremental_mode_page_candidates(has_link_16: bool) -> &'static [(u8, u8, u8, u32)] {
    if has_link_16 {
        &[(0x60, 0x05, 0x10, 0), (0x60, 0x25, 0x10, 16), (0x40, 0x05, 0x00, 0), (0x40, 0xC4, 0x00, 0)]
    } else {
        &[(0x40, 0x05, 0x00, 0), (0x40, 0xC4, 0x00, 0), (0x60, 0x05, 0x10, 0), (0x60, 0x25, 0x10, 16)]
    }
}

fn sleep_cancellable(cancel: &AtomicBool, dur: Duration) -> Result<(), DaoBurnError> {
    let end = Instant::now() + dur;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Cancelled);
        }
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// Progressive backoff (ms) for consecutive `write_busy()` (`02/04/08` / `02/04/07`) responses
/// matching `ImgBurn.exe` (`VA 0x475F1D..0x475FB8`):
/// - Lead-In (`lba < 672`): `0 ms` (<24) -> `5 ms` (<49) -> `10 ms` (<99) -> `20 ms` (99+),
///   guaranteeing host wakeup well before the ~72.6 ms post-Lead-In drive buffer drain on
///   MediaTek MT1882N / ASUS DRW-24D1ST (preventing BURN-Proof relink stalls at LBA 832).
/// - Data Zone (`lba >= 672`): `0 ms` (<50) -> `1 ms` (<100) -> `5 ms` (100+), never sleeping
///   200-250 ms while the drive is actively draining media at 5x-16x.
pub(super) fn busy_backoff_ms(attempt_index: u32, lba: u32) -> u64 {
    if lba < LEADIN_0X5C_GATE_SECTORS {
        match attempt_index {
            0..=23 => 0,
            24..=48 => 5,
            49..=98 => 10,
            _ => 20,
        }
    } else {
        match attempt_index {
            0..=49 => 0,
            50..=99 => 1,
            _ => 5,
        }
    }
}

/// Transport error (`ERROR_SEM_TIMEOUT = 121` or any Win32 I/O failure), `UNIT ATTENTION`
/// (`SK = 0x06`, fixed or descriptor), short `DATA_OUT` transfer, or unparsed non-BUSY SCSI
/// sense during a write or busy-wait means the drive's track state is unknown and `WRITE(10)`,
/// `SYNC CACHE`, and `CLOSE` must never be sent.
pub(super) fn is_write_transport_or_ua_abort(f: &Failure) -> bool {
    f.win32.is_some()
        || f.unparsed_sense
        || f.short_transfer.is_some()
        || f.sense_key == UNIT_ATTENTION
}

pub(super) fn should_sync_cache_on_write_err(err: &DaoBurnError) -> bool {
    matches!(err, DaoBurnError::Cancelled)
}

pub(super) struct BusyWaitCtx<'a> {
    pub lba: u32,
    pub write_sectors: u32,
    pub smoothed_mb_s: f64,
    pub pause_started: Instant,
    pub pause_retries: u32,
    pub retry_deadline: Instant,
    pub last_busy_ui: &'a mut Instant,
    pub cancel: &'a AtomicBool,
    pub on_progress: &'a (dyn Fn(f64, &str) + Send + Sync),
}

/// Backs off after `WRITE(10)` receives `write_busy()` (`02/04/08` / `02/04/07` / `BUSY`)
/// using `ImgBurn.exe` (`VA 0x475F1D..0x475FB8`) retry pacing without sending `0x00 TEST UNIT READY`
/// or blocking `0x5C` polls: returns immediately (`0 ms`) for initial busy responses, then steps up to
/// `5 -> 10 -> 20 ms` in Lead-In (`lba < 672`) or `1 -> 5 ms` in Data Zone (`lba >= 672`).
fn wait_after_write_busy(ctx: &mut BusyWaitCtx<'_>) -> Result<bool, DaoBurnError> {
    if ctx.cancel.load(Ordering::Relaxed) {
        return Err(DaoBurnError::Cancelled);
    }
    if Instant::now() >= ctx.retry_deadline {
        return Ok(false);
    }
    let delay_ms = busy_backoff_ms(ctx.pause_retries.saturating_sub(1), ctx.lba);
    if delay_ms > 0 {
        sleep_cancellable(ctx.cancel, Duration::from_millis(delay_ms))?;
    }
    if ctx.last_busy_ui.elapsed() >= Duration::from_secs(1) {
        *ctx.last_busy_ui = Instant::now();
        let pct = (ctx.lba as f64 * 99.0 / ctx.write_sectors.max(1) as f64).clamp(0.0, 99.0);
        let secs = ctx.pause_started.elapsed().as_secs();
        let msg = if ctx.smoothed_mb_s > 0.05 {
            let x = ctx.smoothed_mb_s / 1.385;
            format!("写入数据 · 等待光驱校准/缓存 ({secs}s, {x:.1}x)")
        } else {
            format!("写入数据 · 等待光驱校准/缓存 ({secs}s)")
        };
        (ctx.on_progress)(pct, &msg);
    }
    if Instant::now() >= ctx.retry_deadline {
        return Ok(false);
    }
    Ok(true)
}

/// Issues a single `0x5C READ BUFFER CAPACITY` probe immediately after the first `WRITE(10)`
/// (`LBA 0`) succeeds, matching `ImgBurn.exe` (`VA 0x474C90 -> 0x5A303C`). Retries `write_busy()`
/// (`02/04/07` / `02/04/08`) using Lead-In pacing (`0/5/10/20 ms`), aborts with `TransportAbort`
/// on Win32 transport error or `UNIT ATTENTION`, and treats unsupported/timeout replies as non-fatal.
pub(super) fn poll_buffer_capacity_after_first_write<D: ScsiTransport>(
    d: &mut D,
    buf: &mut AlignedBuffer,
    cancel: &AtomicBool,
    trace: &mut BurnTrace,
    max_wait: Duration,
) -> Result<(), DaoBurnError> {
    let deadline = Instant::now() + max_wait;
    let mut attempt = 0u32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            d.sync_cache_immed();
            return Err(DaoBurnError::Cancelled);
        }
        match d.exec_once(&mmc::read_buffer_capacity(), Some(buf.as_mut_slice()), 5) {
            Ok(()) => {
                let parsed = mmc::parse_buffer_capacity(buf.as_slice());
                trace.log(&format!("POST-LBA0 0x5C: parsed={parsed:?} raw={}", hex_preview(buf.as_slice())));
                return Ok(());
            }
            Err(f) if is_write_transport_or_ua_abort(&f) => {
                trace.log(&format!("POST-LBA0 0x5C transport/UA abort: {}", f.text(0x5C)));
                return Err(DaoBurnError::TransportAbort(format_write_failure_with_diag(&f, 0, None)));
            }
            Err(f) if f.write_busy() => {
                if Instant::now() >= deadline {
                    trace.log(&format!("POST-LBA0 0x5C busy timeout (non-fatal): {}", f.text(0x5C)));
                    return Ok(());
                }
                let delay_ms = busy_backoff_ms(attempt, 0);
                attempt = attempt.saturating_add(1);
                if delay_ms > 0 {
                    if let Err(e) = sleep_cancellable(cancel, Duration::from_millis(delay_ms)) {
                        d.sync_cache_immed();
                        return Err(e);
                    }
                }
            }
            Err(f) => {
                trace.log(&format!("POST-LBA0 0x5C failed (non-fatal): {}", f.text(0x5C)));
                return Ok(());
            }
        }
    }
}

/// Polls `0x00 TEST UNIT READY` strictly via `exec_once` during `SEND OPC (0x54)`,
/// `SYNCHRONIZE CACHE (0x35)`, or `CLOSE TRACK/SESSION (0x5B)` without ever swallowing
/// `UNIT ATTENTION` (`SK = 0x06`, e.g. `06/29/00` bus reset), Win32 errors (`121`),
/// short transfers, or unparsed sense (`DaoBurnError::TransportAbort`), and immediately
/// failing (`DaoBurnError::Failed`) on deferred medium/hardware errors (`71 00 03 ... 0C 00`).
fn wait_ready_progress_strict<D: ScsiTransport>(
    d: &mut D,
    op: u8,
    cancel: &AtomicBool,
    abort_on_cancel: bool,
    max_wait: Duration,
    poll_sleep: Duration,
    on_wait: impl Fn(Option<f64>, u64),
) -> Result<(), DaoBurnError> {
    let started = Instant::now();
    let deadline = started + max_wait;
    loop {
        if abort_on_cancel && cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Cancelled);
        }
        match d.exec_once(&TEST_UNIT_READY, None, TIMEOUT_S) {
            Ok(()) => return Ok(()),
            Err(f) if is_write_transport_or_ua_abort(&f) => {
                return Err(DaoBurnError::TransportAbort(format!(
                    "{} 等待就绪期间总线重置或传输中断（{}）",
                    command_name(op),
                    f.text(0x00)
                )));
            }
            Err(f) if f.write_busy() => {
                let pct = f.sksv_progress.map(|v| (v as f64 * 100.0 / 65535.0).clamp(0.0, 100.0));
                on_wait(pct, started.elapsed().as_secs());
                if Instant::now() >= deadline {
                    return Err(DaoBurnError::Failed(format!(
                        "{} 等待超时（{}）",
                        command_name(op),
                        f.text(0x00)
                    )));
                }
                if abort_on_cancel {
                    sleep_cancellable(cancel, poll_sleep)?;
                } else if !poll_sleep.is_zero() {
                    std::thread::sleep(poll_sleep);
                }
            }
            Err(f) => {
                return Err(DaoBurnError::Failed(format!(
                    "{} 失败（{}）",
                    command_name(op),
                    f.text(0x00)
                )));
            }
        }
    }
}

/// Runs explicit Optimum Power Calibration (`SEND OPC INFORMATION`, `0x54`) and records elapsed time.
pub(super) fn run_opc<D: ScsiTransport>(
    d: &mut D,
    cancel: &AtomicBool,
    trace: &mut BurnTrace,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> Result<OpcOutcome, DaoBurnError> {
    let started = Instant::now();
    on_progress(0.0, "校准激光功率 (OPC)…");
    let wait_opc = |d: &mut D| {
        wait_ready_progress_strict(
            d,
            0x54,
            cancel,
            true,
            Duration::from_secs(90),
            Duration::from_millis(1000),
            |pct, secs| {
                if let Some(p) = pct {
                    on_progress(0.0, &format!("校准激光功率 (OPC) · {p:.0}%"));
                } else {
                    on_progress(0.0, &format!("校准激光功率 (OPC)… ({secs}s)"));
                }
            },
        )
    };
    for attempt in 0..2 {
        match d.exec_once(&mmc::send_opc(true), None, 90) {
            Ok(()) => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                trace.log(&format!("SEND OPC attempt={attempt} -> Ok elapsed_ms={elapsed_ms}"));
                on_progress(0.0, &format!("激光功率校准完成 ({:.1}s)", elapsed_ms as f64 / 1000.0));
                return Ok(OpcOutcome::Done { elapsed_ms });
            }
            Err(f) if is_write_transport_or_ua_abort(&f) => {
                let msg = format!("激光功率校准 (OPC) 传输中断或总线重置（{}）", f.text(0x54));
                trace.log(&format!("SEND OPC attempt={attempt} -> TransportAbort {}", f.text(0x54)));
                return Err(DaoBurnError::TransportAbort(msg));
            }
            Err(f) => {
                trace.log(&format!("SEND OPC attempt={attempt} -> Err {}", f.text(0x54)));
                match classify_opc_error(&f) {
                    OpcAction::WaitReady => {
                        wait_opc(d)?;
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        trace.log(&format!("SEND OPC in_progress -> done elapsed_ms={elapsed_ms}"));
                        on_progress(0.0, &format!("激光功率校准完成 ({:.1}s)", elapsed_ms as f64 / 1000.0));
                        return Ok(OpcOutcome::Done { elapsed_ms });
                    }
                    OpcAction::RetryOnceAfterReady if attempt == 0 => {
                        wait_opc(d)?;
                    }
                    OpcAction::RetryOnceAfterReady => {
                        return Err(DaoBurnError::Failed(format!("激光功率校准 (OPC) 持续忙（{}）", f.text(0x54))));
                    }
                    OpcAction::DeferAfterReserve => return Ok(OpcOutcome::Deferred),
                    OpcAction::UnsupportedSkip => return Ok(OpcOutcome::Unsupported),
                    OpcAction::Fatal(msg) => return Err(DaoBurnError::Failed(msg)),
                }
            }
        }
    }
    Ok(OpcOutcome::Unsupported)
}

pub(super) fn run_sync_cache_finalize<D: ScsiTransport>(
    d: &mut D,
    cancel: &AtomicBool,
    poll_sleep: Duration,
    report_finalize: &impl Fn(Option<f64>, u64),
) -> Result<(), DaoBurnError> {
    let budget = Duration::from_secs(FINALIZE_TIMEOUT_S as u64);
    match d.exec_once(&mmc::sync_cache(true), None, 60) {
        Ok(()) => wait_ready_progress_strict(d, 0x35, cancel, true, budget, poll_sleep, report_finalize),
        Err(f) if f.in_progress() => {
            wait_ready_progress_strict(d, 0x35, cancel, true, budget, poll_sleep, report_finalize)
        }
        Err(f) if f.is_invalid_command() => match d.exec_once(&mmc::sync_cache(false), None, FINALIZE_TIMEOUT_S) {
            Ok(()) => Ok(()),
            Err(e) if is_write_transport_or_ua_abort(&e) => Err(DaoBurnError::TransportAbort(e.text(0x35))),
            Err(e) => Err(DaoBurnError::Failed(e.text(0x35))),
        },
        Err(f) if is_write_transport_or_ua_abort(&f) => Err(DaoBurnError::TransportAbort(f.text(0x35))),
        Err(f) => Err(DaoBurnError::Failed(f.text(0x35))),
    }
}

fn run_close_cdb<D: ScsiTransport>(
    d: &mut D,
    cdb: &[u8; 10],
    cancel: &AtomicBool,
    ignore_seq_err: bool,
    poll_sleep: Duration,
    report_finalize: &impl Fn(Option<f64>, u64),
) -> Result<(), DaoBurnError> {
    let budget = Duration::from_secs(FINALIZE_TIMEOUT_S as u64);
    match d.exec_once(cdb, None, 60) {
        Ok(()) => wait_ready_progress_strict(d, cdb[0], cancel, true, budget, poll_sleep, report_finalize),
        Err(f) if f.in_progress() => {
            wait_ready_progress_strict(d, cdb[0], cancel, true, budget, poll_sleep, report_finalize)
        }
        Err(f) if is_write_transport_or_ua_abort(&f) => Err(DaoBurnError::TransportAbort(f.text(cdb[0]))),
        Err(f)
            if ignore_seq_err
                && (f.is_invalid_command()
                    || (f.win32.is_none()
                        && !f.unparsed_sense
                        && f.short_transfer.is_none()
                        && f.sense_key == 0x05
                        && matches!(f.asc, 0x2C | 0x72))) =>
        {
            Ok(())
        }
        Err(f) => Err(DaoBurnError::Failed(f.text(cdb[0]))),
    }
}

fn query_disc_status_strict<D: ScsiTransport>(d: &mut D) -> Result<Option<u8>, DaoBurnError> {
    let mut b = [0u8; 34];
    match d.exec_once(&READ_DISC_INFORMATION, Some(&mut b), TIMEOUT_S) {
        Ok(()) => Ok(Some(mmc::disc_status(&b))),
        Err(f) if is_write_transport_or_ua_abort(&f) => Err(DaoBurnError::TransportAbort(f.text(0x51))),
        Err(_) => Ok(None),
    }
}

/// Runs `0x5B CLOSE TRACK / SESSION / FINALIZE` strictly for `DvdrWriteMode::Incremental`.
/// In `DvdrWriteMode::Dao`, `0x35 SYNCHRONIZE CACHE` already writes Lead-Out and finalizes the
/// disc atomically, so `0x5B` is **never** sent (100% parity with `ImgBurn` and `growisofs`).
pub(super) fn finalize_post_sync_close<D: ScsiTransport>(
    d: &mut D,
    write_mode: DvdrWriteMode,
    cancel: &AtomicBool,
    poll_sleep: Duration,
    report_finalize: &impl Fn(Option<f64>, u64),
) -> Result<(), DaoBurnError> {
    if write_mode != DvdrWriteMode::Incremental {
        return Ok(());
    }
    run_close_cdb(d, &mmc::close_track(true, 1), cancel, true, poll_sleep, report_finalize)?;
    if query_disc_status_strict(d)? != Some(2) {
        run_close_cdb(d, &mmc::close_session(true), cancel, true, poll_sleep, report_finalize)?;
        if query_disc_status_strict(d)? != Some(2) {
            run_close_cdb(d, &mmc::finalize_disc(true), cancel, true, poll_sleep, report_finalize)?;
        }
    }
    Ok(())
}

/// Whether a failed `WRITE(10)` may be re-issued at the same LBA after waiting.
/// Never retries on Win32 transport timeouts (`ERROR_SEM_TIMEOUT = 121`),
/// `UNIT ATTENTION` (`SK = 0x06`), short transfers, or unparsed sense, because the
/// drive may already have committed or aborted the track (risking `05/21/02`).
pub(super) fn should_retry_write(f: &Failure) -> bool {
    f.write_busy()
}

pub(super) struct WriteChunkCtx<'a> {
    pub reserve_sectors: u32,
    pub write_mode: DvdrWriteMode,
    pub opc_outcome: &'a OpcOutcome,
    pub pause_stats: &'a mut WritePauseStats,
    pub smoothed_mb_s: f64,
    pub cancel: &'a AtomicBool,
    pub trace: &'a mut BurnTrace,
    pub on_progress: &'a (dyn Fn(f64, &str) + Send + Sync),
}

pub(super) fn write_chunk_with_busy_retry<D: ScsiTransport>(
    d: &mut D,
    lba: u32,
    blocks: u32,
    chunk_slice: &mut [u8],
    ctx: &mut WriteChunkCtx<'_>,
) -> Result<(), DaoBurnError> {
    let bytes = chunk_slice.len();
    let req_bytes = bytes as u32;
    let cdb = mmc::write10(lba, blocks as u16);
    let retry_deadline = Instant::now() + Duration::from_secs(WRITE_TIMEOUT_S as u64);
    let mut last_busy_ui = Instant::now();
    let mut pause_started: Option<Instant> = None;
    let mut pause_retries = 0u32;
    let mut pause_sense = (0u8, 0u8, 0u8);
    loop {
        if ctx.cancel.load(Ordering::Relaxed) {
            d.sync_cache_immed();
            return Err(DaoBurnError::Cancelled);
        }
        // Sent once, never repeated on UNIT ATTENTION, Win32 transport timeout, short write,
        // or unparsed sense: after a bus reset or timeout the drive's track state is unknown.
        let write_started = Instant::now();
        let write_res = d.exec_write_once(&cdb, chunk_slice, WRITE_TIMEOUT_S);
        let write_elapsed_ms = write_started.elapsed().as_millis();
        let is_busy_err = matches!(&write_res, Err(f) if should_retry_write(f));
        if write_elapsed_ms >= SLOW_WRITE_LOG_MS
            || (write_res.is_err() && (!is_busy_err || pause_retries == 0 || pause_retries % 50 == 0))
        {
            ctx.trace.log(&format_write10_trace(
                lba,
                blocks,
                req_bytes,
                WRITE_TIMEOUT_S,
                write_elapsed_ms,
                &write_res,
            ));
        }
        match write_res {
            Ok(_) => {
                if let Some(t0) = pause_started {
                    let ms = t0.elapsed().as_millis() as u64;
                    ctx.pause_stats.record(lba, ms, pause_retries, pause_sense);
                    if ms >= 250 {
                        ctx.trace.log(&format!(
                            "write_busy pause cleared at LBA {lba}: {ms}ms retries={pause_retries} sense={:02X}/{:02X}/{:02X}",
                            pause_sense.0, pause_sense.1, pause_sense.2
                        ));
                    }
                }
                return Ok(());
            }
            Err(f) if should_retry_write(&f) => {
                let pause_t0 = *pause_started.get_or_insert_with(Instant::now);
                pause_retries += 1;
                pause_sense = (f.sense_key, f.asc, f.ascq);
                let mut busy_ctx = BusyWaitCtx {
                    lba,
                    write_sectors: ctx.reserve_sectors,
                    smoothed_mb_s: ctx.smoothed_mb_s,
                    pause_started: pause_t0,
                    pause_retries,
                    retry_deadline,
                    last_busy_ui: &mut last_busy_ui,
                    cancel: ctx.cancel,
                    on_progress: ctx.on_progress,
                };
                match wait_after_write_busy(&mut busy_ctx) {
                    Ok(true) => {}
                    Ok(false) => {
                        if let Some(t0) = pause_started {
                            ctx.pause_stats.record(
                                lba,
                                t0.elapsed().as_millis() as u64,
                                pause_retries,
                                pause_sense,
                            );
                        }
                        let diag = build_burn_diag_for_failure(
                            ctx.write_mode,
                            ctx.opc_outcome,
                            ctx.pause_stats,
                            lba,
                            &f,
                        );
                        ctx.trace
                            .log(&format!("WRITE(10) timeout at LBA {lba}: {} [{diag}]", f.text(0x2A)));
                        return Err(DaoBurnError::Failed(format_write_failure_with_diag(
                            &f,
                            lba,
                            Some(&diag),
                        )));
                    }
                    Err(e) => {
                        if should_sync_cache_on_write_err(&e) {
                            d.sync_cache_immed();
                        }
                        return Err(e);
                    }
                }
            }
            Err(f) => {
                if let Some(t0) = pause_started {
                    ctx.pause_stats.record(
                        lba,
                        t0.elapsed().as_millis() as u64,
                        pause_retries,
                        pause_sense,
                    );
                }
                let diag = build_burn_diag_for_failure(
                    ctx.write_mode,
                    ctx.opc_outcome,
                    ctx.pause_stats,
                    lba,
                    &f,
                );
                ctx.trace
                    .log(&format!("WRITE(10) Err at LBA {lba}: {} [{diag}]", f.text(0x2A)));
                let msg = format_write_failure_with_diag(&f, lba, Some(&diag));
                if is_write_transport_or_ua_abort(&f) {
                    return Err(DaoBurnError::TransportAbort(msg));
                }
                return Err(DaoBurnError::Failed(msg));
            }
        }
    }
}

/// Waits for `TEST UNIT READY` after `RESERVE TRACK` without swallowing `UNIT ATTENTION`
/// (`SK=06`), `Win32` transport errors (`121`), or unparsed sense: a reset after track
/// reservation wipes mode page `0x05` / track state and must abort before `WRITE(10)`.
pub(super) fn wait_ready_after_reserve<D: ScsiTransport>(
    d: &mut D,
    cancel: &AtomicBool,
    max_wait: Duration,
) -> Result<(), DaoBurnError> {
    let deadline = Instant::now() + max_wait;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Cancelled);
        }
        match d.exec_once(&TEST_UNIT_READY, None, 15) {
            Ok(()) => return Ok(()),
            Err(f) if is_write_transport_or_ua_abort(&f) => {
                return Err(DaoBurnError::TransportAbort(f.text(0x00)));
            }
            Err(f) if f.write_busy() => {
                if Instant::now() >= deadline {
                    return Err(DaoBurnError::Failed(f.text(0x00)));
                }
                sleep_cancellable(cancel, Duration::from_millis(250))?;
            }
            Err(f) => return Err(DaoBurnError::Failed(f.text(0x00))),
        }
    }
}

/// Burns a blank single-layer `DVD-R` via direct SCSI MMC-5 (`Incremental` or `DAO`).
/// Returns `DaoBurnError::Unsupported` only before sending any `WRITE(10)` so callers can fall
/// back to IMAPI2 safely (when `debug.test_write == false`).
pub(super) fn burn_dvdr_direct(req: &BurnRequest<'_>, tray_reloaded: &mut bool) -> Result<(), DaoBurnError> {
    let drive_id = req.drive_id;
    let iso = req.iso;
    let speed = req.speed;
    let verify = req.verify;
    let perform_opc = req.perform_opc;
    let write_mode = req.write_mode;
    let debug = req.debug;
    let cancel = req.cancel;
    let on_progress = req.on_progress;
    const BUFFER_POOL_COUNT: usize = 1024;

    let _prio = BurnThreadPriority::enter();
    let _cdb_trace = CdbTraceGuard::enter(debug.full_cdb_trace || env_cdb_trace_enabled(), Some(iso));
    let (effective_verify, effective_opc) = effective_opc_and_verify(verify, perform_opc, debug);
    let mut trace = BurnTrace::open();
    trace.log(&format!(
        "START drive={drive_id} speed={speed}x verify={effective_verify}(req={verify}) opc={effective_opc}(req={perform_opc}) mode={} test_write={} max_sectors={:?} full_cdb_trace={} iso={iso}",
        write_mode.label(),
        debug.test_write,
        debug.max_sectors,
        debug.full_cdb_trace
    ));

    let outcome: Result<WritePauseStats, DaoBurnError> = (|| {
        {
            let mut probe = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
            for _ in 0..3 {
                if probe.exec(&TEST_UNIT_READY, None).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let prof = probe.current_profile();
            let st = probe.disc_status();
            trace.log(&format!("PROBE profile={prof:?} disc_status={st:?}"));
            if prof != Some(mmc::PROFILE_DVDR_SEQ) || st != Some(0) {
                return Err(DaoBurnError::Unsupported);
            }
        }
        let mut d = open_locked_for_burn(drive_id).map_err(DaoBurnError::Failed)?;
        trace.log(&format!(
            "LOCKED lock_mode={} vol_lock={} dismount={} mcn_off={} exclusive={}",
            d.lock_mode,
            d.vol_locked,
            d.dismount_state.label(),
            d.mcn_disabled,
            d.exclusive_locked
        ));

        let file = File::open(iso).map_err(|e| DaoBurnError::Failed(format!("无法打开镜像：{e}")))?;
        let file_len = file.metadata().map_err(|e| DaoBurnError::Failed(format!("读取镜像信息失败：{e}")))?.len();
        if file_len == 0 {
            return Err(DaoBurnError::Failed("镜像文件为空".into()));
        }
        let file_sectors = u32::try_from(file_len.div_ceil(2048))
            .map_err(|_| DaoBurnError::Failed("镜像大小超出 32 位扇区范围".into()))?;
        let reserve_sectors = effective_reserve_sectors(file_sectors, debug);
        let write_sectors = effective_write_sectors(file_sectors, debug);
        let skip_sync_cache = should_skip_sync_cache_after_write(file_sectors, debug);

        let mut track_buf = AlignedBuffer::new_zeroed(40);
        if d.exec(&mmc::read_track_info(1, track_buf.as_slice().len() as u16), Some(track_buf.as_mut_slice())).is_ok() {
            let free_opt = mmc::parse_track_free_blocks(track_buf.as_slice());
            trace.log(&format!(
                "READ TRACK INFO(1): free={free_opt:?} reserve_sectors={reserve_sectors} write_sectors={write_sectors}"
            ));
            if let Some(free) = free_opt {
                if reserve_sectors > free {
                    return Err(DaoBurnError::Failed(format!("镜像有 {reserve_sectors} 个扇区，光盘只剩 {free} 个")));
                }
            }
        }

        let mut lock = DaoTrayLock(&mut *d, false);
        let chunk_sectors = query_max_transfer_sectors(lock.0);
        let chunk_capacity = chunk_sectors as usize * 2048;
        trace.log(&format!(
            "TRANSFER chunk_sectors={chunk_sectors} chunk_bytes={chunk_capacity} pool={BUFFER_POOL_COUNT} write_timeout_s={WRITE_TIMEOUT_S} write_sectors={write_sectors} reserve_sectors={reserve_sectors}"
        ));
        let _ = lock.0.exec(&mmc::prevent_medium_removal(true), None);
        let _ = lock.0.exec(&mmc::sync_cache(false), None);

        let (wrc, end_lba, read_kbps, write_kbps, listed_speeds) =
            pick_dao_speed(lock.0, speed, reserve_sectors.saturating_sub(1));
        trace.log(&format!(
            "SPEED listed={listed_speeds:?} -> chosen=(wrc={wrc}, end_lba={end_lba}, read_kbps={read_kbps}, write_kbps={write_kbps})"
        ));
        let stream_raw = mmc::set_streaming_descriptor(wrc, end_lba, read_kbps, write_kbps);
        let mut stream_desc = AlignedBuffer::from_slice(&stream_raw);
        match lock.0.exec_out(&mmc::set_streaming_cdb(stream_desc.as_slice().len() as u16), stream_desc.as_mut_slice(), TIMEOUT_S) {
            Ok(()) => trace.log(&format!("SET STREAMING Ok: {}", hex_preview(stream_desc.as_slice()))),
            Err(f) => {
                trace.log(&format!("SET STREAMING Err {} -> fallback SET CD SPEED", f.text(0xB6)));
                let _ = lock.0.exec(&mmc::set_write_speed(0xFFFF, write_kbps.min(u16::MAX as u32) as u16), None);
            }
        }
        on_progress(0.0, &format!("写入速度 {}x ({})", (write_kbps as f64 / 138.5).round() / 10.0, write_mode.label()));

        let mut mp_2a = AlignedBuffer::new_zeroed(0xFC);
        let mp_2a_ok = match lock.0.exec(&mmc::mode_sense_10(0x2A, mp_2a.as_slice().len() as u16), Some(mp_2a.as_mut_slice())) {
            Ok(()) => {
                trace.log(&format!("MODE SENSE 2A Ok: {}", hex_preview(mp_2a.as_slice())));
                true
            }
            Err(f) => {
                trace.log(&format!("MODE SENSE 2A Err: {}", f.text(0x5A)));
                false
            }
        };
        if debug.test_write && (!mp_2a_ok || !mmc::mode_page_2a_supports_test_write(mp_2a.as_slice())) {
            return Err(DaoBurnError::Failed(
                "当前光驱未声明支持 Test Write 模拟刻录（Mode Page 0x2A TestWrite=0），已安全中止以保护光盘".into(),
            ));
        }
        let mut gp_nom = AlignedBuffer::new_zeroed(24);
        match lock.0.exec(&mmc::get_performance_nominal_write(1), Some(gp_nom.as_mut_slice())) {
            Ok(()) => trace.log(&format!("GET PERF 0x14 Ok: {}", hex_preview(gp_nom.as_slice()))),
            Err(f) => trace.log(&format!("GET PERF 0x14 Err: {}", f.text(0xAC))),
        }

        let mut mp_cur = AlignedBuffer::new_zeroed(0xFC);
        match lock.0.exec(&mmc::mode_sense_10(0x05, mp_cur.as_slice().len() as u16), Some(mp_cur.as_mut_slice())) {
            Ok(()) => trace.log(&format!("MODE SENSE 05 initial Ok: {}", hex_preview(mp_cur.as_slice()))),
            Err(f) => trace.log(&format!("MODE SENSE 05 initial Err: {}", f.text(0x5A))),
        }

        let mut mp_def = AlignedBuffer::new_zeroed(0xFC);
        if lock.0.exec(&mmc::mode_sense_10_defaults(0x05, mp_def.as_slice().len() as u16), Some(mp_def.as_mut_slice())).is_ok() {
            trace.log(&format!("MODE SENSE 85 defaults: {}", hex_preview(mp_def.as_slice())));
            if let Some(reset_vec) = mmc::build_mode_page_05_reset(mp_def.as_slice()) {
                let mut reset_page = AlignedBuffer::from_slice(&reset_vec);
                if let Ok(len) = u16::try_from(reset_page.as_slice().len()) {
                    let r = lock.0.exec_out(&mmc::mode_select_10(len), reset_page.as_mut_slice(), TIMEOUT_S);
                    trace.log(&format!("MODE SELECT reset ({len}B): {:?}", r.as_ref().err().map(|f| f.text(0x55))));
                }
            }
        }

        let mut feat_0021 = AlignedBuffer::new_zeroed(0xFC);
        let feat_ok = lock.0
            .exec(&mmc::get_config_feature(0x0021, feat_0021.as_slice().len() as u16), Some(feat_0021.as_mut_slice()))
            .is_ok();
        let feat_opt = feat_ok.then_some(feat_0021.as_slice());
        trace.log(&format!(
            "GET CONFIG 0x0021 ok={feat_ok} has_link_16={} raw={}",
            feat_opt.is_some_and(mmc::feature_0021_has_link_size_16),
            hex_preview(feat_0021.as_slice())
        ));

        let mut mp_buf = AlignedBuffer::new_zeroed(0xFC);
        lock.0
            .exec(&mmc::mode_sense_10(0x05, mp_buf.as_slice().len() as u16), Some(mp_buf.as_mut_slice()))
            .map_err(|_| DaoBurnError::Unsupported)?;
        let test_bit = if debug.test_write { 0x10 } else { 0x00 };
        let mut mode_applied = false;
        match write_mode {
            DvdrWriteMode::Dao => {
                for with_link_size in dao_link_size_order(feat_opt) {
                    let Some(page_vec) = mmc::build_mode_page_05_dao_with_test(mp_buf.as_slice(), with_link_size, debug.test_write) else {
                        return Err(DaoBurnError::Unsupported);
                    };
                    let mut page = AlignedBuffer::from_slice(&page_vec);
                    let page_len = u16::try_from(page.as_slice().len()).map_err(|_| DaoBurnError::Unsupported)?;
                    let preview = hex_preview(&page.as_slice()[8..]);
                    match lock.0.exec_out(&mmc::mode_select_10(page_len), page.as_mut_slice(), TIMEOUT_S) {
                        Ok(()) => {
                            trace.log(&format!("MODE SELECT DAO (with_link={with_link_size} test_write={}) Ok: {preview}", debug.test_write));
                            mode_applied = true;
                            break;
                        }
                        Err(f) => trace.log(&format!("MODE SELECT DAO (with_link={with_link_size} test_write={}) Err {}: {preview}", debug.test_write, f.text(0x55))),
                    }
                }
            }
            DvdrWriteMode::Incremental => {
                let has_link_16 = feat_opt.is_some_and(mmc::feature_0021_has_link_size_16);
                for &(b10, b11, ls, pkt) in incremental_mode_page_candidates(has_link_16) {
                    let b10_eff = b10 | test_bit;
                    let Some(page_vec) = mmc::build_mode_page_05_incremental(mp_buf.as_slice(), b10_eff, b11, ls, pkt) else {
                        return Err(DaoBurnError::Unsupported);
                    };
                    let mut page = AlignedBuffer::from_slice(&page_vec);
                    let page_len = u16::try_from(page.as_slice().len()).map_err(|_| DaoBurnError::Unsupported)?;
                    let preview = hex_preview(&page.as_slice()[8..]);
                    match lock.0.exec_out(&mmc::mode_select_10(page_len), page.as_mut_slice(), TIMEOUT_S) {
                        Ok(()) => {
                            trace.log(&format!("MODE SELECT INC ({b10_eff:02X} {b11:02X}) Ok: {preview}"));
                            mode_applied = true;
                            break;
                        }
                        Err(f) => trace.log(&format!("MODE SELECT INC ({b10_eff:02X} {b11:02X}) Err {}: {preview}", f.text(0x55))),
                    }
                }
            }
        }
        if !mode_applied {
            return Err(DaoBurnError::Unsupported);
        }

        let mut check_buf = AlignedBuffer::new_zeroed(0xFC);
        lock.0
            .exec(&mmc::mode_sense_10(0x05, check_buf.as_slice().len() as u16), Some(check_buf.as_mut_slice()))
            .map_err(|_| DaoBurnError::Unsupported)?;
        trace.log(&format!("MODE SENSE 05 verify: {}", hex_preview(check_buf.as_slice())));
        let check_slice = check_buf.as_slice();
        let bdl = u16::from_be_bytes([check_slice[6], check_slice[7]]) as usize;
        let p = 8 + bdl;
        let expected_write_type = match write_mode {
            DvdrWriteMode::Incremental => 0,
            DvdrWriteMode::Dao => 2,
        };
        let mode_ok = check_slice
            .get(p + 2)
            .is_some_and(|v| (v & 0x10) == test_bit && (v & 0x0F) == expected_write_type);
        if !mode_ok {
            trace.log(&format!("MODE SENSE 05 mismatch: p={p} b2={:?} expected_test_bit={test_bit:#x}", check_slice.get(p + 2)));
            if debug.test_write {
                return Err(DaoBurnError::Failed(
                    "光驱未接受 Mode Page 0x05 Test Write 标志，已安全中止以防止误刻实盘".into(),
                ));
            }
            return Err(DaoBurnError::Unsupported);
        }

        let mut opc_outcome = if effective_opc {
            match run_opc(lock.0, cancel, &mut trace, on_progress) {
                Ok(o) => o,
                Err(e) => {
                    if matches!(e, DaoBurnError::TransportAbort(_)) {
                        lock.1 = true;
                    }
                    return Err(e);
                }
            }
        } else {
            OpcOutcome::Disabled
        };

        if write_mode == DvdrWriteMode::Dao {
            match lock.0.exec_once(&mmc::reserve_track(reserve_sectors), None, 30) {
                Ok(()) => trace.log(&format!("RESERVE TRACK({reserve_sectors}) Ok")),
                Err(f) if f.in_progress() => {
                    trace.log(&format!("RESERVE TRACK({reserve_sectors}) in_progress {} -> waiting", f.text(0x53)));
                    if let Err(e) = wait_ready_after_reserve(lock.0, cancel, Duration::from_secs(30)) {
                        if matches!(e, DaoBurnError::TransportAbort(_)) {
                            lock.1 = true;
                        }
                        return Err(e);
                    }
                }
                Err(f) if f.is_invalid_command() => return Err(DaoBurnError::Unsupported),
                Err(f) => {
                    trace.log(&format!("RESERVE TRACK({reserve_sectors}) Err {}", f.text(0x53)));
                    if is_write_transport_or_ua_abort(&f) {
                        lock.1 = true;
                        return Err(DaoBurnError::TransportAbort(f.text(0x53)));
                    }
                    return Err(DaoBurnError::Failed(f.text(0x53)));
                }
            }

            if effective_opc && should_retry_opc_after_reserve(&opc_outcome) {
                let retry_outcome = match run_opc(lock.0, cancel, &mut trace, on_progress) {
                    Ok(o) => o,
                    Err(e) => {
                        if matches!(e, DaoBurnError::TransportAbort(_)) {
                            lock.1 = true;
                        }
                        return Err(e);
                    }
                };
                trace.log(&format!("SEND OPC post-reserve retry: {retry_outcome:?}"));
                opc_outcome = match (&opc_outcome, &retry_outcome) {
                    (OpcOutcome::Done { elapsed_ms: prev }, OpcOutcome::Done { elapsed_ms: next }) if prev >= next => opc_outcome,
                    _ => retry_outcome,
                };
            }
        }

        let mut init_cap = AlignedBuffer::new_zeroed(12);
        match lock.0.exec_once(&mmc::read_buffer_capacity(), Some(init_cap.as_mut_slice()), 5) {
            Ok(()) => {
                let parsed = mmc::parse_buffer_capacity(init_cap.as_slice());
                trace.log(&format!("INIT 0x5C: parsed={parsed:?} raw={}", hex_preview(init_cap.as_slice())));
            }
            Err(f) if is_write_transport_or_ua_abort(&f) => {
                let msg = format!("写入前缓存探测异常中止：{}", f.text(0x5C));
                trace.log(&format!("INIT 0x5C transport/UA abort: {}", f.text(0x5C)));
                lock.1 = true;
                return Err(DaoBurnError::TransportAbort(msg));
            }
            Err(f) => trace.log(&format!("INIT 0x5C failed (non-fatal): {}", f.text(0x5C))),
        }

        on_progress(0.0, &format!("写入数据 ({})", write_mode.label()));
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(u32, usize, AlignedBuffer), String>>(BUFFER_POOL_COUNT);
        let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel::<AlignedBuffer>(BUFFER_POOL_COUNT);
        for _ in 0..BUFFER_POOL_COUNT {
            let _ = recycle_tx.send(AlignedBuffer::new_zeroed(chunk_capacity));
        }

        struct PrefillDoneGuard(Arc<(Mutex<(usize, bool)>, Condvar)>);
        impl Drop for PrefillDoneGuard {
            fn drop(&mut self) {
                if let Ok(mut state) = self.0 .0.lock() {
                    state.1 = true;
                    self.0 .1.notify_all();
                }
            }
        }

        let prefill = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
        let reader_stop = Arc::new(AtomicBool::new(false));
        let reader_thread = {
            let reader_stop = reader_stop.clone();
            let reader_prefill = prefill.clone();
            std::thread::spawn(move || {
                let _prefill_done = PrefillDoneGuard(reader_prefill.clone());
                let mut reader = BufReader::with_capacity(4 << 20, file);
                let mut lba = 0u32;
                while lba < write_sectors && !reader_stop.load(Ordering::Relaxed) {
                    let blocks = chunk_sectors.min(write_sectors - lba);
                    let bytes = blocks as usize * 2048;
                    let mut chunk = match recycle_rx.recv() {
                        Ok(buf) => buf,
                        Err(_) => return,
                    };
                    let slice = chunk.as_mut_slice();
                    let mut filled = 0usize;
                    while filled < bytes {
                        match reader.read(&mut slice[filled..bytes]) {
                            Ok(0) => break,
                            Ok(n) => filled += n,
                            Err(e) => {
                                let _ = tx.send(Err(format!("读取镜像失败：{e}")));
                                return;
                            }
                        }
                    }
                    if filled < bytes {
                        slice[filled..bytes].fill(0);
                    }
                    if tx.send(Ok((blocks, bytes, chunk))).is_err() {
                        return;
                    }
                    if let Ok(mut state) = reader_prefill.0.lock() {
                        state.0 += 1;
                        reader_prefill.1.notify_all();
                    }
                    lba += blocks;
                }
            })
        };

        let total_chunks = write_sectors.div_ceil(chunk_sectors) as usize;
        let prefill_target = total_chunks.min(BUFFER_POOL_COUNT);
        {
            let prefill_deadline = Instant::now() + Duration::from_secs(8);
            if let Ok(mut guard) = prefill.0.lock() {
                while guard.0 < prefill_target && !guard.1 && !cancel.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if now >= prefill_deadline {
                        break;
                    }
                    let wait_for = (prefill_deadline - now).min(Duration::from_millis(50));
                    let res = prefill.1.wait_timeout(guard, wait_for).unwrap_or_else(|e| e.into_inner());
                    guard = res.0;
                }
            }
        }

        let mut pause_stats = WritePauseStats::default();
        let write_res: Result<(), DaoBurnError> = (|| {
            let mut last_report = Instant::now();
            let mut last_report_lba = 0u32;
            let mut smoothed_mb_s = 0.0f64;
            let mut lba = 0u32;

            while lba < write_sectors {
                if cancel.load(Ordering::Relaxed) {
                    lock.0.sync_cache_immed();
                    return Err(DaoBurnError::Cancelled);
                }
                let (blocks, bytes, mut chunk) = match rx.recv() {
                    Ok(Ok(triple)) => triple,
                    Ok(Err(e)) => return Err(DaoBurnError::Failed(e)),
                    Err(_) => return Err(DaoBurnError::Failed("镜像读取线程意外结束".into())),
                };

                let mut chunk_ctx = WriteChunkCtx {
                    reserve_sectors: write_sectors,
                    write_mode,
                    opc_outcome: &opc_outcome,
                    pause_stats: &mut pause_stats,
                    smoothed_mb_s,
                    cancel,
                    trace: &mut trace,
                    on_progress,
                };
                write_chunk_with_busy_retry(
                    &mut *lock.0,
                    lba,
                    blocks,
                    &mut chunk.as_mut_slice()[..bytes],
                    &mut chunk_ctx,
                )?;
                let _ = recycle_tx.send(chunk);
                if lba == 0 {
                    poll_buffer_capacity_after_first_write(
                        &mut *lock.0,
                        &mut init_cap,
                        cancel,
                        &mut trace,
                        Duration::from_secs(5),
                    )?;
                }
                lba += blocks;
                let dt = last_report.elapsed().as_secs_f64();
                if dt >= 0.5 || lba >= write_sectors {
                    if dt >= 0.4 && lba > last_report_lba {
                        let inst_mb_s = ((lba - last_report_lba) as f64 * 2048.0) / dt / 1e6;
                        smoothed_mb_s = if smoothed_mb_s <= 0.0 {
                            inst_mb_s
                        } else {
                            0.6 * inst_mb_s + 0.4 * smoothed_mb_s
                        };
                    }
                    last_report = Instant::now();
                    last_report_lba = lba;
                    let pct = (lba as f64 * 99.0 / write_sectors.max(1) as f64).clamp(0.0, 99.0);
                    if smoothed_mb_s > 0.05 {
                        let x = smoothed_mb_s / 1.385;
                        on_progress(pct, &format!("写入数据 · {x:.1}x ({smoothed_mb_s:.1} MB/s)"));
                    } else {
                        on_progress(pct, "写入数据");
                    }
                }
            }
            Ok(())
        })();

        reader_stop.store(true, Ordering::Relaxed);
        drop(rx);
        drop(recycle_tx);
        let _ = reader_thread.join();
        if matches!(write_res, Err(DaoBurnError::TransportAbort(_))) {
            lock.1 = true;
        }
        write_res?;

        if skip_sync_cache {
            trace.log(&format!(
                "TEST_WRITE truncated at write_sectors={write_sectors}/{reserve_sectors} -> skipping SYNC CACHE before mandatory tray reload"
            ));
            return Ok(pause_stats);
        }

        let finalize_started = Instant::now();
        let finalize_verb = if debug.test_write { "刷新模拟缓存" } else { "封盘" };
        let report_finalize = |pct: Option<f64>, _step_secs: u64| {
            let total_secs = finalize_started.elapsed().as_secs();
            if let Some(p) = pct {
                on_progress((99.0 + p * 0.009).clamp(99.0, 99.9), &format!("{finalize_verb} · {p:.0}% ({total_secs}s)"));
            } else {
                on_progress(99.0, &format!("{finalize_verb} ({total_secs}s)"));
            }
        };
        on_progress(99.0, finalize_verb);
        if let Err(e) = run_sync_cache_finalize(lock.0, cancel, Duration::from_millis(1000), &report_finalize) {
            if matches!(e, DaoBurnError::TransportAbort(_)) {
                lock.1 = true;
            }
            return Err(e);
        }

        if debug.test_write {
            return Ok(pause_stats);
        }

        if let Err(e) = finalize_post_sync_close(lock.0, write_mode, cancel, Duration::from_millis(1000), &report_finalize) {
            if matches!(e, DaoBurnError::TransportAbort(_)) {
                lock.1 = true;
            }
            return Err(e);
        }

        if effective_verify {
            on_progress(99.5, "校验刻录结果");
            verify_written_spots(lock.0, iso, file_len, file_sectors, cancel).map_err(map_wait_err)?;
        }

        on_progress(100.0, "刻录完成");
        trace.log(&format!(
            "DONE ok ({})",
            pause_stats.summary().unwrap_or_else(|| "no pauses".to_string())
        ));
        Ok(pause_stats)
    })();

    if should_reload_tray_after_test_write(debug.test_write, &outcome) {
        *tray_reloaded = true;
        let (reloaded, disc_st) = reload_tray_after_test_write(drive_id, &mut |m| trace.log(m), on_progress);
        match &outcome {
            Ok(pause_stats) => {
                if reloaded {
                    on_progress(100.0, "模拟刻录完成（激光未写盘，光盘仍为空白）");
                } else {
                    on_progress(100.0, "模拟刻录完成（请手动弹出并合上光驱托盘以刷新空白盘状态）");
                }
                trace.log(&format!(
                    "DONE test_write ok reloaded={reloaded} disc_status={disc_st:?} ({})",
                    pause_stats.summary().unwrap_or_else(|| "no pauses".to_string())
                ));
            }
            Err(err) => {
                trace.log(&format!(
                    "TEST_WRITE cleanup reload after err={err:?}: reloaded={reloaded} disc_status={disc_st:?}"
                ));
            }
        }
    } else if debug.test_write {
        trace.log("WARN TEST_WRITE skipping tray reload due to TransportAbort");
    }

    outcome.map(|_| ())
}
