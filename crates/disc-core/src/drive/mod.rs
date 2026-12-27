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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpticalDriveInfo {
    /// What the drive is opened by. On macOS it names the disc, so it changes with the disc and
    /// is empty without one.
    pub id: String,
    /// The drive itself, the same whatever disc is in it: what a user's choice of drive is kept
    /// by. Filled in by `list_drives` where a backend has nothing better than the `id`.
    #[serde(default)]
    pub key: String,
    pub vendor: String,
    pub product: String,
    pub revision: String,
    pub media_present: bool,
    pub media_type: String,
    pub media_id: String,
    /// On a disc that can be burned, the sectors the drive says are free to write; on a
    /// written one, the sectors written. 0 when the drive would not say.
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
    /// Identifies the disc approved for in-place overwrite, where erasing and writing
    /// are a single operation. A different disc must get its own confirmation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite_id: Option<String>,
    /// True while the OS is still probing an inserted disc (e.g. macOS IODVDMedia /
    /// IOCDMedia is busy or has no BSD Name yet). Burning is never offered while set.
    #[serde(default)]
    pub probing: bool,
    /// Sectors an image burned to this disc should have: what the burner can still put on
    /// it, the one size every image and every check goes by. 0 when nothing can be burned
    /// on it. Filled in by `list_drives`, so no backend can forget it.
    #[serde(default)]
    pub image_sectors: u32,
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
    /// A written rewritable disc: the burn either quick-erases it or overwrites it in place.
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
        } else if can_rewrite(media_type) {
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

/// macOS and Windows have a separate erase step. On Linux growisofs replaces
/// a DVD+RW in one pass; a sequential DVD-RW would need a separate blanking tool.
pub fn erases_before_burn() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

fn can_rewrite(media_type: &str) -> bool {
    (erases_before_burn() && is_rewritable(media_type)) || (cfg!(target_os = "linux") && media_type.trim() == "DVD+RW")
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
pub fn check_burnable(id: &str, iso: &str, overwrite_id: Option<&str>) -> Result<DiscUse, String> {
    // The disc as it is now, not as the poll last saw it: a burn that failed partway left it
    // written, and only a fresh answer says whether it has to be erased first.
    let d = list_drives_fresh().into_iter().find(|d| d.id == id).ok_or_else(|| format!("找不到光驱 {id}"))?;
    check_disc(&d, overwrite_id)?;
    let image = std::fs::metadata(iso).map_err(|e| format!("读不到镜像：{e}"))?.len().div_ceil(2048);
    let room = match Media::of_type(&d.media_type) {
        Some(m) if d.total_sectors > 0 => d.total_sectors.saturating_sub(burner_overhead(m)),
        _ => 0,
    };
    image_fits(image, room as u64)?;
    Ok(d.disc)
}

/// Refuses an erase of anything but a written rewritable disc, on a platform with an erase of its own.
pub fn check_erasable(id: &str, overwrite_id: Option<&str>) -> Result<(), String> {
    let d = list_drives_fresh().into_iter().find(|d| d.id == id).ok_or_else(|| format!("找不到光驱 {id}"))?;
    check_disc(&d, overwrite_id)?;
    if d.disc != DiscUse::Erasable {
        return Err("这张光盘是空白的，不需要擦除".into());
    }
    if !erases_before_burn() {
        return Err("这个平台不能单独擦除光盘，刻录时会直接覆盖".into());
    }
    Ok(())
}

fn check_disc(d: &OpticalDriveInfo, overwrite_id: Option<&str>) -> Result<(), String> {
    if d.probing {
        return Err("系统正在读取这张光盘，请稍候".into());
    }
    match d.disc {
        DiscUse::None => return Err("光驱里没有光盘".into()),
        DiscUse::Unsupported => return Err(format!("目前只支持 DVD 和 CD 光盘，这张是 {}", d.media_type)),
        DiscUse::Written => return Err("这张盘已经刻过，不能再写。请换一张空白光盘".into()),
        DiscUse::Blank | DiscUse::Erasable => {}
    }
    if cfg!(target_os = "linux") && Media::of_type(&d.media_type) == Some(Media::Cd) {
        return Err("Linux 暂不支持刻录 CD 光盘，目前仅支持 DVD".into());
    }
    if cfg!(target_os = "linux") && d.disc == DiscUse::Erasable && d.overwrite_id.is_none() {
        return Err("无法取得光盘的换盘序号，不能安全地覆盖这张光盘".into());
    }
    if d.overwrite_id.as_deref() != overwrite_id {
        return Err("光驱里的光盘已更换，请重新确认要刻录的光盘".into());
    }
    Ok(())
}

/// Sectors this platform's burner writes after the image on a disc of `media`, which the
/// room the drive reports has to hold as well. IMAPI ends a CD data track with a postgap
/// of two seconds (150 sectors) of its own unless told the image already has one.
pub fn burner_overhead(media: Media) -> u32 {
    burner_overhead_on(cfg!(target_os = "windows"), media)
}

fn burner_overhead_on(windows: bool, media: Media) -> u32 {
    match media {
        Media::Cd if windows => 150,
        _ => 0,
    }
}

/// The image a disc of `media` takes when the drive reports `free` sectors to write. When
/// the drive would not say, or said something no disc of the family holds, the smallest
/// blank of the family stands in for the disc, and the check before the burn has the last word.
pub fn image_sectors_for(media: Media, free: u32) -> u32 {
    image_sectors_with(burner_overhead(media), media, free)
}

fn image_sectors_with(overhead: u32, media: Media, free: u32) -> u32 {
    media
        .image_for_room(free.saturating_sub(overhead))
        .or_else(|| media.image_for_room(media.nominal_room() - overhead))
        .unwrap_or(0)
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
        if d.key.is_empty() {
            d.key = if d.id.is_empty() { format!("{}/{}", d.vendor, d.product) } else { d.id.clone() };
        }
        d.supported = d.media_present && is_supported_media(&d.media_type);
        d.disc = if d.probing {
            DiscUse::None
        } else {
            DiscUse::of(d.media_present, &d.media_type, d.is_blank)
        };
        d.rewritable = !d.probing && d.media_present && can_rewrite(&d.media_type);
        // Erasing or overwriting reclaims the whole disc, even when the drive
        // reports only the sectors written in the previous session.
        if d.rewritable {
            if let Some(m) = Media::of_type(&d.media_type) {
                d.total_sectors = d.total_sectors.max(m.nominal_room());
            }
        }
        d.image_sectors = match Media::of_type(&d.media_type) {
            Some(m) if d.disc.burnable() => image_sectors_for(m, d.total_sectors),
            _ => 0,
        };
    }
    v
}

/// Quick-erases a written rewritable disc: `burn_iso_to_drive` before it burns one again, and
/// `erase_disc`, both only when the user, or an assistant they let near discs, asked for it. The erase cannot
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
    return linux::list(force);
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
    let rewritable = can_rewrite(media_type);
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

/// What a command was doing, in the words a failure opens with. The command's own name
/// goes behind them with the raw code (see `command_failure`).
fn action_name(op: u8) -> &'static str {
    match op {
        0x00 => "检查光驱状态",
        0x12 | 0x46 => "读取光驱信息",
        0x1E => "锁定光驱托盘",
        0x25 => "读取光盘容量",
        0x28 | 0xA8 | 0xBE => "读取光盘",
        0x2A => "写入光盘",
        0x35 => "完成写入",
        0x51 | 0x52 | 0xAD => "读取光盘信息",
        0x53 => "准备写入",
        0x54 => "校准激光功率",
        0x55 => "设置光驱",
        0x5A => "读取光驱设置",
        0x5B => "封盘",
        0xAC => "读取光驱速度",
        0xB6 | 0xBB => "设置光驱转速",
        _ => "光驱操作",
    }
}

/// A failed command as the page shows it: the step, what went wrong and what to do, then
/// the command's name and the raw detail, so a report still says exactly what failed.
pub fn command_failure(op: u8, why: &str, raw: &str) -> String {
    format!("{}失败：{why}（{}，{raw}）", action_name(op), command_name(op))
}

/// The answer to a command that never reached the drive, or whose reply never came back.
pub const DRIVE_LOST: &str = "光驱没有响应，连接可能已中断。请重新插拔光驱后重试（USB 光驱可换一个 USB 口）";

/// The name of an MMC command, for the raw code behind a failure message.
pub fn command_name(op: u8) -> &'static str {
    match op {
        0x00 => "TEST UNIT READY",
        0x12 => "INQUIRY",
        0x1E => "PREVENT ALLOW MEDIUM REMOVAL",
        0x25 => "READ CAPACITY",
        0x28 => "READ(10)",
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
        0xA8 => "READ(12)",
        0xAC => "GET PERFORMANCE",
        0xB6 => "SET STREAMING",
        0xBE => "READ CD",
        0xBB => "SET CD SPEED",
        0xAD => "READ DISC STRUCTURE",
        _ => "SCSI 命令",
    }
}

/// What a failed command's sense code means, and what to do about it, in the words the
/// page shows. The wording is the diagnosis: an ASC that names a step (`0x0C` on a
/// write, `0x73` calibrating, `0x11` on a read) says what went wrong there, and the
/// sense-key fallbacks below it say whose fault to chase next — the disc, the drive,
/// or nobody yet. None for a code nobody has an answer for: the raw code stays, rather
/// than a guess the drive never made.
pub fn sense_explanation(sense_key: u8, asc: u8, ascq: u8) -> Option<&'static str> {
    Some(match (sense_key, asc, ascq) {
        (_, 0x73, 0x03) => "光驱无法在这张盘上校准激光功率，盘上还没有写入数据。这张盘可能与此光驱不兼容，请换一张盘或换一台光驱再试",
        (_, 0x73, _) => "光驱无法在这张盘上完成写入准备（功率校准失败）。这张盘可能与此光驱不兼容，请换一张盘或换一台光驱再试",
        (_, 0x0C, _) => "写入过程中光盘出错，这次写入已经失败，一次性光盘已写的部分无法续写。可降低刻录速度或换一张盘再试；换盘仍失败，多半是光驱老化或镜片脏污",
        (_, 0x10 | 0x11, _) => "光盘的这一部分读不出来，可能有划痕或脏污，请擦净盘面；擦净后仍读不出请换一张盘",
        (_, 0x30, _) => "光驱不支持这张光盘，请换一张光驱支持的光盘再试",
        (_, 0x3A, _) => "光驱中没有光盘，请放入光盘后重试",
        (_, 0x21, _) => "写入位置超出了光盘的容量，请确认镜像与光盘匹配，或换一张容量更大的光盘",
        (0x03, _, _) => "光盘出错，可能是盘面损坏或脏污、或这张盘与此光驱不兼容，请擦净盘面或换一张盘再试",
        (0x04, _, _) => "光驱硬件出错，请重试一次；仍失败请重新插拔光驱（USB 光驱可换一个 USB 口）",
        (0x05, _, _) => "光驱不接受这条命令，可能是光驱固件不支持此操作，请换一台光驱再试；若所有光驱都如此，请把这条错误反馈给开发者",
        (0x02, _, _) => "光驱还没准备好，请稍候重试",
        (0x06, _, _) => "光驱刚初始化或刚换盘，请重试",
        (0x0B, _, _) => "命令被中止，请重试一次；仍失败请重新插拔光驱",
        _ => return None,
    })
}

/// What an IMAPI2 error code means and what to do about it: the Windows counterpart of
/// `sense_explanation`. Any call of a burn or an erase can raise these, so the words claim
/// neither that writing began nor that it did not. None leaves Windows' own text to speak.
/// Codes: <https://learn.microsoft.com/windows/win32/imapi/imapi-return-values>
#[cfg(any(target_os = "windows", test))]
fn imapi_explanation(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC0AA_0007 => "刻好的数据没有通过校验，这张盘可能读不出来。请降低刻录速度或换一张盘再试",
        0xC0AA_0202 => "光驱中没有光盘，请放入光盘后重试",
        0xC0AA_0203 | 0xC0AA_0406 | 0x80AA_0904 | 0xC0AA_0909 => "光驱不支持在这张光盘上进行此操作，请换一张空白光盘再试",
        0xC0AA_0204 => "光盘放反了，请翻面后重试",
        0xC0AA_0205 => "光驱还没准备好，请稍候重试",
        0xC0AA_0206 => "光盘正在格式化，请等它完成后重试",
        0xC0AA_0207 => "光驱正忙，可能还在完成上一次写入，请稍候重试",
        0xC0AA_0209 => "这张光盘有写保护，请换一张空白光盘",
        0xC0AA_020B => "光驱暂时无法使用所需的功能，请重新放入光盘再试；仍失败请换一张盘或换一台光驱",
        0xC0AA_020D => "光驱长时间没有响应，请重新插拔光驱后重试（USB 光驱可换一个 USB 口）",
        0xC0AA_020F => "光盘与光驱支持的速度不匹配，请换一个刻录速度或换一张盘再试",
        0xC0AA_0210 => "光驱正被其他程序占用，请关闭其他刻录软件后重试",
        0xC0AA_0300 => "数据没有及时送到光驱，写入中断。请关闭其他占用磁盘的程序，降低刻录速度后换一张盘再试",
        0xC0AA_0301 => "光驱报告了无法恢复的错误。请换一张空白光盘、降低刻录速度再试；仍失败请重新插拔光驱（USB 光驱可换一个 USB 口）或换一台光驱",
        0xC0AA_0402 => "这张光盘目前的状态不能写入，可能是之前刻录失败留下的。请换一张全新的空白光盘；可擦写光盘请先擦除",
        0xC0AA_0404 => "镜像比光盘的剩余空间大，请换一张容量更大的空白光盘",
        0xC0AA_0405 => "这张光盘不是空白的，请换一张空白光盘",
        0xC0AA_0407 | 0xC0AA_090A => "这台光驱不支持此操作，请换一台光驱再试",
        0x80AA_0905..=0x80AA_0907 => "光驱没能擦除这张光盘，请重新放入光盘再试；仍失败请换一张盘",
        _ => return None,
    })
}

/// For a sense code nobody has an answer for.
const UNKNOWN_SENSE: &str = "光驱报告了未知错误，请重试；仍失败请换一张盘或换一台光驱";

/// An IMAPI error as the page shows it: our words when there are any, Windows' own text
/// otherwise, and always the code behind them for a bug report.
#[cfg(any(target_os = "windows", test))]
fn imapi_failure(code: u32, windows_text: &str) -> String {
    // Some drivers raise the feature page refusal as a bare E_FAIL, told apart only by its text.
    let known = if windows_text.contains("feature page") { 0xC0AA_020B } else { code };
    match imapi_explanation(known).unwrap_or(windows_text) {
        "" => format!("Windows 刻录接口返回了未知错误，请重试；仍失败请把这条错误反馈给开发者（0x{code:08X}）"),
        why => format!("{}（0x{code:08X}）", why.trim_end_matches(['。', '.'])),
    }
}

/// A command the drive refused, explained by its sense code.
pub fn sense_failure(op: u8, status: u8, sense_key: u8, asc: u8, ascq: u8) -> String {
    let raw = format!("SCSI 状态 {status:#04x}，sense {sense_key:02X}/{asc:02X}/{ascq:02X}");
    command_failure(op, sense_explanation(sense_key, asc, ascq).unwrap_or(UNKNOWN_SENSE), &raw)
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
    /// GET CONFIGURATION with RT=1: the current profile of the loaded medium.
    pub const GET_CURRENT_PROFILE: [u8; 10] = [0x46, 0x01, 0, 0, 0, 0, 0, 0, 8, 0];
    pub const READ_DISC_INFORMATION: [u8; 10] = [0x51, 0, 0, 0, 0, 0, 0, 0, 34, 0];

    /// SET CD SPEED with plain rotation control, the mode every measured disc used.
    pub fn set_speed(kbps: u16) -> [u8; 12] {
        let k = kbps.to_be_bytes();
        [0xBB, 0, k[0], k[1], 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]
    }

    pub fn prevent_medium_removal(prevent: bool) -> [u8; 6] {
        [0x1E, 0, 0, 0, u8::from(prevent), 0]
    }

    pub fn start_stop_unit(start: bool) -> [u8; 6] {
        [0x1B, 0, 0, 0, u8::from(start), 0]
    }

    pub fn get_performance_write_speeds(max_descriptors: u16) -> [u8; 12] {
        let m = max_descriptors.to_be_bytes();
        [0xAC, 0, 0, 0, 0, 0, 0, 0, m[0], m[1], 0x03, 0]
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

    pub fn mode_select_10(len: u16) -> [u8; 10] {
        let l = len.to_be_bytes();
        [0x55, 0x10, 0, 0, 0, 0, 0, l[0], l[1], 0]
    }

    /// Rebuilds Mode Page 0x05 (Write Parameters) from a MODE SENSE(10) reply for
    /// single-session Mode-1 DVD-R Disc-at-Once (WriteType=2, BUFE=1).
    pub fn build_mode_page_05_dao(mode_sense_reply: &[u8], with_link_size: bool) -> Option<Vec<u8>> {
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
        if with_link_size {
            out[10] = 0x62;
            out[11] = 0x25;
            out[12] = 0x08;
            out[13] = 0x10;
            if page_len >= 14 {
                out[18..22].copy_from_slice(&16u32.to_be_bytes());
            }
        } else {
            out[10] = 0x42;
            out[11] = 0x04;
            out[12] = 0x08;
            out[13] = 0x00;
        }
        Some(out)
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

    pub fn close_session(immed: bool) -> [u8; 10] {
        [0x5B, u8::from(immed), 0x02, 0, 0, 0, 0, 0, 0, 0]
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

    /// The last track of the last session, from a READ DISC INFORMATION reply. On a disc
    /// still open for writing it is the track the next burn goes to, and its free blocks
    /// are the room left on the disc. The number is split across bytes 6 (low) and 11 (high).
    pub fn last_track(b: &[u8]) -> Option<u32> {
        (b.len() >= 12).then(|| u32::from(b[11]) << 8 | u32::from(b[6])).filter(|&t| t > 0)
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
        fn the_room_on_a_blank_disc_is_its_open_track_s_free_blocks() {
            // A blank disc: one session, its first and last track both track 1.
            let mut info = [0u8; 34];
            info[2] = 0x00;
            info[3] = 1;
            info[4] = 1;
            info[5] = 1;
            info[6] = 1;
            assert_eq!(last_track(&info), Some(1));
            // A track number past 255 keeps its high byte in byte 11.
            info[6] = 0x02;
            info[11] = 0x01;
            assert_eq!(last_track(&info), Some(0x102));
            // No track at all, or a reply too short to say, names none.
            assert_eq!(last_track(&[0u8; 34]), None);
            assert_eq!(last_track(&[0u8; 8]), None);

            let cdb = read_track_info(1, 40);
            assert_eq!(cdb[0], 0x52);
            assert_eq!(cdb[1], 0x01);
            assert_eq!(&cdb[2..6], &[0, 0, 0, 1]);
            let mut track = [0u8; 40];
            track[16..20].copy_from_slice(&359_843u32.to_be_bytes());
            assert_eq!(parse_track_free_blocks(&track), Some(359_843));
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

            // With an 8-byte block descriptor that must be stripped before MODE SELECT(10).
            let mut with_bd = vec![0u8; 68];
            with_bd[7] = 8;
            with_bd[16] = 0x85;
            with_bd[17] = 0x32;
            let rebuilt = build_mode_page_05_dao(&with_bd, true).unwrap();
            assert_eq!(rebuilt.len(), 60);
            assert_eq!((rebuilt[10], rebuilt[11], rebuilt[13]), (0x62, 0x25, 0x10));
            assert_eq!(&rebuilt[18..22], &16u32.to_be_bytes());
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
            assert_eq!(close_session(true), [0x5B, 0x01, 0x02, 0, 0, 0, 0, 0, 0, 0]);
            let sd = set_streaming_descriptor(1, 2_297_887, 22_160, 11_080);
            assert_eq!(sd[0], 0x08);
            assert_eq!(&sd[8..12], &2_297_887u32.to_be_bytes());
            assert_eq!(&sd[20..28], &[0, 0, 0x2B, 0x48, 0, 0, 0x03, 0xE8]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sense_code_says_what_to_do_next() {
        // The reported burn failure (WRITE(10), sense 03/0C/00): the disc failed
        // mid-write, and the raw code stays behind the words for a bug report.
        let s = sense_failure(0x2A, 0x02, 0x03, 0x0C, 0x00);
        assert!(s.starts_with("写入光盘失败：写入过程中光盘出错"), "{s}");
        assert!(s.contains("换一张盘再试"), "{s}");
        assert!(s.ends_with("（WRITE(10)，SCSI 状态 0x02，sense 03/0C/00）"), "{s}");
        // A calibration failure never wrote anything, so a retry costs no disc.
        assert!(sense_explanation(3, 0x73, 0x03).unwrap().contains("还没有写入数据"));
        // An unreadable spot on a read is the disc's surface, not the drive's.
        assert!(sense_explanation(3, 0x11, 0).unwrap().contains("读不出来"));
        // An unknown code is called unknown rather than explained by a guess.
        let s = sense_failure(0xA8, 0x02, 0x01, 0x99, 0x99);
        assert!(s.starts_with("读取光盘失败：光驱报告了未知错误"), "{s}");
        assert!(s.ends_with("（READ(12)，SCSI 状态 0x02，sense 01/99/99）"), "{s}");
    }

    #[test]
    fn an_imapi_code_says_what_to_do_next() {
        // Our words replace Windows' text, and the code stays last.
        let s = imapi_failure(0xC0AA_0301, "写入失败，因为驱动器返回无法恢复的错误信息。");
        assert!(s.starts_with("光驱报告了无法恢复的错误") && s.ends_with("（0xC0AA0301）"), "{s}");
        assert!(!s.contains("驱动器返回"), "{s}");
        assert!(imapi_failure(0xC0AA_0402, "").contains("换一张全新的空白光盘"));
        // A feature page refusal raised without a code of its own keeps the code it came with.
        let s = imapi_failure(0x8000_4005, "The feature page requested is supported, but is not marked as current.");
        assert!(s.starts_with("光驱暂时无法使用") && s.ends_with("（0x80004005）"), "{s}");
        // A code nobody has words for keeps Windows' text, or says it is unknown.
        assert_eq!(imapi_failure(0x8000_4005, "Something else went wrong."), "Something else went wrong（0x80004005）");
        assert!(imapi_failure(0x8000_4005, "").contains("未知错误"));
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

    /// Issue #92: a blank 80-minute CD-R, an image sized for it, and the burner's own
    /// sectors after the image all have to fit in what the drive reports free.
    #[test]
    fn an_image_sized_for_a_disc_fits_it_with_what_the_burner_adds() {
        for free in [359_843, 359_849, 350_000] {
            let image = image_sectors_for(Media::Cd, free);
            assert!(image + burner_overhead(Media::Cd) + crate::media::CD_MARGIN_SECTORS <= free);
            assert!(image_fits(image as u64, (free - burner_overhead(Media::Cd)) as u64).is_ok());
        }
        let dvd = image_sectors_for(Media::Dvd, 2_298_496);
        assert_eq!((dvd, dvd % 16), (2_298_496, 0));
        // A drive that will not say stands the smallest blank of the family in for the disc.
        assert_eq!(image_sectors_for(Media::Dvd, 0), 2_295_104);
        assert!(image_sectors_for(Media::Cd, 0) <= 359_843 - burner_overhead(Media::Cd) - crate::media::CD_MARGIN_SECTORS);
        // A size left over from the other family is none of this one's (issue #8).
        assert_eq!(image_sectors_for(Media::Dvd, 359_843), 2_295_104);
        assert_eq!(image_sectors_for(Media::Cd, 2_295_104), image_sectors_for(Media::Cd, 0));
    }

    /// Issue #92 on Windows, where IMAPI writes a 150-sector postgap after a CD image. The
    /// v0.3.4 image filled the disc as macOS burns it and left the postgap no room.
    #[test]
    fn a_windows_cd_image_leaves_room_for_imapi_s_postgap() {
        let overhead = burner_overhead_on(true, Media::Cd);
        assert_eq!(overhead, 150);
        assert_eq!(burner_overhead_on(true, Media::Dvd), 0);
        assert_eq!(burner_overhead_on(false, Media::Cd), 0);
        let free = 359_843;
        let image = image_sectors_with(overhead, Media::Cd, free);
        assert_eq!(image, 359_629);
        assert!(image + overhead + crate::media::CD_MARGIN_SECTORS <= free);
        assert!(image_fits(image as u64, (free - overhead) as u64).is_ok());
        // The image v0.3.4 burned, against the same room: refused before IMAPI starts.
        assert!(image_fits(359_779, (free - overhead) as u64).unwrap_err().contains("放不下"));
        // macOS keeps the size its CD calibrations were burned with.
        assert_eq!(image_sectors_with(burner_overhead_on(false, Media::Cd), Media::Cd, free), 359_779);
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
        let plus = if cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux")) {
            DiscUse::Erasable
        } else {
            DiscUse::Written
        };
        assert_eq!(DiscUse::of(true, "DVD+RW", false), plus);
        let minus = if erases_before_burn() { DiscUse::Erasable } else { DiscUse::Written };
        assert_eq!(DiscUse::of(true, "DVD-RW", false), minus);
        assert!(DiscUse::Blank.burnable() && DiscUse::Erasable.burnable());
        assert!(!DiscUse::Written.burnable() && !DiscUse::None.burnable() && !DiscUse::Unsupported.burnable());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_overwrite_only_applies_to_the_disc_confirmed_by_the_user() {
        let mut d = decorate(vec![OpticalDriveInfo {
            media_present: true,
            media_type: "DVD+RW".into(),
            total_sectors: 400_000,
            overwrite_id: Some("/dev/sr0:42".into()),
            ..Default::default()
        }]).pop().unwrap();
        assert_eq!(d.image_sectors, Media::Dvd.nominal_room());
        assert!(check_disc(&d, Some("/dev/sr0:42")).is_ok());
        assert!(check_disc(&d, Some("/dev/sr0:41")).is_err());
        assert!(check_disc(&d, None).is_err());
        d.overwrite_id = None;
        assert!(check_disc(&d, None).is_err());

        let cd = decorate(vec![OpticalDriveInfo {
            media_present: true,
            media_type: "CD-R".into(),
            is_blank: true,
            total_sectors: 359_849,
            ..Default::default()
        }]).pop().unwrap();
        assert!(check_disc(&cd, None).unwrap_err().contains("CD"));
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
        let whole = if erases_before_burn() { Media::Dvd.nominal_room() } else { 400_000 };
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
        let expected = if can_rewrite("DVD+RW") { (vec![2, 4], 4) } else { (Vec::new(), 0) };
        assert_eq!(derive_write_speeds("DVD+RW", false, Vec::new(), None), expected);
        // A written disc that cannot be written again is still offered nothing.
        assert_eq!(derive_write_speeds("DVD-R", false, vec![2, 4], Some(8)), (Vec::new(), 0));
        // What the drive reported is kept, up to the drive's own limit.
        if can_rewrite("DVD+RW") {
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