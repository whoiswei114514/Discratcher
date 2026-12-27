//! Carving grey into the data layer: sampling along the spiral, servo-safe dithering, where a
//! CD's bytes land, and writing the image file.

use crate::ecma130;
use crate::ecma267::*;
use crate::spiral::Spiral;
use memmap2::MmapMut;
use rayon::prelude::*;
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Luma is re-sampled every this many bytes, about 76 channel bits or 10 µm of track.
/// Source pixels are far larger, so sampling each byte would only burn time.
const SAMPLE_EVERY_BYTES: usize = 4;
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub servo_safe: bool,
    /// Luma floor in 0..=255, only used when `servo_safe` is set.
    pub min_luma: f32,
}

impl Tone {
    pub fn from_duty(servo_safe: bool, duty: f64) -> Self {
        let duty = duty.clamp(0.50, 0.85);
        Self { servo_safe, min_luma: (255.0 * (1.0 - duty)).round() as f32 }
    }
}

/// Low-discrepancy start phase, so neighbouring blocks do not line their dither up
/// into radial streaks. Deterministic, which keeps builds reproducible.
#[inline]
pub(crate) fn block_phase(block: u32) -> f32 {
    let f = (block as f64 * 0.618_033_988_749_894_9).fract();
    (f - 0.5) as f32
}

/// Walk one sector's bytes in runs of `SAMPLE_EVERY_BYTES`, handing `f` each run's index and
/// where on the disc it lies, as a share of the diameter from the centre (see `artwork`).
#[inline]
pub(crate) fn for_each_sample(spiral: &Spiral, lba: u32, mut f: impl FnMut(usize, f64, f64)) {
    let bits = SECTOR_CHANNEL_BITS as f64;
    let half_step = 0.5 / SECTOR_BYTES as f64;
    let (r0, th0) = spiral.locate((lba as f64 + half_step) * bits);
    let (r1, th1) = spiral.locate((lba as f64 + 1.0 - half_step) * bits);
    let chunks = SECTOR_BYTES / SAMPLE_EVERY_BYTES;
    let (dr, dth) = ((r1 - r0) / (chunks - 1) as f64, (th1 - th0) / (chunks - 1) as f64);
    let ro2 = 2.0 * spiral.params.ro;
    // Phasor stepping: the angle moves a fraction of a radian per sector, and this loop
    // runs billions of times on a full disc, so no sin/cos per sample.
    let (mut s, mut c) = th0.sin_cos();
    let (ds, dc) = dth.sin_cos();
    for i in 0..chunks {
        let r = r0 + i as f64 * dr;
        f(i, r * c / ro2, r * s / ro2);
        let (ns, nc) = (s * dc + c * ds, c * dc - s * ds);
        s = ns;
        c = nc;
    }
}

/// Write `grey` (0 ..= 255) as dark and light bytes into one run, dithered.
/// `acc` carries the error diffusion along the track.
#[inline]
pub(crate) fn tone_run(tone: Tone, grey: f32, acc: &mut f32, run: &mut [u8]) {
    if tone.servo_safe {
        let p = grey.max(tone.min_luma) / 255.0;
        for b in run {
            *acc += p;
            let white = *acc >= 0.5;
            if white {
                *acc -= 1.0;
            }
            *b = if white { LIGHT_BYTE } else { DARK_BYTE };
        }
    } else {
        run.fill(if grey >= 128.0 { LIGHT_BYTE } else { DARK_BYTE });
    }
}

/// The bytes of the `i`th run of a sector.
#[inline]
pub(crate) fn run_of(sector: &mut [u8], i: usize) -> &mut [u8] {
    &mut sector[i * SAMPLE_EVERY_BYTES..(i + 1) * SAMPLE_EVERY_BYTES]
}

fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        Some(s.f_bavail as u64 * s.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Create an output file of exactly this size, after making sure the disk can hold it.
pub(crate) fn create_sized(path: &Path, bytes: u64) -> Result<std::fs::File, String> {
    if let Some(free) = free_space(path) {
        if free < bytes {
            return Err(format!("磁盘空间不足：需要 {:.2} GB，只剩 {:.2} GB", bytes as f64 / 1e9, free as f64 / 1e9));
        }
    }
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| format!("无法创建 {}：{e}", path.display()))?;
    f.set_len(bytes).map_err(|e| e.to_string())?;
    Ok(f)
}

/// Map a fresh output file, refusing up front if it cannot fit: writing past a full
/// disk through a mapping would kill the process.
pub(crate) fn create_mapped(path: &Path, bytes: u64) -> Result<MmapMut, String> {
    let f = create_sized(path, bytes)?;
    unsafe { MmapMut::map_mut(&f) }.map_err(|e| e.to_string())
}

/// Makes an image at `path`, `fill` writing `chunk` sectors at a time from the LBA it is handed,
/// many at once, and `progress` told the share done, 0 to 1. The volume is the caller's to add.
/// A cancelled image is deleted.
pub(crate) fn fill_image(
    path: &Path,
    sectors: u32,
    chunk: usize,
    cancel: &AtomicBool,
    progress: impl Fn(f64) + Sync,
    fill: impl Fn(u32, &mut [u8]) + Sync,
) -> Result<MmapMut, String> {
    let mut map = create_mapped(path, sectors as u64 * SECTOR_BYTES as u64)?;
    let chunks = (sectors as u64).div_ceil(chunk as u64);
    let tick = (chunks / 200).max(1);
    let done = AtomicU64::new(0);
    let run = map.par_chunks_mut(chunk * SECTOR_BYTES).enumerate().try_for_each(|(i, out)| {
        if cancel.load(Ordering::Relaxed) {
            return Err(());
        }
        fill((i * chunk) as u32, out);
        let d = done.fetch_add(1, Ordering::Relaxed) + 1;
        if d % tick == 0 {
            progress(d as f64 / chunks as f64);
        }
        Ok(())
    });
    if run.is_err() {
        drop(map);
        let _ = std::fs::remove_file(path);
        return Err("已取消".into());
    }
    Ok(map)
}

/// Sectors written together on a CD: enough work per task, small enough for progress.
pub(crate) const CD_CHUNK_SECTORS: usize = 64;

/// Where on the disc a CD sector's bytes land, and what turns them into the bytes to write.
pub struct CdTrack<'a> {
    pub spiral: &'a Spiral,
    pub user_offset: usize,
    /// XORed over the bytes wanted on the disc.
    pub mask: [u8; SECTOR_BYTES],
    pub placements: [ecma130::Placement; 24],
    /// See `DiscGeometryPreset::along_track_bits`.
    pub shift_bits: f64,
}

/// One user byte of a CD sector on the track.
pub(crate) struct CdByte {
    /// Its place in the 2048.
    pub index: usize,
    /// The recorded frame and data slot it ends up in.
    pub frame: u64,
    pub slot: u8,
    /// Where that is, as a share of the diameter from the centre (see `artwork`).
    pub x: f64,
    pub y: f64,
}

impl<'a> CdTrack<'a> {
    pub fn new(spiral: &'a Spiral, user_offset: usize, shift_bits: f64) -> Self {
        Self { spiral, user_offset, mask: ecma130::user_mask(user_offset), placements: ecma130::placements(), shift_bits }
    }

    /// Hands `f` every user byte of sector `lba`.
    ///
    /// Bytes that enter the encoder in the same position of a frame keep the same delay, so
    /// each of the 24 positions is a straight run of 98 frames along the track: its ends are
    /// looked up on the spiral and the rest stepped between them.
    pub(crate) fn for_each_byte(&self, lba: u32, mut f: impl FnMut(CdByte)) {
        let frames = ecma130::FRAMES_PER_SECTOR as usize;
        let first_frame = lba as u64 * frames as u64;
        let ro2 = 2.0 * self.spiral.params.ro;
        for (q, place) in self.placements.iter().enumerate() {
            let start = first_frame + place.delay as u64;
            let bit = |frame: u64| ecma130::symbol_bit(frame as f64, place.slot) - self.shift_bits;
            let (r0, th0) = self.spiral.locate(bit(start));
            let (r1, th1) = self.spiral.locate(bit(start + frames as u64 - 1));
            let (dr, dth) = ((r1 - r0) / (frames - 1) as f64, (th1 - th0) / (frames - 1) as f64);
            let (mut s, mut c) = th0.sin_cos();
            let (ds, dc) = dth.sin_cos();
            for k in 0..frames {
                // Clause 16 swaps each byte pair on the way in.
                let raw = (k * 24 + q) ^ 1;
                if (self.user_offset..self.user_offset + SECTOR_BYTES).contains(&raw) {
                    let r = r0 + k as f64 * dr;
                    f(CdByte { index: raw - self.user_offset, frame: start + k as u64, slot: place.slot, x: r * c / ro2, y: r * s / ro2 });
                }
                let (ns, nc) = (s * dc + c * ds, c * dc - s * ds);
                s = ns;
                c = nc;
            }
        }
    }
}

/// Dither threshold in 0..1 for a symbol, from its place on the track. A CD sector's
/// bytes are scattered over two sectors' length, so error cannot be carried from one
/// byte to the next as on a DVD; a golden-ratio sequence along the track spreads the
/// dark bytes just as evenly and needs no neighbour.
#[inline]
pub(crate) fn track_threshold(frame: u64, slot: u8) -> f32 {
    let i = frame * 32 + slot as u64;
    (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32
}

/// The byte recorded for `grey` (0 ..= 255) at a symbol of a CD.
#[inline]
pub(crate) fn cd_tone(tone: Tone, grey: f32, frame: u64, slot: u8) -> u8 {
    let white = if tone.servo_safe { track_threshold(frame, slot) < grey.max(tone.min_luma) / 255.0 } else { grey >= 128.0 };
    if white { ecma130::LIGHT_BYTE } else { ecma130::DARK_BYTE }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::{Composition, Picture};
    use crate::preset::{reference_preset, DiscGeometryPreset};

    fn dvd() -> Spiral {
        reference_preset().spiral().unwrap()
    }

    /// A picture of one grey covering the disc.
    fn flat(grey: u8) -> Composition {
        crate::artwork::tests::whole(Picture::from_luma(4, 4, vec![grey; 16]))
    }

    fn safe() -> Tone {
        Tone::from_duty(true, 0.65)
    }

    /// The recorded bytes of a DVD's ECC block with `art` carved over all of it.
    fn carved_block(spiral: &Spiral, art: &Composition, tone: Tone, block: u32) -> Vec<u8> {
        let mut out = vec![0u8; ECC_BLOCK_BYTES];
        let mut acc = block_phase(block);
        for (lba, sector) in (block * ECC_BLOCK_SECTORS as u32..).zip(out.chunks_exact_mut(SECTOR_BYTES)) {
            for_each_sample(spiral, lba, |i, x, y| tone_run(tone, art.sample(x, y), &mut acc, run_of(sector, i)));
        }
        out
    }

    fn dark_in(bytes: &[u8]) -> usize {
        bytes.iter().filter(|b| **b == DARK_BYTE).count()
    }

    /// A CD's sector with `art` carved over it, as the host writes it; returns how many bytes are dark.
    fn carve_cd_sector(track: &CdTrack, art: &Composition, tone: Tone, lba: u32, out: &mut [u8]) -> usize {
        let mut dark = 0;
        track.for_each_byte(lba, |at| {
            let wanted = cd_tone(tone, art.sample(at.x, at.y), at.frame, at.slot);
            dark += (wanted == ecma130::DARK_BYTE) as usize;
            out[at.index] = wanted ^ track.mask[at.index];
        });
        dark
    }

    #[test]
    fn duty_floor_is_rounded_as_documented() {
        assert_eq!(Tone::from_duty(true, 0.65).min_luma, 89.0);
        assert_eq!(Tone::from_duty(true, 0.10).min_luma, 128.0, "clamped to 0.50");
    }

    /// The failure this layer exists for: a pure black sector must stay under what a drive's
    /// servo stands, and no long uninterrupted dark run may survive.
    #[test]
    fn pure_black_stays_under_servo_limit() {
        for block in [100_000u32, 100_001, 123_456] {
            let bytes = carved_block(&dvd(), &flat(0), safe(), block);
            for sector in bytes.chunks_exact(SECTOR_BYTES) {
                let ratio = dark_in(sector) as f64 / SECTOR_BYTES as f64;
                assert!((0.60..=0.70).contains(&ratio), "{ratio}");
            }
            let longest = bytes.split(|b| *b == LIGHT_BYTE).map(<[u8]>::len).max().unwrap();
            assert!(longest <= 3, "{longest}");
        }
    }

    #[test]
    fn without_guard_black_reaches_full_duty() {
        assert_eq!(dark_in(&carved_block(&dvd(), &flat(0), Tone::from_duty(false, 0.65), 100_000)), ECC_BLOCK_BYTES);
    }

    #[test]
    fn white_stays_all_light_and_mean_tracks_gray() {
        assert_eq!(dark_in(&carved_block(&dvd(), &flat(255), safe(), 90_000)), 0);
        let share = dark_in(&carved_block(&dvd(), &flat(191), safe(), 90_000)) as f64 / ECC_BLOCK_BYTES as f64;
        assert!((share - 0.25).abs() < 0.01, "{share}");
    }

    /// What a CD player's laser would meet: walk whole recorded frames, find which host
    /// byte the encoder put in each symbol, and compare its tone with the picture at that
    /// spot on the disc. This runs the mapping backwards from how the carver uses it.
    fn frames_show_the_picture(along_track_frames: Option<f64>, user_offset: usize) {
        let preset = DiscGeometryPreset { along_track_frames, ..crate::preset::cd_test_preset() };
        let spiral = Spiral::new(preset.spiral_params()).unwrap();
        // Left half black, right half white.
        let art = crate::artwork::tests::whole(Picture::from_luma(64, 64, (0..64 * 64).map(|i| if i % 64 < 32 { 0 } else { 255 }).collect()));
        let track = CdTrack::new(&spiral, user_offset, preset.along_track_bits());
        let (first, count) = (150_000u32, 6usize);
        let mut sectors = vec![0u8; count * SECTOR_BYTES];
        let mut dark = 0;
        for (i, s) in sectors.chunks_exact_mut(SECTOR_BYTES).enumerate() {
            dark += carve_cd_sector(&track, &art, Tone::from_duty(false, 0.65), first + i as u32, s);
        }
        assert!(dark > 1000 && (dark as usize) < count * SECTOR_BYTES - 1000, "both tones present: {dark}");
        let (mut seen, mut wrong, mut mixed) = (0, 0, 0);
        let ro2 = 2.0 * spiral.params.ro;
        // Frames every one of whose data symbols comes from the carved sectors.
        for frame in first as u64 * 98 + 108..(first as u64 + count as u64) * 98 {
            let mut sources = std::collections::HashSet::new();
            for (q, place) in track.placements.iter().enumerate() {
                let global = (frame - place.delay as u64) * 24 + q as u64;
                let (lba, raw) = (global / 2352, (global % 2352) as usize ^ 1);
                if !(user_offset..user_offset + SECTOR_BYTES).contains(&raw) {
                    continue;
                }
                let i = raw - user_offset;
                let recorded = sectors[(lba as usize - first as usize) * SECTOR_BYTES + i] ^ track.mask[i];
                assert!(recorded == ecma130::DARK_BYTE || recorded == ecma130::LIGHT_BYTE);
                let (r, th) = spiral.locate(ecma130::symbol_bit(frame as f64, place.slot) - preset.along_track_bits());
                let want_light = art.sample(r * th.cos() / ro2, r * th.sin() / ro2) >= 128.0;
                seen += 1;
                wrong += (want_light != (recorded == ecma130::LIGHT_BYTE)) as usize;
                sources.insert(lba);
            }
            mixed += (sources.len() > 1) as usize;
        }
        assert!(seen > 8000, "{seen}");
        assert!(wrong * 500 < seen, "{wrong} of {seen} symbols show the wrong tone");
        assert!(mixed > 300, "CIRC mixes sectors within a frame: {mixed}");
    }

    #[test]
    fn cd_frames_show_the_picture() {
        frames_show_the_picture(None, ecma130::MODE1_USER_OFFSET);
        frames_show_the_picture(Some(206.0), ecma130::MODE2_FORM1_USER_OFFSET);
    }

    #[test]
    fn cd_dither_follows_grey_and_keeps_the_guard() {
        let spiral = crate::preset::cd_test_preset().spiral().unwrap();
        let track = CdTrack::new(&spiral, ecma130::MODE1_USER_OFFSET, 0.0);
        let mut out = [0u8; SECTOR_BYTES];
        for (grey, want) in [(191u8, 0.25), (0, 0.651), (255, 0.0)] {
            for lba in [1000u32, 200_000, 359_000] {
                let share = carve_cd_sector(&track, &flat(grey), safe(), lba, &mut out) as f64 / SECTOR_BYTES as f64;
                assert!((share - want).abs() < 0.02, "grey {grey} lba {lba}: {share}");
            }
        }
    }

    /// Orientation oracle: per-sector dark share in a real burned image must follow the
    /// source art through our mapping. Handedness errors collapse this to about zero, which
    /// byte-for-byte agreement would hide on a mostly-light, finely dithered source.
    #[test]
    fn orientation_matches_real_burned_image() {
        let Some(root) = crate::probe_root() else { return };
        let (iso, art) = (root.join("carved_artwork.iso"), root.join("artwork_safe_dither.png"));
        let Ok(mut f) = std::fs::File::open(&iso) else { return };
        // The source is square and was carved filling the disc.
        let picture = Picture::load(&art, None).unwrap();
        assert_eq!(picture.width, picture.height);
        let (spiral, art, lut) = (dvd(), crate::artwork::tests::whole(picture), build_scrambler_lut());
        use std::io::{Read, Seek, SeekFrom};
        let (mut mine, mut theirs) = (Vec::new(), Vec::new());
        let mut b = vec![0u8; ECC_BLOCK_BYTES];
        for k in 1..2000u32 {
            let block = k * 571 % 143_444;
            f.seek(SeekFrom::Start(block as u64 * ECC_BLOCK_BYTES as u64)).unwrap();
            f.read_exact(&mut b).unwrap();
            mine.push(dark_in(&carved_block(&spiral, &art, Tone::from_duty(false, 0.65), block)) as f64);
            let mut d = 0.0;
            for (i, v) in b.iter().enumerate() {
                d += ((v ^ lut[seed_index(block * 16)][i % 2048]) == DARK_BYTE) as u32 as f64;
            }
            theirs.push(d);
        }
        let n = mine.len() as f64;
        let (mx, my) = (mine.iter().sum::<f64>() / n, theirs.iter().sum::<f64>() / n);
        let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
        for (x, y) in mine.iter().zip(&theirs) {
            xy += (x - mx) * (y - my);
            xx += (x - mx).powi(2);
            yy += (y - my).powi(2);
        }
        let corr = xy / (xx * yy).sqrt();
        eprintln!("orientation correlation {corr:.4}");
        assert!(corr > 0.90, "{corr}");
    }
}
