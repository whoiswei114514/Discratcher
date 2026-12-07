//! Windows optical drive exclusive-lock isolation and post-`Test Write` tray reload.

use super::super::mmc;
use super::sptd::{
    open_handle, open_rw, CdromExclusiveAccess, CdromExclusiveLock, Failure, ScsiTransport,
    WinDrive, CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
    CDROM_EXCLUSIVE_CALLER, CDROM_LOCK_IGNORE_VOLUME, DEVICE_ACCESS,
    EXCLUSIVE_ACCESS_LOCK_DEVICE, EXCLUSIVE_ACCESS_UNLOCK_DEVICE, FILE_READ_ATTRIBUTES,
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, FSCTL_UNLOCK_VOLUME, GET_CURRENT_PROFILE,
    GUID_DEVINTERFACE_CDROM, IOCTL_CDROM_EXCLUSIVE_ACCESS, IOCTL_STORAGE_MCN_CONTROL,
    READ_DISC_INFORMATION, SCSI_STATUS_BUSY, TEST_UNIT_READY, TEST_WRITE_RELOAD_TIMEOUT_S,
    TIMEOUT_S, UNIT_ATTENTION,
};
use super::{device_number, drive_letter, invalidate_drive_cache};
use std::ffi::c_void;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::IO::DeviceIoControl;

pub(super) struct DaoTrayLock<'a>(pub(super) &'a mut WinDrive, pub(super) bool);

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
pub(super) enum VolumeDismountState {
    NotOpened,
    SkippedLockFailed,
    Dismounted,
    Failed,
}

impl VolumeDismountState {
    pub(super) fn label(self) -> &'static str {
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
pub(super) struct BurnHandle {
    drive: Option<WinDrive>,
    _mcn_lock: Option<WinDrive>,
    _vol_lock: Option<WinDrive>,
    pub(super) vol_locked: bool,
    pub(super) dismount_state: VolumeDismountState,
    pub(super) mcn_disabled: bool,
    pub(super) exclusive_locked: bool,
    drive_owns_vol_lock: bool,
    pub(super) lock_mode: &'static str,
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

pub(super) fn open_locked_for_burn(drive_id: &str) -> Result<BurnHandle, String> {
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

pub(super) fn wait_and_verify_post_reload_disc<D: ScsiTransport>(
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

/// Cycles the optical tray (`0x1E 00` unlock -> `0x1B 02` Eject -> `1.2s` -> `0x1B 03` Load ->
/// `TEST UNIT READY` -> `0x51 READ DISC INFORMATION`) after a DVD-R `Test Write` simulation so
/// the drive clears its simulated RAM track table and reports `Blank (0)` again (MMC-5 §4.3.4.3,
/// `ImgBurn.exe VA 0x4786CB`). Returns `(verified_blank, disc_status)` where `verified_blank` is
/// `true` only when `0x51` explicitly confirmed `disc_status == Some(0)`.
pub(super) fn reload_tray_after_test_write(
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
