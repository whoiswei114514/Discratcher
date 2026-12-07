//! Windows backend: IOCTL_SCSI_PASS_THROUGH_DIRECT.
//!
//! There is no drutil to ask here, so the drive is questioned with the same MMC
//! commands the other transports send: INQUIRY for the model, GET CONFIGURATION for
//! what is loaded, READ DISC INFORMATION for whether it is blank, READ CAPACITY for
//! its size. SPTI carries FUA and SET CD SPEED, so a timed read is byte-for-byte the
//! command macOS sends over IOKit.

use super::{
    burner, mmc, BurnDebugOptions, DvdrWriteMode, OpticalDriveInfo, TimedDrive, TimedRead, WindowsBurnEngine,
};
use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::{Deref, DerefMut};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Where a drive can be found: the class driver names every optical device, whether
/// or not it has a letter or a disc.
const DEVICE_PREFIX: &str = r"\\.\CdRom";
/// Enough device numbers for any machine; missing ones fail to open at once.
const DEVICE_SCAN: u32 = 16;

/// SPTI is refused on a read-only handle, so the drive has to be opened for writing
/// even to ask it a question.
const DEVICE_ACCESS: u32 = GENERIC_READ | GENERIC_WRITE;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;

const IOCTL_SCSI_PASS_THROUGH_DIRECT: u32 = 0x0004_D014;
/// Answers which drive a handle belongs to, whatever name it was opened under.
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
/// Asks whether the medium changed, without reading the medium: the commands that do
/// read it spin the drive up, and the page asks every three seconds.
const IOCTL_STORAGE_CHECK_VERIFY: u32 = 0x002D_0801;
/// Disables or restores `cdrom.sys` periodic media-change polling (`0x4A GESN` / `TUR`).
const IOCTL_STORAGE_MCN_CONTROL: u32 = 0x002D_0944;
const IOCTL_CDROM_EXCLUSIVE_ACCESS: u32 = 0x0002_C05C;
const EXCLUSIVE_ACCESS_LOCK_DEVICE: u32 = 1;
const EXCLUSIVE_ACCESS_UNLOCK_DEVICE: u32 = 2;
const CDROM_LOCK_IGNORE_VOLUME: u32 = 1;
const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_UNLOCK_VOLUME: u32 = 0x0009_001C;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const SCSI_IOCTL_DATA_OUT: u8 = 0;
const SCSI_IOCTL_DATA_IN: u8 = 1;
const SCSI_IOCTL_DATA_UNSPECIFIED: u8 = 2;
/// Long enough to spin a disc up and seek, short enough that a wedged USB bridge
/// cannot hold the whole drive list hostage.
const TIMEOUT_S: u32 = 20;
/// SPTD timeout (seconds) for `WRITE(10)` during DVD-R burning. Must exceed ~120s
/// drive-side WOPC / recalibration plateaus observed on USB-SATA optical drives
/// (up to 98.4s recovered on ASUS DRW-24D1ST + RITEKF1) so `USBSTOR.SYS` never
/// aborts an in-flight write with `ERROR_SEM_TIMEOUT (121)`.
const WRITE_TIMEOUT_S: u32 = 600;
/// Timeout budget (seconds) for DVD-R Lead-Out / cache flush (`0x35`) and track/session/disc
/// close (`0x5B`). Real 8x DAO Lead-Out on ASUS DRW-24D1ST + RITEKF1 took up to 258s (and
/// low-speed full-disc Lead-Out can exceed 300s), so 900s (15 min) gives ample headroom.
const FINALIZE_TIMEOUT_S: u32 = 900;
/// Post-`0x1B 03` (`START STOP UNIT` Load) spin-up and TOC/ADIP recognition timeout (seconds)
/// when cycling the tray after a DVD-R `Test Write` simulation.
const TEST_WRITE_RELOAD_TIMEOUT_S: u64 = 45;
/// Threshold (ms) above which a completed `WRITE(10)` is logged to `last-burn-scsi.log`.
const SLOW_WRITE_LOG_MS: u128 = 500;
/// ImgBurn (`VA 0x474CBA`) keeps `0x5C` buffer polling suspended during Lead-In until
/// `TotalBytesWritten >= TotalBufferLength + 64 KiB` (`1,308,672 + 65,536 = 1,374,208 B`
/// = `21 * 32 = 672` sectors), so `LBA 0..640` never issues periodic `0x5C` CDBs.
const LEADIN_0X5C_GATE_SECTORS: u32 = 672;
/// ERROR_NOT_READY, ERROR_MEDIUM_NOT_PRESENT.
const MEDIUM_ABSENT: [i32; 2] = [21, 55];
const ACCESS_DENIED: i32 = 5;
const ERROR_SEM_TIMEOUT: i32 = 121;
const SCSI_STATUS_BUSY: u8 = 0x08;
/// Sense key 6: a freshly opened drive answers once with UNIT ATTENTION.
const UNIT_ATTENTION: u8 = 6;
const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
const CDROM_EXCLUSIVE_CALLER: &[u8] = b"Discratcher";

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

#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const GUID_DEVINTERFACE_CDROM: Guid = Guid {
    data1: 0x53f5_6308,
    data2: 0xb6bf,
    data3: 0x11d0,
    data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
};

#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Get_Device_Interface_List_SizeW(
        pul_len: *mut u32,
        interface_class_guid: *const Guid,
        device_id: *const u16,
        flags: u32,
    ) -> u32;
    fn CM_Get_Device_Interface_ListW(
        interface_class_guid: *const Guid,
        device_id: *const u16,
        buffer: *mut u16,
        buffer_len: u32,
        flags: u32,
    ) -> u32;
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CTRL_BREAK_EVENT: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawFileTime {
    low: u32,
    high: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> HANDLE;
    fn GetThreadPriority(thread: HANDLE) -> i32;
    fn SetThreadPriority(thread: HANDLE, priority: i32) -> i32;
    fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> i32;
    fn QueryPerformanceCounter(lp_performance_count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(lp_frequency: *mut i64) -> i32;
    fn GetSystemTimePreciseAsFileTime(lp_system_time_as_file_time: *mut RawFileTime);
    fn SetLastError(dw_err_code: u32);
}

fn query_qpc_ticks() -> i64 {
    let mut ticks = 0i64;
    let _ = unsafe { QueryPerformanceCounter(&mut ticks) };
    ticks
}

fn query_qpc_freq() -> i64 {
    let mut freq = 0i64;
    let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
    freq.max(1)
}

fn query_utc_100ns() -> u64 {
    let mut ft = RawFileTime::default();
    unsafe { GetSystemTimePreciseAsFileTime(&mut ft) };
    ((ft.high as u64) << 32) | (ft.low as u64)
}

struct BurnThreadPriority {
    prev: Option<i32>,
}

impl BurnThreadPriority {
    fn enter() -> Self {
        let prev = unsafe {
            let cur = GetCurrentThread();
            let old = GetThreadPriority(cur);
            if old != i32::MAX && SetThreadPriority(cur, THREAD_PRIORITY_ABOVE_NORMAL) != 0 {
                Some(old)
            } else {
                None
            }
        };
        Self { prev }
    }
}

impl Drop for BurnThreadPriority {
    fn drop(&mut self) {
        if let Some(old) = self.prev {
            unsafe {
                SetThreadPriority(GetCurrentThread(), old);
            }
        }
    }
}

#[repr(C)]
struct CdromExclusiveAccess {
    request_type: u32,
    flags: u32,
}

#[repr(C)]
struct CdromExclusiveLock {
    access: CdromExclusiveAccess,
    caller_name: [u8; 64],
}

const TEST_UNIT_READY: [u8; 6] = [0x00; 6];
const INQUIRY: [u8; 6] = [0x12, 0, 0, 0, 36, 0];
/// GET CONFIGURATION with RT=1: the current profile of the loaded medium.
const GET_CURRENT_PROFILE: [u8; 10] = [0x46, 0x01, 0, 0, 0, 0, 0, 0, 8, 0];
const READ_DISC_INFORMATION: [u8; 10] = [0x51, 0, 0, 0, 0, 0, 0, 0, 34, 0];
/// READ DISC STRUCTURE answers with a structure a couple of kilobytes long; the
/// maker and the media code sit well past the header.
const DISC_STRUCTURE_BYTES: usize = 4096;
/// Some USB bridges never answer this command at all (measured on a GUD1N over
/// USB). The drive list is polled every three seconds and the full probe runs
/// whenever the medium changed, so a bridge that swallows the command must not
/// hold the list for as long as the general timeout lasts. A few seconds is
/// enough for a drive that answers at all: the disc is awake by then.
const DISC_STRUCTURE_TIMEOUT_S: u32 = 5;

/// STORAGE_DEVICE_NUMBER, filled in by IOCTL_STORAGE_GET_DEVICE_NUMBER.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct StorageDeviceNumber {
    device_type: u32,
    device_number: u32,
    partition_number: u32,
}

#[repr(C)]
struct Sptd {
    length: u16,
    scsi_status: u8,
    path_id: u8,
    target_id: u8,
    lun: u8,
    cdb_length: u8,
    sense_info_length: u8,
    data_in: u8,
    data_transfer_length: u32,
    timeout_value: u32,
    data_buffer: *mut c_void,
    sense_info_offset: u32,
    cdb: [u8; 16],
}

#[repr(C)]
struct SptdSense {
    sptd: Sptd,
    sense: [u8; 32],
}

/// Why a command did not come back clean. Which way it failed matters: an empty tray
/// and an unsupported command are both errors, but only one of them means no disc.
#[derive(Clone, Copy, Debug, Default)]
struct Failure {
    /// GetLastError, when the ioctl refused the command outright.
    win32: Option<i32>,
    scsi_status: u8,
    sense_key: u8,
    asc: u8,
    ascq: u8,
    sksv_progress: Option<u16>,
    /// True when a non-GOOD, non-BUSY SCSI status arrived without recognizable sense data.
    unparsed_sense: bool,
    /// Bytes reported in `sptd.data_transfer_length` when the ioctl completed.
    transferred_bytes: Option<u32>,
    /// `(transferred, requested)` when a WRITE `DATA_OUT` ioctl reported `GOOD` with fewer bytes than requested.
    short_transfer: Option<(u32, u32)>,
}

impl Failure {
    fn medium_absent(&self) -> bool {
        self.win32.is_some_and(|c| MEDIUM_ABSENT.contains(&c))
            || (self.win32.is_none()
                && !self.unparsed_sense
                && self.short_transfer.is_none()
                && self.sense_key == 0x02
                && self.asc == 0x3A)
    }

    fn retryable(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == UNIT_ATTENTION
    }

    fn in_progress(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x02
            && self.asc == 0x04
            && matches!(self.ascq, 0x01 | 0x04 | 0x07 | 0x08)
    }

    fn write_busy(&self) -> bool {
        self.in_progress()
            || (self.win32.is_none()
                && !self.unparsed_sense
                && self.short_transfer.is_none()
                && (self.scsi_status == SCSI_STATUS_BUSY
                    || (self.sense_key == 0x02 && self.asc == 0x04 && self.ascq == 0x00)))
    }

    fn is_invalid_command(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x05
            && matches!(self.asc, 0x20 | 0x24)
    }

    fn is_sequence_error(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x05
            && self.asc == 0x2C
    }

    /// Named in the message: a sense code alone says nothing about which step failed.
    fn text(&self, op: u8) -> String {
        let name = command_name(op);
        match self.win32 {
            Some(c) if c == ACCESS_DENIED => format!("{name} 被拒绝：需要以管理员身份运行"),
            Some(c) => format!("{name} 失败：{}", std::io::Error::from_raw_os_error(c)),
            None if self.short_transfer.is_some() => {
                let (got, req) = self.short_transfer.unwrap_or((0, 0));
                format!("{name} 失败：短写入 {got}/{req} 字节（SCSI 状态 {:#04x}）", self.scsi_status)
            }
            None if self.unparsed_sense => {
                format!("{name} 失败：SCSI 状态 {:#04x}，sense 未知/未解析", self.scsi_status)
            }
            None => format!(
                "{name} 失败：SCSI 状态 {:#04x}，sense {:02X}/{:02X}/{:02X}",
                self.scsi_status, self.sense_key, self.asc, self.ascq
            ),
        }
    }
}

/// Parses SPC Fixed (`0x70`/`0x71`, including `VALID=1` `0xF0`/`0xF1`) and Descriptor
/// (`0x72`/`0x73`) format SCSI sense buffers into `(sense_key, asc, ascq, sksv_progress)`.
/// Returns `None` on empty, truncated, or unrecognized response codes so callers fail closed.
fn parse_scsi_sense(sense: &[u8]) -> Option<(u8, u8, u8, Option<u16>)> {
    let first = *sense.first()?;
    match first & 0x7F {
        0x70 | 0x71 => {
            if sense.len() < 14 {
                return None;
            }
            let sksv_progress = (sense.len() >= 18 && (sense[15] & 0x80) != 0)
                .then(|| u16::from_be_bytes([sense[16], sense[17]]));
            Some((sense[2] & 0x0F, sense[12], sense[13], sksv_progress))
        }
        0x72 | 0x73 if (first & 0x80) == 0 => {
            if sense.len() < 4 {
                return None;
            }
            let mut sksv_progress = None;
            if let Some(&add_len) = sense.get(7) {
                let end = (8usize.saturating_add(add_len as usize)).min(sense.len());
                let mut pos = 8usize;
                while pos + 2 <= end {
                    let desc_type = sense[pos];
                    let desc_len = sense[pos + 1] as usize;
                    let next = pos + 2 + desc_len;
                    if next > end {
                        break;
                    }
                    if desc_type == 0x02 && desc_len >= 5 && (sense[pos + 4] & 0x80) != 0 {
                        sksv_progress = Some(u16::from_be_bytes([sense[pos + 5], sense[pos + 6]]));
                        break;
                    }
                    pos = next;
                }
            }
            Some((sense[1] & 0x0F, sense[2], sense[3], sksv_progress))
        }
        _ => None,
    }
}

fn is_write_cdb(cdb: &[u8]) -> bool {
    matches!(cdb.first().copied(), Some(0x2A | 0xAA | 0x2E))
}

fn evaluate_sptd_outcome(
    cdb: &[u8],
    dir: u8,
    requested_len: u32,
    bytes_returned: u32,
    scsi_status: u8,
    transferred_len: u32,
    sense_info_len: u8,
    sense_buf: &[u8],
) -> Result<u32, Failure> {
    let sptd_hdr_len = std::mem::size_of::<Sptd>();
    if (bytes_returned as usize) < sptd_hdr_len {
        return Err(Failure {
            scsi_status,
            unparsed_sense: true,
            ..Default::default()
        });
    }
    if scsi_status != 0 {
        let returned_sense = (bytes_returned as usize).saturating_sub(sptd_hdr_len);
        let valid_len = returned_sense.min(sense_info_len as usize).min(sense_buf.len());
        let sense_slice = &sense_buf[..valid_len];
        if let Some((sense_key, asc, ascq, sksv_progress)) = parse_scsi_sense(sense_slice) {
            return Err(Failure {
                win32: None,
                scsi_status,
                sense_key,
                asc,
                ascq,
                sksv_progress,
                unparsed_sense: false,
                transferred_bytes: Some(transferred_len),
                short_transfer: None,
            });
        }
        return Err(Failure {
            win32: None,
            scsi_status,
            unparsed_sense: scsi_status != SCSI_STATUS_BUSY,
            transferred_bytes: Some(transferred_len),
            ..Default::default()
        });
    }
    if dir == SCSI_IOCTL_DATA_OUT && is_write_cdb(cdb) && requested_len > 0 && transferred_len < requested_len {
        return Err(Failure {
            scsi_status,
            transferred_bytes: Some(transferred_len),
            short_transfer: Some((transferred_len, requested_len)),
            ..Default::default()
        });
    }
    Ok(transferred_len)
}

fn format_write_failure_with_diag(f: &Failure, lba: u32, diag: Option<&str>) -> String {
    let diag_suffix = diag.filter(|d| !d.is_empty()).map(|d| format!("；[{d}]")).unwrap_or_default();
    let base = f.text(0x2A);
    if f.win32 == Some(ERROR_SEM_TIMEOUT) {
        return format!("{base}（LBA {lba}；USB 光驱桥接芯片等待超时或复位，请检查供电/USB 线缆并降低刻录倍速{diag_suffix}）");
    }
    if f.win32.is_none() && !f.unparsed_sense && f.short_transfer.is_none() {
        match (f.sense_key, f.asc, f.ascq) {
            (0x03, 0x0C, _) => {
                return format!("{base}（LBA {lba}；光盘介质写入错误，常见于光驱中途激光功率校准 WOPC 失败、盘片染料批次不兼容、外接光驱 12V 供电不稳或倍速过高；建议开启 OPC、降低倍速、检查 12V 供电或更换盘片如 Verbatim AZO{diag_suffix}）");
            }
            (0x03, 0x73, _) => {
                return format!("{base}（LBA {lba}；光盘功率校准区 PCA 写入失败或已满，请更换新的空白光盘{diag_suffix}）");
            }
            (0x04, _, _) => {
                return format!("{base}（LBA {lba}；光驱硬件错误，请检查外接光驱 12V 供电或光头状态{diag_suffix}）");
            }
            (0x05, 0x21, 0x02) => {
                return format!("{base}（LBA {lba}；写入地址无效，光驱可能已中止当前轨道或盘片状态异常{diag_suffix}）");
            }
            _ => {}
        }
    }
    format!("{base}（LBA {lba}{diag_suffix}）")
}

#[cfg(test)]
fn format_write_failure(f: &Failure, lba: u32) -> String {
    format_write_failure_with_diag(f, lba, None)
}

fn command_name(op: u8) -> &'static str {
    match op {
        0x00 => "TEST UNIT READY",
        0x12 => "INQUIRY",
        0x1B => "START STOP UNIT",
        0x1E => "PREVENT ALLOW MEDIUM REMOVAL",
        0x25 => "READ CAPACITY",
        0x2A => "WRITE(10)",
        0x2E => "WRITE AND VERIFY(10)",
        0x35 => "SYNCHRONIZE CACHE",
        0x46 => "GET CONFIGURATION",
        0x51 => "READ DISC INFORMATION",
        0x52 => "READ TRACK INFORMATION",
        0x53 => "RESERVE TRACK",
        0x54 => "SEND OPC INFORMATION",
        0x55 => "MODE SELECT(10)",
        0x5A => "MODE SENSE(10)",
        0x5B => "CLOSE TRACK/SESSION",
        0x5C => "READ BUFFER CAPACITY",
        0xA8 => "READ(12)",
        0xAA => "WRITE(12)",
        0xAC => "GET PERFORMANCE",
        0xB6 => "SET STREAMING",
        0xBE => "READ CD",
        0xBB => "SET CD SPEED",
        0xAD => "READ DISC STRUCTURE",
        _ => "SCSI 命令",
    }
}

pub struct WinDrive {
    h: HANDLE,
    epoch: Instant,
}

unsafe impl Send for WinDrive {}

impl Drop for WinDrive {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.h) };
    }
}

impl WinDrive {
    fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
        let dir = if data.is_some() { SCSI_IOCTL_DATA_IN } else { SCSI_IOCTL_DATA_UNSPECIFIED };
        self.exec_dir_once(cdb, dir, data, timeout_s)
    }

    fn exec_dir_once(&mut self, cdb: &[u8], dir: u8, data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
        self.exec_dir_once_len(cdb, dir, data, timeout_s).map(|_| ())
    }

    fn exec_dir_once_len(
        &mut self,
        cdb: &[u8],
        dir: u8,
        mut data: Option<&mut [u8]>,
        timeout_s: u32,
    ) -> Result<u32, Failure> {
        let tracing = CDB_TRACE_ACTIVE.load(Ordering::Acquire);
        let mut out_snap = [0u8; 64];
        let mut out_snap_len = 0usize;
        if tracing && dir == SCSI_IOCTL_DATA_OUT && !is_write_cdb(cdb) {
            if let Some(d) = data.as_deref() {
                out_snap_len = d.len().min(out_snap.len());
                out_snap[..out_snap_len].copy_from_slice(&d[..out_snap_len]);
            }
        }
        let (ptr, len) = match data.as_deref_mut() {
            Some(d) => (d.as_mut_ptr() as *mut c_void, d.len() as u32),
            None => (std::ptr::null_mut(), 0),
        };
        let mut c = [0u8; 16];
        c[..cdb.len()].copy_from_slice(cdb);
        let mut r = SptdSense {
            sptd: Sptd {
                length: std::mem::size_of::<Sptd>() as u16,
                scsi_status: 0,
                path_id: 0,
                target_id: 0,
                lun: 0,
                cdb_length: cdb.len() as u8,
                sense_info_length: 32,
                data_in: dir,
                data_transfer_length: len,
                timeout_value: timeout_s,
                data_buffer: ptr,
                sense_info_offset: std::mem::size_of::<Sptd>() as u32,
                cdb: c,
            },
            sense: [0; 32],
        };
        let mut got = 0u32;
        let size = std::mem::size_of::<SptdSense>() as u32;
        let p = &mut r as *mut SptdSense as *mut c_void;
        let qpc_t0 = if tracing { query_qpc_ticks() } else { 0 };
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_SCSI_PASS_THROUGH_DIRECT, p, size, p, size, &mut got, std::ptr::null_mut())
        };
        let saved_gle = if ok == 0 {
            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
        } else {
            0
        };
        if tracing {
            let qpc_t1 = query_qpc_ticks();
            let utc100ns = query_utc_100ns();
            let hdr_valid = ok != 0 && (got as usize) >= std::mem::size_of::<Sptd>();
            let payload_slice: Option<&[u8]> = if is_write_cdb(cdb) || len == 0 {
                None
            } else if dir == SCSI_IOCTL_DATA_OUT {
                (out_snap_len > 0).then_some(&out_snap[..out_snap_len])
            } else if dir == SCSI_IOCTL_DATA_IN && hdr_valid {
                data.as_deref().and_then(|d| {
                    let n = (r.sptd.data_transfer_length as usize).min(d.len()).min(64);
                    (n > 0).then_some(&d[..n])
                })
            } else {
                None
            };
            record_cdb_trace_call(
                qpc_t0,
                qpc_t1,
                utc100ns,
                cdb,
                dir,
                len,
                ok != 0,
                got,
                r.sptd.scsi_status,
                r.sptd.data_transfer_length,
                r.sptd.sense_info_length,
                &r.sense,
                payload_slice,
                saved_gle,
            );
            if ok == 0 {
                unsafe { SetLastError(saved_gle as u32) };
            }
        }
        if ok == 0 {
            return Err(Failure {
                win32: Some(saved_gle),
                ..Default::default()
            });
        }
        evaluate_sptd_outcome(
            cdb,
            dir,
            len,
            got,
            r.sptd.scsi_status,
            r.sptd.data_transfer_length,
            r.sptd.sense_info_length,
            &r.sense,
        )
    }

    fn exec_out(&mut self, cdb: &[u8], data: &mut [u8], timeout_s: u32) -> Result<(), Failure> {
        let first = self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s);
        match &first {
            Err(f) if f.retryable() => self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s),
            _ => first,
        }
    }

    fn wait_ready(&mut self, cancel: &AtomicBool, abort_on_cancel: bool, max_wait: Duration) -> Result<(), String> {
        self.wait_ready_progress(cancel, abort_on_cancel, max_wait, |_, _| {})
    }

    fn wait_ready_progress(
        &mut self,
        cancel: &AtomicBool,
        abort_on_cancel: bool,
        max_wait: Duration,
        on_wait: impl Fn(Option<f64>, u64),
    ) -> Result<(), String> {
        let started = Instant::now();
        let deadline = started + max_wait;
        loop {
            if abort_on_cancel && cancel.load(Ordering::Relaxed) {
                return Err("已取消".into());
            }
            match self.exec(&TEST_UNIT_READY, None) {
                Ok(()) => return Ok(()),
                Err(f) if f.in_progress() || f.retryable() => {
                    let pct = f.sksv_progress.map(|v| (v as f64 * 100.0 / 65535.0).clamp(0.0, 100.0));
                    on_wait(pct, started.elapsed().as_secs());
                    if Instant::now() >= deadline {
                        return Err(f.text(0x00));
                    }
                    std::thread::sleep(Duration::from_millis(1000));
                }
                Err(f) => return Err(f.text(0x00)),
            }
        }
    }

    fn exec(&mut self, cdb: &[u8], data: Option<&mut [u8]>) -> Result<(), Failure> {
        self.exec_with_timeout(cdb, data, TIMEOUT_S)
    }

    /// The same, with a timeout of its own: a command that some bridges never
    /// answer must not hold the drive list for as long as the general timeout.
    fn exec_with_timeout(
        &mut self,
        cdb: &[u8],
        mut data: Option<&mut [u8]>,
        timeout_s: u32,
    ) -> Result<(), Failure> {
        let first = self.exec_once(cdb, data.as_deref_mut(), timeout_s);
        match &first {
            Err(f) if f.retryable() => self.exec_once(cdb, data.as_deref_mut(), timeout_s),
            _ => first,
        }
    }

    /// Vendor, product and revision. Best effort: a bridge that will not answer leaves
    /// the model strings empty, but the drive is still listed.
    fn inquiry(&mut self) -> Result<(String, String, String), Failure> {
        let mut b = [0u8; 36];
        self.exec(&INQUIRY, Some(&mut b))?;
        Ok(mmc::parse_inquiry(&b))
    }

    /// TEMPORARY: which error the cheap check actually returns.
    pub fn debug_check(&mut self) -> i32 {
        let mut got = 0u32;
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_STORAGE_CHECK_VERIFY, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut got, std::ptr::null_mut())
        };
        if ok != 0 {
            return 0;
        }
        std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)
    }

    /// Same medium as the last full report? This ioctl reads no sectors, so poll it as
    /// often as the page likes without the drive spinning up.
    fn media_event(&mut self) -> MediaEvent {
        let mut got = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                self.h,
                IOCTL_STORAGE_CHECK_VERIFY,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return MediaEvent::Unchanged;
        }
        match std::io::Error::last_os_error().raw_os_error().unwrap_or(0) {
            // ERROR_NOT_READY, ERROR_MEDIUM_NOT_PRESENT.
            21 | 55 => MediaEvent::Absent,
            _ => MediaEvent::Changed,
        }
    }

    /// True when a disc is in the drive. An empty tray answers TEST UNIT READY with
    /// "medium not present"; when a drive words it some other way READ CAPACITY is
    /// the last word, because no medium can answer it.
    fn media_present(&mut self) -> bool {
        match self.exec(&TEST_UNIT_READY, None) {
            Ok(()) => true,
            Err(f) if f.medium_absent() => false,
            Err(_) => self.read_capacity().is_ok(),
        }
    }

    /// Last addressable sector plus one, counted the way the disc counts them.
    fn read_capacity(&mut self) -> Result<u32, Failure> {
        let mut b = [0u8; 8];
        self.exec(&mmc::read_capacity(), Some(&mut b))?;
        Ok(mmc::parse_capacity(&b))
    }

    fn current_profile(&mut self) -> Option<u16> {
        let mut b = [0u8; 8];
        self.exec(&GET_CURRENT_PROFILE, Some(&mut b)).ok()?;
        Some(u16::from_be_bytes([b[6], b[7]]))
    }

    fn disc_status(&mut self) -> Option<u8> {
        let mut b = [0u8; 34];
        self.exec(&READ_DISC_INFORMATION, Some(&mut b)).ok()?;
        Some(mmc::disc_status(&b))
    }

    /// The disc's own identification code, out of the structure the drive reads
    /// for itself. It is the one number that says which disc this is, so a
    /// calibration can be looked up by the disc in the drive instead of by hand.
    /// A drive that will not answer leaves the code empty.
    ///
    /// A DVD-R keeps its code in a table of records and a DVD+R in ADIP, and the
    /// kind of disc in the drive says which of the two shapes to expect.
    fn media_id(&mut self, media_type: &str) -> Option<String> {
        let mut b = vec![0u8; DISC_STRUCTURE_BYTES];
        self.exec_with_timeout(
            &mmc::read_disc_structure(0x00, DISC_STRUCTURE_BYTES as u16),
            Some(&mut b[..]),
            DISC_STRUCTURE_TIMEOUT_S,
        )
        .ok()?;
        if media_type.starts_with("DVD+") {
            mmc::parse_adip_id(&b)
        } else {
            mmc::parse_medium_id(&b)
        }
    }

    /// Everything the rest of the app expects, from as few commands as will answer.
    fn info(&mut self, id: &str) -> OpticalDriveInfo {
        let (vendor, product, revision) = self.inquiry().unwrap_or_default();
        let media_present = self.media_present();
        let mut info = OpticalDriveInfo {
            id: id.to_string(),
            vendor,
            product,
            revision,
            media_present,
            media_type: "None".into(),
            ..Default::default()
        };
        if !media_present {
            return info;
        }
        if let Some(profile) = self.current_profile().and_then(mmc::profile_media_type) {
            info.media_type = profile.to_string();
        }
        // A disc whose status cannot be read counts as written: never offer to burn
        // over something that may already hold a recording.
        info.is_blank = self.disc_status().is_some_and(|s| s == 0);
        // Blank media can report no capacity at all until something is written to it,
        // and the nominal size at least matches the disc in the tray.
        let reported = self.read_capacity().unwrap_or(0);
        info.total_sectors = if reported < 2 || reported > 0x7FFF_FFFF {
            mmc::nominal_sectors(&info.media_type)
        } else {
            reported
        };
        // The disc names itself, so the app can tell which disc is in the drive
        // without the user typing a code. A blank disc carries that code just as
        // a written one does: it is stamped on the disc, so the calibration of
        // the disc about to be burned can be found before anything is written.
        // Not every drive answers: a USB bridge that never returns the structure
        // leaves it empty, and a preset can still be picked by hand.
        info.media_id = self.media_id(&info.media_type).unwrap_or_default();
        //
        // Both sides of the pair matter: a 16x disc in an 8x drive is written at 8x.
        let raw = imapi_write_speeds(id, (info.total_sectors, info.is_blank));
        let (speeds, max) = speeds_to_offer(&raw, &info.media_type);
        info.write_speeds = speeds;
        info.max_write_speed = max;
        info
    }
}

impl TimedDrive for WinDrive {
    fn read_timed(&mut self, lba: u32, fua: bool) -> Result<TimedRead, String> {
        let mut b = vec![0u8; 2048];
        self.exec(&mmc::read12(lba, 1, fua), Some(&mut b)).map_err(|f| f.text(0xA8))?;
        Ok(TimedRead { t_end_ns: self.epoch.elapsed().as_nanos() as f64 })
    }

    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 2048]) -> Result<(), String> {
        self.exec(&mmc::read12(lba, 1, false), Some(&mut buf[..])).map_err(|f| f.text(0xA8))
    }

    fn read_raw_sector(&mut self, lba: u32, buf: &mut [u8; 2352]) -> Result<(), String> {
        self.exec(&mmc::read_cd_raw(lba), Some(&mut buf[..])).map_err(|f| f.text(0xBE))
    }

    fn capacity(&mut self) -> Result<u32, String> {
        self.read_capacity().map_err(|f| f.text(0x25))
    }

    fn supports_fua(&self) -> bool {
        true
    }

    fn set_read_speed(&mut self, kbps: u16) -> Result<(), String> {
        self.exec(&mmc::set_speed(kbps), None).map_err(|f| f.text(0xBB))
    }

    fn wake_cav(&mut self, target_kbps: u16, total_sectors: u32, cancel: &AtomicBool) -> Result<bool, String> {
        super::wake_cav_sequence(target_kbps, total_sectors, true, cancel, |cdb, data_out, data| {
            if data_out {
                data.is_some_and(|d| self.exec_out(cdb, d, TIMEOUT_S).is_ok())
            } else {
                self.exec(cdb, data).is_ok()
            }
        })
    }

    fn host_wait(&mut self, ns: u64) {
        std::thread::sleep(Duration::from_nanos(ns));
    }
}

fn open_handle(id: &str, access: u32) -> Result<WinDrive, i32> {
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    Ok(WinDrive { h, epoch: Instant::now() })
}

pub fn open(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    Ok(Box::new(open_rw(id)?))
}

fn open_rw(id: &str) -> Result<WinDrive, String> {
    open_handle(id, DEVICE_ACCESS).map_err(|code| {
        if code == ACCESS_DENIED {
            format!("打不开 {id}：权限不足，需要以管理员身份运行")
        } else {
            format!("打不开 {id}：{}", std::io::Error::from_raw_os_error(code))
        }
    })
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

struct DaoTrayLock<'a>(&'a mut WinDrive, bool);

impl Drop for DaoTrayLock<'_> {
    fn drop(&mut self) {
        if !self.1 {
            let _ = self.0.exec_once(&mmc::prevent_medium_removal(false), None, 5);
        }
    }
}

fn cdrom_device_interface_path(drive_id: &str) -> Option<String> {
    let target = device_number(drive_id)?;
    let mut len = 0u32;
    let cr = unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_CDROM, std::ptr::null(), 0) };
    if cr != 0 || len <= 1 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    let cr = unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_CDROM, std::ptr::null(), buf.as_mut_ptr(), len, 0) };
    if cr != 0 {
        return None;
    }
    for slice in buf.split(|&c| c == 0) {
        if slice.is_empty() {
            continue;
        }
        let path = String::from_utf16_lossy(slice);
        if device_number(&path) == Some(target) {
            return Some(path);
        }
    }
    None
}

fn lock_cdrom_exclusive(h: HANDLE) -> bool {
    let mut lock = CdromExclusiveLock {
        access: CdromExclusiveAccess { request_type: EXCLUSIVE_ACCESS_LOCK_DEVICE, flags: 0 },
        caller_name: [0u8; 64],
    };
    let n = CDROM_EXCLUSIVE_CALLER.len().min(lock.caller_name.len());
    lock.caller_name[..n].copy_from_slice(&CDROM_EXCLUSIVE_CALLER[..n]);
    for flags in [0u32, CDROM_LOCK_IGNORE_VOLUME] {
        lock.access.flags = flags;
        let mut got = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_CDROM_EXCLUSIVE_ACCESS,
                &lock as *const CdromExclusiveLock as *const c_void,
                std::mem::size_of::<CdromExclusiveLock>() as u32,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return true;
        }
    }
    false
}

fn unlock_cdrom_exclusive(h: HANDLE) {
    let unlock = CdromExclusiveAccess { request_type: EXCLUSIVE_ACCESS_UNLOCK_DEVICE, flags: 0 };
    let mut got = 0u32;
    let _ = unsafe {
        DeviceIoControl(
            h,
            IOCTL_CDROM_EXCLUSIVE_ACCESS,
            &unlock as *const CdromExclusiveAccess as *const c_void,
            std::mem::size_of::<CdromExclusiveAccess>() as u32,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        )
    };
}

fn set_mcn_disable(h: HANDLE, disable: bool) -> bool {
    let flag_u32: u32 = u32::from(disable);
    let mut got = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_MCN_CONTROL,
            &flag_u32 as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        return true;
    }
    let flag_u8: u8 = u8::from(disable);
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_MCN_CONTROL,
            &flag_u8 as *const u8 as *const c_void,
            std::mem::size_of::<u8>() as u32,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    ok != 0
}

fn unlock_volume(h: HANDLE) {
    let mut got = 0u32;
    let _ = unsafe {
        DeviceIoControl(
            h,
            FSCTL_UNLOCK_VOLUME,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        )
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VolumeDismountState {
    NotOpened,
    SkippedLockFailed,
    Dismounted,
    Failed,
}

impl VolumeDismountState {
    fn label(self) -> &'static str {
        match self {
            Self::NotOpened => "no_vol",
            Self::SkippedLockFailed => "skipped",
            Self::Dismounted => "ok",
            Self::Failed => "failed",
        }
    }
}

/// Holds ImgBurn-style three-handle isolation across the entire burn:
/// 1. `drive`: PnP CDROM interface handle (`GENERIC_READ | GENERIC_WRITE`) with
///    `IOCTL_CDROM_EXCLUSIVE_ACCESS`, carrying all SPTD commands.
/// 2. `_mcn_lock`: PnP CDROM interface handle (`FILE_READ_ATTRIBUTES = 0x80`) with
///    `IOCTL_STORAGE_MCN_CONTROL` (`DisableMediaChangeDetection = 1`).
/// 3. `_vol_lock`: Volume handle (`\\.\G:`) holding `FSCTL_LOCK_VOLUME` +
///    `FSCTL_DISMOUNT_VOLUME` (never queried for `CDROM_EXCLUSIVE_ACCESS`).
struct BurnHandle {
    drive: Option<WinDrive>,
    _mcn_lock: Option<WinDrive>,
    _vol_lock: Option<WinDrive>,
    vol_locked: bool,
    dismount_state: VolumeDismountState,
    mcn_disabled: bool,
    exclusive_locked: bool,
    drive_owns_vol_lock: bool,
    lock_mode: &'static str,
}

impl Deref for BurnHandle {
    type Target = WinDrive;
    fn deref(&self) -> &Self::Target {
        self.drive.as_ref().expect("burn drive handle active")
    }
}

impl DerefMut for BurnHandle {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.drive.as_mut().expect("burn drive handle active")
    }
}

impl Drop for BurnHandle {
    fn drop(&mut self) {
        // Teardown order: FSCTL_UNLOCK + close volume FIRST -> exclusive UNLOCK + close iface SECOND
        // -> restore MCN(0) + close MCN LAST (so cdrom.sys polling only resumes after all burn handles close).
        if let Some(vol) = self._vol_lock.take() {
            if self.vol_locked {
                unlock_volume(vol.h);
            }
            drop(vol);
        }
        if let Some(drive) = self.drive.take() {
            if self.drive_owns_vol_lock && self.vol_locked {
                unlock_volume(drive.h);
            }
            if self.exclusive_locked {
                unlock_cdrom_exclusive(drive.h);
            }
            drop(drive);
        }
        if let Some(mcn) = self._mcn_lock.take() {
            if self.mcn_disabled {
                let _ = set_mcn_disable(mcn.h, false);
            }
            drop(mcn);
        }
    }
}

fn lock_and_dismount_volume(vol: &WinDrive) -> (bool, VolumeDismountState) {
    let mut got = 0u32;
    let mut locked = false;
    for attempt in 0..3 {
        let ok = unsafe {
            DeviceIoControl(
                vol.h,
                FSCTL_LOCK_VOLUME,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            locked = true;
            break;
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    if !locked {
        return (false, VolumeDismountState::SkippedLockFailed);
    }
    let dismounted = unsafe {
        DeviceIoControl(
            vol.h,
            FSCTL_DISMOUNT_VOLUME,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut got,
            std::ptr::null_mut(),
        ) != 0
    };
    let state = if dismounted {
        VolumeDismountState::Dismounted
    } else {
        VolumeDismountState::Failed
    };
    (true, state)
}

fn open_locked_for_burn(drive_id: &str) -> Result<BurnHandle, String> {
    let iface_path = cdrom_device_interface_path(drive_id);
    let mcn_target = iface_path.as_deref().unwrap_or(drive_id);

    // 1. Open low-privilege MCN handle (0x80) before acquiring CDROM exclusive access.
    let mut mcn_disabled = false;
    let _mcn_lock = open_handle(mcn_target, FILE_READ_ATTRIBUTES).ok().and_then(|mcn| {
        if set_mcn_disable(mcn.h, true) {
            mcn_disabled = true;
            Some(mcn)
        } else {
            None
        }
    });

    // 2. Open \\.\G: volume handle for FSCTL_LOCK_VOLUME + gated FSCTL_DISMOUNT_VOLUME and keep it open.
    let mut vol_locked = false;
    let mut dismount_state = VolumeDismountState::NotOpened;
    let mut _vol_lock = drive_letter(drive_id)
        .and_then(|letter| open_handle(&format!(r"\\.\{letter}"), DEVICE_ACCESS).ok())
        .map(|vol| {
            let (lk, dm) = lock_and_dismount_volume(&vol);
            vol_locked = lk;
            dismount_state = dm;
            vol
        });

    // 3. Open PnP CDROM interface handle for IOCTL_CDROM_EXCLUSIVE_ACCESS + all SPTD traffic.
    if let Some(ref iface) = iface_path {
        if let Ok(drive) = open_handle(iface, DEVICE_ACCESS) {
            let exclusive_locked = lock_cdrom_exclusive(drive.h);
            let lock_mode = match (_vol_lock.is_some(), exclusive_locked) {
                (true, true) => "vol+iface+exclusive",
                (false, true) => "iface+exclusive",
                (true, false) => "vol+iface",
                (false, false) => "iface",
            };
            return Ok(BurnHandle {
                drive: Some(drive),
                _mcn_lock,
                _vol_lock,
                vol_locked,
                dismount_state,
                mcn_disabled,
                exclusive_locked,
                drive_owns_vol_lock: false,
                lock_mode,
            });
        }
    }

    match open_rw(drive_id) {
        Ok(drive) => {
            let exclusive_locked = lock_cdrom_exclusive(drive.h);
            let lock_mode = match (_vol_lock.is_some(), exclusive_locked) {
                (true, true) => "vol+rw+exclusive",
                (false, true) => "rw+exclusive",
                (true, false) => "vol+rw",
                (false, false) => "rw",
            };
            Ok(BurnHandle {
                drive: Some(drive),
                _mcn_lock,
                _vol_lock,
                vol_locked,
                dismount_state,
                mcn_disabled,
                exclusive_locked,
                drive_owns_vol_lock: false,
                lock_mode,
            })
        }
        Err(e) => {
            if let Some(vol) = _vol_lock.take() {
                let exclusive_locked = lock_cdrom_exclusive(vol.h);
                Ok(BurnHandle {
                    drive: Some(vol),
                    _mcn_lock,
                    _vol_lock: None,
                    vol_locked,
                    dismount_state,
                    mcn_disabled,
                    exclusive_locked,
                    drive_owns_vol_lock: true,
                    lock_mode: if exclusive_locked { "volume+exclusive" } else { "volume" },
                })
            } else {
                Err(e)
            }
        }
    }
}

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
    let chosen_kbps = super::burner::pick_speed(speed as i64 * 1385, &speeds_kbps) as u32;
    let chosen = listed
        .iter()
        .find(|x| x.write_kbps == chosen_kbps)
        .map_or((0, nominal_end_lba, 22_160, chosen_kbps), |x| (x.wrc, x.end_lba, x.read_kbps, x.write_kbps));
    (chosen.0, chosen.1, chosen.2, chosen.3, listed)
}

fn verify_written_spots(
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

/// 4096-byte page-aligned DMA buffer so SPTD writes never straddle USBSTOR's physical page ceiling.
struct AlignedBuffer {
    ptr: *mut u8,
    len: usize,
    layout: Layout,
}

unsafe impl Send for AlignedBuffer {}

impl AlignedBuffer {
    fn new_zeroed(len: usize) -> Self {
        let alloc_len = len.max(4096);
        let layout = Layout::from_size_align(alloc_len, 4096).expect("valid aligned buffer layout");
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            handle_alloc_error(layout);
        }
        Self { ptr, len, layout }
    }

    fn from_slice(src: &[u8]) -> Self {
        let mut buf = Self::new_zeroed(src.len());
        buf.as_mut_slice().copy_from_slice(src);
        buf
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        unsafe { dealloc(self.ptr, self.layout) };
    }
}

fn select_transfer_sectors(max_len: u32, max_pages: u32) -> u32 {
    let page_bytes = if max_pages > 1 { max_pages.saturating_sub(1).saturating_mul(4096) } else { u32::MAX };
    let limit_bytes = match (max_len > 0, page_bytes < u32::MAX) {
        (true, true) => max_len.min(page_bytes),
        (true, false) => max_len,
        (false, true) => page_bytes,
        (false, false) => 65_536,
    };
    let sectors = limit_bytes / 2048;
    let ecc_aligned = (sectors / 16) * 16;
    ecc_aligned.clamp(16, 32)
}

#[repr(C)]
struct StoragePropertyQuery {
    property_id: u32,
    query_type: u32,
    additional: [u8; 4],
}

/// Queries the host adapter transfer limit (`StorageAdapterProperty`) and picks an ECC-aligned
/// write chunk size in `[16, 32]` sectors. Because `AlignedBuffer` is 4096-byte page aligned, a
/// 64 KB (32-sector) transfer fits in 16 physical pages (< 17) over USB BOT as well as SATA.
fn query_max_transfer_sectors(d: &WinDrive) -> u32 {
    let query = StoragePropertyQuery {
        property_id: 1, // StorageAdapterProperty
        query_type: 0,  // PropertyStandardQuery
        additional: [0; 4],
    };
    let mut out = [0u8; 64];
    let mut got = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            d.h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const StoragePropertyQuery as *const c_void,
            std::mem::size_of::<StoragePropertyQuery>() as u32,
            out.as_mut_ptr() as *mut c_void,
            out.len() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 && got >= 16 {
        let max_len = u32::from_le_bytes([out[8], out[9], out[10], out[11]]);
        let max_pages = u32::from_le_bytes([out[12], out[13], out[14], out[15]]);
        return select_transfer_sectors(max_len, max_pages);
    }
    32
}

#[derive(Debug, PartialEq, Eq)]
enum OpcAction {
    WaitReady,
    RetryOnceAfterReady,
    DeferAfterReserve,
    UnsupportedSkip,
    Fatal(String),
}

fn classify_opc_error(f: &Failure) -> OpcAction {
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
enum OpcOutcome {
    Done { elapsed_ms: u64 },
    Deferred,
    Unsupported,
    Disabled,
}

impl OpcOutcome {
    fn summary(&self) -> String {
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
struct WritePauseStats {
    count: u32,
    total_ms: u64,
    last_lba: Option<u32>,
    last_ms: u64,
    last_retries: u32,
    last_sense: Option<(u8, u8, u8)>,
}

impl WritePauseStats {
    fn record(&mut self, lba: u32, elapsed_ms: u64, retries: u32, sense: (u8, u8, u8)) {
        self.count += 1;
        self.total_ms += elapsed_ms;
        self.last_lba = Some(lba);
        self.last_ms = elapsed_ms;
        self.last_retries = retries;
        self.last_sense = Some(sense);
    }

    fn summary(&self) -> Option<String> {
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

fn build_burn_diag_for_failure(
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

fn should_retry_opc_after_reserve(outcome: &OpcOutcome) -> bool {
    match outcome {
        OpcOutcome::Deferred => true,
        OpcOutcome::Done { elapsed_ms } => *elapsed_ms < 1000,
        OpcOutcome::Unsupported | OpcOutcome::Disabled => false,
    }
}

fn open_burn_log(filename: &str) -> Option<BufWriter<File>> {
    open_burn_log_with_fallback(filename, None)
}

fn open_burn_log_with_fallback(filename: &str, iso_path: Option<&str>) -> Option<BufWriter<File>> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .and_then(|local| {
            let mut path = PathBuf::from(local);
            path.push("dev.popcornboom.discratcher");
            path.push("burn");
            std::fs::create_dir_all(&path).ok().map(|_| path)
        })
        .or_else(|| {
            iso_path
                .and_then(|p| std::path::Path::new(p).parent().map(PathBuf::from))
                .filter(|p| !p.as_os_str().is_empty())
        })?;
    let path = dir.join(filename);
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .ok()
        .map(BufWriter::new)
}

fn hex_upper_compact(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02X}");
    }
    out
}

fn sptd_dir_label(dir: u8) -> &'static str {
    match dir {
        SCSI_IOCTL_DATA_OUT => "out",
        SCSI_IOCTL_DATA_IN => "in",
        _ => "none",
    }
}

#[derive(serde::Serialize)]
struct CdbTraceRecord {
    seq: u64,
    qpc_t0: i64,
    qpc_t1: i64,
    qpc_freq: i64,
    utc100ns: u64,
    elapsed_ms: f64,
    cdb_hex: String,
    dir: &'static str,
    req_len: u32,
    xfer_len: Option<u32>,
    payload_hex: Option<String>,
    scsi_status: Option<u8>,
    sense_hex: Option<String>,
    win32: i32,
}

#[allow(clippy::too_many_arguments)]
fn format_cdb_trace_jsonl(
    seq: u64,
    qpc_t0: i64,
    qpc_t1: i64,
    qpc_freq: i64,
    utc100ns: u64,
    cdb: &[u8],
    dir: u8,
    req_len: u32,
    ioctl_ok: bool,
    bytes_returned: u32,
    scsi_status: u8,
    reported_xfer: u32,
    sense_info_len: u8,
    sense: &[u8],
    payload: Option<&[u8]>,
    win32: i32,
) -> String {
    let freq = qpc_freq.max(1);
    let raw_ms = ((qpc_t1.saturating_sub(qpc_t0)).max(0) as f64 * 1000.0) / (freq as f64);
    let elapsed_ms = (raw_ms * 1000.0).round() / 1000.0;
    let hdr_size = std::mem::size_of::<Sptd>();
    let hdr_valid = ioctl_ok && (bytes_returned as usize) >= hdr_size;
    let xfer_len = hdr_valid.then_some(reported_xfer);
    let status_opt = hdr_valid.then_some(scsi_status);
    let sense_hex = if hdr_valid && scsi_status != 0 {
        let returned_after_hdr = (bytes_returned as usize).saturating_sub(hdr_size);
        let valid_len = returned_after_hdr.min(sense_info_len as usize).min(sense.len());
        (valid_len > 0 && sense[..valid_len].iter().any(|&b| b != 0)).then(|| hex_upper_compact(&sense[..valid_len]))
    } else {
        None
    };
    let payload_hex = if is_write_cdb(cdb) || req_len == 0 {
        None
    } else {
        payload
            .filter(|s| !s.is_empty())
            .map(|s| hex_upper_compact(&s[..s.len().min(64)]))
    };
    let rec = CdbTraceRecord {
        seq,
        qpc_t0,
        qpc_t1,
        qpc_freq: freq,
        utc100ns,
        elapsed_ms,
        cdb_hex: hex_upper_compact(cdb),
        dir: sptd_dir_label(dir),
        req_len,
        xfer_len,
        payload_hex,
        scsi_status: status_opt,
        sense_hex,
        win32: if ioctl_ok { 0 } else { win32 },
    };
    serde_json::to_string(&rec).unwrap_or_default()
}

struct CdbTraceSession {
    file: BufWriter<File>,
    next_seq: u64,
    qpc_freq: i64,
}

static CDB_TRACE_ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_CDB_TRACE: Mutex<Option<CdbTraceSession>> = Mutex::new(None);

fn env_cdb_trace_enabled() -> bool {
    std::env::var("DISCRATCHER_CDB_TRACE").is_ok_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "all")
    })
}

struct CdbTraceGuard {
    active: bool,
}

impl CdbTraceGuard {
    fn enter(enabled: bool, iso_path: Option<&str>) -> Self {
        if !enabled {
            return Self { active: false };
        }
        let Some(file) = open_burn_log_with_fallback("last-burn-cdb-trace.jsonl", iso_path) else {
            return Self { active: false };
        };
        let session = CdbTraceSession {
            file,
            next_seq: 1,
            qpc_freq: query_qpc_freq(),
        };
        if let Ok(mut slot) = ACTIVE_CDB_TRACE.lock() {
            *slot = Some(session);
            CDB_TRACE_ACTIVE.store(true, Ordering::Release);
            Self { active: true }
        } else {
            Self { active: false }
        }
    }
}

impl Drop for CdbTraceGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        CDB_TRACE_ACTIVE.store(false, Ordering::Release);
        if let Ok(mut slot) = ACTIVE_CDB_TRACE.lock() {
            if let Some(mut session) = slot.take() {
                let _ = session.file.flush();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_cdb_trace_call(
    qpc_t0: i64,
    qpc_t1: i64,
    utc100ns: u64,
    cdb: &[u8],
    dir: u8,
    req_len: u32,
    ioctl_ok: bool,
    bytes_returned: u32,
    scsi_status: u8,
    reported_xfer: u32,
    sense_info_len: u8,
    sense: &[u8],
    payload: Option<&[u8]>,
    win32: i32,
) {
    let Ok(mut guard) = ACTIVE_CDB_TRACE.lock() else {
        return;
    };
    let Some(ref mut session) = *guard else {
        return;
    };
    let seq = session.next_seq;
    session.next_seq = session.next_seq.saturating_add(1);
    let line = format_cdb_trace_jsonl(
        seq,
        qpc_t0,
        qpc_t1,
        session.qpc_freq,
        utc100ns,
        cdb,
        dir,
        req_len,
        ioctl_ok,
        bytes_returned,
        scsi_status,
        reported_xfer,
        sense_info_len,
        sense,
        payload,
        win32,
    );
    if !line.is_empty() {
        let _ = writeln!(session.file, "{line}");
        let is_write = is_write_cdb(cdb);
        if !is_write || !ioctl_ok || scsi_status != 0 || seq % 64 == 0 {
            let _ = session.file.flush();
        }
    }
}

fn should_poll_buffer_capacity_at_lba(lba: u32, buf_cap_supported: bool) -> bool {
    buf_cap_supported && lba >= LEADIN_0X5C_GATE_SECTORS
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

fn is_growisofs_transport_abort(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("win32=121")
        || lower.contains("win32=55")
        || lower.contains("win32=1167")
        || lower.contains("error 121")
        || lower.contains("os error 121")
        || lower.contains("semaphore timeout")
        || stderr.contains("信号灯超时")
        || stderr.contains("设备没有连接")
        || lower.contains("device is not connected")
        || lower.contains("sk=6h")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReloadTurPoll {
    Ready,
    SpinningUp,
    Abort,
}

/// Classifies `0x00 TEST UNIT READY` responses while waiting for the drive to close the tray
/// and spin up after `0x1B 03`: tolerates `02/3A` (tray moving), `02/04` (spinning up), `BUSY`,
/// and `06/28/00` (`NOT READY TO READY CHANGE`), while refusing `06/29/00` (bus/device reset)
/// or Win32 transport errors.
fn classify_reload_tur(res: &Result<(), Failure>) -> ReloadTurPoll {
    match res {
        Ok(()) => ReloadTurPoll::Ready,
        Err(f) if f.win32.is_some() || f.unparsed_sense || f.short_transfer.is_some() => ReloadTurPoll::Abort,
        Err(f)
            if f.in_progress()
                || f.scsi_status == SCSI_STATUS_BUSY
                || (f.sense_key == 0x02 && matches!(f.asc, 0x04 | 0x3A))
                || (f.sense_key == UNIT_ATTENTION && f.asc == 0x28 && f.ascq == 0x00) =>
        {
            ReloadTurPoll::SpinningUp
        }
        Err(_) => ReloadTurPoll::Abort,
    }
}

fn wait_and_verify_post_reload_disc<D: ScsiTransport>(
    rd: &mut D,
    max_wait: Duration,
    poll_sleep: Duration,
) -> (bool, Option<u16>, Option<u8>) {
    let deadline = Instant::now() + max_wait;
    let mut tur_ready = false;
    while Instant::now() < deadline {
        match classify_reload_tur(&rd.exec_once(&TEST_UNIT_READY, None, 10)) {
            ReloadTurPoll::Ready => {
                tur_ready = true;
                break;
            }
            ReloadTurPoll::SpinningUp => {
                if !poll_sleep.is_zero() {
                    std::thread::sleep(poll_sleep);
                }
            }
            ReloadTurPoll::Abort => {
                return (false, None, None);
            }
        }
    }
    if !tur_ready {
        return (false, None, None);
    }
    let mut prof = None;
    let mut prof_buf = [0u8; 8];
    for _ in 0..2 {
        match rd.exec_once(&GET_CURRENT_PROFILE, Some(&mut prof_buf), TIMEOUT_S) {
            Ok(()) => {
                prof = Some(u16::from_be_bytes([prof_buf[6], prof_buf[7]]));
                break;
            }
            Err(f)
                if f.win32.is_none()
                    && !f.unparsed_sense
                    && f.short_transfer.is_none()
                    && f.sense_key == UNIT_ATTENTION
                    && f.asc == 0x28
                    && f.ascq == 0x00 => {}
            Err(_) => break,
        }
    }
    let mut st = None;
    let mut disc_buf = [0u8; 34];
    while Instant::now() < deadline {
        match rd.exec_once(&READ_DISC_INFORMATION, Some(&mut disc_buf), TIMEOUT_S) {
            Ok(()) => {
                st = Some(mmc::disc_status(&disc_buf));
                break;
            }
            Err(f)
                if f.win32.is_none()
                    && !f.unparsed_sense
                    && f.short_transfer.is_none()
                    && ((f.sense_key == UNIT_ATTENTION && f.asc == 0x28 && f.ascq == 0x00)
                        || f.in_progress()
                        || (f.sense_key == 0x02 && f.asc == 0x04)) =>
            {
                if !poll_sleep.is_zero() {
                    std::thread::sleep(poll_sleep.min(Duration::from_millis(300)));
                }
            }
            Err(_) => break,
        }
    }
    (st == Some(0), prof, st)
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

/// Cycles the optical tray (`0x1E 00` unlock -> `0x1B 02` Eject -> `1.2s` -> `0x1B 03` Load ->
/// `TEST UNIT READY` -> `0x51 READ DISC INFORMATION`) after a DVD-R `Test Write` simulation so
/// the drive clears its simulated RAM track table and reports `Blank (0)` again (MMC-5 §4.3.4.3,
/// `ImgBurn.exe VA 0x4786CB`). Returns `(verified_blank, disc_status)` where `verified_blank` is
/// `true` only when `0x51` explicitly confirmed `disc_status == Some(0)`.
fn reload_tray_after_test_write(
    drive_id: &str,
    log_fn: &mut dyn FnMut(&str),
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> (bool, Option<u8>) {
    on_progress(99.5, "正在重载托盘清除模拟轨道状态…");
    let mut rd = match open_rw(drive_id) {
        Ok(d) => d,
        Err(e) => {
            log_fn(&format!("WARN TEST_WRITE tray reload open_rw failed: {e}"));
            invalidate_drive_cache(drive_id);
            return (false, None);
        }
    };
    let _ = rd.exec_once(&mmc::prevent_medium_removal(false), None, 5);
    if let Err(f) = rd.exec_with_timeout(&mmc::start_stop_unit_tray(true), None, 30) {
        log_fn(&format!("WARN TEST_WRITE tray eject (0x1B 02) failed: {}", f.text(0x1B)));
        invalidate_drive_cache(drive_id);
        return (false, None);
    }
    log_fn("TEST_WRITE tray eject (0x1B 02) Ok");
    std::thread::sleep(Duration::from_millis(1200));
    if let Err(f) = rd.exec_with_timeout(&mmc::start_stop_unit_tray(false), None, 30) {
        log_fn(&format!(
            "WARN TEST_WRITE motorized tray load (0x1B 03) failed (manual tray close may be required): {}",
            f.text(0x1B)
        ));
        invalidate_drive_cache(drive_id);
        return (false, None);
    }
    log_fn("TEST_WRITE tray load (0x1B 03) Ok -> waiting TUR (up to 45s)");
    on_progress(99.8, "等待光驱重新识别空白盘…");
    let (verified_blank, prof, st) = wait_and_verify_post_reload_disc(
        &mut rd,
        Duration::from_secs(TEST_WRITE_RELOAD_TIMEOUT_S),
        Duration::from_millis(500),
    );
    log_fn(&format!(
        "TEST_WRITE RELOAD verify: profile={prof:?} disc_status={st:?} (verified_blank={verified_blank})"
    ));
    invalidate_drive_cache(drive_id);
    (verified_blank, st)
}

fn hex_preview(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().min(32) * 3);
    for (idx, b) in bytes.iter().take(32).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > 32 {
        out.push_str(" ...");
    }
    out
}

/// Lightweight burn trace writer (`%LOCALAPPDATA%\dev.popcornboom.discratcher\burn\last-burn-scsi.log`).
struct BurnTrace {
    file: Option<BufWriter<File>>,
    started: Instant,
}

impl BurnTrace {
    fn open() -> Self {
        Self { file: open_burn_log("last-burn-scsi.log"), started: Instant::now() }
    }

    fn log(&mut self, msg: &str) {
        if let Some(ref mut w) = self.file {
            let secs = self.started.elapsed().as_secs_f64();
            let _ = writeln!(w, "[+{secs:.3}s] {msg}");
            let _ = w.flush();
        }
    }
}

impl Drop for BurnTrace {
    fn drop(&mut self) {
        if let Some(ref mut w) = self.file {
            let _ = w.flush();
        }
    }
}

fn dao_link_size_order(feature_0021_reply: Option<&[u8]>) -> [bool; 2] {
    if feature_0021_reply.is_some_and(mmc::feature_0021_has_link_size_16) {
        [true, false]
    } else {
        [false, true]
    }
}

fn incremental_mode_page_candidates(has_link_16: bool) -> &'static [(u8, u8, u8, u32)] {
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

/// Progressive backoff (ms) for consecutive `write_busy()` (`02/04/08`) responses on a chunk:
/// gentle `50 ms -> 100 ms -> 250 ms` (`4 Hz` cap) pacing with zero interleaved `0x00 TUR`
/// commands, matching `ImgBurn.exe` (`VA 0x475F1D`) while avoiding USB BOT command storms.
fn busy_backoff_ms(attempt_index: u32) -> u64 {
    match attempt_index {
        0 => 50,
        1 => 100,
        _ => 250,
    }
}

/// Transport error (`ERROR_SEM_TIMEOUT = 121` or any Win32 I/O failure), `UNIT ATTENTION`
/// (`SK = 0x06`, fixed or descriptor), short `DATA_OUT` transfer, or unparsed non-BUSY SCSI
/// sense during a write or busy-wait means the drive's track state is unknown and `WRITE(10)`,
/// `SYNC CACHE`, and `CLOSE` must never be sent.
fn is_write_transport_or_ua_abort(f: &Failure) -> bool {
    f.win32.is_some()
        || f.unparsed_sense
        || f.short_transfer.is_some()
        || f.sense_key == UNIT_ATTENTION
}

fn should_sync_cache_on_write_err(err: &DaoBurnError) -> bool {
    matches!(err, DaoBurnError::Cancelled)
}

trait ScsiTransport {
    fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure>;
    fn exec_write_once(&mut self, cdb: &[u8], data: &mut [u8], timeout_s: u32) -> Result<u32, Failure>;
    fn sync_cache_immed(&mut self);
}

impl ScsiTransport for WinDrive {
    fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
        WinDrive::exec_once(self, cdb, data, timeout_s)
    }

    fn exec_write_once(&mut self, cdb: &[u8], data: &mut [u8], timeout_s: u32) -> Result<u32, Failure> {
        WinDrive::exec_dir_once_len(self, cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s)
    }

    fn sync_cache_immed(&mut self) {
        let _ = self.exec_with_timeout(&mmc::sync_cache(true), None, 30);
    }
}

/// Backs off after `WRITE(10)` receives `write_busy()` (`02/04/08` / `02/04/07` / `BUSY`):
/// sleeps with progressive `50 ms -> 100 ms -> 250 ms` (`4 Hz`) delays and **never** sends
/// `0x00 TEST UNIT READY` (proven on MediaTek MT1882N to return `0x00 GOOD` while `WRITE(10)`
/// is still in `02/04/08`, and matching `ImgBurn.exe VA 0x475F1D`). During Lead-In
/// (`lba < 672`) or the first two fast retries, returns directly so `WRITE(10)` is retried
/// with zero extra CDBs; during sustained Data-Zone pauses (`lba >= 672`, `pause_retries >= 3`),
/// polls `0x5C READ BUFFER CAPACITY` at <= 5 Hz until `free >= bytes` (with a 1s escape hatch).
/// Aborts immediately with `DaoBurnError::TransportAbort` on Win32 error, `SK = 0x06`, or
/// unparsed sense.
#[allow(clippy::too_many_arguments)]
fn wait_after_write_busy<D: ScsiTransport>(
    d: &mut D,
    bytes: usize,
    lba: u32,
    write_sectors: u32,
    smoothed_mb_s: f64,
    pause_started: Instant,
    pause_retries: u32,
    retry_deadline: Instant,
    last_busy_ui: &mut Instant,
    cap_buf: &mut AlignedBuffer,
    buf_cap_supported: &mut bool,
    buf_cap_seen_nonzero_free: &mut bool,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> Result<bool, DaoBurnError> {
    if Instant::now() >= retry_deadline {
        return Ok(false);
    }
    let delay_ms = busy_backoff_ms(pause_retries.saturating_sub(1));
    sleep_cancellable(cancel, Duration::from_millis(delay_ms))?;
    let report_busy_ui = |last_ui: &mut Instant| {
        if last_ui.elapsed() >= Duration::from_secs(1) {
            *last_ui = Instant::now();
            let pct = (lba as f64 * 99.0 / write_sectors.max(1) as f64).clamp(0.0, 99.0);
            let secs = pause_started.elapsed().as_secs();
            let msg = if smoothed_mb_s > 0.05 {
                let x = smoothed_mb_s / 1.385;
                format!("写入数据 · 等待光驱校准/缓存 ({secs}s, {x:.1}x)")
            } else {
                format!("写入数据 · 等待光驱校准/缓存 ({secs}s)")
            };
            on_progress(pct, &msg);
        }
    };
    report_busy_ui(last_busy_ui);
    if Instant::now() >= retry_deadline {
        return Ok(false);
    }
    if pause_retries < 3 || !should_poll_buffer_capacity_at_lba(lba, *buf_cap_supported) {
        return Ok(true);
    }
    let cap_wait_started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Cancelled);
        }
        if Instant::now() >= retry_deadline {
            return Ok(false);
        }
        report_busy_ui(last_busy_ui);
        match d.exec_once(&mmc::read_buffer_capacity(), Some(cap_buf.as_mut_slice()), 5) {
            Ok(()) => {
                if let Some((total, free)) = mmc::parse_buffer_capacity(cap_buf.as_slice()) {
                    if total > 0 && free > 0 {
                        *buf_cap_seen_nonzero_free = true;
                    }
                    if total == 0 || free >= bytes as u32 || cap_wait_started.elapsed() >= Duration::from_secs(1) {
                        return Ok(true);
                    }
                } else {
                    return Ok(true);
                }
            }
            Err(cf) if is_write_transport_or_ua_abort(&cf) => {
                return Err(DaoBurnError::TransportAbort(format_write_failure_with_diag(&cf, lba, None)));
            }
            Err(cf) if cf.is_invalid_command() => {
                *buf_cap_supported = false;
                return Ok(true);
            }
            Err(cf) if cf.write_busy() => {}
            Err(_) => return Ok(true),
        }
        sleep_cancellable(cancel, Duration::from_millis(200))?;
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
fn run_opc<D: ScsiTransport>(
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
                wait_opc(d)?;
                let elapsed_ms = started.elapsed().as_millis() as u64;
                trace.log(&format!("SEND OPC attempt={attempt} -> Ok waited elapsed_ms={elapsed_ms}"));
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

fn run_sync_cache_finalize<D: ScsiTransport>(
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
fn finalize_post_sync_close<D: ScsiTransport>(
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
fn should_retry_write(f: &Failure) -> bool {
    f.write_busy()
}

fn format_write10_trace(
    lba: u32,
    blocks: u32,
    req_bytes: u32,
    timeout_s: u32,
    elapsed_ms: u128,
    res: &Result<u32, Failure>,
) -> String {
    match res {
        Ok(xfer) => format!(
            "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer={xfer}/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=0x00 sense=00/00/00 win32=0"
        ),
        Err(f) => {
            if let Some(w) = f.win32 {
                format!(
                    "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer=NA/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=NA sense=NA win32={w}"
                )
            } else {
                let xfer = f
                    .short_transfer
                    .map(|(got, _)| got)
                    .or(f.transferred_bytes)
                    .map_or_else(|| "NA".to_string(), |v| v.to_string());
                let sense = if f.unparsed_sense || f.short_transfer.is_some() || f.scsi_status == SCSI_STATUS_BUSY {
                    "NA".to_string()
                } else {
                    format!("{:02X}/{:02X}/{:02X}", f.sense_key, f.asc, f.ascq)
                };
                format!(
                    "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer={xfer}/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=0x{:02x} sense={sense} win32=0",
                    f.scsi_status
                )
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_chunk_with_busy_retry<D: ScsiTransport>(
    d: &mut D,
    lba: u32,
    blocks: u32,
    reserve_sectors: u32,
    chunk_slice: &mut [u8],
    write_mode: DvdrWriteMode,
    opc_outcome: &OpcOutcome,
    pause_stats: &mut WritePauseStats,
    smoothed_mb_s: f64,
    cap_buf: &mut AlignedBuffer,
    buf_cap_supported: &mut bool,
    buf_cap_seen_nonzero_free: &mut bool,
    cancel: &AtomicBool,
    trace: &mut BurnTrace,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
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
        if cancel.load(Ordering::Relaxed) {
            d.sync_cache_immed();
            return Err(DaoBurnError::Cancelled);
        }
        // Sent once, never repeated on UNIT ATTENTION, Win32 transport timeout, short write,
        // or unparsed sense: after a bus reset or timeout the drive's track state is unknown.
        let write_started = Instant::now();
        let write_res = d.exec_write_once(&cdb, chunk_slice, WRITE_TIMEOUT_S);
        let write_elapsed_ms = write_started.elapsed().as_millis();
        if write_elapsed_ms >= SLOW_WRITE_LOG_MS || write_res.is_err() {
            trace.log(&format_write10_trace(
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
                    pause_stats.record(lba, ms, pause_retries, pause_sense);
                    if ms >= 250 {
                        trace.log(&format!(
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
                match wait_after_write_busy(
                    d,
                    bytes,
                    lba,
                    reserve_sectors,
                    smoothed_mb_s,
                    pause_t0,
                    pause_retries,
                    retry_deadline,
                    &mut last_busy_ui,
                    cap_buf,
                    buf_cap_supported,
                    buf_cap_seen_nonzero_free,
                    cancel,
                    on_progress,
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        if let Some(t0) = pause_started {
                            pause_stats.record(lba, t0.elapsed().as_millis() as u64, pause_retries, pause_sense);
                        }
                        let diag = build_burn_diag_for_failure(write_mode, opc_outcome, pause_stats, lba, &f);
                        trace.log(&format!("WRITE(10) timeout at LBA {lba}: {} [{diag}]", f.text(0x2A)));
                        return Err(DaoBurnError::Failed(format_write_failure_with_diag(&f, lba, Some(&diag))));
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
                    pause_stats.record(lba, t0.elapsed().as_millis() as u64, pause_retries, pause_sense);
                }
                let diag = build_burn_diag_for_failure(write_mode, opc_outcome, pause_stats, lba, &f);
                trace.log(&format!("WRITE(10) Err at LBA {lba}: {} [{diag}]", f.text(0x2A)));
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
fn wait_ready_after_reserve<D: ScsiTransport>(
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
#[allow(clippy::too_many_arguments)]
fn burn_dvdr_direct(
    drive_id: &str,
    iso: &str,
    speed: u8,
    verify: bool,
    perform_opc: bool,
    write_mode: DvdrWriteMode,
    debug: &BurnDebugOptions,
    tray_reloaded: &mut bool,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> Result<(), DaoBurnError> {
    const BUFFER_POOL_COUNT: usize = 512;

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
        if let Err(e) = wait_ready_after_reserve(lock.0, cancel, Duration::from_secs(30)) {
            if matches!(e, DaoBurnError::TransportAbort(_)) {
                lock.1 = true;
            }
            return Err(e);
        }

        let mut init_cap = AlignedBuffer::new_zeroed(12);
        let mut buf_cap_seen_nonzero_free = false;
        match lock.0.exec_once(&mmc::read_buffer_capacity(), Some(init_cap.as_mut_slice()), 5) {
            Ok(()) => {
                let parsed = mmc::parse_buffer_capacity(init_cap.as_slice());
                if let Some((total, free)) = parsed {
                    if total > 0 && free > 0 {
                        buf_cap_seen_nonzero_free = true;
                    }
                }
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

        let chunk_sectors = query_max_transfer_sectors(lock.0);
        let chunk_capacity = chunk_sectors as usize * 2048;
        trace.log(&format!(
            "TRANSFER chunk_sectors={chunk_sectors} chunk_bytes={chunk_capacity} pool={BUFFER_POOL_COUNT} write_timeout_s={WRITE_TIMEOUT_S} write_sectors={write_sectors} reserve_sectors={reserve_sectors}"
        ));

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
            let prefill_deadline = Instant::now() + Duration::from_secs(5);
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
            let mut buf_cap_supported = true;
            let mut cap_buf = init_cap;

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

                write_chunk_with_busy_retry(
                    &mut *lock.0,
                    lba,
                    blocks,
                    write_sectors,
                    &mut chunk.as_mut_slice()[..bytes],
                    write_mode,
                    &opc_outcome,
                    &mut pause_stats,
                    smoothed_mb_s,
                    &mut cap_buf,
                    &mut buf_cap_supported,
                    &mut buf_cap_seen_nonzero_free,
                    cancel,
                    &mut trace,
                    on_progress,
                )?;
                let _ = recycle_tx.send(chunk);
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

fn find_growisofs_exe() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("DISCRATCHER_GROWISOFS") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["growisofs.exe", "growisofs-x86_64-pc-windows-msvc.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("growisofs.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_growisofs_profile(profile: u16) -> bool {
    matches!(
        profile,
        0x0011
            | 0x0012
            | 0x0013
            | 0x0014
            | 0x0015
            | 0x0016
            | 0x001A
            | 0x001B
            | 0x002A
            | 0x002B
            | 0x0041
            | 0x0042
            | 0x0043
    )
}

#[cfg(test)]
fn build_growisofs_args(
    letter: &str,
    iso: &str,
    speed: u8,
    perform_opc: bool,
    is_blank_dvdr: bool,
    write_mode: DvdrWriteMode,
) -> Vec<String> {
    build_growisofs_args_with_debug(
        letter,
        iso,
        speed,
        perform_opc,
        is_blank_dvdr,
        write_mode,
        &BurnDebugOptions::default(),
    )
}

fn build_growisofs_args_with_debug(
    letter: &str,
    iso: &str,
    speed: u8,
    perform_opc: bool,
    is_blank_dvdr: bool,
    write_mode: DvdrWriteMode,
    debug: &BurnDebugOptions,
) -> Vec<String> {
    let (_, effective_opc) = effective_opc_and_verify(false, perform_opc, debug);
    let mut args = vec![
        "-dvd-compat".to_string(),
        "-use-the-force-luke=tty".to_string(),
        "-use-the-force-luke=notray".to_string(),
        "-use-the-force-luke=bufsize:32m".to_string(),
    ];
    if debug.test_write {
        args.push("-use-the-force-luke=dummy".to_string());
    }
    if is_blank_dvdr && write_mode == DvdrWriteMode::Dao {
        args.push("-use-the-force-luke=dao".to_string());
    }
    if !effective_opc {
        args.push("-use-the-force-luke=noopc".to_string());
    }
    if speed > 0 {
        args.push(format!("-speed={speed}"));
    }
    args.push("-Z".to_string());
    args.push(format!("{letter}={iso}"));
    args
}

#[allow(clippy::too_many_arguments)]
fn burn_with_growisofs(
    exe: &std::path::Path,
    drive_id: &str,
    iso: &str,
    speed: u8,
    verify: bool,
    perform_opc: bool,
    write_mode: DvdrWriteMode,
    debug: &BurnDebugOptions,
    tray_reloaded: &mut bool,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> Result<(), DaoBurnError> {
    let mut log = open_burn_log_with_fallback("last-burn-growisofs.log", Some(iso));
    let mut write_log = |msg: &str| {
        if let Some(ref mut w) = log {
            let _ = writeln!(w, "{msg}");
            let _ = w.flush();
        }
    };
    let _cdb_trace = CdbTraceGuard::enter(debug.full_cdb_trace || env_cdb_trace_enabled(), Some(iso));

    let outcome: Result<(), DaoBurnError> = (|| {
        let file = File::open(iso).map_err(|e| DaoBurnError::Failed(format!("无法打开镜像：{e}")))?;
        let file_len = file
            .metadata()
            .map_err(|e| DaoBurnError::Failed(format!("读取镜像信息失败：{e}")))?
            .len();
        drop(file);
        if file_len == 0 {
            return Err(DaoBurnError::Failed("镜像文件为空".into()));
        }
        let file_sectors = u32::try_from(file_len.div_ceil(2048))
            .map_err(|_| DaoBurnError::Failed("镜像大小超出 32 位扇区范围".into()))?;
        let (effective_verify, effective_opc) = effective_opc_and_verify(verify, perform_opc, debug);
        let reserve_sectors = effective_reserve_sectors(file_sectors, debug);
        let write_sectors = effective_write_sectors(file_sectors, debug);

        let (prof, disc_status, supports_test_write) = {
            let mut probe = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
            for _ in 0..3 {
                if probe.exec(&TEST_UNIT_READY, None).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let prof = probe.current_profile();
            let st = probe.disc_status();
            let test_cap = if debug.test_write {
                let mut mp_2a = AlignedBuffer::new_zeroed(0xFC);
                probe
                    .exec(&mmc::mode_sense_10(0x2A, mp_2a.as_slice().len() as u16), Some(mp_2a.as_mut_slice()))
                    .is_ok()
                    && mmc::mode_page_2a_supports_test_write(mp_2a.as_slice())
            } else {
                false
            };
            (prof, st, test_cap)
        };
        write_log(&format!(
            "PROBE drive={drive_id} profile={prof:?} disc_status={disc_status:?} test_write={} test_cap={supports_test_write} effective_opc={effective_opc} reserve_sectors={reserve_sectors} write_sectors={write_sectors}",
            debug.test_write
        ));
        if debug.test_write {
            if prof != Some(mmc::PROFILE_DVDR_SEQ) || disc_status != Some(0) {
                return Err(DaoBurnError::Failed(
                    "growisofs Test Write 模拟刻录仅支持空白单层 DVD-R 光盘，已安全中止".into(),
                ));
            }
            if !supports_test_write {
                return Err(DaoBurnError::Failed(
                    "当前光驱未声明支持 Test Write 模拟刻录（Mode Page 0x2A TestWrite=0），已安全中止".into(),
                ));
            }
        } else if !prof.is_some_and(is_growisofs_profile) {
            return Err(DaoBurnError::Unsupported);
        }

        let letter = drive_letter(drive_id)
            .ok_or_else(|| DaoBurnError::Failed(format!("{drive_id} 没有盘符，无法交给 growisofs")))?;
        let is_blank_dvdr = prof == Some(mmc::PROFILE_DVDR_SEQ) && disc_status == Some(0);
        let args = build_growisofs_args_with_debug(&letter, iso, speed, perform_opc, is_blank_dvdr, write_mode, debug);
        write_log(&format!("SPAWN {} {}", exe.display(), args.join(" ")));
        on_progress(0.0, &format!("初始化刻录引擎 (growisofs, {})…", write_mode.label()));

        let mut cmd = Command::new(exe);
        cmd.args(&args)
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if debug.full_cdb_trace && std::env::var_os("DISCRATCHER_GROWISOFS_TRACE").is_none() {
            cmd.env("DISCRATCHER_GROWISOFS_TRACE", "1");
        }
        if debug.test_write && debug.force_opc_in_test_write {
            cmd.env("DISCRATCHER_GROWISOFS_FORCE_OPC", "1");
        }
        if debug.test_write && debug.max_sectors.is_some() {
            cmd.env("DISCRATCHER_GROWISOFS_MAX_SECTORS", write_sectors.to_string());
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| DaoBurnError::Failed(format!("无法启动 {}：{e}", exe.display())))?;

        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let tx_out = tx.clone();
        let out_thread = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx_out.send((false, line)).is_err() {
                    break;
                }
            }
        });
        let err_thread = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send((true, line)).is_err() {
                    break;
                }
            }
        });

        let mut stderr_lines: Vec<String> = Vec::new();
        let mut last_pct = 0.0f64;
        let mut stopped_at: Option<Instant> = None;

        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((is_err, line)) => {
                    write_log(&format!("[{}] {line}", if is_err { "stderr" } else { "stdout" }));
                    if is_err && !line.trim().is_empty() {
                        stderr_lines.push(line.clone());
                    }
                    if let Some(p) = burner::parse_growisofs_line(&line) {
                        if let Some(pct) = p.percent {
                            last_pct = last_pct.max(pct);
                        }
                        on_progress(last_pct, &p.message);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }

            if cancel.load(Ordering::Relaxed) {
                match stopped_at {
                    None => {
                        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) != 0 };
                        write_log(&format!("CANCEL requested -> CTRL_BREAK_EVENT sent={sent}"));
                        if !sent {
                            let _ = child.kill();
                        }
                        stopped_at = Some(Instant::now());
                    }
                    Some(t) if t.elapsed() >= Duration::from_secs(10) => {
                        write_log("CANCEL grace expired -> kill()");
                        let _ = child.kill();
                        break;
                    }
                    Some(_) => {}
                }
            }
        }

        let status = child.wait().map_err(|e| DaoBurnError::Failed(format!("等待 growisofs 退出失败：{e}")))?;
        let _ = out_thread.join();
        let _ = err_thread.join();
        write_log(&format!("EXIT code={:?}", status.code()));

        if stopped_at.is_some() {
            return Err(DaoBurnError::Cancelled);
        }

        if !status.success() {
            let code = status.code().unwrap_or(-1);
            let stderr_all = stderr_lines.join("\n");
            let msg = burner::format_growisofs_error(&stderr_all, code);
            if is_growisofs_transport_abort(&stderr_all) {
                return Err(DaoBurnError::TransportAbort(msg));
            }
            return Err(DaoBurnError::Failed(msg));
        }

        if debug.test_write {
            return Ok(());
        }

        if effective_verify {
            on_progress(99.5, "校验刻录结果");
            let mut vd = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
            let _ = vd.wait_ready(cancel, true, Duration::from_secs(15));
            verify_written_spots(&mut vd, iso, file_len, file_sectors, cancel).map_err(map_wait_err)?;
        }

        on_progress(100.0, "刻录完成");
        Ok(())
    })();

    if should_reload_tray_after_test_write(debug.test_write, &outcome) {
        *tray_reloaded = true;
        let (reloaded, disc_st) = reload_tray_after_test_write(drive_id, &mut write_log, on_progress);
        match &outcome {
            Ok(()) => {
                write_log(&format!("DONE test_write ok reloaded={reloaded} disc_status={disc_st:?}"));
                if reloaded {
                    on_progress(100.0, "模拟刻录完成（激光未写盘，光盘仍为空白）");
                } else {
                    on_progress(100.0, "模拟刻录完成（请手动弹出并合上光驱托盘以刷新空白盘状态）");
                }
            }
            Err(err) => {
                write_log(&format!(
                    "TEST_WRITE cleanup reload after err={err:?}: reloaded={reloaded} disc_status={disc_st:?}"
                ));
            }
        }
    } else if debug.test_write {
        write_log("WARN TEST_WRITE skipping tray reload due to TransportAbort");
    }

    outcome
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
    match engine {
        WindowsBurnEngine::Growisofs => {
            if let Some(exe) = find_growisofs_exe() {
                let res = burn_with_growisofs(
                    &exe,
                    id,
                    iso_path,
                    speed,
                    verify,
                    perform_opc,
                    write_mode,
                    &debug,
                    &mut tray_reloaded,
                    &cancel,
                    &on_progress,
                );
                if let Some(done) = finalize_engine_outcome(res, &mut tray_reloaded) {
                    return done;
                }
            } else if debug.test_write {
                return Err("找不到 growisofs.exe，无法执行 growisofs Test Write 模拟刻录".into());
            } else {
                if let Some(mut log) = open_burn_log_with_fallback("last-burn-growisofs.log", Some(iso_path)) {
                    let _ = writeln!(log, "WARN growisofs.exe not found; falling back to native SCSI/IMAPI2");
                }
                let res = burn_dvdr_direct(
                    id,
                    iso_path,
                    speed,
                    verify,
                    perform_opc,
                    write_mode,
                    &debug,
                    &mut tray_reloaded,
                    &cancel,
                    &on_progress,
                );
                if let Some(done) = finalize_engine_outcome(res, &mut tray_reloaded) {
                    return done;
                }
            }
        }
        WindowsBurnEngine::NativeScsi => {
            let res = burn_dvdr_direct(
                id,
                iso_path,
                speed,
                verify,
                perform_opc,
                write_mode,
                &debug,
                &mut tray_reloaded,
                &cancel,
                &on_progress,
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test that needs hardware: DISC_HW=1 cargo test -p disc-core. It runs with
    /// an empty tray too, because that report has to be right as well.
    #[test]
    fn real_drive_reports_what_is_in_it() {
        if std::env::var("DISC_HW").is_err() {
            return;
        }
        let drives = list(true);
        assert!(!drives.is_empty(), "没有找到光驱");
        let d = &drives[0];
        eprintln!("{d:#?}");
        assert!(!d.product.is_empty(), "INQUIRY 没有型号");
        assert!(device_number(&d.id).is_some(), "设备编号读不到");
        let letter = drive_letter(&d.id).expect("盘符查不到");
        eprintln!("drive letter: {letter}");
        assert_eq!(device_number(&format!(r"\\.\{letter}")), device_number(&d.id));
        for d in drives.iter().filter(|d| d.media_present) {
            assert!(d.total_sectors > 1000, "有盘却只有 {} 个扇区", d.total_sectors);
            // A DVD names itself, blank or written; a CD keeps no maker and media
            // code in this structure, so it has no code to read.
            if d.media_type.starts_with("DVD") {
                assert!(!d.media_id.is_empty(), "{} holds a disc whose MID cannot be read", d.product);
            }
        }
        if !d.media_present {
            assert_eq!(d.total_sectors, 0, "空仓不该报容量");
            assert_eq!(d.media_type, "None");
        }
    }

    #[test]
    fn select_transfer_sectors_uses_32_sectors_when_aligned_within_limits() {
        assert_eq!(select_transfer_sectors(65_536, 17), 32);
        assert_eq!(select_transfer_sectors(65_536, 16), 16);
        assert_eq!(select_transfer_sectors(32_768, 9), 16);
        assert_eq!(select_transfer_sectors(0, 0), 32);
    }

    #[test]
    fn aligned_buffer_is_4k_page_aligned_and_zeroed() {
        let buf = AlignedBuffer::new_zeroed(32 * 1024);
        assert_eq!((buf.as_slice().as_ptr() as usize) % 4096, 0);
        assert_eq!(buf.as_slice().len(), 32 * 1024);
        assert!(buf.as_slice().iter().all(|&b| b == 0));
    }

    #[test]
    fn failure_write_busy_covers_scsi_busy_and_not_ready_variants() {
        assert!(Failure { scsi_status: SCSI_STATUS_BUSY, ..Default::default() }.write_busy());
        assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x00, ..Default::default() }.write_busy());
        assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x07, ..Default::default() }.write_busy());
        assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() }.write_busy());
        assert!(!Failure { sense_key: 0x05, asc: 0x20, ascq: 0x00, ..Default::default() }.write_busy());
        assert!(!Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }.write_busy());
    }

    #[test]
    fn format_write_failure_includes_lba_and_usb_hint_for_sem_timeout() {
        let usb_msg = format_write_failure(&Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }, 66_784);
        assert!(usb_msg.contains("LBA 66784"), "got: {usb_msg}");
        assert!(usb_msg.contains("USB"), "got: {usb_msg}");

        let scsi_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() }, 128);
        assert!(scsi_msg.contains("LBA 128"), "got: {scsi_msg}");
        assert!(scsi_msg.contains("WOPC"), "got: {scsi_msg}");
        assert!(!scsi_msg.contains("USB"), "got: {scsi_msg}");

        let pca_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x73, ascq: 0x03, ..Default::default() }, 64);
        assert!(pca_msg.contains("PCA"), "got: {pca_msg}");

        let hw_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x04, asc: 0x00, ascq: 0x00, ..Default::default() }, 64);
        assert!(hw_msg.contains("硬件"), "got: {hw_msg}");

        let addr_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x05, asc: 0x21, ascq: 0x02, ..Default::default() }, 66_800);
        assert!(addr_msg.contains("地址无效"), "got: {addr_msg}");
    }

    #[test]
    fn dao_link_size_order_prefers_16_when_advertised_by_feature_0021() {
        let real_feat: [u8; 20] = [
            0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x11,
            0x00, 0x21, 0x0D, 0x08, 0x01, 0x00, 0x07, 0x02,
            0x01, 0x10, 0x00, 0x00,
        ];
        assert_eq!(dao_link_size_order(Some(&real_feat)), [true, false]);
        assert_eq!(dao_link_size_order(None), [false, true]);
        let mut without_16 = real_feat;
        without_16[17] = 0x07;
        assert_eq!(dao_link_size_order(Some(&without_16)), [false, true]);
    }

    #[test]
    fn classify_opc_error_distinguishes_retryable_deferred_unsupported_and_fatal() {
        assert_eq!(
            classify_opc_error(&Failure { sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() }),
            OpcAction::WaitReady
        );
        assert_eq!(
            classify_opc_error(&Failure { scsi_status: SCSI_STATUS_BUSY, ..Default::default() }),
            OpcAction::RetryOnceAfterReady
        );
        assert_eq!(
            classify_opc_error(&Failure { sense_key: 0x02, asc: 0x04, ascq: 0x00, ..Default::default() }),
            OpcAction::RetryOnceAfterReady
        );
        assert_eq!(
            classify_opc_error(&Failure { sense_key: 0x05, asc: 0x2C, ascq: 0x00, ..Default::default() }),
            OpcAction::DeferAfterReserve
        );
        assert_eq!(
            classify_opc_error(&Failure { sense_key: 0x05, asc: 0x20, ascq: 0x00, ..Default::default() }),
            OpcAction::UnsupportedSkip
        );
        assert_eq!(
            classify_opc_error(&Failure { sense_key: 0x05, asc: 0x26, ascq: 0x00, ..Default::default() }),
            OpcAction::UnsupportedSkip
        );
        assert!(matches!(
            classify_opc_error(&Failure { sense_key: 0x03, asc: 0x73, ascq: 0x03, ..Default::default() }),
            OpcAction::Fatal(_)
        ));
        assert!(matches!(
            classify_opc_error(&Failure { sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() }),
            OpcAction::Fatal(_)
        ));
        assert!(matches!(
            classify_opc_error(&Failure { sense_key: 0x04, asc: 0x00, ascq: 0x00, ..Default::default() }),
            OpcAction::Fatal(_)
        ));
        assert!(matches!(
            classify_opc_error(&Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }),
            OpcAction::Fatal(_)
        ));
        assert!(matches!(
            classify_opc_error(&Failure { sense_key: 0x05, asc: 0x21, ascq: 0x00, ..Default::default() }),
            OpcAction::Fatal(_)
        ));
        assert!(matches!(
            classify_opc_error(&Failure { sense_key: 0x0B, asc: 0x00, ascq: 0x00, ..Default::default() }),
            OpcAction::Fatal(_)
        ));
    }

    #[test]
    fn incremental_mode_page_candidates_prioritize_link_size_16_when_advertised() {
        let with_16 = incremental_mode_page_candidates(true);
        assert_eq!(with_16.first(), Some(&(0x60, 0x05, 0x10, 0)));
        assert_eq!(with_16.last(), Some(&(0x40, 0xC4, 0x00, 0)));

        let without_16 = incremental_mode_page_candidates(false);
        assert_eq!(without_16.first(), Some(&(0x40, 0x05, 0x00, 0)));
        assert_eq!(without_16.last(), Some(&(0x60, 0x25, 0x10, 16)));
    }

    #[test]
    fn opc_and_pause_diagnostics_format_cleanly() {
        assert_eq!(OpcOutcome::Done { elapsed_ms: 13_200 }.summary(), "OPC 13.2s");
        assert_eq!(OpcOutcome::Done { elapsed_ms: 250 }.summary(), "OPC 0.2s(秒回)");
        assert_eq!(OpcOutcome::Deferred.summary(), "OPC 延迟未执行");
        assert_eq!(OpcOutcome::Unsupported.summary(), "OPC 不支持");
        assert_eq!(OpcOutcome::Disabled.summary(), "OPC 已关闭");

        let mut stats = WritePauseStats::default();
        assert_eq!(stats.summary(), None);
        stats.record(66_784, 8_100, 32, (0x02, 0x04, 0x08));
        stats.record(83_776, 10_900, 44, (0x02, 0x04, 0x08));
        let summary = stats.summary().unwrap();
        assert!(summary.contains("2 次"), "got: {summary}");
        assert!(summary.contains("LBA 83776"), "got: {summary}");
        assert!(summary.contains("02/04/08"), "got: {summary}");

        let msg = format_write_failure_with_diag(
            &Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() },
            117_808,
            Some("模式 Incremental；OPC 13.2s"),
        );
        assert!(msg.contains("LBA 117808"), "got: {msg}");
        assert!(msg.contains("模式 Incremental；OPC 13.2s"), "got: {msg}");
    }

    #[test]
    fn busy_backoff_stays_fast_before_escalating_to_quiet_polling() {
        assert_eq!(busy_backoff_ms(0), 50);
        assert_eq!(busy_backoff_ms(1), 100);
        assert_eq!(busy_backoff_ms(2), 250);
        assert_eq!(busy_backoff_ms(3), 250);
        assert_eq!(busy_backoff_ms(10), 250);
    }

    #[test]
    fn incremental_early_stall_adds_dao_fallback_hint() {
        let stats = WritePauseStats::default();
        let opc = OpcOutcome::Done { elapsed_ms: 12_500 };
        let normal_err = Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() };
        let timeout_err = Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() };

        let inc_early = build_burn_diag_for_failure(DvdrWriteMode::Incremental, &opc, &stats, 608, &normal_err);
        assert!(inc_early.contains("不兼容增量模式"), "got: {inc_early}");

        let inc_timeout = build_burn_diag_for_failure(DvdrWriteMode::Incremental, &opc, &stats, 50_000, &timeout_err);
        assert!(inc_timeout.contains("不兼容增量模式"), "got: {inc_timeout}");

        let dao_early = build_burn_diag_for_failure(DvdrWriteMode::Dao, &opc, &stats, 608, &normal_err);
        assert!(!dao_early.contains("不兼容增量模式"), "got: {dao_early}");

        let dao_timeout = build_burn_diag_for_failure(DvdrWriteMode::Dao, &opc, &stats, 50_000, &timeout_err);
        assert!(!dao_timeout.contains("不兼容增量模式"), "got: {dao_timeout}");
    }

    #[test]
    fn aligned_buffer_from_slice_preserves_bytes_and_alignment() {
        let payload: Vec<u8> = (0..60).map(|i| (i * 3 + 7) as u8).collect();
        let buf = AlignedBuffer::from_slice(&payload);
        assert_eq!((buf.as_slice().as_ptr() as usize) % 4096, 0);
        assert_eq!(buf.as_slice(), payload.as_slice());
    }

    #[test]
    fn growisofs_args_and_profiles_match_dvdr_dao_expectations() {
        assert!(is_growisofs_profile(0x0011));
        assert!(is_growisofs_profile(0x001B));
        assert!(!is_growisofs_profile(0x0009));

        let dao = build_growisofs_args("G:", r"C:\iso\holo.iso", 8, true, true, DvdrWriteMode::Dao);
        assert!(dao.contains(&"-dvd-compat".to_string()));
        assert!(dao.contains(&"-use-the-force-luke=dao".to_string()));
        assert!(dao.contains(&"-use-the-force-luke=bufsize:32m".to_string()));
        assert!(!dao.contains(&"-use-the-force-luke=noopc".to_string()));
        assert!(dao.contains(&"-speed=8".to_string()));
        assert_eq!(&dao[dao.len() - 2..], &["-Z".to_string(), r"G:=C:\iso\holo.iso".to_string()]);

        let inc_noopc = build_growisofs_args("G:", "test.iso", 4, false, true, DvdrWriteMode::Incremental);
        assert!(!inc_noopc.contains(&"-use-the-force-luke=dao".to_string()));
        assert!(inc_noopc.contains(&"-use-the-force-luke=noopc".to_string()));
    }

    #[test]
    fn should_retry_opc_after_reserve_retries_fast_or_deferred_opc() {
        assert!(should_retry_opc_after_reserve(&OpcOutcome::Deferred));
        assert!(should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 0 }));
        assert!(should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 999 }));
        assert!(!should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 1000 }));
        assert!(!should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 13_000 }));
        assert!(!should_retry_opc_after_reserve(&OpcOutcome::Unsupported));
        assert!(!should_retry_opc_after_reserve(&OpcOutcome::Disabled));
    }

    #[test]
    fn write_timeout_and_safety_invariants_forbid_resend_on_121_or_unit_attention() {
        assert!(WRITE_TIMEOUT_S >= 600, "WRITE_TIMEOUT_S={WRITE_TIMEOUT_S}");

        let sem_timeout = Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() };
        assert!(!sem_timeout.write_busy());
        assert!(!sem_timeout.in_progress());
        assert!(!sem_timeout.retryable());
        assert!(!should_retry_write(&sem_timeout));
        assert!(is_write_transport_or_ua_abort(&sem_timeout));

        let sem_with_ua = Failure {
            win32: Some(ERROR_SEM_TIMEOUT),
            scsi_status: 0x02,
            sense_key: UNIT_ATTENTION,
            asc: 0x29,
            ascq: 0x00,
            ..Default::default()
        };
        assert!(!sem_with_ua.write_busy());
        assert!(!sem_with_ua.retryable());
        assert!(!should_retry_write(&sem_with_ua));

        let bus_reset_ua = Failure {
            scsi_status: 0x02,
            sense_key: UNIT_ATTENTION,
            asc: 0x29,
            ascq: 0x00,
            ..Default::default()
        };
        assert!(!bus_reset_ua.write_busy());
        assert!(!bus_reset_ua.in_progress());
        assert!(!should_retry_write(&bus_reset_ua));
        assert!(is_write_transport_or_ua_abort(&bus_reset_ua));

        let media_changed_ua = Failure {
            scsi_status: 0x02,
            sense_key: UNIT_ATTENTION,
            asc: 0x28,
            ascq: 0x00,
            ..Default::default()
        };
        assert!(!media_changed_ua.write_busy());
        assert!(!should_retry_write(&media_changed_ua));

        let long_write = Failure {
            scsi_status: 0x02,
            sense_key: 0x02,
            asc: 0x04,
            ascq: 0x08,
            ..Default::default()
        };
        assert!(should_retry_write(&long_write));
        assert!(!is_write_transport_or_ua_abort(&long_write));
    }

    #[test]
    fn format_write10_trace_records_lba_hex_xfer_residue_na_on_win32_and_sense() {
        let slow_ok = format_write10_trace(66_784, 32, 65_536, 600, 812, &Ok(65_536));
        assert_eq!(
            slow_ok,
            "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=65536/65536 timeout=600s elapsed=812ms scsi=0x00 sense=00/00/00 win32=0"
        );

        let err_121 = format_write10_trace(
            66_784,
            32,
            65_536,
            600,
            600_001,
            &Err(Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }),
        );
        assert_eq!(
            err_121,
            "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=NA/65536 timeout=600s elapsed=600001ms scsi=NA sense=NA win32=121"
        );
        assert!(!err_121.contains("scsi=0x00"));
        assert!(!err_121.contains("sense=00/00/00"));

        let err_short = format_write10_trace(
            66_784,
            32,
            65_536,
            600,
            45,
            &Err(Failure {
                scsi_status: 0x00,
                transferred_bytes: Some(32_768),
                short_transfer: Some((32_768, 65_536)),
                ..Default::default()
            }),
        );
        assert_eq!(
            err_short,
            "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=32768/65536 timeout=600s elapsed=45ms scsi=0x00 sense=NA win32=0"
        );

        let err_unparsed = format_write10_trace(
            66_784,
            32,
            65_536,
            600,
            15,
            &Err(Failure {
                scsi_status: 0x02,
                unparsed_sense: true,
                transferred_bytes: Some(0),
                ..Default::default()
            }),
        );
        assert_eq!(
            err_unparsed,
            "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=0/65536 timeout=600s elapsed=15ms scsi=0x02 sense=NA win32=0"
        );

        let err_wopc = format_write10_trace(
            66_784,
            32,
            65_536,
            600,
            95_600,
            &Err(Failure {
                scsi_status: 0x02,
                sense_key: 0x03,
                asc: 0x0C,
                ascq: 0x00,
                transferred_bytes: Some(0),
                ..Default::default()
            }),
        );
        assert_eq!(
            err_wopc,
            "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=0/65536 timeout=600s elapsed=95600ms scsi=0x02 sense=03/0C/00 win32=0"
        );
    }

    #[test]
    fn parse_scsi_sense_and_sptd_outcome_handle_fixed_descriptor_and_unparsed_formats() {
        let mut fixed_sksv = [0u8; 18];
        fixed_sksv[0] = 0x70;
        fixed_sksv[2] = 0x02;
        fixed_sksv[7] = 0x0A;
        fixed_sksv[12] = 0x04;
        fixed_sksv[13] = 0x08;
        fixed_sksv[15] = 0x80;
        fixed_sksv[16] = 0x40;
        fixed_sksv[17] = 0x00;
        assert_eq!(parse_scsi_sense(&fixed_sksv), Some((0x02, 0x04, 0x08, Some(0x4000))));

        let mut fixed_valid_bit = [0u8; 18];
        fixed_valid_bit[0] = 0xF0;
        fixed_valid_bit[2] = 0x06;
        fixed_valid_bit[12] = 0x29;
        fixed_valid_bit[13] = 0x00;
        assert_eq!(parse_scsi_sense(&fixed_valid_bit), Some((0x06, 0x29, 0x00, None)));

        let mut fixed_deferred = [0u8; 14];
        fixed_deferred[0] = 0x71;
        fixed_deferred[2] = 0x03;
        fixed_deferred[12] = 0x0C;
        fixed_deferred[13] = 0x00;
        assert_eq!(parse_scsi_sense(&fixed_deferred), Some((0x03, 0x0C, 0x00, None)));

        let full_ret = std::mem::size_of::<SptdSense>() as u32;
        let hdr_only = std::mem::size_of::<Sptd>() as u32;

        let desc_ua = [0x72u8, 0x06, 0x29, 0x00, 0, 0, 0, 0];
        let desc_err = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only + 8, 0x02, 0, 8, &desc_ua)
            .expect_err("descriptor CHECK CONDITION must fail");
        assert_eq!((desc_err.sense_key, desc_err.asc, desc_err.ascq), (UNIT_ATTENTION, 0x29, 0x00));
        assert!(!desc_err.unparsed_sense);
        assert!(is_write_transport_or_ua_abort(&desc_err));
        assert!(!should_retry_write(&desc_err));
        assert!(!desc_err.write_busy());

        let desc_sksv = [
            0x73u8, 0x02, 0x04, 0x08, 0, 0, 0, 0x08,
            0x02, 0x06, 0, 0, 0x80, 0x20, 0x00, 0,
        ];
        assert_eq!(parse_scsi_sense(&desc_sksv), Some((0x02, 0x04, 0x08, Some(0x2000))));

        assert_eq!(parse_scsi_sense(&[]), None);
        assert_eq!(parse_scsi_sense(&[0x70, 0x00, 0x02]), None);
        assert_eq!(parse_scsi_sense(&[0x72, 0x06, 0x29]), None);
        assert_eq!(parse_scsi_sense(&[0x00; 18]), None);

        let truncated_hdr = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only - 1, 0x00, 65_536, 32, &[0u8; 32])
            .expect_err("truncated SPTD header must never be treated as GOOD");
        assert!(truncated_hdr.unparsed_sense);
        assert!(is_write_transport_or_ua_abort(&truncated_hdr));

        let no_returned_sense = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x02, 0, 32, &fixed_sksv)
            .expect_err("CHECK CONDITION with zero returned sense bytes beyond header must fail closed");
        assert!(no_returned_sense.unparsed_sense);
        assert!(is_write_transport_or_ua_abort(&no_returned_sense));

        let unparsed = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, full_ret, 0x02, 0, 0, &[0u8; 32])
            .expect_err("zero-sense CHECK CONDITION must fail closed");
        assert!(unparsed.unparsed_sense);
        assert!(!unparsed.write_busy());
        assert!(!unparsed.in_progress());
        assert!(!unparsed.retryable());
        assert!(!should_retry_write(&unparsed));
        assert!(is_write_transport_or_ua_abort(&unparsed));

        let busy = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, SCSI_STATUS_BUSY, 0, 0, &[0u8; 32])
            .expect_err("SCSI BUSY must remain retryable");
        assert!(!busy.unparsed_sense);
        assert!(busy.write_busy());
        assert!(should_retry_write(&busy));
        assert!(!is_write_transport_or_ua_abort(&busy));
    }

    #[test]
    fn short_data_out_is_enforced_for_write_cdbs_only() {
        assert!(is_write_cdb(&mmc::write10(0, 32)));
        assert!(is_write_cdb(&[0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0]));
        assert!(is_write_cdb(&[0x2E, 0, 0, 0, 0, 0, 0, 0, 32, 0]));
        assert!(!is_write_cdb(&mmc::mode_select_10(60)));
        assert!(!is_write_cdb(&mmc::set_streaming_cdb(28)));
        assert!(!is_write_cdb(&mmc::send_opc(true)));
        assert!(!is_write_cdb(&TEST_UNIT_READY));

        let hdr_only = std::mem::size_of::<Sptd>() as u32;
        let short_w = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x00, 32_768, 32, &[0u8; 32])
            .expect_err("short WRITE(10) DATA_OUT must fail");
        assert_eq!(short_w.short_transfer, Some((32_768, 65_536)));
        assert!(!short_w.write_busy());
        assert!(!should_retry_write(&short_w));
        assert!(is_write_transport_or_ua_abort(&short_w));
        assert!(short_w.text(0x2A).contains("32768/65536"));

        assert_eq!(
            evaluate_sptd_outcome(&mmc::mode_select_10(60), SCSI_IOCTL_DATA_OUT, 60, hdr_only, 0x00, 0, 32, &[0u8; 32])
                .expect("MODE SELECT with residual transfer length must not false-abort"),
            0
        );
        assert_eq!(
            evaluate_sptd_outcome(&mmc::set_streaming_cdb(28), SCSI_IOCTL_DATA_OUT, 28, hdr_only, 0x00, 0, 32, &[0u8; 32])
                .expect("SET STREAMING with residual transfer length must not false-abort"),
            0
        );
    }

    #[test]
    fn transport_abort_during_busy_wait_never_sends_sync_cache_even_when_cancelled() {
        use std::collections::VecDeque;

        enum Step {
            WriteErr { cancel_too: bool, err: Failure },
            ExecOk,
            ExecErr { cancel_too: bool, err: Failure },
        }

        struct FakeScsi<'a> {
            steps: VecDeque<Step>,
            ops: Vec<u8>,
            cancel: &'a AtomicBool,
        }

        impl ScsiTransport for FakeScsi<'_> {
            fn exec_once(&mut self, cdb: &[u8], _data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
                self.ops.push(cdb[0]);
                match self.steps.pop_front().expect("unexpected exec_once call") {
                    Step::ExecOk => Ok(()),
                    Step::ExecErr { cancel_too, err } => {
                        if cancel_too {
                            self.cancel.store(true, Ordering::Relaxed);
                        }
                        Err(err)
                    }
                    Step::WriteErr { .. } => panic!("expected exec_once step, got WriteErr"),
                }
            }

            fn exec_write_once(&mut self, cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
                self.ops.push(cdb[0]);
                match self.steps.pop_front().expect("unexpected exec_write_once call") {
                    Step::WriteErr { cancel_too, err } => {
                        if cancel_too {
                            self.cancel.store(true, Ordering::Relaxed);
                        }
                        Err(err)
                    }
                    _ => panic!("expected WriteErr step"),
                }
            }

            fn sync_cache_immed(&mut self) {
                self.ops.push(0x35);
            }
        }

        let long_write = Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() };
        let mut chunk = AlignedBuffer::new_zeroed(65_536);
        let mut cap_buf = AlignedBuffer::new_zeroed(12);
        let mut trace = BurnTrace { file: None, started: Instant::now() };
        let opc = OpcOutcome::Done { elapsed_ms: 13_000 };

        // Scenario A: 3x 02/04/08 at LBA 66,784 (>= 672) -> zero TUR -> 0x5C sets cancel=true and fails with Win32 121.
        let cancel_a = AtomicBool::new(false);
        let mut stats_a = WritePauseStats::default();
        let mut buf_sup_a = true;
        let mut seen_free_a = false;
        let mut fake_a = FakeScsi {
            steps: VecDeque::from(vec![
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::ExecErr {
                    cancel_too: true,
                    err: Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() },
                },
            ]),
            ops: Vec::new(),
            cancel: &cancel_a,
        };
        let res_a = write_chunk_with_busy_retry(
            &mut fake_a,
            66_784,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats_a,
            11.0,
            &mut cap_buf,
            &mut buf_sup_a,
            &mut seen_free_a,
            &cancel_a,
            &mut trace,
            &|_, _| {},
        );
        assert!(matches!(res_a, Err(DaoBurnError::TransportAbort(_))), "got: {res_a:?}");
        assert!(!should_sync_cache_on_write_err(res_a.as_ref().unwrap_err()));
        assert_eq!(fake_a.ops, vec![0x2A, 0x2A, 0x2A, 0x5C]);
        assert!(!fake_a.ops.contains(&0x00));

        // Scenario B: 3x 02/04/08 at LBA 66,784 -> zero TUR -> 0x5C sets cancel=true and fails with descriptor 72 06 29 00.
        let hdr_only = std::mem::size_of::<Sptd>() as u32;
        let desc_ua = evaluate_sptd_outcome(&TEST_UNIT_READY, SCSI_IOCTL_DATA_UNSPECIFIED, 0, hdr_only + 8, 0x02, 0, 8, &[0x72, 0x06, 0x29, 0x00, 0, 0, 0, 0])
            .unwrap_err();
        let cancel_b = AtomicBool::new(false);
        let mut stats_b = WritePauseStats::default();
        let mut buf_sup_b = true;
        let mut seen_free_b = false;
        let mut fake_b = FakeScsi {
            steps: VecDeque::from(vec![
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::WriteErr { cancel_too: false, err: long_write },
                Step::ExecErr { cancel_too: true, err: desc_ua },
            ]),
            ops: Vec::new(),
            cancel: &cancel_b,
        };
        let res_b = write_chunk_with_busy_retry(
            &mut fake_b,
            66_784,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats_b,
            11.0,
            &mut cap_buf,
            &mut buf_sup_b,
            &mut seen_free_b,
            &cancel_b,
            &mut trace,
            &|_, _| {},
        );
        assert!(matches!(res_b, Err(DaoBurnError::TransportAbort(_))), "got: {res_b:?}");
        assert_eq!(fake_b.ops, vec![0x2A, 0x2A, 0x2A, 0x5C]);
        assert!(!fake_b.ops.contains(&0x00));

        // Scenario C: Short WRITE(10) with cancel=true toggled mid-write -> TransportAbort, zero SYNC CACHE.
        let short_err = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x00, 32_768, 32, &[0u8; 32])
            .unwrap_err();
        let cancel_c = AtomicBool::new(false);
        let mut stats_c = WritePauseStats::default();
        let mut buf_sup_c = true;
        let mut seen_free_c = false;
        let mut fake_c = FakeScsi {
            steps: VecDeque::from(vec![Step::WriteErr { cancel_too: true, err: short_err }]),
            ops: Vec::new(),
            cancel: &cancel_c,
        };
        let res_c = write_chunk_with_busy_retry(
            &mut fake_c,
            66_784,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats_c,
            11.0,
            &mut cap_buf,
            &mut buf_sup_c,
            &mut seen_free_c,
            &cancel_c,
            &mut trace,
            &|_, _| {},
        );
        assert!(matches!(res_c, Err(DaoBurnError::TransportAbort(_))), "got: {res_c:?}");
        assert_eq!(fake_c.ops, vec![0x2A]);

        // Scenario D: Clean user cancellation with no transport error -> Cancelled, SYNC CACHE sent once.
        let cancel_d = AtomicBool::new(false);
        let mut stats_d = WritePauseStats::default();
        let mut buf_sup_d = true;
        let mut seen_free_d = false;
        let mut fake_d = FakeScsi {
            steps: VecDeque::from(vec![Step::WriteErr { cancel_too: true, err: long_write }]),
            ops: Vec::new(),
            cancel: &cancel_d,
        };
        let res_d = write_chunk_with_busy_retry(
            &mut fake_d,
            66_784,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats_d,
            11.0,
            &mut cap_buf,
            &mut buf_sup_d,
            &mut seen_free_d,
            &cancel_d,
            &mut trace,
            &|_, _| {},
        );
        assert_eq!(res_d, Err(DaoBurnError::Cancelled));
        assert_eq!(fake_d.ops, vec![0x2A, 0x35]);

        // Scenario E: Post-RESERVE wait_ready_after_reserve aborts on UA without swallowing it.
        let cancel_e = AtomicBool::new(false);
        let mut fake_e = FakeScsi {
            steps: VecDeque::from(vec![Step::ExecErr { cancel_too: false, err: desc_ua }]),
            ops: Vec::new(),
            cancel: &cancel_e,
        };
        let res_e = wait_ready_after_reserve(&mut fake_e, &cancel_e, Duration::from_secs(5));
        assert!(matches!(res_e, Err(DaoBurnError::TransportAbort(_))), "got: {res_e:?}");
        assert_eq!(fake_e.ops, vec![0x00]);
    }

    #[test]
    fn volume_dismount_state_labels_distinguish_skipped_from_failed_and_ok() {
        assert_eq!(VolumeDismountState::NotOpened.label(), "no_vol");
        assert_eq!(VolumeDismountState::SkippedLockFailed.label(), "skipped");
        assert_eq!(VolumeDismountState::Dismounted.label(), "ok");
        assert_eq!(VolumeDismountState::Failed.label(), "failed");
    }

    #[test]
    fn leadin_lba_below_672_suppresses_0x5c_polls_matching_imgburn() {
        use std::collections::VecDeque;

        assert!(!should_poll_buffer_capacity_at_lba(0, true));
        assert!(!should_poll_buffer_capacity_at_lba(640, true));
        assert!(!should_poll_buffer_capacity_at_lba(671, true));
        assert!(should_poll_buffer_capacity_at_lba(672, true));
        assert!(!should_poll_buffer_capacity_at_lba(672, false));

        enum Step {
            WriteOk(u32),
            WriteErr(Failure),
            BufCapOk([u8; 12]),
        }

        struct LeadinFake {
            steps: VecDeque<Step>,
            ops: Vec<u8>,
        }

        impl ScsiTransport for LeadinFake {
            fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
                self.ops.push(cdb[0]);
                match self.steps.pop_front().expect("unexpected exec_once") {
                    Step::BufCapOk(reply) => {
                        assert_eq!(cdb[0], 0x5C);
                        let out = data.expect("0x5C buffer");
                        out[..12].copy_from_slice(&reply);
                        Ok(())
                    }
                    _ => panic!("expected BufCapOk"),
                }
            }

            fn exec_write_once(&mut self, cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
                self.ops.push(cdb[0]);
                match self.steps.pop_front().expect("unexpected exec_write_once") {
                    Step::WriteOk(n) => Ok(n),
                    Step::WriteErr(e) => Err(e),
                    _ => panic!("expected Write step"),
                }
            }

            fn sync_cache_immed(&mut self) {
                self.ops.push(0x35);
            }
        }

        let long_write = Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() };
        let mut chunk = AlignedBuffer::new_zeroed(65_536);
        let mut cap_buf = AlignedBuffer::new_zeroed(12);
        let mut trace = BurnTrace { file: None, started: Instant::now() };
        let opc = OpcOutcome::Disabled;
        let cancel = AtomicBool::new(false);

        // At LBA 640 (< 672, Lead-In chunk #20): 4x 02/04/08 -> retries WRITE(10) directly with ZERO TUR and ZERO 0x5C!
        let mut fake_leadin = LeadinFake {
            steps: VecDeque::from(vec![
                Step::WriteErr(long_write),
                Step::WriteErr(long_write),
                Step::WriteErr(long_write),
                Step::WriteErr(long_write),
                Step::WriteOk(65_536),
            ]),
            ops: Vec::new(),
        };
        let mut stats = WritePauseStats::default();
        let mut buf_sup = true;
        let mut seen_free = false;
        write_chunk_with_busy_retry(
            &mut fake_leadin,
            640,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats,
            0.0,
            &mut cap_buf,
            &mut buf_sup,
            &mut seen_free,
            &cancel,
            &mut trace,
            &|_, _| {},
        )
        .expect("Lead-In chunk at LBA 640 should succeed without TUR or 0x5C");
        assert_eq!(fake_leadin.ops, vec![0x2A, 0x2A, 0x2A, 0x2A, 0x2A]);
        assert!(!fake_leadin.ops.contains(&0x00));
        assert!(!fake_leadin.ops.contains(&0x5C));

        // At LBA 672 (>= 672, post-Lead-In): 3x 02/04/08 -> zero TUR -> 0x5C (free=131072) -> WRITE(10) Ok.
        let mut fake_post = LeadinFake {
            steps: VecDeque::from(vec![
                Step::WriteErr(long_write),
                Step::WriteErr(long_write),
                Step::WriteErr(long_write),
                Step::BufCapOk([0x00, 0x0A, 0, 0, 0x00, 0x13, 0xF8, 0x00, 0x00, 0x02, 0x00, 0x00]),
                Step::WriteOk(65_536),
            ]),
            ops: Vec::new(),
        };
        write_chunk_with_busy_retry(
            &mut fake_post,
            672,
            32,
            2_295_104,
            chunk.as_mut_slice(),
            DvdrWriteMode::Dao,
            &opc,
            &mut stats,
            11.0,
            &mut cap_buf,
            &mut buf_sup,
            &mut seen_free,
            &cancel,
            &mut trace,
            &|_, _| {},
        )
        .expect("post-Lead-In chunk at LBA 672 should poll 0x5C without TUR");
        assert_eq!(fake_post.ops, vec![0x2A, 0x2A, 0x2A, 0x5C, 0x2A]);
        assert!(!fake_post.ops.contains(&0x00));
    }

    #[test]
    fn test_write_skips_opc_and_verify_by_default_truncates_max_sectors_and_rejects_imapi2() {
        let sim_default = BurnDebugOptions {
            test_write: true,
            max_sectors: Some(100_000),
            full_cdb_trace: true,
            force_opc_in_test_write: false,
        };
        // Even if caller requested verify=true and perform_opc=true, test_write forces verify=false and skips 0x54 OPC!
        assert_eq!(effective_opc_and_verify(true, true, &sim_default), (false, false));

        let sim_force_opc = BurnDebugOptions {
            force_opc_in_test_write: true,
            ..sim_default.clone()
        };
        assert_eq!(effective_opc_and_verify(true, false, &sim_force_opc), (false, true));
        assert_eq!(effective_opc_and_verify(true, true, &BurnDebugOptions::default()), (true, true));

        // RESERVE TRACK always reserves the full 16-sector-aligned ISO (>= 380,000 MMC-5 legal DAO
        // geometry), while WRITE(10) streaming truncates to `effective_write_sectors` and skips SYNC CACHE!
        assert_eq!(effective_reserve_sectors(2_295_104, &sim_default), 2_295_104);
        assert_eq!(effective_write_sectors(2_295_104, &sim_default), 100_000);
        assert!(should_skip_sync_cache_after_write(2_295_104, &sim_default));

        let sim_full = BurnDebugOptions {
            test_write: true,
            max_sectors: None,
            full_cdb_trace: true,
            force_opc_in_test_write: false,
        };
        assert_eq!(effective_reserve_sectors(2_295_104, &sim_full), 2_295_104);
        assert_eq!(effective_write_sectors(2_295_104, &sim_full), 2_295_104);
        assert!(!should_skip_sync_cache_after_write(2_295_104, &sim_full));

        assert_eq!(
            effective_write_sectors(2_295_104, &BurnDebugOptions { test_write: true, max_sectors: Some(0), ..Default::default() }),
            16
        );
        let sim_100 = BurnDebugOptions { test_write: true, max_sectors: Some(100), ..Default::default() };
        assert_eq!(effective_reserve_sectors(2_295_104, &sim_100), 2_295_104);
        assert_eq!(effective_write_sectors(2_295_104, &sim_100), 112);
        assert!(should_skip_sync_cache_after_write(2_295_104, &sim_100));
        assert_eq!(
            effective_write_sectors(2_295_104, &BurnDebugOptions { test_write: true, max_sectors: Some(9_000_000), ..Default::default() }),
            2_295_104
        );
        let real_with_max = BurnDebugOptions { test_write: false, max_sectors: Some(100), ..Default::default() };
        assert_eq!(effective_reserve_sectors(2_295_104, &real_with_max), 2_295_104);
        assert_eq!(effective_write_sectors(2_295_104, &real_with_max), 2_295_104);
        assert!(!should_skip_sync_cache_after_write(2_295_104, &real_with_max));

        // Simulated truncated write loop check (`max_sectors = 100` -> `reserve = 2,295,104`, `write = 112` -> 4 WRITE(10) chunks: 32+32+32+16).
        let reserve = effective_reserve_sectors(2_295_104, &sim_100);
        let write_sec = effective_write_sectors(2_295_104, &sim_100);
        assert_eq!(reserve, 2_295_104);
        assert_eq!(write_sec, 112);
        assert_eq!(mmc::reserve_track(reserve), [0x53, 0, 0, 0, 0, 0x00, 0x23, 0x05, 0x40, 0]);
        let mut issued_writes = Vec::new();
        let mut lba = 0u32;
        while lba < write_sec {
            let blocks = 32u32.min(write_sec - lba);
            issued_writes.push(mmc::write10(lba, blocks as u16));
            lba += blocks;
        }
        assert_eq!(issued_writes.len(), 4);
        assert_eq!(issued_writes[0], [0x2A, 0, 0, 0, 0, 0, 0, 0, 32, 0]);
        assert_eq!(issued_writes[3], [0x2A, 0, 0, 0, 0, 96, 0, 0, 16, 0]);

        // growisofs CLI arguments in Test Write mode include `dummy` and `noopc` by default.
        let gw_sim = build_growisofs_args_with_debug("G:", r"C:\iso\holo.iso", 8, true, true, DvdrWriteMode::Dao, &sim_default);
        assert!(gw_sim.contains(&"-use-the-force-luke=dummy".to_string()));
        assert!(gw_sim.contains(&"-use-the-force-luke=dao".to_string()));
        assert!(gw_sim.contains(&"-use-the-force-luke=noopc".to_string()));

        let gw_force_opc = build_growisofs_args_with_debug("G:", r"C:\iso\holo.iso", 8, false, true, DvdrWriteMode::Dao, &sim_force_opc);
        assert!(gw_force_opc.contains(&"-use-the-force-luke=dummy".to_string()));
        assert!(!gw_force_opc.contains(&"-use-the-force-luke=noopc".to_string()));

        // IMAPI2 must be rejected immediately in Test Write without touching any drive handle.
        let imapi_err = burn_with_debug(
            r"\\.\CdRom99",
            r"C:\nonexistent\holo.iso",
            8,
            true,
            true,
            DvdrWriteMode::Dao,
            WindowsBurnEngine::Imapi2,
            sim_default,
            Arc::new(AtomicBool::new(false)),
            |_, _| {},
        )
        .expect_err("IMAPI2 must be refused when test_write is enabled");
        assert!(imapi_err.contains("IMAPI2"), "got: {imapi_err}");
    }

    #[test]
    fn format_cdb_trace_jsonl_captures_control_payload_omits_write_data_and_records_sense_and_win32() {
        let hdr_size = std::mem::size_of::<Sptd>() as u32;
        let full_ret = std::mem::size_of::<SptdSense>() as u32;

        // 1. Control DATA_OUT (`0x55 MODE SELECT` with Test Write `0x72`): payload captured up to 64B.
        let mut page05 = [0u8; 60];
        page05[8] = 0x05;
        page05[9] = 0x32;
        page05[10] = 0x72;
        page05[11] = 0x25;
        page05[12] = 0x08;
        page05[13] = 0x10;
        let line_55 = format_cdb_trace_jsonl(
            1,
            1_000_000,
            1_025_000,
            10_000_000,
            134_095_000_000_000_000,
            &mmc::mode_select_10(60),
            SCSI_IOCTL_DATA_OUT,
            60,
            true,
            hdr_size,
            0x00,
            60,
            0,
            &[0u8; 32],
            Some(&page05),
            0,
        );
        let v55: serde_json::Value = serde_json::from_str(&line_55).unwrap();
        assert_eq!(v55["seq"], 1);
        assert_eq!(v55["cdb_hex"], "55100000000000003C00");
        assert_eq!(v55["dir"], "out");
        assert_eq!(v55["req_len"], 60);
        assert_eq!(v55["xfer_len"], 60);
        assert_eq!(v55["elapsed_ms"], 2.5);
        assert_eq!(v55["scsi_status"], 0);
        assert!(v55["sense_hex"].is_null());
        assert_eq!(v55["win32"], 0);
        let p55 = v55["payload_hex"].as_str().unwrap();
        assert_eq!(p55.len(), 120);
        assert!(p55.starts_with("0000000000000000053272250810"));

        // 2. Bulk `0x2A WRITE(10)` DATA_OUT: payload_hex MUST be null even if slice passed.
        let dummy_iso = [0xAAu8; 64];
        let line_2a_ok = format_cdb_trace_jsonl(
            2,
            2_000_000,
            2_040_000,
            10_000_000,
            134_095_000_001_000_000,
            &mmc::write10(66_784, 32),
            SCSI_IOCTL_DATA_OUT,
            65_536,
            true,
            hdr_size,
            0x00,
            65_536,
            0,
            &[0u8; 32],
            Some(&dummy_iso),
            0,
        );
        let v2a: serde_json::Value = serde_json::from_str(&line_2a_ok).unwrap();
        assert_eq!(v2a["cdb_hex"], "2A00000104E000002000");
        assert!(v2a["payload_hex"].is_null());
        assert_eq!(v2a["xfer_len"], 65_536);

        // 3. `0x2A WRITE(10)` CHECK CONDITION `03/0C/00`: sense_hex captured cleanly.
        let mut sense_030c = [0u8; 32];
        sense_030c[0] = 0x70;
        sense_030c[2] = 0x03;
        sense_030c[7] = 0x0A;
        sense_030c[12] = 0x0C;
        sense_030c[13] = 0x00;
        let line_2a_err = format_cdb_trace_jsonl(
            3,
            3_000_000,
            1_814_070_000,
            10_000_000,
            134_095_001_814_000_000,
            &mmc::write10(83_808, 32),
            SCSI_IOCTL_DATA_OUT,
            65_536,
            true,
            full_ret,
            0x02,
            0,
            18,
            &sense_030c,
            None,
            0,
        );
        let verr: serde_json::Value = serde_json::from_str(&line_2a_err).unwrap();
        assert_eq!(verr["scsi_status"], 2);
        assert_eq!(verr["xfer_len"], 0);
        assert_eq!(verr["sense_hex"], "700003000000000A000000000C0000000000");
        assert_eq!(verr["win32"], 0);

        // 4. Win32 `ERROR_SEM_TIMEOUT (121)` (`ioctl_ok = false`): scsi_status, xfer_len, sense_hex are all null!
        let line_121 = format_cdb_trace_jsonl(
            4,
            4_000_000,
            6_004_000_000,
            10_000_000,
            134_095_006_004_000_000,
            &mmc::write10(66_784, 32),
            SCSI_IOCTL_DATA_OUT,
            65_536,
            false,
            0,
            0x00,
            0,
            32,
            &sense_030c,
            None,
            ERROR_SEM_TIMEOUT,
        );
        let v121: serde_json::Value = serde_json::from_str(&line_121).unwrap();
        assert!(v121["scsi_status"].is_null());
        assert!(v121["xfer_len"].is_null());
        assert!(v121["sense_hex"].is_null());
        assert_eq!(v121["win32"], 121);
    }

    #[test]
    fn strict_finalize_and_opc_waits_abort_on_06_29_00_and_deferred_71_03_0c_00_and_dao_skips_0x5b() {
        use std::collections::VecDeque;

        assert_eq!(FINALIZE_TIMEOUT_S, 900);
        assert_eq!(TEST_WRITE_RELOAD_TIMEOUT_S, 45);

        enum Reply {
            OkNoData,
            OkData(Vec<u8>),
            Err(Failure),
        }

        struct StrictFake {
            replies: VecDeque<Reply>,
            cdbs: Vec<Vec<u8>>,
            timeouts: Vec<u32>,
        }

        impl StrictFake {
            fn new(replies: Vec<Reply>) -> Self {
                Self {
                    replies: VecDeque::from(replies),
                    cdbs: Vec::new(),
                    timeouts: Vec::new(),
                }
            }
        }

        impl ScsiTransport for StrictFake {
            fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
                self.cdbs.push(cdb.to_vec());
                self.timeouts.push(timeout_s);
                match self.replies.pop_front().expect("unexpected exec_once") {
                    Reply::OkNoData => Ok(()),
                    Reply::OkData(bytes) => {
                        let out = data.expect("expected data buffer");
                        let n = bytes.len().min(out.len());
                        out[..n].copy_from_slice(&bytes[..n]);
                        Ok(())
                    }
                    Reply::Err(f) => Err(f),
                }
            }

            fn exec_write_once(&mut self, _cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
                panic!("unexpected exec_write_once");
            }

            fn sync_cache_immed(&mut self) {
                self.cdbs.push(mmc::sync_cache(true).to_vec());
            }
        }

        let hdr_only = std::mem::size_of::<Sptd>() as u32;
        let full_ret = std::mem::size_of::<SptdSense>() as u32;
        let cancel = AtomicBool::new(false);

        // 1. Mid-Lead-Out USB bus reset `06/29/00` after `0x35 02` -> MUST return TransportAbort (never swallowed to Ok)!
        let ua_reset = Failure {
            scsi_status: 0x02,
            sense_key: UNIT_ATTENTION,
            asc: 0x29,
            ascq: 0x00,
            ..Default::default()
        };
        let busy_progress = Failure {
            scsi_status: 0x02,
            sense_key: 0x02,
            asc: 0x04,
            ascq: 0x08,
            sksv_progress: Some(32_768),
            ..Default::default()
        };
        let mut fake_sync_ua = StrictFake::new(vec![
            Reply::OkNoData,
            Reply::Err(busy_progress),
            Reply::Err(ua_reset),
            Reply::OkNoData, // must NEVER be reached!
        ]);
        let res_ua = run_sync_cache_finalize(&mut fake_sync_ua, &cancel, Duration::ZERO, &|_, _| {});
        assert!(matches!(res_ua, Err(DaoBurnError::TransportAbort(_))), "got: {res_ua:?}");
        assert_eq!(fake_sync_ua.cdbs.len(), 3);
        assert_eq!(fake_sync_ua.cdbs[0][0], 0x35);
        assert_eq!(fake_sync_ua.cdbs[1][0], 0x00);
        assert_eq!(fake_sync_ua.cdbs[2][0], 0x00);

        // 2. Deferred Lead-Out Write Error `71 00 03 ... 0C 00` during `0x35 02` TUR poll -> MUST return Failed!
        let mut raw_71_030c = [0u8; 32];
        raw_71_030c[0] = 0x71;
        raw_71_030c[2] = 0x03;
        raw_71_030c[7] = 0x0A;
        raw_71_030c[12] = 0x0C;
        raw_71_030c[13] = 0x00;
        let deferred_030c = evaluate_sptd_outcome(
            &TEST_UNIT_READY,
            SCSI_IOCTL_DATA_UNSPECIFIED,
            0,
            full_ret,
            0x02,
            0,
            20,
            &raw_71_030c,
        )
        .expect_err("deferred 0x71 03/0C/00 must parse as Failure");
        let mut fake_sync_030c = StrictFake::new(vec![
            Reply::OkNoData,
            Reply::Err(busy_progress),
            Reply::Err(deferred_030c),
            Reply::OkNoData, // must NEVER be reached!
        ]);
        let res_030c = run_sync_cache_finalize(&mut fake_sync_030c, &cancel, Duration::ZERO, &|_, _| {});
        match res_030c {
            Err(DaoBurnError::Failed(msg)) => assert!(msg.contains("03/0C/00"), "got: {msg}"),
            other => panic!("expected DaoBurnError::Failed with 03/0C/00, got: {other:?}"),
        }
        assert_eq!(fake_sync_030c.cdbs.len(), 3);

        // 3. Synchronous `0x35 00` fallback uses full 900s FINALIZE_TIMEOUT_S budget.
        let inv_field = Failure { scsi_status: 0x02, sense_key: 0x05, asc: 0x24, ascq: 0x00, ..Default::default() };
        let mut fake_sync_900 = StrictFake::new(vec![Reply::Err(inv_field), Reply::OkNoData]);
        run_sync_cache_finalize(&mut fake_sync_900, &cancel, Duration::ZERO, &|_, _| {})
            .expect("synchronous 0x35 00 fallback should succeed");
        assert_eq!(fake_sync_900.cdbs[0], mmc::sync_cache(true));
        assert_eq!(fake_sync_900.cdbs[1], mmc::sync_cache(false));
        assert_eq!(fake_sync_900.timeouts[1], 900);

        // 4. `SEND OPC (0x54)` aborts with TransportAbort if TUR sees descriptor `72 06 29 00`.
        let desc_ua = evaluate_sptd_outcome(
            &TEST_UNIT_READY,
            SCSI_IOCTL_DATA_UNSPECIFIED,
            0,
            hdr_only + 8,
            0x02,
            0,
            8,
            &[0x72, 0x06, 0x29, 0x00, 0, 0, 0, 0],
        )
        .unwrap_err();
        let mut trace = BurnTrace { file: None, started: Instant::now() };
        let mut fake_opc_ua = StrictFake::new(vec![Reply::OkNoData, Reply::Err(desc_ua)]);
        let opc_res = run_opc(&mut fake_opc_ua, &cancel, &mut trace, &|_, _| {});
        assert!(matches!(opc_res, Err(DaoBurnError::TransportAbort(_))), "got: {opc_res:?}");

        // 5. `DvdrWriteMode::Dao` NEVER sends `0x5B CLOSE TRACK/SESSION` or post-sync `0x51`!
        let mut fake_dao_close = StrictFake::new(vec![]);
        finalize_post_sync_close(&mut fake_dao_close, DvdrWriteMode::Dao, &cancel, Duration::ZERO, &|_, _| {})
            .expect("DAO post-sync close must be a no-op");
        assert!(fake_dao_close.cdbs.is_empty(), "DAO must issue 0 0x5B/0x51 CDBs");

        // 6. `DvdrWriteMode::Incremental` sends `0x5B` and aborts if post-track `0x51` hits Win32 121 (never swallowed!).
        let mut disc_complete = vec![0u8; 34];
        disc_complete[2] = 0x0E; // disc_status = 2 (Complete)
        let mut fake_inc_ok = StrictFake::new(vec![
            Reply::OkNoData,              // 0x5B close_track(1)
            Reply::OkNoData,              // TUR ready
            Reply::OkData(disc_complete), // 0x51 -> Complete (2), so session/finalize skipped
        ]);
        finalize_post_sync_close(&mut fake_inc_ok, DvdrWriteMode::Incremental, &cancel, Duration::ZERO, &|_, _| {})
            .expect("Incremental close_track + complete disc_status should succeed");
        assert_eq!(fake_inc_ok.cdbs[0][0], 0x5B);
        assert_eq!(fake_inc_ok.cdbs[1][0], 0x00);
        assert_eq!(fake_inc_ok.cdbs[2][0], 0x51);

        let mut fake_inc_121 = StrictFake::new(vec![
            Reply::OkNoData, // 0x5B close_track(1)
            Reply::OkNoData, // TUR ready
            Reply::Err(Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }), // 0x51 Win32 121
        ]);
        let inc_121_res =
            finalize_post_sync_close(&mut fake_inc_121, DvdrWriteMode::Incremental, &cancel, Duration::ZERO, &|_, _| {});
        assert!(matches!(inc_121_res, Err(DaoBurnError::TransportAbort(_))), "got: {inc_121_res:?}");
    }

    #[test]
    fn post_test_write_reload_verifies_blank_tolerates_06_28_00_rejects_06_29_00_and_runs_on_non_transport_errors() {
        use std::collections::VecDeque;

        // P1-4 policy: reload runs on Ok, Cancelled, Failed, Unsupported when test_write=true; skipped ONLY on TransportAbort!
        assert!(should_reload_tray_after_test_write(true, &Ok::<(), DaoBurnError>(())));
        assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Cancelled)));
        assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Failed("03/0C/00".into()))));
        assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Unsupported)));
        assert!(!should_reload_tray_after_test_write(
            true,
            &Err::<(), DaoBurnError>(DaoBurnError::TransportAbort("win32=121".into()))
        ));
        assert!(!should_reload_tray_after_test_write(false, &Ok::<(), DaoBurnError>(())));

        // growisofs stderr TransportAbort classifier distinguishes Win32 121 / SK=6h from 03/0C/00 Medium Error.
        assert!(is_growisofs_transport_abort(":-( unable to WRITE@LBA=104e0h: 信号灯超时时间已到。 (win32=121)"));
        assert!(is_growisofs_transport_abort("FATAL: SK=6h/ASC=29h/ASCQ=00h"));
        assert!(!is_growisofs_transport_abort(":-( unable to WRITE@LBA=340h: SK=3h/ASC=0Ch/ASCQ=00h"));

        enum Step {
            OkNoData,
            OkData(Vec<u8>),
            Err(Failure),
        }

        struct ReloadFake(VecDeque<Step>);
        impl ScsiTransport for ReloadFake {
            fn exec_once(&mut self, _cdb: &[u8], data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
                match self.0.pop_front().expect("unexpected exec_once") {
                    Step::OkNoData => Ok(()),
                    Step::OkData(b) => {
                        let out = data.expect("data buffer");
                        let n = b.len().min(out.len());
                        out[..n].copy_from_slice(&b[..n]);
                        Ok(())
                    }
                    Step::Err(f) => Err(f),
                }
            }
            fn exec_write_once(&mut self, _cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
                panic!("unexpected write")
            }
            fn sync_cache_immed(&mut self) {}
        }

        // 1. Spin-up sequence: 02/3A/00 -> 02/04/01 -> 06/28/00 -> TUR Ok -> 0x46 (0x0011) -> 0x51 (disc_status=0) => verified_blank = true!
        let mut prof_dvdr = vec![0u8; 8];
        prof_dvdr[6] = 0x00;
        prof_dvdr[7] = 0x11;
        let mut disc_blank = vec![0u8; 34];
        disc_blank[2] = 0x00; // disc_status = 0 (Blank)
        let mut fake_ok = ReloadFake(VecDeque::from(vec![
            Step::Err(Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x3A, ascq: 0x00, ..Default::default() }),
            Step::Err(Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x01, ..Default::default() }),
            Step::Err(Failure { scsi_status: 0x02, sense_key: UNIT_ATTENTION, asc: 0x28, ascq: 0x00, ..Default::default() }),
            Step::OkNoData,
            Step::OkData(prof_dvdr.clone()),
            Step::OkData(disc_blank),
        ]));
        assert_eq!(
            wait_and_verify_post_reload_disc(&mut fake_ok, Duration::from_secs(5), Duration::ZERO),
            (true, Some(0x0011), Some(0))
        );

        // 2. Non-blank `disc_status = 2` -> verified_blank MUST be false!
        let mut disc_written = vec![0u8; 34];
        disc_written[2] = 0x0E; // disc_status = 2
        let mut fake_written = ReloadFake(VecDeque::from(vec![
            Step::OkNoData,
            Step::OkData(prof_dvdr),
            Step::OkData(disc_written),
        ]));
        assert_eq!(
            wait_and_verify_post_reload_disc(&mut fake_written, Duration::from_secs(5), Duration::ZERO),
            (false, Some(0x0011), Some(2))
        );

        // 3. `06/29/00` (bus reset) during reload TUR -> MUST NOT be swallowed, aborts with verified_blank = false!
        let mut fake_reset = ReloadFake(VecDeque::from(vec![Step::Err(Failure {
            scsi_status: 0x02,
            sense_key: UNIT_ATTENTION,
            asc: 0x29,
            ascq: 0x00,
            ..Default::default()
        })]));
        assert_eq!(
            wait_and_verify_post_reload_disc(&mut fake_reset, Duration::from_secs(5), Duration::ZERO),
            (false, None, None)
        );
    }
}
