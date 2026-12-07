//! Windows backend: IOCTL_SCSI_PASS_THROUGH_DIRECT.
//!
//! There is no drutil to ask here, so the drive is questioned with the same MMC
//! commands the other transports send: INQUIRY for the model, GET CONFIGURATION for
//! what is loaded, READ DISC INFORMATION for whether it is blank, READ CAPACITY for
//! its size. SPTI carries FUA and SET CD SPEED, so a timed read is byte-for-byte the
//! command macOS sends over IOKit.

mod dao;
mod growisofs;
mod locking;
mod sptd;
mod trace;

#[cfg(test)]
mod tests;

pub use sptd::WinDrive;

use super::{BurnDebugOptions, DvdrWriteMode, OpticalDriveInfo, TimedDrive, WindowsBurnEngine};
use dao::burn_dvdr_direct;
use growisofs::{burn_with_growisofs, find_growisofs_exe};
use locking::reload_tray_after_test_write;
use sptd::{
    open_handle, open_rw, StorageDeviceNumber, DEVICE_ACCESS, DEVICE_PREFIX, DEVICE_SCAN,
    IOCTL_STORAGE_GET_DEVICE_NUMBER,
};
use trace::open_burn_log_with_fallback;
use std::ffi::c_void;
use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Guards `list()` against probing `\\.\CdRomN` handles while a burn or erase is active.
static BURN_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

struct BurnActivityGuard;

impl BurnActivityGuard {
    fn enter() -> Self {
        BURN_IN_PROGRESS.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for BurnActivityGuard {
    fn drop(&mut self) {
        BURN_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

pub fn open(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    Ok(Box::new(open_rw(id)?))
}

/// Write speeds Windows offers for this drive and the disc in it, in the units its burn
/// interface uses. IMAPI2 is the only place Windows reports the pair: the SCSI command the
/// other backends use answers with zeroed descriptors on this drive.
///
/// Cached, because the answer only changes when the media does and asking costs a process.
fn imapi_write_speeds(id: &str, media_key: (u32, bool)) -> Vec<u32> {
    static CACHE: Mutex<Option<(String, (u32, bool), Vec<u32>)>> = Mutex::new(None);
    let mut cache = match CACHE.lock() {
        Ok(c) => c,
        Err(e) => e.into_inner(),
    };
    if let Some((cached_id, cached_key, speeds)) = cache.as_ref() {
        if cached_id == id && *cached_key == media_key {
            return speeds.clone();
        }
    }
    let speeds = match drive_letter(id) {
        Some(letter) => query_write_speeds(&format!("{letter}\\")),
        None => Vec::new(),
    };
    *cache = Some((id.to_string(), media_key, speeds.clone()));
    speeds
}

fn query_write_speeds(volume: &str) -> Vec<u32> {
    let script = format!(
        r#"$ProgressPreference = 'SilentlyContinue'
$ErrorActionPreference = 'Stop'
$target = '{volume}'
try {{
  $master = New-Object -ComObject IMAPI2.MsftDiscMaster2
  foreach ($entry in $master) {{
    $recorder = New-Object -ComObject IMAPI2.MsftDiscRecorder2
    $recorder.InitializeDiscRecorder($entry)
    if (@($recorder.VolumePathNames) -notcontains $target) {{ continue }}
    $format = New-Object -ComObject IMAPI2.MsftDiscFormat2Data
    $format.Recorder = $recorder
    if (-not $format.IsCurrentMediaSupported($recorder)) {{ break }}
    $raw = @($format.SupportedWriteSpeedDescriptors | ForEach-Object {{ [int]$_.WriteSpeed }})
    'SPEEDS:' + ($raw -join ',')
    break
  }}
}} catch {{ }}
'SPEEDS:'"#,
        volume = volume.replace('\'', "''"),
    );
    let encoded = {
        use base64::Engine;
        let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    };
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded])
        .output();
    let Ok(out) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find_map(|l| l.trim().strip_prefix("SPEEDS:")).unwrap_or("");
    line.split(',')
        .filter_map(|v| v.trim().parse::<u32>().ok())
        .filter(|v| *v > 0)
        .collect()
}

/// Descriptor value to write speed multiple. One DVD speed is 692.5 sectors per second and
/// one CD speed is 75; the figure was confirmed against a timed burn (see the module tests).
fn multiples_per_x(media_type: &str) -> f32 {
    if media_type.to_ascii_uppercase().contains("CD") {
        75.0
    } else {
        692.5
    }
}

/// The speeds to offer, rounded to the multiples the page shows, with the drive's ceiling.
fn speeds_to_offer(raw: &[u32], media_type: &str) -> (Vec<u8>, u8) {
    let per_x = multiples_per_x(media_type);
    let mut speeds: Vec<u8> = raw
        .iter()
        .map(|v| (*v as f32 / per_x).round() as u8)
        .filter(|x| (1..=48).contains(x))
        .collect();
    speeds.sort_unstable();
    speeds.dedup();
    let max = speeds.iter().copied().max().unwrap_or(0);
    (speeds, max)
}

/// The drive letter Windows gave this drive, so a tool that wants one can be handed
/// it. The letter belongs to the drive, so it is there with a blank disc and even
/// with no disc at all.
pub fn drive_letter(id: &str) -> Option<String> {
    let target = device_number(id)?;
    (b'A'..=b'Z').find_map(|c| {
        let root = format!("{}:", c as char);
        (device_number(&format!(r"\\.\{root}"))? == target).then_some(root)
    })
}

/// The shell's own Eject, the one the drive's context menu runs.
pub fn eject(id: &str) -> Result<(), String> {
    let letter = drive_letter(id).ok_or_else(|| "找不到这个光驱的盘符".to_string())?;
    let script = format!("(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{letter}').InvokeVerb('Eject')");
    match Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("光驱没有弹出，可能有别的程序正在使用这张光盘".into()),
        Err(e) => Err(format!("PowerShell 运行不了：{e}")),
    }
}

/// The identity behind a device name: same drive, same triple, however it was opened.
fn device_number(id: &str) -> Option<StorageDeviceNumber> {
    let d = open_handle(id, 0).ok()?;
    let mut n = StorageDeviceNumber::default();
    let mut got = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            d.h,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            std::ptr::null(),
            0,
            &mut n as *mut StorageDeviceNumber as *mut c_void,
            std::mem::size_of::<StorageDeviceNumber>() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(n)
}

/// What the cheap check can say about the medium since the last full report.
enum MediaEvent {
    /// Same medium, still loaded.
    Unchanged,
    /// Nothing loaded, as far as the last report knows.
    Absent,
    /// Something was put in, taken out, or the drive cannot say: ask the drive properly.
    Changed,
}

/// The last report per drive. The page asks every three seconds, and re-reading the
/// medium that often makes the drive hunt audibly for nothing.
static REPORTS: Mutex<Vec<(String, OpticalDriveInfo)>> = Mutex::new(Vec::new());

/// Every optical drive on the machine, with whatever is in it. Device numbers can
/// have gaps and a drive without a disc has no letter at all, so the names are
/// walked rather than the volumes.
pub fn list(force: bool) -> Vec<OpticalDriveInfo> {
    let mut reports = match REPORTS.lock() {
        Ok(r) => r,
        Err(e) => e.into_inner(),
    };
    if BURN_IN_PROGRESS.load(Ordering::Acquire) {
        return reports.iter().map(|(_, info)| info.clone()).collect();
    }
    let mut drives = Vec::new();
    for i in 0..DEVICE_SCAN {
        let id = format!("{DEVICE_PREFIX}{i}");
        let Ok(mut d) = open_handle(&id, DEVICE_ACCESS) else { continue };
        let slot = reports.iter().position(|(key, _)| *key == id);
        let cached = if force { None } else { slot.map(|s| reports[s].1.clone()) };
        // Only a change is worth a full probe: everything else would just wake the drive.
        let info = match (d.media_event(), cached) {
            (MediaEvent::Unchanged, Some(info)) if info.media_present => info,
            (MediaEvent::Absent, Some(info)) if !info.media_present => info,
            _ => {
                let info = d.info(&id);
                match slot {
                    Some(s) => reports[s].1 = info.clone(),
                    None => reports.push((id.clone(), info.clone())),
                }
                info
            }
        };
        drives.push(info);
    }
    reports.retain(|(key, _)| drives.iter().any(|d| &d.id == key));
    drives
}

/// Reason direct DVD-R DAO could not handle a burn. `Unsupported` only occurs before
/// any sector is written, so callers can safely hand off to IMAPI2. `TransportAbort`
/// marks a Win32 transport timeout (`121`), `UNIT ATTENTION` (`SK=06`), short write,
/// or unparsed sense after track reservation/writing has begun, forbidding any further
/// `WRITE(10)`, `SYNC CACHE`, `CLOSE`, tray-unlock CDBs, or IMAPI2 fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DaoBurnError {
    Unsupported,
    Cancelled,
    TransportAbort(String),
    Failed(String),
}

fn map_wait_err(e: String) -> DaoBurnError {
    if e == "已取消" {
        DaoBurnError::Cancelled
    } else {
        DaoBurnError::Failed(e)
    }
}

struct BurnRequest<'a> {
    pub drive_id: &'a str,
    pub iso: &'a str,
    pub speed: u8,
    pub verify: bool,
    pub perform_opc: bool,
    pub write_mode: DvdrWriteMode,
    pub debug: &'a BurnDebugOptions,
    pub cancel: &'a AtomicBool,
    pub on_progress: &'a (dyn Fn(f64, &str) + Send + Sync),
}

/// Sectors passed to `0x53 RESERVE TRACK` (ECC-block aligned to 16 sectors).
/// Always reserves the full ISO image length even when `debug.max_sectors` truncates a
/// `Test Write`, because single-session DVD-R DAO requires >= ~380,000 sectors (30 mm
/// Lead-Out outer radius, ECMA-267 / MMC-5) for legal DAO geometry.
fn effective_reserve_sectors(file_sectors: u32, _debug: &BurnDebugOptions) -> u32 {
    file_sectors.div_ceil(16) * 16
}

/// Sectors actually streamed via `0x2A WRITE(10)` before stopping.
/// Equal to `effective_reserve_sectors` for real burns and full-disc `Test Write`, or
/// clamped/16-aligned to `debug.max_sectors` for a truncated quick `Test Write`.
fn effective_write_sectors(file_sectors: u32, debug: &BurnDebugOptions) -> u32 {
    let iso_aligned = effective_reserve_sectors(file_sectors, debug);
    if !debug.test_write {
        return iso_aligned;
    }
    match debug.max_sectors {
        Some(n) => (n.max(16).div_ceil(16) * 16).min(iso_aligned),
        None => iso_aligned,
    }
}

fn should_skip_sync_cache_after_write(file_sectors: u32, debug: &BurnDebugOptions) -> bool {
    debug.test_write && effective_write_sectors(file_sectors, debug) < effective_reserve_sectors(file_sectors, debug)
}

fn should_reload_tray_after_test_write<T>(test_write: bool, res: &Result<T, DaoBurnError>) -> bool {
    test_write && !matches!(res, Err(DaoBurnError::TransportAbort(_)))
}

fn effective_opc_and_verify(verify: bool, perform_opc: bool, debug: &BurnDebugOptions) -> (bool, bool) {
    if debug.test_write {
        (false, debug.force_opc_in_test_write)
    } else {
        (verify, perform_opc)
    }
}

fn invalidate_drive_cache(drive_id: &str) {
    if let Ok(mut reports) = REPORTS.lock() {
        reports.retain(|(key, _)| key != drive_id);
    }
}

/// Burns an ISO on Windows using the configured engine (`growisofs` by default, falling back cleanly
/// for unsupported media like CD-R), direct SCSI MMC-5, or IMAPI2.
#[allow(clippy::too_many_arguments)]
pub fn burn(
    drive_id: &str,
    iso: &str,
    speed: u8,
    verify: bool,
    perform_opc: bool,
    write_mode: DvdrWriteMode,
    engine: WindowsBurnEngine,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(f64, &str) + Send + Sync + 'static,
) -> Result<(), String> {
    burn_with_debug(
        drive_id,
        iso,
        speed,
        verify,
        perform_opc,
        write_mode,
        engine,
        BurnDebugOptions::default(),
        cancel,
        on_progress,
    )
}

/// Burns or simulates (`debug.test_write == true`) an ISO on Windows with optional wire-level
/// CDB tracing (`last-burn-cdb-trace.jsonl`) and sector-count truncation (`debug.max_sectors`).
#[allow(clippy::too_many_arguments)]
pub fn burn_with_debug(
    id: &str,
    iso_path: &str,
    speed: u8,
    verify: bool,
    perform_opc: bool,
    write_mode: super::DvdrWriteMode,
    engine: super::WindowsBurnEngine,
    debug: super::BurnDebugOptions,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(f64, &str) + Send + Sync + 'static,
) -> Result<(), String> {
    if engine == WindowsBurnEngine::Imapi2 && debug.test_write {
        return Err("IMAPI2 不支持 Test Write 模拟刻录，请选用 Native SCSI 或 growisofs".into());
    }
    let _guard = BurnActivityGuard::enter();
    let fail_prefix = if debug.test_write { "模拟刻录失败" } else { "刻录失败" };
    let mut tray_reloaded = false;
    let finalize_engine_outcome = |res: Result<(), DaoBurnError>, reloaded: &mut bool| -> Option<Result<(), String>> {
        if should_reload_tray_after_test_write(debug.test_write, &res) && !*reloaded {
            *reloaded = true;
            let _ = reload_tray_after_test_write(id, &mut |_| {}, &on_progress);
        }
        match res {
            Ok(()) => Some(Ok(())),
            Err(DaoBurnError::Cancelled) => Some(Err("已取消".into())),
            Err(DaoBurnError::TransportAbort(e) | DaoBurnError::Failed(e)) => {
                Some(Err(if e == "已取消" { e } else { format!("{fail_prefix}：{e}") }))
            }
            Err(DaoBurnError::Unsupported) => None,
        }
    };
    let req = BurnRequest {
        drive_id: id,
        iso: iso_path,
        speed,
        verify,
        perform_opc,
        write_mode,
        debug: &debug,
        cancel: &cancel,
        on_progress: &on_progress,
    };
    match engine {
        WindowsBurnEngine::Growisofs => {
            if let Some(exe) = find_growisofs_exe() {
                let res = burn_with_growisofs(&exe, &req, &mut tray_reloaded);
                if let Some(done) = finalize_engine_outcome(res, &mut tray_reloaded) {
                    return done;
                }
            } else if debug.test_write {
                return Err("找不到 growisofs.exe，无法执行 growisofs Test Write 模拟刻录".into());
            } else {
                if let Some(mut log) = open_burn_log_with_fallback("last-burn-growisofs.log", Some(iso_path)) {
                    let _ = writeln!(log, "WARN growisofs.exe not found; falling back to native SCSI/IMAPI2");
                }
                let res = burn_dvdr_direct(&req, &mut tray_reloaded);
                if let Some(done) = finalize_engine_outcome(res, &mut tray_reloaded) {
                    return done;
                }
            }
        }
        WindowsBurnEngine::NativeScsi => {
            let res = burn_dvdr_direct(&req, &mut tray_reloaded);
            if let Some(done) = finalize_engine_outcome(res, &mut tray_reloaded) {
                return done;
            }
        }
        WindowsBurnEngine::Imapi2 => {}
    }
    if debug.test_write {
        if !tray_reloaded {
            let _ = reload_tray_after_test_write(id, &mut |_| {}, &on_progress);
        }
        return Err("当前光盘或光驱不支持 Test Write 模拟刻录（仅支持空白单层 DVD-R），已阻止回退至 IMAPI2 实盘刻录".into());
    }
    let letter = drive_letter(id).ok_or_else(|| format!("{id} 没有盘符，无法交给刻录机"))?;
    super::imapi::burn(&letter, iso_path, speed, verify, perform_opc, cancel, on_progress)
}

/// Quick-erases a written rewritable disc before it is burned again.
pub fn erase(drive_id: &str) -> Result<(), String> {
    let _guard = BurnActivityGuard::enter();
    let letter = drive_letter(drive_id).ok_or_else(|| format!("{drive_id} 没有盘符，无法交给刻录机"))?;
    super::imapi::erase(&letter)
}
