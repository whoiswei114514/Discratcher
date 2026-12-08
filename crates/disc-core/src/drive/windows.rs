//! Windows backend: IOCTL_SCSI_PASS_THROUGH_DIRECT.
//!
//! There is no drutil to ask here, so the drive is questioned with the same MMC
//! commands the other transports send: INQUIRY for the model, GET CONFIGURATION for
//! what is loaded, READ DISC INFORMATION for whether it is blank, READ CAPACITY for
//! its size. SPTI carries FUA and SET CD SPEED, so a timed read is byte-for-byte the
//! command macOS sends over IOKit.

use super::{mmc, OpticalDriveInfo, TimedDrive, TimedRead};
use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::{Deref, DerefMut};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

const IOCTL_SCSI_PASS_THROUGH_DIRECT: u32 = 0x0004_D014;
/// Answers which drive a handle belongs to, whatever name it was opened under.
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
/// Asks whether the medium changed, without reading the medium: the commands that do
/// read it spin the drive up, and the page asks every three seconds.
const IOCTL_STORAGE_CHECK_VERIFY: u32 = 0x002D_0801;
const IOCTL_STORAGE_MCN_CONTROL: u32 = 0x002D_0944;
const IOCTL_CDROM_EXCLUSIVE_ACCESS: u32 = 0x0002_C05C;
const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_UNLOCK_VOLUME: u32 = 0x0009_001C;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const EXCLUSIVE_ACCESS_LOCK_DEVICE: u32 = 1;
const EXCLUSIVE_ACCESS_UNLOCK_DEVICE: u32 = 2;
const CDROM_LOCK_IGNORE_VOLUME: u32 = 1;
const CDROM_EXCLUSIVE_CALLER: &[u8] = b"Discratcher";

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

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> HANDLE;
    fn GetThreadPriority(thread: HANDLE) -> i32;
    fn SetThreadPriority(thread: HANDLE, priority: i32) -> i32;
}

/// 4 KiB page-aligned heap buffer so `IOCTL_SCSI_PASS_THROUGH_DIRECT` never trips
/// unaligned USB-BOT / Storport DMA bounce checks.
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

struct BurnThreadPriority {
    thread: HANDLE,
    previous: i32,
    changed: bool,
}

impl BurnThreadPriority {
    fn raise() -> Self {
        const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
        const THREAD_PRIORITY_ERROR_RETURN: i32 = i32::MAX;
        let thread = unsafe { GetCurrentThread() };
        let previous = unsafe { GetThreadPriority(thread) };
        let changed = previous != THREAD_PRIORITY_ERROR_RETURN
            && previous < THREAD_PRIORITY_ABOVE_NORMAL
            && unsafe { SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL) } != 0;
        Self { thread, previous, changed }
    }
}

impl Drop for BurnThreadPriority {
    fn drop(&mut self) {
        if self.changed {
            unsafe {
                let _ = SetThreadPriority(self.thread, self.previous);
            }
        }
    }
}
const SCSI_IOCTL_DATA_OUT: u8 = 0;
const SCSI_IOCTL_DATA_IN: u8 = 1;
const SCSI_IOCTL_DATA_UNSPECIFIED: u8 = 2;
/// Long enough to spin a disc up and seek, short enough that a wedged USB bridge
/// cannot hold the whole drive list hostage.
const TIMEOUT_S: u32 = 20;
/// ERROR_NOT_READY, ERROR_MEDIUM_NOT_PRESENT.
const MEDIUM_ABSENT: [i32; 2] = [21, 55];
const ACCESS_DENIED: i32 = 5;
/// Sense key 6: a freshly opened drive answers once with UNIT ATTENTION.
const UNIT_ATTENTION: u8 = 6;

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
}

impl Failure {
    fn medium_absent(&self) -> bool {
        self.win32.is_some_and(|c| MEDIUM_ABSENT.contains(&c)) || (self.sense_key == 0x02 && self.asc == 0x3A)
    }

    fn retryable(&self) -> bool {
        self.sense_key == UNIT_ATTENTION
    }

    fn in_progress(&self) -> bool {
        self.win32.is_none() && self.sense_key == 0x02 && self.asc == 0x04 && matches!(self.ascq, 0x01 | 0x07 | 0x08)
    }

    fn is_invalid_command(&self) -> bool {
        self.win32.is_none() && self.sense_key == 0x05 && matches!(self.asc, 0x20 | 0x24)
    }

    /// Named in the message: a sense code alone says nothing about which step failed.
    fn text(&self, op: u8) -> String {
        let name = command_name(op);
        match self.win32 {
            Some(c) if c == ACCESS_DENIED => format!("{name} 被拒绝：需要以管理员身份运行"),
            Some(c) => format!("{name} 失败：{}", std::io::Error::from_raw_os_error(c)),
            None => format!(
                "{name} 失败：SCSI 状态 {:#04x}，sense {:02X}/{:02X}/{:02X}",
                self.scsi_status, self.sense_key, self.asc, self.ascq
            ),
        }
    }
}

fn command_name(op: u8) -> &'static str {
    match op {
        0x00 => "TEST UNIT READY",
        0x12 => "INQUIRY",
        0x1E => "PREVENT ALLOW MEDIUM REMOVAL",
        0x25 => "READ CAPACITY",
        0x2A => "WRITE(10)",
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
        let (ptr, len) = match data {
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
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_SCSI_PASS_THROUGH_DIRECT, p, size, p, size, &mut got, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(Failure { win32: Some(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)), ..Default::default() });
        }
        if r.sptd.scsi_status != 0 {
            return Err(Failure {
                win32: None,
                scsi_status: r.sptd.scsi_status,
                sense_key: r.sense[2] & 15,
                asc: r.sense[12],
                ascq: r.sense[13],
            });
        }
        Ok(())
    }

    fn exec_out(&mut self, cdb: &[u8], data: &mut [u8], timeout_s: u32) -> Result<(), Failure> {
        let first = self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s);
        match &first {
            Err(f) if f.retryable() => self.exec_dir_once(cdb, SCSI_IOCTL_DATA_OUT, Some(data), timeout_s),
            _ => first,
        }
    }

    fn wait_ready(&mut self, cancel: &AtomicBool, abort_on_cancel: bool, max_wait: Duration) -> Result<(), String> {
        let deadline = Instant::now() + max_wait;
        loop {
            if abort_on_cancel && cancel.load(Ordering::Relaxed) {
                return Err("已取消".into());
            }
            match self.exec(&TEST_UNIT_READY, None) {
                Ok(()) => return Ok(()),
                Err(f) if f.in_progress() || f.retryable() => {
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

    fn disc_info(&mut self) -> Option<[u8; 34]> {
        let mut b = [0u8; 34];
        self.exec(&READ_DISC_INFORMATION, Some(&mut b)).ok()?;
        Some(b)
    }

    fn disc_status(&mut self) -> Option<u8> {
        self.disc_info().map(|b| mmc::disc_status(&b))
    }

    /// Sectors still free on `track`, by READ TRACK INFORMATION. None when the drive
    /// will not say, or says nothing is free.
    fn free_blocks(&mut self, track: u32) -> Option<u32> {
        let mut b = [0u8; 40];
        self.exec(&mmc::read_track_info(track, b.len() as u16), Some(&mut b[..])).ok()?;
        mmc::parse_track_free_blocks(&b).filter(|&n| n > 0)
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
        let disc_info = self.disc_info();
        info.is_blank = disc_info.as_ref().is_some_and(|b| mmc::disc_status(b) == 0);
        // A blank disc has nothing written for READ CAPACITY to count, so its room is what
        // the drive reports free on the track a burn would write: the size it read from the
        // disc's pregroove, and the size the burner checks the image against (issue #92).
        let track = disc_info.as_ref().filter(|_| info.is_blank).and_then(|b| mmc::last_track(b));
        let free = track.and_then(|t| self.free_blocks(t));
        info.total_sectors = match free {
            Some(n) => n,
            None => self.read_capacity().ok().filter(|&n| (2..=0x7FFF_FFFF).contains(&n)).unwrap_or(0),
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
/// any sector is written, so callers can safely hand off to IMAPI2.
#[derive(Debug)]
enum DaoBurnError {
    Unsupported,
    Failed(String),
}

struct DaoTrayLock<'a>(&'a mut BurnHandle);

impl Drop for DaoTrayLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.exec(&mmc::prevent_medium_removal(false), None);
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
    let flag_u32 = u32::from(disable);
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
    let flag_u8 = u8::from(disable);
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

/// Three-handle Windows burn lock matching ImgBurn: PnP interface (`IOCTL_CDROM_EXCLUSIVE_ACCESS`),
/// MCN suppression handle (`IOCTL_STORAGE_MCN_CONTROL`), and volume lock/dismount (`\\.\G:`).
struct BurnHandle {
    drive: Option<WinDrive>,
    _mcn_lock: Option<WinDrive>,
    _vol_lock: Option<WinDrive>,
    vol_locked: bool,
    mcn_disabled: bool,
    exclusive_locked: bool,
    drive_owns_vol_lock: bool,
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

fn open_locked_for_burn(drive_id: &str) -> Result<BurnHandle, String> {
    let mut vol_handle: Option<WinDrive> = None;
    let mut vol_locked = false;
    if let Some(letter) = drive_letter(drive_id) {
        if let Ok(vol) = open_handle(&format!(r"\\.\{letter}"), DEVICE_ACCESS) {
            let mut got = 0u32;
            for attempt in 0..3 {
                let locked = unsafe {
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
                if locked != 0 {
                    vol_locked = true;
                    break;
                }
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            if vol_locked {
                unsafe {
                    DeviceIoControl(
                        vol.h,
                        FSCTL_DISMOUNT_VOLUME,
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        0,
                        &mut got,
                        std::ptr::null_mut(),
                    );
                }
            }
            vol_handle = Some(vol);
        }
    }

    let iface_path = cdrom_device_interface_path(drive_id);
    let mut mcn_lock = iface_path
        .as_deref()
        .and_then(|p| open_handle(p, FILE_READ_ATTRIBUTES).ok());
    let mcn_disabled = mcn_lock.as_ref().is_some_and(|m| set_mcn_disable(m.h, true));
    if !mcn_disabled {
        mcn_lock = None;
    }

    if let Some(iface) = iface_path.as_deref().and_then(|p| open_handle(p, DEVICE_ACCESS).ok()) {
        let exclusive_locked = lock_cdrom_exclusive(iface.h);
        return Ok(BurnHandle {
            drive: Some(iface),
            _mcn_lock: mcn_lock,
            _vol_lock: vol_handle,
            vol_locked,
            mcn_disabled,
            exclusive_locked,
            drive_owns_vol_lock: false,
        });
    }

    if let Some(vol) = vol_handle {
        return Ok(BurnHandle {
            drive: Some(vol),
            _mcn_lock: mcn_lock,
            _vol_lock: None,
            vol_locked,
            mcn_disabled,
            exclusive_locked: false,
            drive_owns_vol_lock: true,
        });
    }

    let raw = open_rw(drive_id)?;
    let exclusive_locked = lock_cdrom_exclusive(raw.h);
    Ok(BurnHandle {
        drive: Some(raw),
        _mcn_lock: mcn_lock,
        _vol_lock: None,
        vol_locked: false,
        mcn_disabled,
        exclusive_locked,
        drive_owns_vol_lock: false,
    })
}

fn pick_dao_speed(d: &mut WinDrive, speed: u8, nominal_end_lba: u32) -> (u8, u32, u32, u32) {
    let mut buf = vec![0u8; 8 + 16 * 16];
    let listed = if d.exec(&mmc::get_performance_write_speeds(16), Some(&mut buf)).is_ok() {
        mmc::parse_write_speed_descriptors(&buf)
    } else {
        Vec::new()
    };
    if listed.is_empty() {
        return (0, nominal_end_lba, 22_160, speed as u32 * 1385);
    }
    let speeds_kbps: Vec<i64> = listed.iter().map(|x| x.write_kbps as i64).collect();
    let chosen_kbps = super::burner::pick_speed(speed as i64 * 1385, &speeds_kbps) as u32;
    listed
        .iter()
        .find(|x| x.write_kbps == chosen_kbps)
        .map_or((0, nominal_end_lba, 22_160, chosen_kbps), |x| (x.wrc, x.end_lba, x.read_kbps, x.write_kbps))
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

fn sleep_cancellable(cancel: &AtomicBool, dur: Duration) -> Result<(), DaoBurnError> {
    let end = Instant::now() + dur;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Failed("已取消".into()));
        }
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// Backs off during Lead-In or WOPC pauses without flooding USB-BOT with 200 Hz
/// 64 KiB `WRITE(10)` retries; prefers `READ BUFFER CAPACITY (0x5C)` when active
/// and `TEST UNIT READY` whenever `WRITE(10)` reported `02/04/08`.
fn wait_for_write_buffer_ready(
    d: &mut WinDrive,
    buf_cap_live: bool,
    force_tur: bool,
    needed_bytes: u32,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(), DaoBurnError> {
    sleep_cancellable(cancel, Duration::from_millis(120))?;
    let mut cap_buf = AlignedBuffer::new_zeroed(12);
    let mut use_tur = force_tur || !buf_cap_live;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DaoBurnError::Failed("已取消".into()));
        }
        if Instant::now() >= deadline {
            return Err(DaoBurnError::Failed("等待光驱写入缓冲区超时 (02/04/08)".into()));
        }
        if !use_tur {
            match d.exec_with_timeout(&mmc::read_buffer_capacity(), Some(cap_buf.as_mut_slice()), 5) {
                Ok(()) => {
                    if let Some((_, blank)) = mmc::parse_buffer_capacity(cap_buf.as_slice()) {
                        if blank >= needed_bytes {
                            return Ok(());
                        }
                    }
                    sleep_cancellable(cancel, Duration::from_millis(200))?;
                }
                Err(f) if f.in_progress() => sleep_cancellable(cancel, Duration::from_millis(250))?,
                Err(_) => use_tur = true,
            }
        } else {
            match d.exec_with_timeout(&TEST_UNIT_READY, None, 5) {
                Ok(()) => return Ok(()),
                Err(f) if f.in_progress() => sleep_cancellable(cancel, Duration::from_millis(250))?,
                Err(_) => {
                    sleep_cancellable(cancel, Duration::from_millis(200))?;
                    return Ok(());
                }
            }
        }
    }
}

/// Burns a blank single-layer `DVD-R` via direct SCSI MMC-5 Disc-at-Once (DAO).
/// Returns `DaoBurnError::Unsupported` only before sending any `WRITE(10)` so callers can fall
/// back to IMAPI2 safely.
fn burn_dvdr_dao(
    drive_id: &str,
    iso: &str,
    speed: u8,
    verify: bool,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f64, &str) + Send + Sync),
) -> Result<(), DaoBurnError> {
    const DAO_CHUNK_SECTORS: u32 = 32;
    const WRITE_TIMEOUT_S: u32 = 300;
    const POOL_COUNT: usize = 512;
    const PREFILL_CHUNKS: usize = 128;
    const LEADIN_GATE_SECTORS: u32 = 1024;
    const FINALIZE_WAIT: Duration = Duration::from_secs(600);

    {
        let mut probe = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
        for _ in 0..3 {
            if probe.exec(&TEST_UNIT_READY, None).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if probe.current_profile() != Some(mmc::PROFILE_DVDR_SEQ) || probe.disc_status() != Some(0) {
            return Err(DaoBurnError::Unsupported);
        }
    }
    let mut d = open_locked_for_burn(drive_id).map_err(DaoBurnError::Failed)?;

    let file = File::open(iso).map_err(|e| DaoBurnError::Failed(format!("无法打开镜像：{e}")))?;
    let file_len = file.metadata().map_err(|e| DaoBurnError::Failed(format!("读取镜像信息失败：{e}")))?.len();
    if file_len == 0 {
        return Err(DaoBurnError::Failed("镜像文件为空".into()));
    }
    let file_sectors = u32::try_from(file_len.div_ceil(2048))
        .map_err(|_| DaoBurnError::Failed("镜像大小超出 32 位扇区范围".into()))?;
    let reserve_sectors = file_sectors.div_ceil(16) * 16;

    let mut track_buf = [0u8; 40];
    if d.exec(&mmc::read_track_info(1, track_buf.len() as u16), Some(&mut track_buf[..])).is_ok() {
        if let Some(free) = mmc::parse_track_free_blocks(&track_buf) {
            if reserve_sectors > free {
                return Err(DaoBurnError::Failed(format!("镜像有 {reserve_sectors} 个扇区，光盘只剩 {free} 个")));
            }
        }
    }

    let mut lock = DaoTrayLock(&mut d);
    let _ = lock.0.exec(&mmc::prevent_medium_removal(true), None);
    let _ = lock.0.exec(&mmc::sync_cache(false), None);

    let (wrc, end_lba, read_kbps, write_kbps) = pick_dao_speed(lock.0, speed, reserve_sectors.saturating_sub(1));
    let mut stream_desc = AlignedBuffer::from_slice(&mmc::set_streaming_descriptor(wrc, end_lba, read_kbps, write_kbps));
    if lock.0.exec_out(&mmc::set_streaming_cdb(28), stream_desc.as_mut_slice(), TIMEOUT_S).is_err() {
        let _ = lock.0.exec(&mmc::set_speed(write_kbps.min(u16::MAX as u32) as u16), None);
    }
    on_progress(0.0, &format!("写入速度 {}x", (write_kbps as f64 / 138.5).round() / 10.0));

    let mut def_buf = AlignedBuffer::new_zeroed(64);
    if lock.0.exec(&mmc::mode_sense_10_defaults(0x05, 64), Some(def_buf.as_mut_slice())).is_ok() {
        if let Some(reset_vec) = mmc::build_mode_page_05_reset(def_buf.as_slice()) {
            let mut reset_aligned = AlignedBuffer::from_slice(&reset_vec);
            if let Ok(len) = u16::try_from(reset_vec.len()) {
                let _ = lock.0.exec_out(&mmc::mode_select_10(len), reset_aligned.as_mut_slice(), TIMEOUT_S);
            }
        }
    }

    let mut feat_buf = AlignedBuffer::new_zeroed(64);
    let has_link_16 = lock
        .0
        .exec(&mmc::get_configuration_feature(0x0021, 64), Some(feat_buf.as_mut_slice()))
        .is_ok()
        && mmc::feature_0021_has_link_16(feat_buf.as_slice());
    let link_order = if has_link_16 { [true, false] } else { [false, true] };

    let mut mp_buf = AlignedBuffer::new_zeroed(64);
    lock.0
        .exec(&mmc::mode_sense_10(0x05, 64), Some(mp_buf.as_mut_slice()))
        .map_err(|_| DaoBurnError::Unsupported)?;
    let mut dao_applied = false;
    for with_link_size in link_order {
        let Some(dao_page) = mmc::build_mode_page_05_dao(mp_buf.as_slice(), with_link_size) else {
            return Err(DaoBurnError::Unsupported);
        };
        let page_len = u16::try_from(dao_page.len()).map_err(|_| DaoBurnError::Unsupported)?;
        let mut aligned_page = AlignedBuffer::from_slice(&dao_page);
        if lock.0.exec_out(&mmc::mode_select_10(page_len), aligned_page.as_mut_slice(), TIMEOUT_S).is_ok() {
            dao_applied = true;
            break;
        }
    }
    if !dao_applied {
        return Err(DaoBurnError::Unsupported);
    }

    let mut check_buf = AlignedBuffer::new_zeroed(64);
    lock.0
        .exec(&mmc::mode_sense_10(0x05, 64), Some(check_buf.as_mut_slice()))
        .map_err(|_| DaoBurnError::Unsupported)?;
    let check_slice = check_buf.as_slice();
    let bdl = u16::from_be_bytes([check_slice[6], check_slice[7]]) as usize;
    let p = 8 + bdl;
    let dao_ok = check_slice
        .get(p + 2)
        .is_some_and(|v| (v & 0x10) == 0 && (v & 0x0F) == 2);
    if !dao_ok {
        return Err(DaoBurnError::Unsupported);
    }

    on_progress(0.0, "校准激光功率");
    match lock.0.exec_with_timeout(&mmc::send_opc(true), None, 60) {
        Ok(()) => {}
        Err(f) if f.in_progress() => lock.0.wait_ready(cancel, true, Duration::from_secs(60)).map_err(DaoBurnError::Failed)?,
        Err(f) if f.win32.is_none() && f.sense_key == 0x03 && f.asc == 0x73 => {
            return Err(DaoBurnError::Failed(format!("光驱无法在这张盘上校准激光功率（{}）", f.text(0x54))));
        }
        Err(_) => {}
    }

    match lock.0.exec_with_timeout(&mmc::reserve_track(reserve_sectors), None, 30) {
        Ok(()) => {}
        Err(f) if f.is_invalid_command() => return Err(DaoBurnError::Unsupported),
        Err(f) => return Err(DaoBurnError::Failed(f.text(0x53))),
    }

    let mut init_cap = AlignedBuffer::new_zeroed(12);
    let _ = lock.0.exec_with_timeout(&mmc::read_buffer_capacity(), Some(init_cap.as_mut_slice()), 5);

    on_progress(0.0, "写入数据");
    let chunk_cap = DAO_CHUNK_SECTORS as usize * 2048;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(u32, usize, AlignedBuffer), String>>(POOL_COUNT);
    let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel::<AlignedBuffer>(POOL_COUNT);
    for _ in 0..POOL_COUNT {
        let _ = recycle_tx.send(AlignedBuffer::new_zeroed(chunk_cap));
    }

    let reader_stop = Arc::new(AtomicBool::new(false));
    let reader_thread = {
        let reader_stop = reader_stop.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::with_capacity(4 << 20, file);
            let mut lba = 0u32;
            while lba < reserve_sectors && !reader_stop.load(Ordering::Relaxed) {
                let Ok(mut chunk) = recycle_rx.recv() else {
                    return;
                };
                let blocks = DAO_CHUNK_SECTORS.min(reserve_sectors - lba);
                let bytes = blocks as usize * 2048;
                let dst = &mut chunk.as_mut_slice()[..bytes];
                let mut filled = 0usize;
                while filled < bytes {
                    match reader.read(&mut dst[filled..bytes]) {
                        Ok(0) => break,
                        Ok(n) => filled += n,
                        Err(e) => {
                            let _ = tx.send(Err(format!("读取镜像失败：{e}")));
                            return;
                        }
                    }
                }
                if filled < bytes {
                    dst[filled..bytes].fill(0);
                }
                if tx.send(Ok((blocks, bytes, chunk))).is_err() {
                    return;
                }
                lba += blocks;
            }
        })
    };

    let total_chunks = reserve_sectors.div_ceil(DAO_CHUNK_SECTORS) as usize;
    let want_prefill = PREFILL_CHUNKS.min(total_chunks);
    let mut prefill: VecDeque<(u32, usize, AlignedBuffer)> = VecDeque::with_capacity(want_prefill);
    let mut prefill_err: Option<DaoBurnError> = None;
    while prefill.len() < want_prefill {
        if cancel.load(Ordering::Relaxed) {
            prefill_err = Some(DaoBurnError::Failed("已取消".into()));
            break;
        }
        match rx.recv() {
            Ok(Ok(item)) => prefill.push_back(item),
            Ok(Err(e)) => {
                prefill_err = Some(DaoBurnError::Failed(e));
                break;
            }
            Err(_) => {
                prefill_err = Some(DaoBurnError::Failed("镜像读取线程意外结束".into()));
                break;
            }
        }
    }

    let write_res: Result<(), DaoBurnError> = if let Some(err) = prefill_err {
        Err(err)
    } else {
        let _prio = BurnThreadPriority::raise();
        let mut last_report = Instant::now() - Duration::from_secs(1);
        let mut lba = 0u32;
        let mut buf_cap_live = false;
        let mut cap_buf = AlignedBuffer::new_zeroed(12);
        let mut loop_res: Result<(), DaoBurnError> = Ok(());

        while lba < reserve_sectors {
            if cancel.load(Ordering::Relaxed) {
                let _ = lock.0.exec_with_timeout(&mmc::sync_cache(true), None, 30);
                loop_res = Err(DaoBurnError::Failed("已取消".into()));
                break;
            }
            let (blocks, bytes, mut chunk) = if let Some(item) = prefill.pop_front() {
                item
            } else {
                match rx.recv() {
                    Ok(Ok(item)) => item,
                    Ok(Err(e)) => {
                        loop_res = Err(DaoBurnError::Failed(e));
                        break;
                    }
                    Err(_) => {
                        loop_res = Err(DaoBurnError::Failed("镜像读取线程意外结束".into()));
                        break;
                    }
                }
            };

            let cdb = mmc::write10(lba, blocks as u16);
            let retry_deadline = Instant::now() + Duration::from_secs(WRITE_TIMEOUT_S as u64);

            if lba > 0 && lba < LEADIN_GATE_SECTORS && buf_cap_live {
                match lock.0.exec_with_timeout(&mmc::read_buffer_capacity(), Some(cap_buf.as_mut_slice()), 5) {
                    Ok(()) => {
                        if let Some((_, blank)) = mmc::parse_buffer_capacity(cap_buf.as_slice()) {
                            if blank < bytes as u32 {
                                if let Err(e) = wait_for_write_buffer_ready(lock.0, true, false, bytes as u32, cancel, retry_deadline) {
                                    loop_res = Err(e);
                                    break;
                                }
                            }
                        }
                    }
                    Err(f) if f.in_progress() => {
                        if let Err(e) = wait_for_write_buffer_ready(lock.0, true, false, bytes as u32, cancel, retry_deadline) {
                            loop_res = Err(e);
                            break;
                        }
                    }
                    Err(_) => {}
                }
            }

            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = lock.0.exec_with_timeout(&mmc::sync_cache(true), None, 30);
                    loop_res = Err(DaoBurnError::Failed("已取消".into()));
                    break;
                }
                // Sent once, never repeated on UNIT ATTENTION: after a bus reset or a disc
                // change the drive may have dropped the track it was writing.
                match lock.0.exec_dir_once(&cdb, SCSI_IOCTL_DATA_OUT, Some(&mut chunk.as_mut_slice()[..bytes]), WRITE_TIMEOUT_S) {
                    Ok(()) => break,
                    Err(f) if f.in_progress() => {
                        if Instant::now() >= retry_deadline {
                            loop_res = Err(DaoBurnError::Failed(format!(
                                "{} (LBA {lba}/{reserve_sectors}, {:.1}%)",
                                f.text(0x2A),
                                (lba as f64 * 100.0 / reserve_sectors as f64).clamp(0.0, 100.0)
                            )));
                            break;
                        }
                        if let Err(e) = wait_for_write_buffer_ready(lock.0, buf_cap_live, true, bytes as u32, cancel, retry_deadline) {
                            loop_res = Err(e);
                            break;
                        }
                    }
                    Err(f) => {
                        loop_res = Err(DaoBurnError::Failed(format!(
                            "{} (LBA {lba}/{reserve_sectors}, {:.1}%)",
                            f.text(0x2A),
                            (lba as f64 * 100.0 / reserve_sectors as f64).clamp(0.0, 100.0)
                        )));
                        break;
                    }
                }
            }
            if loop_res.is_err() {
                break;
            }

            if lba == 0
                && lock.0.exec_with_timeout(&mmc::read_buffer_capacity(), Some(cap_buf.as_mut_slice()), 5).is_ok()
            {
                if let Some((total, blank)) = mmc::parse_buffer_capacity(cap_buf.as_slice()) {
                    buf_cap_live = total > 0 && blank > 0 && blank <= total;
                }
            }

            let _ = recycle_tx.send(chunk);
            lba += blocks;
            if last_report.elapsed() >= Duration::from_millis(500) || lba >= reserve_sectors {
                last_report = Instant::now();
                let pct = (lba as f64 * 99.0 / reserve_sectors as f64).clamp(0.0, 99.0);
                on_progress(pct, "写入数据");
            }
        }
        loop_res
    };

    reader_stop.store(true, Ordering::Relaxed);
    drop(prefill);
    drop(recycle_tx);
    drop(rx);
    let _ = reader_thread.join();
    write_res?;

    on_progress(99.0, "封盘");
    match lock.0.exec_with_timeout(&mmc::sync_cache(true), None, 60) {
        Ok(()) => lock.0.wait_ready(cancel, true, FINALIZE_WAIT).map_err(DaoBurnError::Failed)?,
        Err(f) if f.is_invalid_command() => {
            lock.0.exec_with_timeout(&mmc::sync_cache(false), None, 600)
                .map_err(|e| DaoBurnError::Failed(e.text(0x35)))?;
        }
        Err(f) if f.in_progress() => lock.0.wait_ready(cancel, true, FINALIZE_WAIT).map_err(DaoBurnError::Failed)?,
        Err(f) => return Err(DaoBurnError::Failed(f.text(0x35))),
    }

    if lock.0.disc_status() != Some(2) {
        match lock.0.exec_with_timeout(&mmc::close_session(true), None, 60) {
            Ok(()) => lock.0.wait_ready(cancel, true, FINALIZE_WAIT).map_err(DaoBurnError::Failed)?,
            Err(f) if f.in_progress() => lock.0.wait_ready(cancel, true, FINALIZE_WAIT).map_err(DaoBurnError::Failed)?,
            Err(f) if f.is_invalid_command() || (f.win32.is_none() && f.sense_key == 0x05 && matches!(f.asc, 0x2C | 0x72)) => {}
            Err(f) => return Err(DaoBurnError::Failed(f.text(0x5B))),
        }
    }

    if verify {
        on_progress(99.5, "校验刻录结果");
        verify_written_spots(lock.0, iso, file_len, file_sectors, cancel).map_err(DaoBurnError::Failed)?;
    }

    on_progress(100.0, "刻录完成");
    Ok(())
}

/// Burns an ISO on Windows: uses direct SCSI MMC-5 DAO for blank single-layer DVD-R (falling back
/// to IMAPI2 if DAO setup is refused before any write), and IMAPI2 for all other media.
pub fn burn(
    drive_id: &str,
    iso: &str,
    speed: u8,
    verify: bool,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(f64, &str) + Send + Sync + 'static,
) -> Result<(), String> {
    match burn_dvdr_dao(drive_id, iso, speed, verify, &cancel, &on_progress) {
        Ok(()) => return Ok(()),
        Err(DaoBurnError::Failed(e)) => {
            return Err(if e == "已取消" { e } else { format!("刻录失败：{e}") });
        }
        Err(DaoBurnError::Unsupported) => {}
    }
    let letter = drive_letter(drive_id).ok_or_else(|| format!("{drive_id} 没有盘符，无法交给刻录机"))?;
    super::imapi::burn(&letter, iso, speed, verify, cancel, on_progress)
}

/// Quick-erases a written rewritable disc before it is burned again.
pub fn erase(drive_id: &str) -> Result<(), String> {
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
            // The image sized for a blank disc has to fit what IMAPI itself will accept,
            // with its own postgap after a CD image (issue #92).
            if d.is_blank {
                let said = super::super::imapi::probe(&drive_letter(&d.id).expect("盘符查不到")).expect("IMAPI 无法读取这张盘");
                eprintln!("{} imapi: {said}", d.media_type);
                let free: u32 = said.split_whitespace().find_map(|w| w.strip_prefix("free_sectors=")).and_then(|v| v.parse().ok()).unwrap_or(0);
                if let Some(m) = crate::media::Media::of_type(&d.media_type) {
                    // This list is the raw one; `list_drives` sizes the image the same way.
                    let image = super::super::image_sectors_for(m, d.total_sectors);
                    eprintln!("image_sectors={image} overhead={}", super::super::burner_overhead(m));
                    assert!(free > 0, "IMAPI 没有报可写扇区");
                    assert!(image + super::super::burner_overhead(m) <= free, "镜像 {image} 扇区放不进 IMAPI 的 {free}");
                }
            }
        }
        if !d.media_present {
            assert_eq!(d.total_sectors, 0, "空仓不该报容量");
            assert_eq!(d.media_type, "None");
        }
    }
}