//! Low-level Windows SCSI Pass-Through Direct (SPTI) transport, FFI bindings, and sense decoding.

use super::super::{mmc, OpticalDriveInfo, TimedDrive, TimedRead};
use super::trace::{self, CdbTraceCall, CDB_TRACE_ACTIVE};
use super::{imapi_write_speeds, speeds_to_offer, MediaEvent};
use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Where a drive can be found: the class driver names every optical device, whether
/// or not it has a letter or a disc.
pub(super) const DEVICE_PREFIX: &str = r"\\.\CdRom";
/// Enough device numbers for any machine; missing ones fail to open at once.
pub(super) const DEVICE_SCAN: u32 = 16;

/// SPTI is refused on a read-only handle, so the drive has to be opened for writing
/// even to ask it a question.
pub(super) const DEVICE_ACCESS: u32 = GENERIC_READ | GENERIC_WRITE;
pub(super) const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;

const IOCTL_SCSI_PASS_THROUGH_DIRECT: u32 = 0x0004_D014;
/// Answers which drive a handle belongs to, whatever name it was opened under.
pub(super) const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
/// Asks whether the medium changed, without reading the medium: the commands that do
/// read it spin the drive up, and the page asks every three seconds.
const IOCTL_STORAGE_CHECK_VERIFY: u32 = 0x002D_0801;
/// Disables or restores `cdrom.sys` periodic media-change polling (`0x4A GESN` / `TUR`).
pub(super) const IOCTL_STORAGE_MCN_CONTROL: u32 = 0x002D_0944;
pub(super) const IOCTL_CDROM_EXCLUSIVE_ACCESS: u32 = 0x0002_C05C;
pub(super) const EXCLUSIVE_ACCESS_LOCK_DEVICE: u32 = 1;
pub(super) const EXCLUSIVE_ACCESS_UNLOCK_DEVICE: u32 = 2;
pub(super) const CDROM_LOCK_IGNORE_VOLUME: u32 = 1;
pub(super) const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
pub(super) const FSCTL_UNLOCK_VOLUME: u32 = 0x0009_001C;
pub(super) const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
pub(super) const SCSI_IOCTL_DATA_OUT: u8 = 0;
pub(super) const SCSI_IOCTL_DATA_IN: u8 = 1;
pub(super) const SCSI_IOCTL_DATA_UNSPECIFIED: u8 = 2;
/// Long enough to spin a disc up and seek, short enough that a wedged USB bridge
/// cannot hold the whole drive list hostage.
pub(super) const TIMEOUT_S: u32 = 20;
/// SPTD timeout (seconds) for `WRITE(10)` during DVD-R burning. Must exceed ~120s
/// drive-side WOPC / recalibration plateaus observed on USB-SATA optical drives
/// (up to 98.4s recovered on ASUS DRW-24D1ST + RITEKF1) so `USBSTOR.SYS` never
/// aborts an in-flight write with `ERROR_SEM_TIMEOUT (121)`.
pub(super) const WRITE_TIMEOUT_S: u32 = 600;
/// Timeout budget (seconds) for DVD-R Lead-Out / cache flush (`0x35`) and track/session/disc
/// close (`0x5B`). Real 8x DAO Lead-Out on ASUS DRW-24D1ST + RITEKF1 took up to 258s (and
/// low-speed full-disc Lead-Out can exceed 300s), so 900s (15 min) gives ample headroom.
pub(super) const FINALIZE_TIMEOUT_S: u32 = 900;
/// Post-`0x1B 03` (`START STOP UNIT` Load) spin-up and TOC/ADIP recognition timeout (seconds)
/// when cycling the tray after a DVD-R `Test Write` simulation.
pub(super) const TEST_WRITE_RELOAD_TIMEOUT_S: u64 = 45;
/// Threshold (ms) above which a completed `WRITE(10)` is logged to `last-burn-scsi.log`.
pub(super) const SLOW_WRITE_LOG_MS: u128 = 500;
/// ImgBurn (`VA 0x474CBA`) keeps `0x5C` buffer polling suspended during Lead-In until
/// `TotalBytesWritten >= TotalBufferLength + 64 KiB` (`1,308,672 + 65,536 = 1,374,208 B`
/// = `21 * 32 = 672` sectors), so `LBA 0..640` never issues periodic `0x5C` CDBs.
pub(super) const LEADIN_0X5C_GATE_SECTORS: u32 = 672;
/// ERROR_NOT_READY, ERROR_MEDIUM_NOT_PRESENT.
const MEDIUM_ABSENT: [i32; 2] = [21, 55];
pub(super) const ACCESS_DENIED: i32 = 5;
pub(super) const ERROR_SEM_TIMEOUT: i32 = 121;
pub(super) const SCSI_STATUS_BUSY: u8 = 0x08;
/// Sense key 6: a freshly opened drive answers once with UNIT ATTENTION.
pub(super) const UNIT_ATTENTION: u8 = 6;
const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
pub(super) const CDROM_EXCLUSIVE_CALLER: &[u8] = b"Discratcher";

#[repr(C)]
pub(super) struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

pub(super) const GUID_DEVINTERFACE_CDROM: Guid = Guid {
    data1: 0x53f5_6308,
    data2: 0xb6bf,
    data3: 0x11d0,
    data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
};

#[link(name = "cfgmgr32")]
extern "system" {
    pub(super) fn CM_Get_Device_Interface_List_SizeW(
        pul_len: *mut u32,
        interface_class_guid: *const Guid,
        device_id: *const u16,
        flags: u32,
    ) -> u32;
    pub(super) fn CM_Get_Device_Interface_ListW(
        interface_class_guid: *const Guid,
        device_id: *const u16,
        buffer: *mut u16,
        buffer_len: u32,
        flags: u32,
    ) -> u32;
}

pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub(super) const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
pub(super) const CTRL_BREAK_EVENT: u32 = 1;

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
    pub(super) fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> i32;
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

pub(super) fn query_qpc_freq() -> i64 {
    let mut freq = 0i64;
    let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
    freq.max(1)
}

fn query_utc_100ns() -> u64 {
    let mut ft = RawFileTime::default();
    unsafe { GetSystemTimePreciseAsFileTime(&mut ft) };
    ((ft.high as u64) << 32) | (ft.low as u64)
}

pub(super) struct BurnThreadPriority {
    prev: Option<i32>,
}

impl BurnThreadPriority {
    pub(super) fn enter() -> Self {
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
pub(super) struct CdromExclusiveAccess {
    pub(super) request_type: u32,
    pub(super) flags: u32,
}

#[repr(C)]
pub(super) struct CdromExclusiveLock {
    pub(super) access: CdromExclusiveAccess,
    pub(super) caller_name: [u8; 64],
}

pub(super) const TEST_UNIT_READY: [u8; 6] = [0x00; 6];
const INQUIRY: [u8; 6] = [0x12, 0, 0, 0, 36, 0];
/// GET CONFIGURATION with RT=1: the current profile of the loaded medium.
pub(super) const GET_CURRENT_PROFILE: [u8; 10] = [0x46, 0x01, 0, 0, 0, 0, 0, 0, 8, 0];
pub(super) const READ_DISC_INFORMATION: [u8; 10] = [0x51, 0, 0, 0, 0, 0, 0, 0, 34, 0];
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
pub(super) struct StorageDeviceNumber {
    device_type: u32,
    device_number: u32,
    partition_number: u32,
}

#[repr(C)]
pub(super) struct Sptd {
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
pub(super) struct SptdSense {
    sptd: Sptd,
    sense: [u8; 32],
}

/// Why a command did not come back clean. Which way it failed matters: an empty tray
/// and an unsupported command are both errors, but only one of them means no disc.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Failure {
    /// GetLastError, when the ioctl refused the command outright.
    pub(super) win32: Option<i32>,
    pub(super) scsi_status: u8,
    pub(super) sense_key: u8,
    pub(super) asc: u8,
    pub(super) ascq: u8,
    pub(super) sksv_progress: Option<u16>,
    /// True when a non-GOOD, non-BUSY SCSI status arrived without recognizable sense data.
    pub(super) unparsed_sense: bool,
    /// Bytes reported in `sptd.data_transfer_length` when the ioctl completed.
    pub(super) transferred_bytes: Option<u32>,
    /// `(transferred, requested)` when a WRITE `DATA_OUT` ioctl reported `GOOD` with fewer bytes than requested.
    pub(super) short_transfer: Option<(u32, u32)>,
}

impl Failure {
    pub(super) fn medium_absent(&self) -> bool {
        self.win32.is_some_and(|c| MEDIUM_ABSENT.contains(&c))
            || (self.win32.is_none()
                && !self.unparsed_sense
                && self.short_transfer.is_none()
                && self.sense_key == 0x02
                && self.asc == 0x3A)
    }

    pub(super) fn retryable(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == UNIT_ATTENTION
    }

    pub(super) fn in_progress(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x02
            && self.asc == 0x04
            && matches!(self.ascq, 0x01 | 0x04 | 0x07 | 0x08)
    }

    pub(super) fn write_busy(&self) -> bool {
        self.in_progress()
            || (self.win32.is_none()
                && !self.unparsed_sense
                && self.short_transfer.is_none()
                && (self.scsi_status == SCSI_STATUS_BUSY
                    || (self.sense_key == 0x02 && self.asc == 0x04 && self.ascq == 0x00)))
    }

    pub(super) fn is_invalid_command(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x05
            && matches!(self.asc, 0x20 | 0x24)
    }

    pub(super) fn is_sequence_error(&self) -> bool {
        self.win32.is_none()
            && !self.unparsed_sense
            && self.short_transfer.is_none()
            && self.sense_key == 0x05
            && self.asc == 0x2C
    }

    /// Named in the message: a sense code alone says nothing about which step failed.
    pub(super) fn text(&self, op: u8) -> String {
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
pub(super) fn parse_scsi_sense(sense: &[u8]) -> Option<(u8, u8, u8, Option<u16>)> {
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

pub(super) fn is_write_cdb(cdb: &[u8]) -> bool {
    matches!(cdb.first().copied(), Some(0x2A | 0xAA | 0x2E))
}

pub(super) fn evaluate_sptd_outcome(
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

pub(super) fn format_write_failure_with_diag(f: &Failure, lba: u32, diag: Option<&str>) -> String {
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


pub(super) fn command_name(op: u8) -> &'static str {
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
    pub(super) h: HANDLE,
    epoch: Instant,
}

unsafe impl Send for WinDrive {}

impl Drop for WinDrive {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.h) };
    }
}

impl WinDrive {
    pub(super) fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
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
            trace::record_cdb_trace_call(&CdbTraceCall {
                qpc_t0,
                qpc_t1,
                utc100ns,
                cdb,
                dir,
                req_len: len,
                ioctl_ok: ok != 0,
                bytes_returned: got,
                scsi_status: r.sptd.scsi_status,
                reported_xfer: r.sptd.data_transfer_length,
                sense_info_len: r.sptd.sense_info_length,
                sense: &r.sense,
                payload: payload_slice,
                win32: saved_gle,
            });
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

    pub(super) fn exec_out(&mut self, cdb: &[u8], data: &mut [u8], timeout_s: u32) -> Result<(), Failure> {
        let first = self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s);
        match &first {
            Err(f) if f.retryable() => self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s),
            _ => first,
        }
    }

    pub(super) fn wait_ready(&mut self, cancel: &AtomicBool, abort_on_cancel: bool, max_wait: Duration) -> Result<(), String> {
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

    pub(super) fn exec(&mut self, cdb: &[u8], data: Option<&mut [u8]>) -> Result<(), Failure> {
        self.exec_with_timeout(cdb, data, TIMEOUT_S)
    }

    /// The same, with a timeout of its own: a command that some bridges never
    /// answer must not hold the drive list for as long as the general timeout.
    pub(super) fn exec_with_timeout(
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

    /// Raw Win32 result of `IOCTL_STORAGE_CHECK_VERIFY` for diagnostics.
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
    pub(super) fn media_event(&mut self) -> MediaEvent {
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

    pub(super) fn current_profile(&mut self) -> Option<u16> {
        let mut b = [0u8; 8];
        self.exec(&GET_CURRENT_PROFILE, Some(&mut b)).ok()?;
        Some(u16::from_be_bytes([b[6], b[7]]))
    }

    pub(super) fn disc_status(&mut self) -> Option<u8> {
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
    pub(super) fn info(&mut self, id: &str) -> OpticalDriveInfo {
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
        super::super::wake_cav_sequence(target_kbps, total_sectors, true, cancel, |cdb, data_out, data| {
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

pub(super) fn open_handle(id: &str, access: u32) -> Result<WinDrive, i32> {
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

pub(super) fn open_rw(id: &str) -> Result<WinDrive, String> {
    open_handle(id, DEVICE_ACCESS).map_err(|code| {
        if code == ACCESS_DENIED {
            format!("打不开 {id}：权限不足，需要以管理员身份运行")
        } else {
            format!("打不开 {id}：{}", std::io::Error::from_raw_os_error(code))
        }
    })
}

/// 4096-byte page-aligned DMA buffer so SPTD writes never straddle USBSTOR's physical page ceiling.
pub(super) struct AlignedBuffer {
    ptr: *mut u8,
    len: usize,
    layout: Layout,
}

unsafe impl Send for AlignedBuffer {}

impl AlignedBuffer {
    pub(super) fn new_zeroed(len: usize) -> Self {
        let alloc_len = len.max(4096);
        let layout = Layout::from_size_align(alloc_len, 4096).expect("valid aligned buffer layout");
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            handle_alloc_error(layout);
        }
        Self { ptr, len, layout }
    }

    pub(super) fn from_slice(src: &[u8]) -> Self {
        let mut buf = Self::new_zeroed(src.len());
        buf.as_mut_slice().copy_from_slice(src);
        buf
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub(super) fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        unsafe { dealloc(self.ptr, self.layout) };
    }
}

pub(super) fn select_transfer_sectors(max_len: u32, max_pages: u32) -> u32 {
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
pub(super) fn query_max_transfer_sectors(d: &WinDrive) -> u32 {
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

pub(super) trait ScsiTransport {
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
