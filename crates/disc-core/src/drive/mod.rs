//! Drive access. Measurement code talks to `TimedDrive`, so the ladder runs
//! unchanged on real hardware and on the tests' simulator.

pub mod burner;
#[cfg(test)]
pub mod sim;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod imapi;
#[cfg(target_os = "windows")]
pub mod windows;

use crate::media::Media;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;

/// DVD-R sequential recording mode on Windows direct SCSI burns.
/// `Dao` (default) writes Disc-at-Once in a single continuous track for broad USB/DVD-R
/// compatibility; `Incremental` is opt-in experimental (defers Lead-In until finalization).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DvdrWriteMode {
    Incremental,
    #[default]
    Dao,
}

impl DvdrWriteMode {
    pub fn from_str_opt(s: Option<&str>) -> Self {
        match s.map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("incremental") => Self::Incremental,
            _ => Self::Dao,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incremental => "incremental",
            Self::Dao => "dao",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Incremental => "Incremental",
            Self::Dao => "DAO",
        }
    }
}

/// Windows optical burning backend selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowsBurnEngine {
    #[default]
    Growisofs,
    NativeScsi,
    Imapi2,
}

impl WindowsBurnEngine {
    pub fn from_str_opt(s: Option<&str>) -> Self {
        match s.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("native" | "native_scsi" | "sptd") => Self::NativeScsi,
            Some("imapi" | "imapi2") => Self::Imapi2,
            _ => Self::Growisofs,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Growisofs => "growisofs",
            Self::NativeScsi => "native",
            Self::Imapi2 => "imapi",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Growisofs => "growisofs",
            Self::NativeScsi => "Native SCSI",
            Self::Imapi2 => "IMAPI2",
        }
    }
}

/// Temporary debug and zero-coaster simulation (`Test Write`) options for optical burning.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnDebugOptions {
    #[serde(default)]
    pub test_write: bool,
    #[serde(default)]
    pub max_sectors: Option<u32>,
    #[serde(default)]
    pub full_cdb_trace: bool,
    #[serde(default)]
    pub force_opc_in_test_write: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpticalDriveInfo {
    pub id: String,
    pub vendor: String,
    pub product: String,
    pub revision: String,
    pub media_present: bool,
    pub media_type: String,
    pub media_id: String,
    pub total_sectors: u32,
    pub is_blank: bool,
    #[serde(default)]
    pub write_speeds: Vec<u8>,
    #[serde(default)]
    pub max_write_speed: u8,
    /// The loaded disc is one Discratcher can calibrate and carve. Filled in by
    /// `list_drives`, so no backend can forget it.
    #[serde(default)]
    pub supported: bool,
    /// What the disc is good for. Filled in by `list_drives`, so no backend can forget it,
    /// and the one thing every page and the burn itself decide by.
    #[serde(default)]
    pub disc: DiscUse,
    /// A rewritable disc this platform can erase: a stopped or failed burn on it costs a
    /// retry, not the disc. Only decides what the pages say, never what is burned.
    #[serde(default)]
    pub rewritable: bool,
    /// True while the OS is still probing an inserted disc (e.g. macOS IODVDMedia /
    /// IOCDMedia is busy or has no BSD Name yet). Burning is never offered while set.
    #[serde(default)]
    pub probing: bool,
}

/// What the disc in the drive can be used for. This is the only place that decides it:
/// the pages show their buttons by it and the burn refuses or erases by it, so a button
/// can never offer what the burn then turns down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscUse {
    /// No disc in the drive.
    #[default]
    None,
    /// A disc Discratcher cannot calibrate or carve.
    Unsupported,
    /// Can be burned as it is.
    Blank,
    /// A written rewritable disc: burned after a quick erase, which the burn does itself.
    Erasable,
    /// Written once and for good: it can be read and measured, never burned again.
    Written,
}

impl DiscUse {
    pub fn of(media_present: bool, media_type: &str, is_blank: bool) -> Self {
        if !media_present {
            Self::None
        } else if !is_supported_media(media_type) {
            Self::Unsupported
        } else if is_blank {
            Self::Blank
        } else if is_rewritable(media_type) && erases_before_burn() {
            Self::Erasable
        } else {
            Self::Written
        }
    }

    pub fn burnable(self) -> bool {
        matches!(self, Self::Blank | Self::Erasable)
    }
}

/// Single-layer DVD and CD only: calibration and carving count the channel bits of
/// those two formats, and a Blu-ray or dual-layer disc would take the burn and come out
/// as noise. Anything not named, including a type nobody could read, is refused.
pub fn is_supported_media(media_type: &str) -> bool {
    Media::of_type(media_type).is_some()
}

/// Discs that can be written again, and so do not have to be new to be used. Only DVD±RW:
/// CD-RW is not supported at all.
pub fn is_rewritable(media_type: &str) -> bool {
    matches!(media_type.trim(), "DVD-RW" | "DVD+RW")
}

/// Whether this platform's burner erases a rewritable disc on its own before writing it.
/// hdiutil and IMAPI2 do; Linux has no erase step wired in yet, so a written disc stays
/// unusable there rather than being burned over blindly.
pub fn erases_before_burn() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Where this platform's burner puts the 2048 user bytes inside a CD sector: IMAPI2 writes
/// Mode 2 Form 1 (found by disc-probe on a burned disc), hdiutil and the rest Mode 1.
/// A burned calibration disc is checked against this before anything is carved.
pub fn cd_user_offset() -> usize {
    if cfg!(target_os = "windows") {
        crate::ecma130::MODE2_FORM1_USER_OFFSET
    } else {
        crate::ecma130::MODE1_USER_OFFSET
    }
}

/// Refuses a burn on anything but a disc the app supports, whatever the page allowed, and
/// an image that does not fit the disc. Every image Discratcher makes covers the whole
/// disc, so one much smaller than the disc was made for another disc (issue #8).
pub fn check_burnable(id: &str, iso: &str) -> Result<(), String> {
    // The disc as it is now, not as the poll last saw it: a burn that failed partway left it
    // written, and only a fresh answer says whether it has to be erased first.
    let d = list_drives_fresh().into_iter().find(|d| d.id == id).ok_or_else(|| format!("找不到光驱 {id}"))?;
    if d.probing {
        return Err("系统正在读取这张光盘，请稍候".into());
    }
    match d.disc {
        DiscUse::None => return Err("光驱里没有光盘".into()),
        DiscUse::Unsupported => return Err(format!("目前只支持 DVD 和 CD 光盘，这张是 {}", d.media_type)),
        DiscUse::Written => return Err("这张盘已经刻过，不能再写。请换一张空白光盘".into()),
        DiscUse::Blank | DiscUse::Erasable => {}
    }
    let image = std::fs::metadata(iso).map_err(|e| format!("读不到镜像：{e}"))?.len().div_ceil(2048);
    image_fits(image, d.total_sectors as u64)
}

pub fn image_fits(image: u64, disc: u64) -> Result<(), String> {
    if disc == 0 {
        return Ok(());
    }
    if image > disc {
        return Err(format!("镜像有 {image} 个扇区，光盘只有 {disc} 个，放不下"));
    }
    if image < disc / 100 * 99 {
        return Err(format!("镜像只有 {image} 个扇区，这张盘有 {disc} 个：镜像是按别的光盘生成的，请重新生成"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TimedRead {
    /// Completion instant, nanoseconds on a monotonic clock.
    pub t_end_ns: f64,
}

pub trait TimedDrive: Send {
    /// Read one sector and report when it finished. `fua` forces media access where the
    /// transport supports it.
    fn read_timed(&mut self, lba: u32, fua: bool) -> Result<TimedRead, String>;
    fn capacity(&mut self) -> Result<u32, String>;
    /// Read one sector's 2048 user bytes. Used to check a calibration disc before it is
    /// timed, never on the timing path.
    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 2048]) -> Result<(), String>;
    /// A CD sector as recorded, all 2352 bytes with sync and header (READ CD). Only
    /// pass-through transports can.
    fn read_raw_sector(&mut self, _lba: u32, _buf: &mut [u8; 2352]) -> Result<(), String> {
        Err("这个通道读不了原始扇区".into())
    }
    /// False when the transport cannot bypass the drive's own cache; callers then have to
    /// evict it with a distant read.
    fn supports_fua(&self) -> bool;
    /// Best effort. Drives may ignore it.
    fn set_read_speed(&mut self, kbps: u16) -> Result<(), String>;
    /// Attempts to wake a drive that started in CLV / quiet mode into CAV mode
    /// and re-apply `target_kbps`. Returns `Ok(true)` once the drive read faster than
    /// CLV allows, `Ok(false)` when it did not or the backend cannot try.
    fn wake_cav(
        &mut self,
        _target_kbps: u16,
        _total_sectors: u32,
        _cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<bool, String> {
        Ok(false)
    }
    fn host_wait(&mut self, ns: u64);
}

/// Whether the system stopped answering about drives, so an empty list says nothing about
/// what is plugged in. Only macOS is known to get into this state.
pub fn stuck() -> bool {
    #[cfg(target_os = "macos")]
    return macos::stuck();
    #[allow(unreachable_code)]
    false
}

/// Whether the drive did not answer and is being left alone for a while: it is busy reading
/// a disc it struggles with, and asking again would only queue behind that.
pub fn busy() -> bool {
    #[cfg(target_os = "macos")]
    return macos::busy();
    #[allow(unreachable_code)]
    false
}

pub fn list_drives() -> Vec<OpticalDriveInfo> {
    decorate(native_list(false))
}

/// Asks the drive about the disc even if it is the one already known. For a user's own
/// refresh, or the end of a job: what changed is the disc itself.
pub fn list_drives_fresh() -> Vec<OpticalDriveInfo> {
    decorate(native_list(true))
}

fn decorate(mut v: Vec<OpticalDriveInfo>) -> Vec<OpticalDriveInfo> {
    for d in &mut v {
        d.supported = d.media_present && is_supported_media(&d.media_type);
        d.disc = if d.probing {
            DiscUse::None
        } else {
            DiscUse::of(d.media_present, &d.media_type, d.is_blank)
        };
        d.rewritable = !d.probing && d.media_present && is_rewritable(&d.media_type) && erases_before_burn();
        // A rewritable disc is erased before it is written, so all of it can be used, while
        // a written one reports only the part that is written: an image sized to that
        // would cover the inner part of the disc alone.
        if d.rewritable {
            d.total_sectors = d.total_sectors.max(mmc::nominal_sectors(&d.media_type));
        }
    }
    v
}

/// Quick-erases a written rewritable disc before it is burned again. Only
/// `burn_iso_to_drive` calls it, after the user pressed the burn button. The erase cannot
/// be stopped once started; `cancel` only stops waiting for it.
pub fn erase(id: &str, cancel: &AtomicBool, on_progress: &mut dyn FnMut(burner::BurnProgress)) -> Result<(), String> {
    on_progress(burner::erase_started());
    #[cfg(target_os = "windows")]
    {
        let _ = cancel;
        windows::erase(id)
    }
    #[cfg(not(target_os = "windows"))]
    burner::erase(&burner::erase_command(id)?, cancel)
}

fn native_list(force: bool) -> Vec<OpticalDriveInfo> {
    #[cfg(target_os = "macos")]
    return macos::list(force);
    #[cfg(target_os = "linux")]
    return {
        let _ = force;
        linux::list()
    };
    #[cfg(target_os = "windows")]
    return windows::list(force);
    #[allow(unreachable_code)]
    Vec::new()
}

/// Open a drive for timing reads.
pub fn open_timed(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    #[cfg(target_os = "macos")]
    return macos::open(id);
    #[cfg(target_os = "linux")]
    return linux::open(id);
    #[cfg(target_os = "windows")]
    return windows::open(id);
    #[allow(unreachable_code)]
    Err("这个平台没有光驱后端".into())
}

/// Open the tray. On macOS the drive's own button does nothing while a disc is mounted,
/// and the Finder cannot eject a disc that an interrupted session left unmounted.
pub fn eject(id: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return macos::eject(id);
    #[cfg(target_os = "linux")]
    return linux::eject(id);
    #[cfg(target_os = "windows")]
    return windows::eject(id);
    #[allow(unreachable_code)]
    Err("这个平台没有光驱后端".into())
}

/// Switches a drive that booted in quiet CLV mode into CAV mode by cycling the spindle,
/// lifting speed limits, reading sequentially past the 2x CLV threshold, and re-locking
/// `target_kbps`. `exec` takes `(cdb, data_out, data)`. Returns whether the reads
/// cleared the CLV ceiling.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux", test))]
pub(crate) fn wake_cav_sequence(
    target_kbps: u16,
    total_sectors: u32,
    send_streaming_defaults: bool,
    cancel: &std::sync::atomic::AtomicBool,
    mut exec: impl FnMut(&[u8], bool, Option<&mut [u8]>) -> bool,
) -> Result<bool, String> {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    const CHUNK: u32 = 32;
    const BLOCK: u32 = 2048;

    let _ = exec(&mmc::start_stop_unit(false), false, None);
    for _ in 0..12 {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = exec(&mmc::start_stop_unit(true), false, None);
    let ready_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < ready_deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        if exec(&[0u8; 6], false, None) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = exec(&mmc::set_speed(0xFFFF), false, None);
    if send_streaming_defaults {
        let mut rdd = mmc::set_streaming_restore_defaults();
        let _ = exec(&mmc::set_streaming_cdb(rdd.len() as u16), true, Some(&mut rdd));
    }

    let max_sec = 24_576u32.min(total_sectors);
    let threshold_kbps = if target_kbps >= 2500 { 6_000.0 } else { 2_400.0 };
    let mut buf = vec![0u8; CHUNK as usize * 2048];
    let mut off = 0u32;
    let mut block_sectors = 0u32;
    let mut block_start = Instant::now();
    let mut cleared = false;
    while off < max_sec {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let blocks = CHUNK.min(max_sec - off);
        let slice = &mut buf[..blocks as usize * 2048];
        // A read that failed returns at once and would pass for a fast one.
        if !exec(&mmc::read10(off, blocks as u16), false, Some(slice)) {
            break;
        }
        off += blocks;
        block_sectors += blocks;
        if block_sectors >= BLOCK {
            let dt = block_start.elapsed().as_secs_f64().max(1e-6);
            let kbps = (block_sectors as f64 * 2.048) / dt;
            if off >= 4_096 && kbps >= threshold_kbps {
                cleared = true;
                break;
            }
            block_sectors = 0;
            block_start = Instant::now();
        }
    }
    let _ = exec(&mmc::set_speed(target_kbps), false, None);
    Ok(cleared)
}

/// Open a drive to read one disc, leaving the drive to the system where the platform can.
/// The timing path takes the drive exclusively on macOS, and with it the ability to eject
/// it, so a read that only decides what the disc is must not go through it.
pub fn open_reader(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    #[cfg(target_os = "macos")]
    if let Ok(d) = macos::open_reader(id) {
        return Ok(d);
    }
    open_timed(id)
}

/// Write speeds to offer for a blank disc, or for a rewritable one the burner erases
/// first. "offered" is what the drive itself reported; "detected_max" is the drive's own
/// limit, which wins over what the disc claims: a 16x disc in an 8x drive is 8x. With
/// nothing reported at all, guess low rather than offer a speed nobody confirmed.
pub fn derive_write_speeds(
    media_type: &str,
    is_blank: bool,
    offered: Vec<u8>,
    detected_max: Option<u8>,
) -> (Vec<u8>, u8) {
    let rewritable = is_rewritable(media_type) && erases_before_burn();
    if !is_blank && !rewritable {
        return (Vec::new(), 0);
    }
    let is_cd = media_type.to_ascii_uppercase().contains("CD");
    // An erased disc has no dye to read an optimum off, and the drive often reports
    // nothing for it, so a rewritable disc is only ever offered the slow, safe end.
    let default_ladder = if rewritable {
        vec![2, 4]
    } else if is_cd {
        vec![4, 8, 10, 16, 24, 32, 40, 48]
    } else {
        vec![2, 4, 6, 8, 12, 16]
    };

    let max_speed = detected_max
        .or_else(|| offered.iter().copied().max())
        .unwrap_or(if rewritable || !is_cd { 4 } else { 16 });

    let mut speeds: Vec<u8> = offered.into_iter().filter(|&s| s <= max_speed).collect();
    if speeds.is_empty() {
        speeds = default_ladder.into_iter().filter(|&s| s <= max_speed).collect();
    }

    let effective_max = speeds.iter().copied().max().unwrap_or(max_speed);
    (speeds, effective_max)
}

/// CDB layouts and reply decoding shared by every transport, so the three backends
/// cannot drift apart, and so the parsing is testable without a drive.
pub mod mmc {
    pub fn read10(lba: u32, blocks: u16) -> [u8; 10] {
        let l = lba.to_be_bytes();
        let n = blocks.to_be_bytes();
        [0x28, 0, l[0], l[1], l[2], l[3], 0, n[0], n[1], 0]
    }

    pub fn read12(lba: u32, sectors: u32, fua: bool) -> [u8; 12] {
        let l = lba.to_be_bytes();
        let n = sectors.to_be_bytes();
        [0xA8, if fua { 0x08 } else { 0 }, l[0], l[1], l[2], l[3], n[0], n[1], n[2], n[3], 0, 0]
    }

    /// READ CD for one whole raw sector of any type: sync, headers, user data, EDC and ECC.
    pub fn read_cd_raw(lba: u32) -> [u8; 12] {
        let l = lba.to_be_bytes();
        [0xBE, 0, l[0], l[1], l[2], l[3], 0, 0, 1, 0xF8, 0, 0]
    }

    pub fn read_capacity() -> [u8; 10] {
        [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    pub const PROFILE_DVDR_SEQ: u16 = 0x0011;

    /// SET CD SPEED with plain rotation control, the mode every measured disc used.
    pub fn set_speed(kbps: u16) -> [u8; 12] {
        let k = kbps.to_be_bytes();
        [0xBB, 0, k[0], k[1], 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]
    }

    /// SET CD SPEED specifying both read and write speeds in KB/s (bytes 2..3 and 4..5).
    pub fn set_write_speed(read_kbps: u16, write_kbps: u16) -> [u8; 12] {
        let r = read_kbps.to_be_bytes();
        let w = write_kbps.to_be_bytes();
        [0xBB, 0, r[0], r[1], w[0], w[1], 0, 0, 0, 0, 0, 0]
    }

    /// READ BUFFER CAPACITY (`0x5C`): queries total and currently free drive buffer bytes.
    pub fn read_buffer_capacity() -> [u8; 10] {
        [0x5C, 0, 0, 0, 0, 0, 0, 0, 12, 0]
    }

    /// Parses a READ BUFFER CAPACITY (`0x5C`) reply into `(total_bytes, free_bytes)`.
    pub fn parse_buffer_capacity(b: &[u8]) -> Option<(u32, u32)> {
        if b.len() < 12 {
            return None;
        }
        let total = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
        let free = u32::from_be_bytes([b[8], b[9], b[10], b[11]]);
        Some((total, free))
    }

    pub fn prevent_medium_removal(prevent: bool) -> [u8; 6] {
        [0x1E, 0, 0, 0, u8::from(prevent), 0]
    }

    pub fn start_stop_unit(start: bool) -> [u8; 6] {
        [0x1B, 0, 0, 0, u8::from(start), 0]
    }

    /// `START STOP UNIT` (`0x1B`) with `LoEj = 1`: `eject = true` (`0x02`) opens the tray,
    /// `eject = false` (`0x03`) closes/loads the tray to clear simulated `Test Write` RAM state.
    pub fn start_stop_unit_tray(eject: bool) -> [u8; 6] {
        [0x1B, 0, 0, 0, if eject { 0x02 } else { 0x03 }, 0]
    }

    pub fn get_performance_write_speeds(max_descriptors: u16) -> [u8; 12] {
        let m = max_descriptors.to_be_bytes();
        [0xAC, 0, 0, 0, 0, 0, 0, 0, m[0], m[1], 0x03, 0]
    }

    pub fn get_performance_nominal_write(max_descriptors: u16) -> [u8; 12] {
        let m = max_descriptors.to_be_bytes();
        [0xAC, 0x14, 0, 0, 0, 0, 0, 0, m[0], m[1], 0x00, 0]
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct WriteSpeedDescriptor {
        pub wrc: u8,
        pub end_lba: u32,
        pub read_kbps: u32,
        pub write_kbps: u32,
    }

    pub fn parse_write_speed_descriptors(b: &[u8]) -> Vec<WriteSpeedDescriptor> {
        if b.len() < 8 {
            return Vec::new();
        }
        let data_len = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
        let limit = data_len.saturating_add(4).min(b.len());
        let mut out = Vec::new();
        let mut o = 8usize;
        while o + 16 <= limit {
            let write_kbps = u32::from_be_bytes([b[o + 12], b[o + 13], b[o + 14], b[o + 15]]);
            if write_kbps > 0 {
                out.push(WriteSpeedDescriptor {
                    wrc: (b[o] >> 3) & 0x03,
                    end_lba: u32::from_be_bytes([b[o + 4], b[o + 5], b[o + 6], b[o + 7]]),
                    read_kbps: u32::from_be_bytes([b[o + 8], b[o + 9], b[o + 10], b[o + 11]]),
                    write_kbps,
                });
            }
            o += 16;
        }
        out
    }

    pub fn set_streaming_cdb(len: u16) -> [u8; 12] {
        let l = len.to_be_bytes();
        [0xB6, 0, 0, 0, 0, 0, 0, 0, 0, l[0], l[1], 0]
    }

    pub fn set_streaming_descriptor(wrc: u8, end_lba: u32, read_kbps: u32, write_kbps: u32) -> [u8; 28] {
        let mut out = [0u8; 28];
        out[0] = (wrc & 0x03) << 3;
        out[8..12].copy_from_slice(&end_lba.to_be_bytes());
        out[12..16].copy_from_slice(&read_kbps.to_be_bytes());
        out[16..20].copy_from_slice(&1000u32.to_be_bytes());
        out[20..24].copy_from_slice(&write_kbps.to_be_bytes());
        out[24..28].copy_from_slice(&1000u32.to_be_bytes());
        out
    }

    pub fn set_streaming_restore_defaults() -> [u8; 28] {
        let mut out = [0u8; 28];
        out[0] = 0x04;
        out
    }

    pub fn mode_sense_10(page: u8, len: u16) -> [u8; 10] {
        let l = len.to_be_bytes();
        [0x5A, 0, page & 0x3F, 0, 0, 0, 0, l[0], l[1], 0]
    }

    /// Queries the firmware default values (`PC = 10b`) for a Mode Page via MODE SENSE(10).
    pub fn mode_sense_10_defaults(page: u8, len: u16) -> [u8; 10] {
        let l = len.to_be_bytes();
        [0x5A, 0, 0x80 | (page & 0x3F), 0, 0, 0, 0, l[0], l[1], 0]
    }

    pub fn mode_select_10(len: u16) -> [u8; 10] {
        let l = len.to_be_bytes();
        [0x55, 0x10, 0, 0, 0, 0, 0, l[0], l[1], 0]
    }

    fn copy_mode_page_05(mode_sense_reply: &[u8]) -> Option<(Vec<u8>, usize)> {
        if mode_sense_reply.len() < 8 {
            return None;
        }
        let bdl = u16::from_be_bytes([mode_sense_reply[6], mode_sense_reply[7]]) as usize;
        let p = 8usize.checked_add(bdl)?;
        if p + 2 > mode_sense_reply.len() || (mode_sense_reply[p] & 0x3F) != 0x05 {
            return None;
        }
        let page_len = mode_sense_reply[p + 1] as usize;
        if page_len < 6 || p + 2 + page_len > mode_sense_reply.len() {
            return None;
        }
        let mut out = vec![0u8; 8 + 2 + page_len];
        out[8..].copy_from_slice(&mode_sense_reply[p..p + 2 + page_len]);
        out[8] = 0x05;
        Some((out, page_len))
    }

    /// Rebuilds Mode Page 0x05 (Write Parameters) unchanged from a `MODE SENSE(10) PC=10b`
    /// default-values reply so a drive starts from a clean default state before DAO setup.
    pub fn build_mode_page_05_reset(mode_sense_reply: &[u8]) -> Option<Vec<u8>> {
        copy_mode_page_05(mode_sense_reply).map(|(out, _)| out)
    }

    /// Rebuilds Mode Page 0x05 (Write Parameters) from a MODE SENSE(10) reply for
    /// single-session Mode-1 DVD-R Disc-at-Once (WriteType=2, BUFE=1).
    pub fn build_mode_page_05_dao(mode_sense_reply: &[u8], with_link_size: bool) -> Option<Vec<u8>> {
        build_mode_page_05_dao_with_test(mode_sense_reply, with_link_size, false)
    }

    /// Rebuilds Mode Page 0x05 (Write Parameters) from a MODE SENSE(10) reply for
    /// single-session Mode-1 DVD-R Disc-at-Once (`WriteType=2`, `BUFE=1`), optionally
    /// enabling MMC-5 `Test Write` (`byte[p + 2] |= 0x10`, i.e. `0x62 -> 0x72` or `0x42 -> 0x52`).
    pub fn build_mode_page_05_dao_with_test(
        mode_sense_reply: &[u8],
        with_link_size: bool,
        test_write: bool,
    ) -> Option<Vec<u8>> {
        let test_bit = if test_write { 0x10 } else { 0x00 };
        if with_link_size {
            build_mode_page_05_incremental(mode_sense_reply, 0x62 | test_bit, 0x25, 0x10, 16)
        } else {
            build_mode_page_05_incremental(mode_sense_reply, 0x42 | test_bit, 0x04, 0x00, 0)
        }
    }

    /// Checks whether a `MODE SENSE(10)` reply for Mode Page `0x2A` (Capabilities and
    /// Mechanical Status) advertises `Test Write` capability (`page[3] & 0x04 != 0`).
    pub fn mode_page_2a_supports_test_write(mode_sense_reply: &[u8]) -> bool {
        if mode_sense_reply.len() < 8 {
            return false;
        }
        let bdl = u16::from_be_bytes([mode_sense_reply[6], mode_sense_reply[7]]) as usize;
        let Some(p) = 8usize.checked_add(bdl) else {
            return false;
        };
        if p + 4 > mode_sense_reply.len() || (mode_sense_reply[p] & 0x3F) != 0x2A {
            return false;
        }
        let page_len = mode_sense_reply[p + 1] as usize;
        page_len >= 2 && p + 2 + page_len <= mode_sense_reply.len() && (mode_sense_reply[p + 3] & 0x04) != 0
    }

    /// Rebuilds Mode Page 0x05 (Write Parameters) from a MODE SENSE(10) reply for Mode-1
    /// DVD-R recording (`byte10` WriteType/BUFE/LS_V, `byte11` TrackMode/FP/MultiSession,
    /// `link_size`, and optional fixed `packet_size`).
    pub fn build_mode_page_05_incremental(
        mode_sense_reply: &[u8],
        byte10: u8,
        byte11: u8,
        link_size: u8,
        packet_size: u32,
    ) -> Option<Vec<u8>> {
        let (mut out, page_len) = copy_mode_page_05(mode_sense_reply)?;
        out[10] = byte10;
        out[11] = byte11;
        out[12] = 0x08;
        out[13] = link_size;
        if page_len >= 14 {
            if packet_size > 0 {
                out[14..18].fill(0);
                out[18..22].copy_from_slice(&packet_size.to_be_bytes());
            } else {
                out[14..22].fill(0);
            }
        }
        Some(out)
    }

    /// Queries a single MMC feature descriptor via GET CONFIGURATION (`RT = 0x02`).
    pub fn get_config_feature(feature: u16, len: u16) -> [u8; 10] {
        let f = feature.to_be_bytes();
        let l = len.to_be_bytes();
        [0x46, 0x02, f[0], f[1], 0, 0, 0, l[0], l[1], 0]
    }

    /// Checks whether a GET CONFIGURATION reply for Feature `0x0021` (Incremental Streaming
    /// Writable) is marked Current and advertises ECC-block Link Size `16`.
    pub fn feature_0021_has_link_size_16(reply: &[u8]) -> bool {
        if reply.len() < 16 {
            return false;
        }
        let feature = u16::from_be_bytes([reply[8], reply[9]]);
        let current = (reply[10] & 0x01) != 0;
        let add_len = reply[11] as usize;
        if feature != 0x0021 || !current || add_len < 4 || 12 + add_len > reply.len() {
            return false;
        }
        let num_link_sizes = (reply[15] as usize).min(add_len - 4);
        16 + num_link_sizes <= reply.len() && reply[16..16 + num_link_sizes].contains(&16)
    }

    pub fn send_opc(do_opc: bool) -> [u8; 10] {
        [0x54, u8::from(do_opc), 0, 0, 0, 0, 0, 0, 0, 0]
    }

    pub fn reserve_track(sectors: u32) -> [u8; 10] {
        let s = sectors.to_be_bytes();
        [0x53, 0, 0, 0, 0, s[0], s[1], s[2], s[3], 0]
    }

    pub fn write10(lba: u32, blocks: u16) -> [u8; 10] {
        let l = lba.to_be_bytes();
        let n = blocks.to_be_bytes();
        [0x2A, 0, l[0], l[1], l[2], l[3], 0, n[0], n[1], 0]
    }

    pub fn sync_cache(immed: bool) -> [u8; 10] {
        [0x35, if immed { 0x02 } else { 0x00 }, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    pub fn close_track(immed: bool, track: u16) -> [u8; 10] {
        let t = track.to_be_bytes();
        [0x5B, u8::from(immed), 0x01, 0, t[0], t[1], 0, 0, 0, 0]
    }

    pub fn close_session(immed: bool) -> [u8; 10] {
        [0x5B, u8::from(immed), 0x02, 0, 0, 0, 0, 0, 0, 0]
    }

    pub fn finalize_disc(immed: bool) -> [u8; 10] {
        [0x5B, u8::from(immed), 0x05, 0, 0, 0, 0, 0, 0, 0]
    }

    pub fn read_track_info(track: u32, len: u16) -> [u8; 10] {
        let t = track.to_be_bytes();
        let l = len.to_be_bytes();
        [0x52, 0x01, t[0], t[1], t[2], t[3], 0, l[0], l[1], 0]
    }

    pub fn parse_track_free_blocks(b: &[u8]) -> Option<u32> {
        (b.len() >= 20).then(|| u32::from_be_bytes([b[16], b[17], b[18], b[19]]))
    }

    /// Capacity from a READ CAPACITY reply.
    pub fn parse_capacity(b: &[u8; 8]) -> u32 {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]]) + 1
    }

    /// Vendor, product and revision from a standard INQUIRY reply. The three fields
    /// are space padded, and not every drive pads them neatly.
    pub fn parse_inquiry(b: &[u8]) -> (String, String, String) {
        let field = |r: std::ops::Range<usize>| {
            let end = r.end.min(b.len());
            let start = r.start.min(end);
            String::from_utf8_lossy(&b[start..end]).trim().to_string()
        };
        (field(8..16), field(16..32), field(32..36))
    }

    /// What is loaded, from the current profile in a GET CONFIGURATION header. The
    /// drive answers with the profile of the medium, not of the drive.
    pub fn profile_media_type(profile: u16) -> Option<&'static str> {
        Some(match profile {
            0x0008 => "CD-ROM",
            0x0009 => "CD-R",
            0x000A => "CD-RW",
            0x0010 => "DVD-ROM",
            0x0011 => "DVD-R",
            0x0012 => "DVD-RAM",
            0x0013 | 0x0014 => "DVD-RW",
            0x001A => "DVD+RW",
            0x001B => "DVD+R",
            0x002B => "DVD+R DL",
            0x0040 => "BD-ROM",
            0x0041 | 0x0042 => "BD-R",
            0x0043 => "BD-RE",
            _ => return None,
        })
    }

    /// Disc status from READ DISC INFORMATION: 0 empty, 1 appendable, 2 finalised, 3 other
    /// (overwritable media). It is the low two bits of byte 2; bit 4 above it is the
    /// erasable flag, which every RW disc sets whether or not anything is on it.
    /// A status nobody can read counts as finalised, so an unknown disc is never
    /// mistaken for a blank one.
    pub fn disc_status(b: &[u8]) -> u8 {
        b.get(2).map_or(2, |v| v & 0x03)
    }

    /// Sectors a blank medium of this type holds. Some drives answer READ CAPACITY
    /// with nothing at all for a disc that has never been written, and one sector is
    /// worse than the nominal size: the calibration would plan its reads around it.
    pub fn nominal_sectors(media_type: &str) -> u32 {
        match media_type {
            "CD-R" | "CD-ROM" => 359_849,
            "DVD+R DL" => 4_173_824,
            m if m.starts_with("DVD") => 2_295_104,
            m if m.starts_with("BD") => 12_219_392,
            _ => 0,
        }
    }

    /// READ DISC STRUCTURE. The command is twelve bytes long: the format code sits
    /// in byte 7 and the allocation length in bytes 8 and 9. A drive handed the
    /// length in the wrong place answers with an empty buffer instead of an error,
    /// which is indistinguishable from a disc that has nothing to say.
    pub fn read_disc_structure(format: u8, allocation: u16) -> [u8; 12] {
        [0xAD, 0, 0, 0, 0, 0, 0, format, (allocation >> 8) as u8, allocation as u8, 0, 0]
    }

    /// One record of the disc structure: an index, six characters of text and a
    /// terminator.
    const RECORD_BYTES: usize = 8;

    /// Where a DVD+R keeps its own code and how long that code is. The maker
    /// takes eight bytes and the media code three, and the pair sits at byte 23
    /// of the structure the drive reports: the same place ImgBurn reads it, and
    /// the place the ADIP answer puts it as well.
    const DISC_CODE_AT: usize = 23;
    const DISC_CODE_BYTES: usize = 11;
    /// The maker's part of that code.
    const MAKER_BYTES: usize = 8;

    /// The disc's own identification code, out of a READ DISC STRUCTURE answer.
    ///
    /// A DVD-R keeps its code in a table of fixed eight byte records. Two of
    /// them hold text, the maker and the media code, and together they spell the
    /// MID the DVD Forum has printed on recordable discs since 2000: a DVD-R
    /// from Mitsubishi reads "MCC 03" and "RG20" there and makes "MCC 03RG20",
    /// the string the calibration library files that disc under.
    ///
    /// A DVD+R keeps its code in ADIP instead, and `parse_adip_id` reads that.
    ///
    /// A drive that answers with something else has nothing to say, and the disc
    /// is then named by hand.
    pub fn parse_medium_id(b: &[u8]) -> Option<String> {
        (0..b.len())
            .filter(|at| is_record_table(b, *at, 1) || is_record_table(b, *at, 0))
            .find_map(|at| {
                let text = |index: usize| {
                    let start = at + (index - 1) * RECORD_BYTES;
                    text_field(b.get(start + 1..start + RECORD_BYTES)?)
                };
                let mid = format!("{}{}", text(3)?, text(4)?).trim_end().to_string();
                (!mid.is_empty()).then_some(mid)
            })
    }

    /// The code of a DVD+R, out of the ADIP the drive reports.
    ///
    /// A DVD+R does not keep its code in a table of records: it keeps it in
    /// ADIP, the address information written into the groove. The drive copies
    /// that into the structure it reports as eleven bytes at byte 23, the maker
    /// in eight and the media code in three, which is where ImgBurn reads it
    /// too.
    ///
    /// The maker is padded out with zeros, and DVDInfo prints that padding as
    /// one space, so the maker "RITEK" and the code "F16" read as "RITEK F16".
    pub fn parse_adip_id(b: &[u8]) -> Option<String> {
        let field = b.get(DISC_CODE_AT..DISC_CODE_AT + DISC_CODE_BYTES)?;
        let (maker, code) = field.split_at(MAKER_BYTES);
        let maker = text_field(maker)?.trim_end().to_string();
        let code = text_field(code)?.trim_end().to_string();
        if maker.is_empty() || code.is_empty() {
            return None;
        }
        // A maker that fills its eight bytes stands next to the code; a padded
        // one is separated from it, the way DVDInfo prints it.
        let space = if maker.len() < MAKER_BYTES { " " } else { "" };
        Some(format!("{maker}{space}{code}"))
    }

    /// Is a record table here, with its first record numbered `first`? The records
    /// count up one by one and every one of them ends in a zero, which no run of
    /// bytes does by accident.
    ///
    /// The numbers are what tells the tables apart. The run of zero bytes in front
    /// of the real one looks like a table of its own, one record off, and a
    /// table found that way would read the wrong fields.
    fn is_record_table(b: &[u8], at: usize, first: u8) -> bool {
        (0..4).all(|k| b.get(at + k * RECORD_BYTES) == Some(&first.wrapping_add(k as u8)))
            && (0..4).all(|k| b.get(at + k * RECORD_BYTES + RECORD_BYTES - 1) == Some(&0))
    }

    /// The text of one record: what is printed there, when it is text at all.
    fn text_field(field: &[u8]) -> Option<String> {
        let chars: Vec<u8> = field.iter().take_while(|&&c| c != 0).copied().collect();
        if chars.is_empty() || !chars.iter().all(|&c| (32..127).contains(&c)) {
            return None;
        }
        Some(String::from_utf8(chars).ok()?)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cdb_layouts() {
            let c = read12(0x0011_2233, 1, true);
            assert_eq!(&c[..6], &[0xA8, 0x08, 0x00, 0x11, 0x22, 0x33]);
            assert_eq!(&c[6..10], &[0, 0, 0, 1]);
            assert_eq!(set_speed(5540)[..4], [0xBB, 0x00, 0x15, 0xA4]);
            assert_eq!(read_cd_raw(0x0102_0304), [0xBE, 0, 1, 2, 3, 4, 0, 0, 1, 0xF8, 0, 0]);
            assert_eq!(parse_capacity(&[0, 0x23, 0x05, 0x3F, 0, 0, 8, 0]), 2_295_104);
        }

        #[test]
        fn inquiry_fields_are_trimmed() {
            let mut b = [0u8; 36];
            b[..8].copy_from_slice(&[0x05, 0x80, 0x00, 0x32, 0x5B, 0x00, 0x00, 0x00]);
            b[8..16].copy_from_slice(b"HL-DT-ST");
            b[16..32].copy_from_slice(b"DVDRAM GUD1N    ");
            b[32..36].copy_from_slice(b"1.01");
            assert_eq!(parse_inquiry(&b), ("HL-DT-ST".into(), "DVDRAM GUD1N".into(), "1.01".into()));
            // A short reply must not panic either.
            assert_eq!(parse_inquiry(&b[..10]).0, "HL");
        }

        #[test]
        fn profiles_name_the_media_not_the_drive() {
            assert_eq!(profile_media_type(0x0011), Some("DVD-R"));
            assert_eq!(profile_media_type(0x0009), Some("CD-R"));
            assert_eq!(profile_media_type(0x002B), Some("DVD+R DL"));
            assert_eq!(profile_media_type(0x0013), Some("DVD-RW"));
            assert_eq!(profile_media_type(0x0043), Some("BD-RE"));
            assert_eq!(profile_media_type(0x0000), None);
        }

        #[test]
        fn disc_status_reads_the_two_bit_field() {
            assert_eq!(disc_status(&[0, 0, 0x00]), 0);
            assert_eq!(disc_status(&[0, 0, 0x01]), 1);
            // A finalised DVD-R: last session complete (bits 3-2) and disc complete.
            assert_eq!(disc_status(&[0, 0, 0x0E]), 2);
            // A blank CD-RW or DVD-RW sets the erasable bit and is still empty.
            assert_eq!(disc_status(&[0, 0, 0x10]), 0);
            assert_eq!(disc_status(&[0, 0, 0x1E]), 2);
            // A reply too short to hold the field must not read as blank.
            assert_eq!(disc_status(&[]), 2);
        }

        /// A disc structure as a drive returns it: a header of zeros, then one
        /// record per field, each an index, six characters and a terminator.
        fn disc_structure(records: &[&[u8]]) -> Vec<u8> {
            let mut b = vec![0u8; 40 + records.len() * RECORD_BYTES];
            for (i, r) in records.iter().enumerate() {
                let at = 40 + i * RECORD_BYTES;
                b[at] = (i + 1) as u8;
                for (j, c) in r.iter().take(6).enumerate() {
                    b[at + 1 + j] = *c;
                }
            }
            b
        }

        #[test]
        fn the_mid_is_the_maker_and_the_media_code() {
            // What a Mitsubishi DVD-R answered: two binary fields, then the maker
            // and the media code, then more binary fields.
            let b = disc_structure(&[
                b"\x40\xc1\xfd\x9e\xd8\x52",
                b"\x85\x0d\x0e\x88\x9a\x80",
                b"MCC 03",
                b"RG20  ",
                b"\x88\x80",
                b"\x88\x80",
            ]);
            assert_eq!(parse_medium_id(&b).as_deref(), Some("MCC 03RG20"));
        }

        /// A DVD+R keeps its code in ADIP, a fixed layout instead of a table of
        /// numbered records, so there is no table to find in its structure.
        #[test]
        fn a_dvd_plus_disc_has_no_table_to_read() {
            let b = disc_structure(&[b"OPTODI", b"SCR016"]);
            assert_eq!(parse_medium_id(&b), None);
        }

        /// The structure a blank RITEK DVD+R answered with, byte for byte. It was
        /// read on an ASUS DRW-24D1ST, which knows no ADIP format of its own
        /// and copies the code into the structure it reports instead.
        const DVD_PLUS_STRUCTURE: &[u8] = &[
            0x08, 0x02, 0x00, 0x00, 0xA1, 0x0F, 0x02, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x26, 0x05, 0x3F,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x52, 0x49, 0x54, 0x45, 0x4B, 0x00, 0x00, 0x00, 0x46,
            0x31, 0x36, 0x01, 0x38, 0x23, 0x54, 0x37, 0x12, 0x02, 0x50, 0x6E, 0x02, 0x8C, 0x68, 0x16, 0x16,
            0x0B, 0x0B, 0x0A, 0x0A, 0x01, 0x1D, 0x1E, 0x0C, 0x0C, 0x12, 0x12, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x38, 0x38, 0x02, 0x2D, 0x62, 0x1E, 0x08, 0x2E, 0x23, 0x10,
            0x04, 0x1E, 0x1D, 0x01, 0x00, 0x00, 0x02, 0x2D, 0x62, 0x1E, 0x08, 0x2E, 0x23, 0x10, 0x04, 0x1E,
            0x1D, 0x01, 0x00, 0x00, 0x02, 0x00, 0x54, 0x70, 0x02, 0x38, 0x64, 0x24, 0x30, 0x18, 0x10, 0x10,
            0x01, 0x20, 0x00, 0x00, 0x00, 0x00, 0x02, 0x48, 0x60, 0x2A, 0x30, 0x18, 0x10, 0x10, 0x01, 0x20,
            0x00, 0x00, 0x00, 0x28, 0x03, 0x00, 0x54, 0xE0, 0x02, 0x41, 0x64, 0x24, 0x30, 0x18, 0x10, 0x10,
            0x01, 0x28, 0x00, 0x00, 0x00, 0x00, 0x02, 0xAF, 0x5B, 0x3E, 0x30, 0x18, 0x10, 0x10, 0x01, 0x28,
            0x00, 0x00, 0x00, 0x5A,
        ];

        #[test]
        fn a_dvd_plus_disc_names_itself_in_adip() {
            assert_eq!(parse_adip_id(DVD_PLUS_STRUCTURE).as_deref(), Some("RITEK F16"));
            // The same structure holds no table of records, so the DVD-R reader
            // finds nothing in it.
            assert_eq!(parse_medium_id(DVD_PLUS_STRUCTURE), None);
        }

        #[test]
        fn a_structure_without_the_adip_code_has_no_mid() {
            assert_eq!(parse_adip_id(&[]), None);
            assert_eq!(parse_adip_id(&[0u8; 64]), None);
            // A DVD-R structure: the code is in the record table, not at byte 23.
            assert_eq!(parse_adip_id(&disc_structure(&[b"MCC 03", b"RG20  "])), None);
        }

        #[test]
        fn a_structure_without_the_table_has_no_mid() {
            assert_eq!(parse_medium_id(&[]), None);
            assert_eq!(parse_medium_id(&[0u8; 64]), None);
            // A table whose third and fourth records are binary carries no code.
            let b = disc_structure(&[b"MCC 03", b"RG20  ", b"\x88\x80", b"\x88\x80", b"\x88\x80"]);
            assert_eq!(parse_medium_id(&b), None);
        }

        #[test]
        fn the_structure_command_puts_its_length_where_the_drive_looks() {
            // Twelve bytes, the format in byte 7 and the length in bytes 8 and 9:
            // the wrong place comes back empty.
            let c = read_disc_structure(0x11, 0x1000);
            assert_eq!(c.len(), 12);
            assert_eq!(c[0], 0xAD);
            assert_eq!(c[7], 0x11);
            assert_eq!(&c[8..10], &[0x10, 0x00]);
        }

        #[test]
        fn nominal_capacity_fills_in_for_a_blank_disc() {
            assert_eq!(nominal_sectors("DVD-R"), 2_295_104);
            assert_eq!(nominal_sectors("DVD+R DL"), 4_173_824);
            assert_eq!(nominal_sectors("CD-R"), 359_849);
            assert_eq!(nominal_sectors("None"), 0);
        }

        #[test]
        fn parses_get_performance_write_speeds() {
            let reply: [u8; 40] = [
                0x00, 0x00, 0x00, 0x24, 0x02, 0x00, 0x00, 0x00, // header (len=36)
                0x08, 0x00, 0x00, 0x00, 0x00, 0x23, 0x10, 0x1F, // end_lba = 2_297_887
                0x00, 0x00, 0x56, 0x90, 0x00, 0x00, 0x56, 0x90, // 22160 / 22160
                0x08, 0x00, 0x00, 0x00, 0x00, 0x23, 0x10, 0x1F, // end_lba = 2_297_887
                0x00, 0x00, 0x56, 0x90, 0x00, 0x00, 0x2B, 0x48, // 22160 / 11080
            ];
            let speeds = parse_write_speed_descriptors(&reply);
            assert_eq!(
                speeds,
                vec![
                    WriteSpeedDescriptor { wrc: 1, end_lba: 2_297_887, read_kbps: 22_160, write_kbps: 22_160 },
                    WriteSpeedDescriptor { wrc: 1, end_lba: 2_297_887, read_kbps: 22_160, write_kbps: 11_080 },
                ]
            );
            assert!(parse_write_speed_descriptors(&[0u8; 4]).is_empty());
        }

        #[test]
        fn builds_dao_mode_page_05_with_and_without_block_descriptor() {
            let mut reply = vec![0u8; 60];
            reply[1] = 0x3A;
            reply[8] = 0x85; // PS bit set + page 0x05
            reply[9] = 0x32; // page len 50
            reply[10] = 0x40;
            reply[11] = 0xC4;
            reply[12] = 0x08;
            let with_ls = build_mode_page_05_dao(&reply, true).unwrap();
            assert_eq!(with_ls.len(), 60);
            assert_eq!(&with_ls[..8], &[0u8; 8]);
            assert_eq!(
                (with_ls[8], with_ls[9], with_ls[10], with_ls[11], with_ls[12], with_ls[13]),
                (0x05, 0x32, 0x62, 0x25, 0x08, 0x10)
            );
            assert_eq!(&with_ls[18..22], &16u32.to_be_bytes());

            let minimal = build_mode_page_05_dao(&reply, false).unwrap();
            assert_eq!(minimal.len(), 60);
            assert_eq!(
                (minimal[8], minimal[10], minimal[11], minimal[12], minimal[13]),
                (0x05, 0x42, 0x04, 0x08, 0x00)
            );
            assert_eq!(&minimal[14..22], &[0u8; 8]);

            // With an 8-byte block descriptor that must be stripped before MODE SELECT(10).
            let mut with_bd = vec![0u8; 68];
            with_bd[7] = 8;
            with_bd[16] = 0x85;
            with_bd[17] = 0x32;
            let rebuilt = build_mode_page_05_dao(&with_bd, true).unwrap();
            assert_eq!(rebuilt.len(), 60);
            assert_eq!((rebuilt[10], rebuilt[11], rebuilt[13]), (0x62, 0x25, 0x10));
            assert_eq!(&rebuilt[18..22], &16u32.to_be_bytes());

            let test_ls = build_mode_page_05_dao_with_test(&reply, true, true).unwrap();
            assert_eq!((test_ls[8], test_ls[9], test_ls[10], test_ls[11], test_ls[12], test_ls[13]), (0x05, 0x32, 0x72, 0x25, 0x08, 0x10));
            assert_eq!(&test_ls[18..22], &16u32.to_be_bytes());

            let test_min = build_mode_page_05_dao_with_test(&reply, false, true).unwrap();
            assert_eq!((test_min[8], test_min[10], test_min[11], test_min[12], test_min[13]), (0x05, 0x52, 0x04, 0x08, 0x00));
        }

        #[test]
        fn parses_mode_page_2a_test_write_capability_and_tray_cdbs() {
            assert_eq!(start_stop_unit_tray(true), [0x1B, 0, 0, 0, 0x02, 0]);
            assert_eq!(start_stop_unit_tray(false), [0x1B, 0, 0, 0, 0x03, 0]);

            // ASUS DRW-24D1ST a 1.01 real Mode Page 0x2A header + page start (`2A 42 3F 37 ...`).
            let mut asus_2a = vec![0u8; 8 + 68];
            asus_2a[1] = 74;
            asus_2a[8] = 0x2A;
            asus_2a[9] = 0x42;
            asus_2a[10] = 0x3F;
            asus_2a[11] = 0x37;
            assert!(mode_page_2a_supports_test_write(&asus_2a));

            let mut no_test = asus_2a.clone();
            no_test[11] = 0x33; // clear bit 2 (0x04)
            assert!(!mode_page_2a_supports_test_write(&no_test));

            let mut with_bd = vec![0u8; 16 + 68];
            with_bd[7] = 8;
            with_bd[16] = 0xAA; // PS=1, page=0x2A
            with_bd[17] = 0x42;
            with_bd[18] = 0x3F;
            with_bd[19] = 0x04;
            assert!(mode_page_2a_supports_test_write(&with_bd));

            assert!(!mode_page_2a_supports_test_write(&[0u8; 10]));
        }

        #[test]
        fn builds_dao_burn_and_wakeup_cdbs() {
            assert_eq!(read10(0x0001_0203, 32), [0x28, 0, 0x00, 0x01, 0x02, 0x03, 0, 0x00, 0x20, 0]);
            assert_eq!(start_stop_unit(false), [0x1B, 0, 0, 0, 0, 0]);
            assert_eq!(start_stop_unit(true), [0x1B, 0, 0, 0, 1, 0]);
            let mut rdd = [0u8; 28];
            rdd[0] = 0x04;
            assert_eq!(set_streaming_restore_defaults(), rdd);
            assert_eq!(reserve_track(2_295_104), [0x53, 0, 0, 0, 0, 0x00, 0x23, 0x05, 0x40, 0]);
            assert_eq!(write10(608, 16), [0x2A, 0, 0x00, 0x00, 0x02, 0x60, 0, 0x00, 0x10, 0]);
            assert_eq!(sync_cache(true), [0x35, 0x02, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(sync_cache(false), [0x35, 0x00, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(close_track(true, 1), [0x5B, 0x01, 0x01, 0, 0, 1, 0, 0, 0, 0]);
            assert_eq!(close_session(true), [0x5B, 0x01, 0x02, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(finalize_disc(true), [0x5B, 0x01, 0x05, 0, 0, 0, 0, 0, 0, 0]);
            let sd = set_streaming_descriptor(1, 2_297_887, 22_160, 11_080);
            assert_eq!(sd[0], 0x08);
            assert_eq!(&sd[8..12], &2_297_887u32.to_be_bytes());
            assert_eq!(&sd[20..28], &[0, 0, 0x2B, 0x48, 0, 0, 0x03, 0xE8]);
            assert_eq!(set_write_speed(0xFFFF, 5540), [0xBB, 0, 0xFF, 0xFF, 0x15, 0xA4, 0, 0, 0, 0, 0, 0]);
            assert_eq!(read_buffer_capacity(), [0x5C, 0, 0, 0, 0, 0, 0, 0, 12, 0]);
            let cap = [0x00, 0x0A, 0, 0, 0x00, 0x20, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00];
            assert_eq!(parse_buffer_capacity(&cap), Some((0x0020_0000, 0x0008_0000)));
            assert_eq!(parse_buffer_capacity(&[0u8; 8]), None);
            assert_eq!(mode_sense_10_defaults(0x05, 64), [0x5A, 0, 0x85, 0, 0, 0, 0, 0, 64, 0]);
            assert_eq!(get_config_feature(0x0021, 32), [0x46, 0x02, 0x00, 0x21, 0, 0, 0, 0, 32, 0]);
            assert_eq!(get_performance_nominal_write(1), [0xAC, 0x14, 0, 0, 0, 0, 0, 0, 0x00, 0x01, 0x00, 0]);
        }

        #[test]
        fn resets_mode_page_05_from_defaults_and_detects_feature_0021_link_size_16() {
            let mut def = vec![0u8; 60];
            def[1] = 0x3A;
            def[8] = 0x85;
            def[9] = 0x32;
            def[10] = 0x41;
            def[11] = 0xC4;
            def[12] = 0x08;
            def[23] = 0x96;
            let reset = build_mode_page_05_reset(&def).unwrap();
            assert_eq!(reset.len(), 60);
            assert_eq!(&reset[..8], &[0u8; 8]);
            assert_eq!((reset[8], reset[9], reset[10], reset[11], reset[12], reset[23]), (0x05, 0x32, 0x41, 0xC4, 0x08, 0x96));

            let mut def_bd = vec![0u8; 68];
            def_bd[7] = 8;
            def_bd[16] = 0x85;
            def_bd[17] = 0x32;
            def_bd[18] = 0x41;
            def_bd[19] = 0xC4;
            def_bd[20] = 0x08;
            def_bd[31] = 0x96;
            let reset_bd = build_mode_page_05_reset(&def_bd).unwrap();
            assert_eq!(reset_bd.len(), 60);
            assert_eq!((reset_bd[8], reset_bd[10], reset_bd[11], reset_bd[12], reset_bd[23]), (0x05, 0x41, 0xC4, 0x08, 0x96));

            let real_feat: [u8; 20] = [
                0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x11,
                0x00, 0x21, 0x0D, 0x08, 0x01, 0x00, 0x07, 0x02,
                0x01, 0x10, 0x00, 0x00,
            ];
            assert!(feature_0021_has_link_size_16(&real_feat));

            let mut not_current = real_feat;
            not_current[10] = 0x0C;
            assert!(!feature_0021_has_link_size_16(&not_current));

            let mut no_16 = real_feat;
            no_16[17] = 0x07;
            assert!(!feature_0021_has_link_size_16(&no_16));

            let mut wrong_feat = real_feat;
            wrong_feat[9] = 0x20;
            assert!(!feature_0021_has_link_size_16(&wrong_feat));

            assert!(!feature_0021_has_link_size_16(&real_feat[..12]));
        }

        #[test]
        fn builds_mode_page_05_incremental_variants_and_strips_block_descriptor() {
            let mut reply = vec![0u8; 60];
            reply[1] = 0x3A;
            reply[8] = 0x85;
            reply[9] = 0x32;
            let inc_ls = build_mode_page_05_incremental(&reply, 0x60, 0x05, 0x10, 0).unwrap();
            assert_eq!(inc_ls.len(), 60);
            assert_eq!((inc_ls[8], inc_ls[10], inc_ls[11], inc_ls[12], inc_ls[13]), (0x05, 0x60, 0x05, 0x08, 0x10));
            assert_eq!(&inc_ls[14..22], &[0u8; 8]);

            let inc_pkt = build_mode_page_05_incremental(&reply, 0x60, 0x25, 0x10, 16).unwrap();
            assert_eq!((inc_pkt[10], inc_pkt[11], inc_pkt[12], inc_pkt[13]), (0x60, 0x25, 0x08, 0x10));
            assert_eq!(&inc_pkt[18..22], &16u32.to_be_bytes());

            let mut with_bd = vec![0u8; 68];
            with_bd[7] = 8;
            with_bd[16] = 0x85;
            with_bd[17] = 0x32;
            let inc_def = build_mode_page_05_incremental(&with_bd, 0x40, 0xC4, 0x00, 0).unwrap();
            assert_eq!(inc_def.len(), 60);
            assert_eq!((inc_def[8], inc_def[10], inc_def[11], inc_def[12], inc_def[13]), (0x05, 0x40, 0xC4, 0x08, 0x00));
            assert_eq!(&inc_def[14..22], &[0u8; 8]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dvdr_write_mode_parses_and_defaults_to_dao() {
        assert_eq!(DvdrWriteMode::default(), DvdrWriteMode::Dao);
        assert_eq!(DvdrWriteMode::from_str_opt(None), DvdrWriteMode::Dao);
        assert_eq!(DvdrWriteMode::from_str_opt(Some("dao")), DvdrWriteMode::Dao);
        assert_eq!(DvdrWriteMode::from_str_opt(Some("unknown")), DvdrWriteMode::Dao);
        assert_eq!(DvdrWriteMode::from_str_opt(Some("incremental")), DvdrWriteMode::Incremental);
        assert_eq!(DvdrWriteMode::from_str_opt(Some(" INCREMENTAL ")), DvdrWriteMode::Incremental);
        assert_eq!(DvdrWriteMode::Incremental.as_str(), "incremental");
        assert_eq!(DvdrWriteMode::Dao.as_str(), "dao");
    }

    #[test]
    fn windows_burn_engine_parses_and_defaults_to_growisofs() {
        assert_eq!(WindowsBurnEngine::default(), WindowsBurnEngine::Growisofs);
        assert_eq!(WindowsBurnEngine::from_str_opt(None), WindowsBurnEngine::Growisofs);
        assert_eq!(WindowsBurnEngine::from_str_opt(Some("growisofs")), WindowsBurnEngine::Growisofs);
        assert_eq!(WindowsBurnEngine::from_str_opt(Some("unknown")), WindowsBurnEngine::Growisofs);
        assert_eq!(WindowsBurnEngine::from_str_opt(Some("native")), WindowsBurnEngine::NativeScsi);
        assert_eq!(WindowsBurnEngine::from_str_opt(Some("sptd")), WindowsBurnEngine::NativeScsi);
        assert_eq!(WindowsBurnEngine::from_str_opt(Some("IMAPI2")), WindowsBurnEngine::Imapi2);
        assert_eq!(WindowsBurnEngine::Growisofs.as_str(), "growisofs");
        assert_eq!(WindowsBurnEngine::NativeScsi.as_str(), "native");
        assert_eq!(WindowsBurnEngine::Imapi2.as_str(), "imapi");
    }

    #[test]
    fn burn_debug_options_serde_defaults_and_camel_case_roundtrip() {
        let def: BurnDebugOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(def, BurnDebugOptions::default());
        assert!(!def.test_write);
        assert_eq!(def.max_sectors, None);
        assert!(!def.full_cdb_trace);
        assert!(!def.force_opc_in_test_write);

        let opts: BurnDebugOptions = serde_json::from_str(
            r#"{"testWrite":true,"maxSectors":100000,"fullCdbTrace":true,"forceOpcInTestWrite":false}"#,
        )
        .unwrap();
        assert!(opts.test_write);
        assert_eq!(opts.max_sectors, Some(100_000));
        assert!(opts.full_cdb_trace);
        assert!(!opts.force_opc_in_test_write);
    }

    #[test]
    fn an_image_must_fill_the_disc_it_is_burned_to() {
        assert!(image_fits(2_295_104, 2_295_104).is_ok());
        assert!(image_fits(2_295_104, 2_297_888).is_ok());
        assert!(image_fits(2_295_104, 0).is_ok());
        assert!(image_fits(2_295_105, 2_295_104).unwrap_err().contains("放不下"));
        // Issue #8: a CD-sized calibration image on a DVD.
        assert!(image_fits(359_849, 2_295_104).unwrap_err().contains("别的光盘"));
    }

    #[test]
    fn what_a_disc_is_good_for_is_decided_once() {
        assert_eq!(DiscUse::of(false, "None", false), DiscUse::None);
        assert_eq!(DiscUse::of(true, "BD-R", true), DiscUse::Unsupported);
        assert_eq!(DiscUse::of(true, "DVD-R", true), DiscUse::Blank);
        assert_eq!(DiscUse::of(true, "DVD-RW", true), DiscUse::Blank);
        assert_eq!(DiscUse::of(true, "CD-RW", true), DiscUse::Unsupported);
        assert_eq!(DiscUse::of(true, "DVD-R", false), DiscUse::Written);
        // A written rewritable disc is burned again where the burn can erase it first.
        let rw = if erases_before_burn() { DiscUse::Erasable } else { DiscUse::Written };
        assert_eq!(DiscUse::of(true, "DVD+RW", false), rw);
        assert!(DiscUse::Blank.burnable() && DiscUse::Erasable.burnable());
        assert!(!DiscUse::Written.burnable() && !DiscUse::None.burnable() && !DiscUse::Unsupported.burnable());
    }

    #[test]
    fn only_single_layer_dvd_and_cd_are_supported() {
        for m in ["DVD-R", "DVD+R", "DVD-RW", "DVD+RW", " DVD-R ", "DVD-ROM", "CD-R", "CD-ROM"] {
            assert!(is_supported_media(m), "{m}");
        }
        for m in ["CD-RW", "BD-R", "BD-RE", "DVD+R DL", "DVD-RAM", "None", ""] {
            assert!(!is_supported_media(m), "{m}");
        }
    }

    /// A written DVD-RW reports only its written part; the disc it is burned as is whole.
    #[test]
    fn a_written_rewritable_disc_counts_as_whole() {
        let written = |media: &str| OpticalDriveInfo {
            media_present: true,
            media_type: media.into(),
            total_sectors: 400_000,
            ..Default::default()
        };
        let v = decorate(vec![written("DVD-RW"), written("DVD-R")]);
        let whole = if erases_before_burn() { mmc::nominal_sectors("DVD-RW") } else { 400_000 };
        assert_eq!(v[0].total_sectors, whole);
        assert_eq!(v[1].total_sectors, 400_000);
    }

    #[test]
    fn only_rewritable_discs_can_be_written_again() {
        for m in ["DVD-RW", "DVD+RW", " DVD-RW "] {
            assert!(is_rewritable(m), "{m}");
        }
        for m in ["CD-RW", "CD-R", "DVD-R", "DVD+R", "DVD+R DL", "BD-RE", "CD-ROM", "None", ""] {
            assert!(!is_rewritable(m), "{m}");
        }
    }

    #[test]
    fn a_rewritable_disc_is_offered_the_slow_end_only() {
        // A written disc is only worth a speed where the burner erases it first.
        let expected = if erases_before_burn() { (vec![2, 4], 4) } else { (Vec::new(), 0) };
        assert_eq!(derive_write_speeds("DVD+RW", false, Vec::new(), None), expected);
        // A written disc that cannot be written again is still offered nothing.
        assert_eq!(derive_write_speeds("DVD-R", false, vec![2, 4], Some(8)), (Vec::new(), 0));
        // What the drive reported is kept, up to the drive's own limit.
        if erases_before_burn() {
            assert_eq!(derive_write_speeds("DVD+RW", false, vec![2, 4, 8], Some(4)), (vec![2, 4], 4));
        }
    }

    #[test]
    fn write_speeds_are_guessed_low_when_nothing_was_reported() {
        assert_eq!(derive_write_speeds("DVD-R", true, Vec::new(), None), (vec![2, 4], 4));
        assert_eq!(derive_write_speeds("CD-R", true, Vec::new(), None), (vec![4, 8, 10, 16], 16));
        // A written disc is not offered a speed at all.
        assert_eq!(derive_write_speeds("DVD-R", false, vec![2, 4], Some(8)), (Vec::new(), 0));
        // Offered speeds above the drive limit are dropped.
        assert_eq!(derive_write_speeds("DVD-R", true, vec![2, 4, 8, 12, 16], Some(8)), (vec![2, 4, 8], 8));
    }

    #[test]
    fn probing_drive_is_not_burnable() {
        let v = decorate(vec![OpticalDriveInfo {
            media_present: true,
            media_type: "DVD+RW".into(),
            is_blank: false,
            probing: true,
            ..Default::default()
        }]);
        let d = &v[0];
        assert!(d.probing);
        assert!(d.media_present);
        assert_eq!(d.media_type, "DVD+RW");
        assert_eq!(d.disc, DiscUse::None);
        assert!(!d.disc.burnable());
        assert!(!d.rewritable);
    }
}