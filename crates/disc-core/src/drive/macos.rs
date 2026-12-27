//! macOS backend.
//!
//! IOKit SCSI tasks give FUA reads and SET CD SPEED, but need exclusive access, which the
//! kernel refuses to some USB drives or while a disc is mounted. `/dev/rdiskN` is the
//! fallback: `F_NOCACHE` skips the OS cache only, so the drive's own cache has to be
//! evicted with distant reads, which `supports_fua() == false` tells the ladder to do.

use super::{derive_write_speeds, is_rewritable, mmc, OpticalDriveInfo, TimedDrive, TimedRead};
use std::ffi::{c_char, c_int, c_void, CString};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

extern "C" {
    fn ds_open(bsd: *const c_char, err: *mut c_int) -> *mut c_void;
    fn ds_close(h: *mut c_void);
    fn ds_list(out: *mut c_char, cap: usize) -> c_int;
    fn ds_path(bsd: *const c_char, out: *mut c_char, cap: usize) -> c_int;
    fn ds_exec(
        h: *mut c_void,
        cdb: *const u8,
        cdb_len: u8,
        direction: c_int,
        buf: *mut u8,
        len: u32,
        timeout_ms: u32,
        status: *mut u8,
        sense: *mut u8,
        t_end_ns: *mut f64,
    ) -> c_int;
}

const OPEN_ATTEMPTS: usize = 4;
const OPEN_RETRY_WAIT: Duration = Duration::from_secs(1);

pub struct Scsi(*mut c_void);

// The handle is only ever used from the thread that owns it.
unsafe impl Send for Scsi {}

impl Drop for Scsi {
    fn drop(&mut self) {
        unsafe { ds_close(self.0) }
    }
}

impl Scsi {
    pub fn open(bsd: Option<&str>) -> Result<Self, String> {
        let name = bsd.map(|b| CString::new(b).unwrap());
        let mut err = 0;
        let h = unsafe { ds_open(name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), &mut err) };
        if h.is_null() {
            return Err(format!("无法使用光驱，可能正被其他程序占用，或连接已中断。请关闭其他刻录软件，或重新插拔光驱后重试（IOKit 0x{:08X}）", err as u32));
        }
        Ok(Self(h))
    }

    /// Returns (completion ns). Fails on any non-GOOD status, with its sense data.
    pub fn exec(&mut self, cdb: &[u8], data: Option<&mut [u8]>) -> Result<f64, String> {
        let (dir, ptr, len) = match data {
            Some(d) => (2, d.as_mut_ptr(), d.len() as u32),
            None => (0, std::ptr::null_mut(), 0),
        };
        let op = cdb.first().copied().unwrap_or(0);
        let (mut status, mut sense, mut t) = (0u8, [0u8; 3], 0f64);
        let rc = unsafe {
            ds_exec(self.0, cdb.as_ptr(), cdb.len() as u8, dir, ptr, len, 30_000, &mut status, sense.as_mut_ptr(), &mut t)
        };
        if rc != 0 {
            return Err(super::command_failure(op, super::DRIVE_LOST, &format!("IOKit 0x{:08X}", rc as u32)));
        }
        if status != 0 {
            return Err(super::sense_failure(op, status, sense[0], sense[1], sense[2]));
        }
        Ok(t)
    }
}

/// A read through the block device, which gives a system error and no sense code.
fn raw_read_failure(lba: u32, e: std::io::Error) -> String {
    format!("读取光盘失败：光盘的这一部分读不出来，或光驱连接已中断。请擦净盘面、重新插拔光驱后重试（LBA {lba}，{e}）")
}

/// `true` when the read bypasses the cache per spec of the transport.
enum Transport {
    Scsi(Scsi),
    Raw(std::fs::File),
}

pub struct MacDrive {
    /// Empty only while the handle is being released, so the disc can be mounted back
    /// after the drive is no longer held.
    t: Option<Transport>,
    epoch: Instant,
    /// A disc that was on the desktop when this session took the drive: the unmount is
    /// this app's doing and is undone on release. Left unmounted, the disc cannot be
    /// ejected from the Finder, and eject then looks like it does nothing.
    remount: Option<String>,
}

impl MacDrive {
    fn t(&mut self) -> &mut Transport {
        self.t.as_mut().expect("驱动已经关闭")
    }
}

impl Drop for MacDrive {
    fn drop(&mut self) {
        let Some(bsd) = self.remount.take() else { return };
        // Release the drive first: exclusive access refuses a mount as well.
        self.t = None;
        let _ = Command::new("diskutil").args(["mountDisk", &bsd]).output();
    }
}

impl TimedDrive for MacDrive {
    fn read_timed(&mut self, lba: u32, fua: bool) -> Result<TimedRead, String> {
        let mut buf = vec![0u8; 2048];
        match self.t() {
            Transport::Scsi(s) => {
                let t_end_ns = s.exec(&mmc::read12(lba, 1, fua), Some(&mut buf))?;
                Ok(TimedRead { t_end_ns })
            }
            Transport::Raw(f) => {
                use std::os::unix::fs::FileExt;
                f.read_exact_at(&mut buf, lba as u64 * 2048).map_err(|e| raw_read_failure(lba, e))?;
                Ok(TimedRead { t_end_ns: self.epoch.elapsed().as_nanos() as f64 })
            }
        }
    }

    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 2048]) -> Result<(), String> {
        match self.t() {
            Transport::Scsi(s) => s.exec(&mmc::read12(lba, 1, false), Some(&mut buf[..])).map(|_| ()),
            Transport::Raw(f) => {
                use std::os::unix::fs::FileExt;
                f.read_exact_at(buf, lba as u64 * 2048).map_err(|e| raw_read_failure(lba, e))
            }
        }
    }

    fn read_raw_sector(&mut self, lba: u32, buf: &mut [u8; 2352]) -> Result<(), String> {
        match self.t() {
            Transport::Scsi(s) => s.exec(&mmc::read_cd_raw(lba), Some(&mut buf[..])).map(|_| ()),
            Transport::Raw(_) => Err("这个通道读不了原始扇区".into()),
        }
    }

    fn capacity(&mut self) -> Result<u32, String> {
        match self.t() {
            Transport::Scsi(s) => {
                let mut b = [0u8; 8];
                s.exec(&mmc::read_capacity(), Some(&mut b))?;
                Ok(mmc::parse_capacity(&b))
            }
            Transport::Raw(f) => {
                let mut bytes: u64 = 0;
                let mut block: u32 = 0;
                // DKIOCGETBLOCKCOUNT and DKIOCGETBLOCKSIZE: file metadata reports 0 on a device.
                const COUNT: libc::c_ulong = 0x4008_6419;
                const SIZE: libc::c_ulong = 0x4004_6418;
                let rc = unsafe {
                    libc::ioctl(f.as_raw_fd(), COUNT, &mut bytes) | libc::ioctl(f.as_raw_fd(), SIZE, &mut block)
                };
                if rc != 0 {
                    return Err("读不到光盘容量".into());
                }
                Ok((bytes * block.max(512) as u64 / 2048) as u32)
            }
        }
    }

    fn supports_fua(&self) -> bool {
        matches!(self.t.as_ref(), Some(Transport::Scsi(_)))
    }

    fn set_read_speed(&mut self, kbps: u16) -> Result<(), String> {
        match self.t() {
            Transport::Scsi(s) => s.exec(&mmc::set_speed(kbps), None).map(|_| ()),
            Transport::Raw(_) => Ok(()),
        }
    }

    fn wake_cav(&mut self, target_kbps: u16, total_sectors: u32, cancel: &AtomicBool) -> Result<bool, String> {
        let Transport::Scsi(s) = self.t() else {
            return Ok(false);
        };
        super::wake_cav_sequence(target_kbps, total_sectors, false, cancel, |cdb, data_out, data| {
            !data_out && s.exec(cdb, data).is_ok()
        })
    }

    fn host_wait(&mut self, ns: u64) {
        std::thread::sleep(Duration::from_nanos(ns));
    }
}

/// Release the disc so exclusive access can succeed. Harmless on an unmounted disc.
fn unmount(bsd: &str) {
    let _ = Command::new("diskutil").args(["unmountDisk", bsd]).output();
}

/// The kernel's mount table. Cheap, and it never touches the drive.
fn mount_table() -> String {
    Command::new("mount").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Whether a volume of this disc is mounted, judged by the source the kernel lists for it
/// (`/dev/disk8s0 on /Volumes/UNTITLED`).
pub fn parse_mount(table: &str, bsd: &str) -> bool {
    table.lines().any(|l| {
        l.split_whitespace()
            .next()
            .and_then(|src| src.strip_prefix("/dev/"))
            .and_then(|src| src.strip_prefix(bsd))
            .is_some_and(|slice| slice.starts_with('s'))
    })
}

/// Whether `drutil status -xml` marks the disc itself blank, as `<blank/>` right after
/// `<mediaInfo>`: the same flag as the text output, without a word to translate. A
/// track's own `<blank/>` sits deeper and must not count.
pub fn xml_is_blank(xml: &str) -> bool {
    xml.split("<mediaInfo>").skip(1).any(|rest| rest.trim_start().starts_with("<blank/>"))
}

/// A CD's whole-disc node hands out 2352-byte raw sectors; its data track is slice 0.
fn raw_file(id: &str) -> Result<std::fs::File, String> {
    let track = format!("/dev/r{id}s0");
    let path = if std::path::Path::new(&track).exists() { track } else { format!("/dev/r{id}") };
    let f = std::fs::File::open(&path).map_err(|e| format!("{path} 打不开：{e}"))?;
    unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
    Ok(f)
}

pub fn open(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    if id.is_empty() {
        return Err("没有选择光驱".into());
    }
    // Unmounting takes the disc off the desktop, and only this app can put it back.
    let remount = parse_mount(&mount_table(), id).then(|| id.to_string());
    // The disc can be remounted, or the drive briefly held, between the two steps. This
    // deserves patience: the fallback below cannot bypass the drive's cache as well.
    let mut scsi_err = String::new();
    for attempt in 0..OPEN_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(OPEN_RETRY_WAIT);
        }
        unmount(id);
        match Scsi::open(Some(id)) {
            Ok(s) => {
                return Ok(Box::new(MacDrive {
                    t: Some(Transport::Scsi(s)),
                    epoch: Instant::now(),
                    remount: remount.clone(),
                }))
            }
            Err(e) => scsi_err = e,
        }
    }
    let f = raw_file(id).map_err(|e| format!("{scsi_err}；{e}"))?;
    Ok(Box::new(MacDrive { t: Some(Transport::Raw(f)), epoch: Instant::now(), remount }))
}

/// `diskutil` takes a mounted disc off the desktop first; `drutil` reaches a blank disc
/// and one left unmounted.
pub fn eject(id: &str) -> Result<(), String> {
    let by_diskutil = !id.is_empty() && Command::new("diskutil").args(["eject", id]).output().is_ok_and(|o| o.status.success());
    let by_drutil = || -> Result<bool, String> {
        let which = drutil_index(id)?.map(|n| n.to_string());
        let mut args = vec!["eject"];
        if let Some(n) = which.as_deref() {
            args.extend(["-drive", n]);
        }
        Ok(drutil(&args).is_some_and(|o| o.status.success()))
    };
    if by_diskutil || by_drutil()? {
        Ok(())
    } else if stuck() {
        Err(STUCK_MESSAGE.into())
    } else {
        Err("光驱没有弹出，可能有别的程序正在使用这张光盘".into())
    }
}

/// Read the disc without taking it away from the system: no unmount, no exclusive access.
/// What the app reads to tell a calibration disc from another must not stop the user from
/// ejecting it, and must not hold the drive the 2 s poll after a burn keeps asking.
pub fn open_reader(id: &str) -> Result<Box<dyn TimedDrive>, String> {
    if id.is_empty() {
        return Err("没有选择光驱".into());
    }
    Ok(Box::new(MacDrive { t: Some(Transport::Raw(raw_file(id)?)), epoch: Instant::now(), remount: None }))
}

/// Value after `key:` on any line of `drutil status` or `drutil info` output.
fn field(text: &str, key: &str) -> String {
    text.lines()
        .find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim_start_matches(':').trim().to_string()))
        // Columns share a line ("Type: DVD-R      Name: /dev/disk8"); two spaces end a value.
        .map(|v| v.split("  ").next().unwrap_or_default().to_string())
        .unwrap_or_default()
}

pub fn parse_speed_multiplier(s: &str) -> Option<u8> {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u8>().ok()
}

pub fn parse_burn_speeds_xml(xml: &str) -> (Vec<u8>, Option<u8>) {
    let mut speeds = Vec::new();
    let mut max_speed = None;

    if let Some(rest) = xml.split("maxSpeed=\"").nth(1) {
        if let Some(val_str) = rest.split('"').next() {
            if let Ok(v) = val_str.parse::<f32>() {
                let speed_int = v.round() as u8;
                // drutil gives kB/s here for a CD ("4233.6"): that is not a multiple.
                if speed_int > 0 && v <= 64.0 {
                    max_speed = Some(speed_int);
                }
            }
        }
    }

    for part in xml.split("<burnSpeed") {
        if let Some(attr) = part.split('>').next() {
            for key in &["dvdXFactor=\"", "cdXFactor=\"", "factor=\"", "speed=\""] {
                if let Some(rest) = attr.split(key).nth(1) {
                    if let Some(val_str) = rest.split('"').next() {
                        // A CD's factor reads "16x", a DVD's "4.0".
                        if let Ok(v) = val_str.trim_end_matches('x').parse::<f32>() {
                            let speed_int = v.round() as u8;
                            if speed_int > 0 && !speeds.contains(&speed_int) {
                                speeds.push(speed_int);
                            }
                        }
                    }
                }
            }
        }
    }
    speeds.sort_unstable();
    (speeds, max_speed)
}

pub fn parse_drutil(text: &str) -> Option<OpticalDriveInfo> {
    let lines: Vec<&str> = text.lines().collect();
    let header = lines.iter().position(|l| l.trim_start().starts_with("Vendor"))?;
    let row = lines.get(header + 1)?;
    let cols: Vec<&str> = row.split_whitespace().collect();
    if cols.len() < 2 {
        return None;
    }
    let vendor = cols[0].to_string();
    let revision = cols[cols.len() - 1].to_string();
    let product = cols[1..cols.len() - 1].join(" ");
    let media_type = field(text, "Type");
    let media_present = !media_type.is_empty() && !media_type.contains("No Media");
    // Device line reads "/dev/disk8" when a disc is in.
    let device = text
        .split_whitespace()
        .find_map(|w| w.strip_prefix("/dev/"))
        .map(str::to_string)
        .unwrap_or_default();
    // "Space Free: 00:00:00 blocks: 2295104 / 4.70GB / 4.38GiB"
    let blocks = |key: &str| -> u32 {
        text.lines()
            .find(|l| l.trim_start().starts_with(key))
            .and_then(|l| l.split("blocks:").nth(1)?.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    };
    let (free, used) = (blocks("Space Free"), blocks("Space Used"));
    // drutil reads READ DISC INFORMATION itself and reports the result on this line, where
    // "blank" means nothing was ever written. The block counts cannot stand in for it: a
    // formatted DVD-RW and an erased CD-RW report no free blocks and no used ones either,
    // and counting them said "written" for a disc with nothing on it.
    let writability = field(text, "Writability");
    let is_blank = if writability.is_empty() { used == 0 } else { writability.contains("blank") };
    // "Overwritable" is the whole formatted surface of a rewritable disc, where drutil
    // reports the written part as used and sometimes nothing free. A rewritable disc
    // that names none of the three gets its whole size in `decorate`.
    let total_sectors = free.max(used).max(blocks("Overwritable"));
    let max_speed_text = parse_speed_multiplier(&field(text, "Max Write"))
        .or_else(|| parse_speed_multiplier(&field(text, "Cur Write")));
    let (write_speeds, max_write_speed) = if media_present {
        derive_write_speeds(&media_type, is_blank, Vec::new(), max_speed_text)
    } else {
        (Vec::new(), 0)
    };

    Some(OpticalDriveInfo {
        id: device,
        key: String::new(),
        vendor,
        product,
        revision,
        media_present,
        media_type: if media_present { media_type } else { "None".into() },
        media_id: field(text, "Media ID"),
        total_sectors,
        is_blank,
        write_speeds,
        max_write_speed,
        supported: false,
        disc: Default::default(),
        rewritable: false,
        overwrite_id: None,
        probing: false,
        image_sectors: 0,
    })
}

/// drutil answers in well under a second. A disc the drive struggles to read takes several:
/// sampling one put it in `DriveReady` waiting on its own SCSI `TestUnitReady`. When the
/// system loses track of a drive (a held drive unplugged, say) it waits in the kernel for
/// good, and not even SIGKILL ends it.
const DRUTIL_TIMEOUT: Duration = Duration::from_secs(20);

/// A drutil that did not answer in time, when that was, and how long the drive is then left
/// alone. A drive retrying a bad sector answers nothing for minutes, and each new question
/// only joins the queue, so the next one waits, longer each time it is still busy.
struct Hung {
    child: Child,
    at: Instant,
    rest: Duration,
}
static HUNG: Mutex<Option<Hung>> = Mutex::new(None);
const FIRST_REST: Duration = Duration::from_secs(30);
const LONGEST_REST: Duration = Duration::from_secs(240);

/// One drutil at a time: a poll and a refresh both reach the drive through the same device,
/// and a second client waits on the first one's SCSI command.
static PROBE: Mutex<()> = Mutex::new(());

/// A parsed disc, with the registry key it was seen under. Asking drutil again costs the
/// drive a SCSI command, which a marginal disc answers slowly, so a disc stays cached for
/// a while: the poll then reads the cache instead of the drive.
struct Cached {
    key: String,
    info: OpticalDriveInfo,
    at: Instant,
    ttl: Duration,
}
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);
/// A drive that answered at once is asked again soon; one that took its time, rarely.
const FAST_TTL: Duration = Duration::from_secs(15);
const SLOW_TTL: Duration = Duration::from_secs(120);
const SLOW_ANSWER: Duration = Duration::from_secs(2);

pub const STUCK_MESSAGE: &str = "系统的光驱服务没有响应。重新插拔光驱，还不行就重启电脑";

/// Whether the system's optical drive service has stopped answering: a drutil killed for
/// taking too long is still there. A busy drive's drutil ends when killed; one waiting in the
/// kernel for a drive the system lost track of does not, and only a replug or restart helps.
pub fn stuck() -> bool {
    let mut held = HUNG.lock().unwrap_or_else(|e| e.into_inner());
    held.as_mut().is_some_and(|h| matches!(h.child.try_wait(), Ok(None)))
}

/// Whether the drive is being left alone after not answering: it is busy with the disc.
pub fn busy() -> bool {
    HUNG.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|h| h.at.elapsed() < h.rest)
}

fn drutil(args: &[&str]) -> Option<Output> {
    ask("drutil", args)
}

/// Runs a tool that asks the drives something, giving up after `DRUTIL_TIMEOUT`. Its output is a
/// few kB, well inside what the pipe holds, so waiting for exit before reading cannot deadlock.
fn ask(tool: &str, args: &[&str]) -> Option<Output> {
    if busy() || stuck() {
        return None;
    }
    let mut child = Command::new(tool).args(args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                // It answered, so the drive is free again.
                *HUNG.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return child.wait_with_output().ok();
            }
            Ok(None) if began.elapsed() < DRUTIL_TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let mut held = HUNG.lock().unwrap_or_else(|e| e.into_inner());
                let rest = held.as_ref().map_or(FIRST_REST, |h| (h.rest * 2).min(LONGEST_REST));
                *held = Some(Hung { child, at: Instant::now(), rest });
                return None;
            }
        }
    }
}

/// One `IODVDMedia` or `IOCDMedia` entry parsed from `ioreg -w 0 -c <class> -r -d 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryMedia {
    /// Device name without the trailing `" Media"` suffix (e.g. `"HL-DT-ST DVDRAM GUD1N"`).
    pub name: String,
    /// `"BSD Name"` (e.g. `"disk4"`), empty until the BSD client attaches.
    pub bsd_name: String,
    /// `"Type"` (e.g. `"DVD+RW"`, `"DVD-R"`, `"CD-R"`).
    pub media_type: String,
    /// `"Size"` in bytes, 0 if absent.
    pub size: u64,
    /// True while IOKit is still probing the media: missing `"BSD Name"`, `busy N` with
    /// `N > 0`, or `!matched`.
    pub probing: bool,
}

/// Parse `ioreg -w 0 -c IODVDMedia|IOCDMedia -r -d 1` output into entries.
pub fn parse_ioreg_media(text: &str) -> Vec<RegistryMedia> {
    let mut entries = Vec::new();
    let mut cur: Option<(RegistryMedia, bool)> = None;
    let finish = |item: Option<(RegistryMedia, bool)>, out: &mut Vec<RegistryMedia>| {
        if let Some((mut m, busy_or_unmatched)) = item {
            m.probing = busy_or_unmatched;
            out.push(m);
        }
    };
    for line in text.lines() {
        if let Some(after) = line.split_once("+-o ").map(|(_, r)| r) {
            finish(cur.take(), &mut entries);
            let (raw_name, meta) = after.split_once('<').unwrap_or((after, ""));
            let name = raw_name.trim().strip_suffix(" Media").unwrap_or(raw_name.trim()).trim().to_string();
            let meta = meta.trim_end_matches('>');
            // Only matching still running counts. A plain `busy` count also rises while a
            // mounted disc is read, and a blank disc has no BSD name for good: neither is a
            // probe, and taking them for one would block a burn.
            let busy_or_unmatched = meta.split(',').map(str::trim).any(|tok| tok == "!matched");
            cur = Some((
                RegistryMedia { name, bsd_name: String::new(), media_type: String::new(), size: 0, probing: false },
                busy_or_unmatched,
            ));
        } else if let Some((ref mut m, _)) = cur {
            if let Some((k, v)) = line.trim().split_once(" = ") {
                let val = v.trim().trim_matches('"');
                match k {
                    "\"BSD Name\"" => m.bsd_name = val.to_string(),
                    "\"Type\"" => m.media_type = val.to_string(),
                    "\"Size\"" => m.size = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
    }
    finish(cur, &mut entries);
    entries
}

/// Discs the kernel has registered, read from the IOKit registry. Unlike drutil this asks
/// the drive nothing, so a disc it struggles to read is not poked.
fn registry_media() -> Vec<RegistryMedia> {
    let mut all = Vec::new();
    for class in ["IODVDMedia", "IOCDMedia"] {
        if let Ok(out) = Command::new("ioreg")
            .args(["-w", "0", "-c", class, "-r", "-d", "1"])
            .stderr(Stdio::null())
            .output()
        {
            all.extend(parse_ioreg_media(&String::from_utf8_lossy(&out.stdout)));
        }
    }
    all
}

/// Cache key for a single ready (non-probing) disc. Empty while probing or with multiple
/// discs, so the caller asks again until settled.
fn registry_media_key(media: &[RegistryMedia]) -> String {
    if media.len() != 1 || media[0].probing || media[0].bsd_name.is_empty() {
        return String::new();
    }
    format!("{}/{}", media[0].bsd_name, media[0].size)
}

fn split_media_name(name: &str) -> (String, String) {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => (String::new(), String::new()),
        [only] => (String::new(), (*only).to_string()),
        [vendor, rest @ ..] => ((*vendor).to_string(), rest.join(" ")),
    }
}

/// Overlay probing media from `ioreg` onto `drutil`'s drive list. While the kernel is
/// probing an inserted disc, `drutil status` answers "No Media Inserted" (or times out);
/// this reports the drive with `media_present: true`, the media type from `ioreg`, and
/// `probing: true` so the UI tells the user the system is reading the disc.
pub fn apply_probing(mut drives: Vec<OpticalDriveInfo>, media: &[RegistryMedia]) -> Vec<OpticalDriveInfo> {
    for pm in media.iter().filter(|m| m.probing) {
        let mtype = if pm.media_type.is_empty() { "DVD".to_string() } else { pm.media_type.clone() };
        let sectors = (pm.size / 2048) as u32;
        let idx = if !pm.bsd_name.is_empty() {
            drives.iter().position(|d| d.id == pm.bsd_name && !d.media_present)
        } else {
            None
        }
        .or_else(|| {
            drives.iter().position(|d| !d.media_present && !d.product.is_empty() && pm.name.contains(&d.product))
        })
        .or_else(|| drives.iter().position(|d| !d.media_present));
        if let Some(i) = idx {
            let d = &mut drives[i];
            if !pm.bsd_name.is_empty() {
                d.id = pm.bsd_name.clone();
            }
            d.media_present = true;
            d.media_type = mtype;
            if sectors > 0 {
                d.total_sectors = sectors;
            }
            d.is_blank = false;
            d.write_speeds.clear();
            d.max_write_speed = 0;
            d.probing = true;
        } else {
            let (vendor, product) = split_media_name(&pm.name);
            drives.push(OpticalDriveInfo {
                id: pm.bsd_name.clone(),
                key: String::new(),
                vendor,
                product,
                revision: String::new(),
                media_present: true,
                media_type: mtype,
                media_id: String::new(),
                total_sectors: sectors,
                is_blank: false,
                write_speeds: Vec::new(),
                max_write_speed: 0,
                supported: false,
                disc: Default::default(),
                rewritable: false,
                overwrite_id: None,
                probing: true,
                image_sectors: 0,
            });
        }
    }
    drives
}

/// The XML status of the disc `text` describes. The app asks every few seconds, and for a
/// rewritable disc each ask makes the drive look at the disc again; the same disc answers the
/// same, so the second command is only run when the first one's answer has changed.
/// `which` is the drive's place in drutil's list, None for the only drive.
fn status_xml(text: &str, which: Option<usize>) -> Option<String> {
    static LAST: Mutex<Vec<(Option<usize>, String, String)>> = Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, xml)) = last.iter().find(|(w, seen, _)| *w == which && seen == text) {
        return Some(xml.clone());
    }
    let xml = String::from_utf8_lossy(&drutil_status(which, &["-xml"])?.stdout).into_owned();
    last.retain(|(w, _, _)| *w != which);
    last.push((which, text.to_string(), xml.clone()));
    Some(xml)
}

/// `drutil status` of one drive.
fn drutil_status(which: Option<usize>, extra: &[&str]) -> Option<Output> {
    let n = which.map(|n| n.to_string());
    let mut args = vec!["status"];
    if let Some(n) = n.as_deref() {
        args.extend(["-drive", n]);
    }
    args.extend(extra);
    drutil(&args)
}

/// A drive as the IOKit registry has it, whether or not it holds a disc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Burner {
    /// Vendor and product, one space between words.
    pub name: String,
    /// Its registry path. It follows the port the drive is plugged into, so it stays the same as
    /// discs come and go and tells two drives of one model apart.
    pub path: String,
}

fn one_spaced(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every drive attached. Asks the drives nothing.
fn attached() -> Vec<Burner> {
    let mut buf = vec![0u8; 16 * 1024];
    unsafe { ds_list(buf.as_mut_ptr().cast(), buf.len()) };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
    let mut all: Vec<Burner> = Vec::new();
    for l in String::from_utf8_lossy(&buf[..end]).lines() {
        let mut f = l.split('\t');
        let path = f.next().unwrap_or_default().to_string();
        if !path.is_empty() && !all.iter().any(|b| b.path == path) {
            all.push(Burner { name: one_spaced(&f.collect::<Vec<_>>().join(" ")), path });
        }
    }
    all
}

/// The registry path of the drive holding the disc `bsd`.
fn path_of_disc(bsd: &str) -> Option<String> {
    let name = CString::new(bsd).ok()?;
    let mut buf = vec![0u8; 2048];
    if unsafe { ds_path(name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0)?;
    String::from_utf8(buf[..end].to_vec()).ok()
}

/// Parse `hdiutil burn -list`: each drive's name, then its registry path on a line of its own.
/// The drives come in the order drutil numbers them.
pub fn parse_burners(text: &str) -> Vec<Burner> {
    let mut name = String::new();
    let mut all = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        match l.trim() {
            path if path.starts_with("IOService:") => all.push(Burner { name: std::mem::take(&mut name), path: path.to_string() }),
            other => name = one_spaced(other.rsplit_once(" via ").map_or(other, |(n, _)| n)),
        }
    }
    all
}

/// The registry path of each drive in `found`, drutil's drives in its order. A disc the registry
/// knows says which drive it is in; the rest go by drutil's order, and then by name. Empty where
/// nothing fits.
pub fn match_burners(found: &[OpticalDriveInfo], burners: &[Burner], by_disc: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut paths: Vec<String> = found.iter().map(|d| if d.id.is_empty() { None } else { by_disc(&d.id) }.unwrap_or_default()).collect();
    let name = |d: &OpticalDriveInfo| one_spaced(&format!("{} {}", d.vendor, d.product));
    for in_order in [true, false] {
        for (i, d) in found.iter().enumerate() {
            if !paths[i].is_empty() {
                continue;
            }
            let fits = |k: usize, b: &Burner| b.name == name(d) && !paths.contains(&b.path) && (!in_order || k == i);
            if let Some((_, b)) = burners.iter().enumerate().find(|(k, b)| fits(*k, b)) {
                paths[i] = b.path.clone();
            }
        }
    }
    paths
}

/// The drives as last asked, when there is more than one.
struct Several {
    /// The drives and the discs in them; empty while a disc is still being read.
    seen: String,
    drives: Vec<OpticalDriveInfo>,
    /// Each drive's registry path, in drutil's order.
    order: Vec<String>,
    at: Instant,
    ttl: Duration,
}
static SEVERAL: Mutex<Option<Several>> = Mutex::new(None);

/// What tells one set of drives and discs from another. Empty while a disc has no name yet.
fn several_key(drives: &[Burner], media: &[RegistryMedia]) -> String {
    if media.iter().any(|m| m.probing || m.bsd_name.is_empty()) {
        return String::new();
    }
    let discs = media.iter().map(|m| format!("{}/{}", m.bsd_name, m.size));
    drives.iter().map(|b| b.path.clone()).chain(discs).collect::<Vec<_>>().join("\n")
}

/// `list` for more than one drive: each is asked by its number.
fn list_several(attached: &[Burner], media: Vec<RegistryMedia>, force: bool) -> Vec<OpticalDriveInfo> {
    let seen = several_key(attached, &media);
    let known = |stale: bool| {
        let held = SEVERAL.lock().unwrap_or_else(|e| e.into_inner());
        held.as_ref().filter(|s| !seen.is_empty() && s.seen == seen && (stale || s.at.elapsed() <= s.ttl)).map(|s| s.drives.clone())
    };
    if let Some(v) = known(false).filter(|_| !force) {
        return v;
    }
    let _one = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = known(false).filter(|_| !force) {
        return v;
    }
    if busy() {
        if let Some(v) = known(true) {
            return v;
        }
    }
    let began = Instant::now();
    let burners = ask("hdiutil", &["burn", "-list"]).map(|o| parse_burners(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default();
    let mut found = Vec::new();
    for n in 1..=attached.len() {
        // One that does not answer would shift the rest off their numbers.
        let Some(d) = probe(Some(n)) else { break };
        found.push(d);
    }
    let order = match_burners(&found, &burners, path_of_disc);
    for (d, path) in found.iter_mut().zip(&order) {
        d.key = path.clone();
    }
    // A disc the registry has and no drive reported is still being read.
    let reading: Vec<RegistryMedia> = media
        .into_iter()
        .map(|m| RegistryMedia { probing: m.probing || (!m.bsd_name.is_empty() && !found.iter().any(|d| d.id == m.bsd_name)), ..m })
        .collect();
    let settled = !seen.is_empty() && found.len() == attached.len() && !reading.iter().any(|m| m.probing);
    let mut v = apply_probing(found, &reading);
    for d in v.iter_mut().filter(|d| d.key.is_empty() && !d.id.is_empty()) {
        d.key = path_of_disc(&d.id).unwrap_or_default();
    }
    let ttl = if began.elapsed() > SLOW_ANSWER * attached.len() as u32 { SLOW_TTL } else { FAST_TTL };
    let seen = if settled { seen } else { String::new() };
    *SEVERAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Several { seen, drives: v.clone(), order, at: Instant::now(), ttl });
    v
}

/// The registry path of the drive holding disc `id`, for a tool that has to be told which of
/// several drives to use. None with one drive, where there is nothing to tell apart.
pub fn burner_path(id: &str) -> Result<Option<String>, String> {
    if attached().len() < 2 {
        return Ok(None);
    }
    let held = SEVERAL.lock().unwrap_or_else(|e| e.into_inner());
    // Better no burn than one in a drive nobody chose.
    let path = held.as_ref().and_then(|s| s.drives.iter().find(|d| !id.is_empty() && d.id == id)).map(|d| d.key.clone());
    path.filter(|p| p.starts_with("IOService:")).map(Some).ok_or_else(|| format!("接了多台光驱，但无法确定 {id} 在哪一台里。请只保留要用的光驱再试"))
}

/// drutil's number for the drive holding disc `id`; None with one drive.
fn drutil_index(id: &str) -> Result<Option<usize>, String> {
    let Some(path) = burner_path(id)? else { return Ok(None) };
    let held = SEVERAL.lock().unwrap_or_else(|e| e.into_inner());
    let at = held.as_ref().and_then(|s| s.order.iter().position(|p| *p == path));
    at.map(|i| Some(i + 1)).ok_or_else(|| format!("找不到光驱 {id}"))
}

/// Lists the drives. `force` asks the drive about the disc even when it is the one already
/// known: only a user's own refresh or the end of a job is worth that.
pub fn list(force: bool) -> Vec<OpticalDriveInfo> {
    let media = registry_media();
    let attached = attached();
    if attached.len() > 1 {
        return list_several(&attached, media, force);
    }
    let mut v = list_one(media, force);
    if let [only] = attached.as_slice() {
        for d in &mut v {
            d.key = only.path.clone();
        }
    }
    v
}

fn list_one(media: Vec<RegistryMedia>, force: bool) -> Vec<OpticalDriveInfo> {
    let key = registry_media_key(&media);
    if !key.is_empty() && !force {
        if let Some(c) = cached(&key) {
            return vec![c];
        }
    }
    let _one = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    // Another thread may have just done this while this one waited.
    if !key.is_empty() && !force {
        if let Some(c) = cached(&key) {
            return vec![c];
        }
    }
    // A drive left alone after not answering still holds the disc it held: say that, rather
    // than nothing, until it can be asked again.
    if busy() && !key.is_empty() {
        if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|c| c.key == key) {
            return vec![c.info.clone()];
        }
    }
    let began = Instant::now();
    let found: Vec<OpticalDriveInfo> = probe(None).into_iter().collect();
    // The registry has a disc but drutil saw none, or did not answer: the system is still
    // reading it (the filesystem probes come after the kernel has matched the disc, and they
    // wait on the same drive). Show the disc as being read rather than no drive at all.
    let reading: Vec<RegistryMedia> = if found.iter().any(|d| d.media_present) {
        media
    } else {
        media.into_iter().map(|m| RegistryMedia { probing: true, ..m }).collect()
    };
    let v = apply_probing(found, &reading);
    let took = began.elapsed();
    if !key.is_empty() {
        // The registry has a disc, so an answer without one is the drive still settling
        // (right after a session it lists itself discless for a few seconds): ask again next time.
        if let Some(d) = v.first().filter(|d| d.media_present && !d.probing) {
            let ttl = if took > SLOW_ANSWER { SLOW_TTL } else { FAST_TTL };
            *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Cached { key, info: d.clone(), at: Instant::now(), ttl });
        }
    }
    v
}

/// The cached disc for `key`, while it is still fresh.
fn cached(key: &str) -> Option<OpticalDriveInfo> {
    let mut held = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let c = held.as_ref()?;
    if c.key != key {
        *held = None;
        return None;
    }
    // Kept once stale: a drive resting after not answering is shown with it.
    if c.at.elapsed() > c.ttl {
        return None;
    }
    Some(c.info.clone())
}

/// Asks a drive about itself and its disc: `which` is its number in drutil's list, None for the only one.
fn probe(which: Option<usize>) -> Option<OpticalDriveInfo> {
    let out = drutil_status(which, &[])?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut drive = parse_drutil(&text);
    let reported_max = parse_speed_multiplier(&field(&text, "Max Write")).or_else(|| parse_speed_multiplier(&field(&text, "Cur Write")));
    if let Some(ref mut d) = drive {
        if d.media_present && (d.is_blank || is_rewritable(&d.media_type)) {
            if let Some(xml) = status_xml(&text, which) {
                let (xml_speeds, xml_max) = parse_burn_speeds_xml(&xml);
                // The framework's own flag, in case the text it printed was in another
                // language than the one this parser reads.
                d.is_blank |= xml_is_blank(&xml);
                let (speeds, max_speed) = derive_write_speeds(
                    &d.media_type,
                    d.is_blank,
                    xml_speeds,
                    // Not d.max_write_speed: that may be the low guess made when nothing was reported.
                    xml_max.or(reported_max),
                );
                if !speeds.is_empty() {
                    d.write_speeds = speeds;
                    d.max_write_speed = max_speed;
                }
            }
        }
    }
    drive
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_empty_drive() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: No Media Inserted\n";
        let d = parse_drutil(t).unwrap();
        assert_eq!((d.vendor.as_str(), d.product.as_str(), d.revision.as_str()), ("HL-DT-ST", "DVDRAM GUD1N", "1.01"));
        assert!(!d.media_present);
        assert_eq!(d.media_type, "None");
        assert!(d.write_speeds.is_empty());
        assert_eq!(d.max_write_speed, 0);
    }

    #[test]
    fn parses_blank_disc() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: DVD-R                Name: /dev/disk8\n       Sessions: 0                  Tracks: 0 \n   Overwritable:   00:00:00         blocks:        0 /   0.00MB /   0.00MiB\n     Space Free:  510:00:44         blocks:  2295104 /   4.70GB /   4.38GiB\n     Space Used:   00:00:00         blocks:        0 /   0.00MB /   0.00MiB\n    Writability: appendable, blank, overwritable\n";
        let d = parse_drutil(t).unwrap();
        assert_eq!(d.id, "disk8");
        assert_eq!(d.media_type, "DVD-R");
        assert_eq!(d.total_sectors, 2_295_104);
        assert!(d.is_blank && d.media_present);
        // Nothing reported the speed, so it must not be assumed fast.
        assert_eq!(d.max_write_speed, 4);
        assert_eq!(d.write_speeds, vec![2, 4]);
    }

    #[test]
    fn parses_disc_with_max_speed() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: DVD-R                Name: /dev/disk8\n      Cur Write: 8x DVD           Sessions: 0 \n      Max Write: 8x DVD             Tracks: 0 \n     Space Free:  510:00:44         blocks:  2295104 /   4.70GB /   4.38GiB\n     Space Used:   00:00:00         blocks:        0 /   0.00MB /   0.00MiB\n    Writability: appendable, blank, overwritable\n";
        let d = parse_drutil(t).unwrap();
        assert_eq!(d.max_write_speed, 8);
        assert_eq!(d.write_speeds, vec![2, 4, 6, 8]);
    }

    #[test]
    fn parses_xml_burn_speed_list() {
        let xml = r#"
        <deviceStatus>
            <writeSpeed maxSpeed="8" currentSpeed="8"/>
            <mediaInfo>
                <mediaType value="DVD-R"/>
                <burnSpeedList>
                    <burnSpeed dvdXFactor="2.0"/>
                    <burnSpeed dvdXFactor="4.0"/>
                    <burnSpeed dvdXFactor="8.0"/>
                </burnSpeedList>
            </mediaInfo>
        </deviceStatus>
        "#;
        let (speeds, max_speed) = parse_burn_speeds_xml(xml);
        assert_eq!(speeds, vec![2, 4, 8]);
        assert_eq!(max_speed, Some(8));
    }

    /// What drutil printed for a blank CD-R in the GUD1N.
    #[test]
    fn parses_cd_burn_speeds() {
        let xml = r#"<writeSpeed maxSpeed="4233.6" currentSpeed="4233.6"/>
            <burnSpeedList>
                <burnSpeed value="1764" cdXFactor="10x"/>
                <burnSpeed value="2822" cdXFactor="16x"/>
                <burnSpeed value="4233" cdXFactor="24x"/>
            </burnSpeedList>"#;
        assert_eq!(parse_burn_speeds_xml(xml), (vec![10, 16, 24], None));
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: CD-R                 Name: /dev/disk9\n   Write Speeds: 10x, 16x, 24x\n   Overwritable:   79:57:68         blocks:   359843 / 736.96MB / 702.82MiB\n     Space Free:   79:57:68         blocks:   359843 / 736.96MB / 702.82MiB\n     Space Used:   00:00:00         blocks:        0 /   0.00MB /   0.00MiB\n    Writability: appendable, blank, overwritable\n";
        let d = parse_drutil(t).unwrap();
        assert_eq!((d.media_type.as_str(), d.total_sectors, d.is_blank), ("CD-R", 359_843, true));
    }

    /// What drutil prints for a DVD+RW that has been burned before: the written part is
    /// used, nothing is free, and only "Overwritable" still describes the whole disc.
    #[test]
    fn sizes_a_used_dvd_plus_rw_to_the_disc_not_to_its_data() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: DVD+RW               Name: /dev/disk8\n       Sessions: 1                  Tracks: 1 \n   Overwritable:  510:00:44         blocks:  2295104 /   4.70GB /   4.38GiB\n     Space Free:    0:00:00         blocks:        0 /   0.00MB /   0.00MiB\n     Space Used:  445:12:00         blocks:  2000000 /   4.10GB /   3.81GiB\n    Writability: overwritable\n";
        let d = parse_drutil(t).unwrap();
        assert_eq!((d.media_type.as_str(), d.is_blank), ("DVD+RW", false));
        assert_eq!(d.total_sectors, 2_295_104);
        // A rewritable disc is offered the slow end, not nothing.
        if crate::drive::erases_before_burn() {
            assert_eq!((d.write_speeds.clone(), d.max_write_speed), (vec![2, 4], 4));
        }
    }

    /// A formatted, never-written DVD-RW: drutil reports no free blocks and no used ones,
    /// and the disc still holds nothing. The block counts said this fresh disc was written.
    #[test]
    fn a_formatted_blank_dvd_rw_is_blank() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: DVD-RW               Name: /dev/disk8\n       Sessions: 0                  Tracks: 0 \n   Overwritable:  510:00:44         blocks:  2295104 /   4.70GB /   4.38GiB\n     Space Free:    0:00:00         blocks:        0 /   0.00MB /   0.00MiB\n     Space Used:    0:00:00         blocks:        0 /   0.00MB /   0.00MiB\n    Writability: overwritable, blank\n";
        let d = parse_drutil(t).unwrap();
        assert!(d.is_blank);
        assert_eq!(d.total_sectors, 2_295_104);
    }

    /// A disc with something on it never carries the blank flag.
    #[test]
    fn a_written_disc_is_not_blank() {
        let t = " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: DVD-R                Name: /dev/disk8\n       Sessions: 1                  Tracks: 1 \n     Space Free:  421:00:00         blocks:  1900000 /   3.90GB /   3.63GiB\n     Space Used:   89:00:44         blocks:   395104 / 772.47MB / 736.64MiB\n    Writability: appendable\n";
        let d = parse_drutil(t).unwrap();
        assert!(!d.is_blank);
    }

    /// The XML marks the disc, not a track on it: a written disc has a `<blank/>` inside
    /// its trackinfo and must still read as written.
    #[test]
    fn the_xml_blank_flag_is_the_disc_not_a_track() {
        let blank = "<mediaInfo>\n<blank/>\n<usedSpace msf=\"00:00:00\"/>\n</mediaInfo>";
        assert!(xml_is_blank(blank));
        let written = "<mediaInfo>\n<usedSpace msf=\"01:00:00\"/>\n<trackInfoList><trackinfo><blank/></trackinfo></trackInfoList>\n</mediaInfo>";
        assert!(!xml_is_blank(written));
        assert!(!xml_is_blank("<statusdoc/>"));
    }

    /// The mount table says which disc the desktop has, and so which one an unmount is
    /// taking away from the user.
    #[test]
    fn the_mount_table_names_the_discs_on_the_desktop() {
        let t = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n/dev/disk8s0 on /Volumes/UNTITLED (cd9660, local, nodev, nosuid, read-only, noowners)\n";
        assert!(parse_mount(t, "disk8"));
        assert!(!parse_mount(t, "disk4"));
        assert!(!parse_mount(t, "disk80"));
        assert!(!parse_mount("", "disk8"));
    }

    #[test]
    fn parses_ioreg_ready_and_probing_media() {
        // Real ioreg format for a settled disc: `busy 0 (630037 ms)` must not count as busy.
        let ready = r#"
+-o HL-DT-ST DVDRAM GUD1N Media  <class IODVDMedia, id 0x100084161, registered, matched, active, busy 0 (630037 ms), retain 13>
    {
      "Size" = 4700372992
      "BSD Name" = "disk4"
      "Type" = "DVD+RW"
    }
"#;
        let entries = parse_ioreg_media(ready);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "HL-DT-ST DVDRAM GUD1N");
        assert_eq!(entries[0].bsd_name, "disk4");
        assert_eq!(entries[0].media_type, "DVD+RW");
        assert_eq!(entries[0].size, 4_700_372_992);
        assert!(!entries[0].probing);
        assert_eq!(registry_media_key(&entries), "disk4/4700372992");

        // While IOKit is still probing: busy > 0, !matched, and no BSD Name yet.
        let probing_unmatched = r#"
+-o HL-DT-ST DVDRAM GUD1N Media  <class IODVDMedia, id 0x100084161, registered, !matched, active, busy 1 (120000 ms), retain 11>
    {
      "Size" = 4700372992
      "Type" = "DVD+RW"
    }
"#;
        let entries = parse_ioreg_media(probing_unmatched);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].probing);
        assert!(entries[0].bsd_name.is_empty());
        assert_eq!(entries[0].media_type, "DVD+RW");
        assert!(registry_media_key(&entries).is_empty());

        // Matched and attached, merely busy reading: not a probe.
        let probing_busy = r#"
+-o HL-DT-ST DVDRAM GUD1N Media  <class IOCDMedia, id 0x100084162, registered, matched, active, busy 2 (500 ms), retain 11>
    {
      "BSD Name" = "disk5"
      "Type" = "CD-R"
    }
"#;
        let entries = parse_ioreg_media(probing_busy);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].probing);
        assert_eq!(entries[0].media_type, "CD-R");

        // Matched with no BSD Name (a blank disc): not a probe, or burning would be blocked.
        let no_bsd = r#"
+-o HL-DT-ST DVDRAM GUD1N Media  <class IODVDMedia, id 0x100084163, registered, matched, active, busy 0 (10 ms), retain 9>
    {
      "Type" = "DVD-R"
    }
"#;
        let entries = parse_ioreg_media(no_bsd);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].probing);
        assert_eq!(entries[0].media_type, "DVD-R");
    }

    #[test]
    fn apply_probing_overlays_no_media_drive_and_synthesizes_when_drutil_empty() {
        let probing_media = parse_ioreg_media(
            r#"
+-o HL-DT-ST DVDRAM GUD1N Media  <class IODVDMedia, id 0x100084161, registered, !matched, active, busy 1 (630037 ms), retain 11>
    {
      "Size" = 4700372992
      "Type" = "DVD+RW"
    }
"#,
        );
        // Case 1: drutil answered "No Media Inserted".
        let empty = parse_drutil(
            " Vendor   Product           Rev \n HL-DT-ST DVDRAM GUD1N      1.01\n\n           Type: No Media Inserted\n",
        )
        .unwrap();
        let patched = apply_probing(vec![empty], &probing_media);
        assert_eq!(patched.len(), 1);
        assert!(patched[0].media_present);
        assert!(patched[0].probing);
        assert_eq!(patched[0].media_type, "DVD+RW");
        assert_eq!(patched[0].vendor, "HL-DT-ST");
        assert_eq!(patched[0].product, "DVDRAM GUD1N");
        assert_eq!(patched[0].total_sectors, 2_295_104);

        // Case 2: drutil timed out / returned nothing; synthesize drive from ioreg.
        let synth = apply_probing(Vec::new(), &probing_media);
        assert_eq!(synth.len(), 1);
        assert!(synth[0].media_present);
        assert!(synth[0].probing);
        assert_eq!(synth[0].media_type, "DVD+RW");
        assert_eq!(synth[0].vendor, "HL-DT-ST");
        assert_eq!(synth[0].product, "DVDRAM GUD1N");
    }

    /// `hdiutil burn -list` as macOS 27 prints it for the GUD1N, and a second drive after it.
    #[test]
    fn the_burner_list_names_each_drive_and_its_path() {
        let t = "HL-DT-ST DVDRAM GUD1N via USB (DRDeviceSupportLevelUnsupported)\n\tIOService:/a/USB2.0 Hub@1/IODVDServices\t\nPIONEER BD-RW   BDR-XD07 via USB (DRDeviceSupportLevelUnsupported)\n\tIOService:/b/IOBDServices\t\n";
        let b = parse_burners(t);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].name.as_str(), b[0].path.as_str()), ("HL-DT-ST DVDRAM GUD1N", "IOService:/a/USB2.0 Hub@1/IODVDServices"));
        assert_eq!((b[1].name.as_str(), b[1].path.as_str()), ("PIONEER BD-RW BDR-XD07", "IOService:/b/IOBDServices"));
        assert!(parse_burners("").is_empty());
    }

    /// Two drives keep their own identity through a swap of discs, two of one model included.
    #[test]
    fn each_drive_keeps_its_path_whatever_disc_is_in_it() {
        let drive = |product: &str, id: &str| OpticalDriveInfo { id: id.into(), vendor: "HL-DT-ST".into(), product: product.into(), ..Default::default() };
        let burner = |product: &str, path: &str| Burner { name: format!("HL-DT-ST {product}"), path: path.into() };
        let nothing = |_: &str| None;

        // Different models are told apart by name even in another order.
        let burners = [burner("A", "pa"), burner("B", "pb")];
        assert_eq!(match_burners(&[drive("B", ""), drive("A", "")], &burners, nothing), ["pb", "pa"]);

        // One model twice: by drutil's order, unless the disc itself says otherwise.
        let twins = [burner("A", "p1"), burner("A", "p2")];
        assert_eq!(match_burners(&[drive("A", ""), drive("A", "disk9")], &twins, nothing), ["p1", "p2"]);
        let disc = |id: &str| (id == "disk9").then(|| "p1".to_string());
        assert_eq!(match_burners(&[drive("A", ""), drive("A", "disk9")], &twins, disc), ["p2", "p1"]);

        // A drive nobody lists is left without one rather than given another's.
        assert_eq!(match_burners(&[drive("C", "")], &twins, nothing), [""]);
    }

    #[test]
    fn exclusive_inquiry_on_real_drive_when_requested() {
        if std::env::var("DISC_HW").is_err() {
            return;
        }
        let mut s = Scsi::open(None).expect("open");
        let mut b = [0u8; 96];
        s.exec(&[0x12, 0, 0, 0, 96, 0], Some(&mut b)).expect("inquiry");
        let id = String::from_utf8_lossy(&b[8..32]).to_string();
        eprintln!("INQUIRY: {id}");
        assert!(id.contains("GUD1N"), "{id}");
    }
}
