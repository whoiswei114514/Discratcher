//! Pictures: carved flat as the carve page carves them, each inside its position's kept area,
//! laid out in the position's own frame, and only where it covers the disc.
//!
//! Disc points here are the carve page's: a share of the diameter from the centre, y down (see
//! `artwork`). That is the solve grid's frame too, so a picture on a position at 0° burns
//! exactly as the same layer does on the carve page.

use super::model3d::{Crop, CropMode, CropSide, Item, MaskChannel, Position, Scene, SceneImage};
use super::turntable::turn;
use crate::artwork::{Composition, Layer, Picture as ArtworkPicture};
use crate::preset::DiscGeometryPreset;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Which picture owns each cell of the solve grid.
#[derive(Clone, Debug, Default)]
pub struct FlatOwners {
    pub grid: usize,
    /// 0 where none does, otherwise 1 + an index into `pictures`.
    pub owner: Vec<u8>,
    /// The pictures: id, and their position's turn in radians.
    pub pictures: Vec<(String, f64)>,
}

impl FlatOwners {
    /// The picture owning the disc point (`x`, `y`), if any.
    #[inline]
    pub fn at(&self, x: f64, y: f64) -> Option<usize> {
        let (u, v) = (x + 0.5, y + 0.5);
        if self.owner.is_empty() || !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        let n = self.grid;
        match self.owner[(v * n as f64) as usize * n + (u * n as f64) as usize] {
            0 => None,
            o => Some(o as usize - 1),
        }
    }
}

/// One picture, turned with its position.
pub struct Picture {
    pub id: String,
    /// Its position's index.
    pub at: usize,
    /// Its place in its position's list.
    pub rank: usize,
    pub phi_rad: f64,
    pub colour: bool,
    /// Target brightness scale for a colour picture, as `SceneImage::exposure`.
    pub exposure: Option<f64>,
    picture: Arc<Composition>,
}

impl Picture {
    /// Grey at the disc point (`x`, `y`) where the picture covers it; none where it leaves the
    /// disc bare, which then stays as it would be without it.
    #[inline]
    pub fn covered(&self, x: f64, y: f64) -> Option<f32> {
        let [lx, ly, _] = turn([x, y, 0.0], -self.phi_rad);
        self.picture.sample_covered(lx, ly)
    }

    /// RGB at the disc point (`x`, `y`) where the picture covers it; none where it leaves the
    /// disc bare.
    #[inline]
    pub fn colour_covered(&self, x: f64, y: f64) -> Option<[f32; 3]> {
        let [lx, ly, _] = turn([x, y, 0.0], -self.phi_rad);
        self.picture.sample_rgb_covered(lx, ly)
    }
}

/// What one frame of an animation asks of each cell of an `n` by `n` grid over the disc, turned
/// with its position by `phi_rad`: the share of light bytes a flat picture would carve there
/// (`carver::tone_run` writes grey / 255), and nothing where the frame leaves the disc bare.
/// Read afresh rather than kept: an animation has many frames, and its solve is kept instead.
pub fn frame_targets(layer: &Layer, phi_rad: f64, n: usize, preset: &DiscGeometryPreset) -> Result<Vec<f32>, String> {
    let picture = Composition::load(std::slice::from_ref(layer), Some(1024))?;
    let across = 2.0 * preset.outer_radius_mm;
    Ok((0..n * n)
        .map(|c| {
            let x = ((c % n) as f64 + 0.5) / n as f64 - 0.5;
            let y = ((c / n) as f64 + 0.5) / n as f64 - 0.5;
            if !on_ring(x * across, y * across, preset) {
                return 0.0;
            }
            let [lx, ly, _] = turn([x, y, 0.0], -phi_rad);
            picture.sample_covered(lx, ly).map_or(0.0, |g| g / 255.0)
        })
        .collect())
}

/// Load each frame of an animated `SceneImage` as an independent [`Composition`] preserving
/// per-frame placement, toning, and ring geometry.
pub fn load_frame_compositions(image: &SceneImage, max_edge: Option<u32>) -> Result<Vec<Composition>, String> {
    image
        .all_frames()
        .map(|layer| Composition::load(std::slice::from_ref(layer), max_edge))
        .collect()
}

/// Every position's pictures, read with their long edge cut to `max_edge` when given.
pub fn pictures(positions: &[Position], max_edge: Option<u32>) -> Result<Vec<Picture>, String> {
    let mut out = vec![];
    for (at, pos) in positions.iter().enumerate() {
        for (rank, it) in pos.items.iter().enumerate() {
            // An animation is solved with the models (`turntable`), not carved flat; on a
            // spinning position without advanced animation flags, it falls back to carving frame 0 flat.
            if let Item::Picture(p) = it {
                if p.animated() && (!pos.spin || p.uses_advanced_animation()) {
                    continue;
                }
                let picture = composition(std::slice::from_ref(&p.layer), max_edge)?;
                out.push(Picture { id: p.id.clone(), at, rank, phi_rad: pos.phi_deg.to_radians(), colour: p.colour, exposure: p.exposure, picture });
            }
        }
    }
    Ok(out)
}

fn kept_sector(nx: f64, ny: f64, deg: f64, side: CropSide, offset_deg: f64) -> bool {
    if (side == CropSide::Both && deg >= 90.0) || deg >= 180.0 {
        return true;
    }
    if nx == 0.0 && ny == 0.0 {
        return true;
    }
    let (s, c) = offset_deg.to_radians().sin_cos();
    let u = [s, -c];
    let from_top = (nx * u[1] - ny * u[0]).abs().atan2(nx * u[0] + ny * u[1]);
    match side {
        CropSide::Both => {
            let crop = deg.clamp(0.0, 90.0).to_radians();
            from_top <= crop || from_top >= std::f64::consts::PI - crop
        }
        CropSide::Up => from_top <= deg.clamp(0.0, 180.0).to_radians(),
        CropSide::Down => from_top >= std::f64::consts::PI - deg.clamp(0.0, 180.0).to_radians(),
    }
}

fn kept_circle(nx: f64, ny: f64, cx: f64, cy: f64, size: f64, stretch_x: f64, stretch_y: f64, rotation_deg: f64) -> bool {
    let rx = (0.5 * size * stretch_x.max(1e-4)).max(1e-6);
    let ry = (0.5 * size * stretch_y.max(1e-4)).max(1e-6);
    let (dx, dy) = (nx - cx, ny - cy);
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let lx = (cos * dx + sin * dy) / rx;
    let ly = (-sin * dx + cos * dy) / ry;
    lx * lx + ly * ly <= 1.0
}

fn kept_polygon(nx: f64, ny: f64, sides: u32, cx: f64, cy: f64, size: f64, stretch_x: f64, stretch_y: f64, rotation_deg: f64) -> bool {
    let rx = (0.5 * size * stretch_x.max(1e-4)).max(1e-6);
    let ry = (0.5 * size * stretch_y.max(1e-4)).max(1e-6);
    let (dx, dy) = (nx - cx, ny - cy);
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let lx = (cos * dx + sin * dy) / rx;
    let ly = (-sin * dx + cos * dy) / ry;
    let r = lx.hypot(ly);
    if r == 0.0 {
        return true;
    }
    let n = sides.clamp(3, 12) as f64;
    let sector = std::f64::consts::TAU / n;
    // Polygon vertex 0 points to -ly (12 o'clock) when rotation_deg = 0.
    let a = lx.atan2(-ly).rem_euclid(sector) - 0.5 * sector;
    r * a.cos() <= (0.5 * sector).cos()
}

fn kept_mask(
    nx: f64,
    ny: f64,
    pic: &ArtworkPicture,
    width: u32,
    height: u32,
    cx: f64,
    cy: f64,
    size: f64,
    stretch_x: f64,
    stretch_y: f64,
    rotation_deg: f64,
    channel: MaskChannel,
) -> bool {
    let long = width.max(height).max(1) as f64;
    let w = (size * stretch_x.max(1e-4) * width.max(1) as f64 / long).max(1e-6);
    let h = (size * stretch_y.max(1e-4) * height.max(1) as f64 / long).max(1e-6);
    let (dx, dy) = (nx - cx, ny - cy);
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let u = (cos * dx + sin * dy) / w + 0.5;
    let v = (-sin * dx + cos * dy) / h + 0.5;
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return false;
    }
    pic.sample_mask(u, v, channel == MaskChannel::Alpha, false) >= 127.5
}

fn mask_picture(path: &str, max_edge: Option<u32>) -> Result<Arc<ArtworkPicture>, String> {
    const KEEP: usize = 64;
    static CACHE: Mutex<Vec<(String, Arc<ArtworkPicture>)>> = Mutex::new(Vec::new());
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let key = serde_json::to_string(&(path, &modified, max_edge)).map_err(|e| e.to_string())?;
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.0 == key) {
        return Ok(c.1.clone());
    }
    let p = Arc::new(ArtworkPicture::load(Path::new(path), max_edge)?);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= KEEP {
        cache.remove(0);
    }
    cache.push((key, p.clone()));
    Ok(p)
}

/// Preloaded crop evaluator for a viewing position across solve-grid cells in mm.
pub struct PositionCrop<'a> {
    pos: &'a Position,
    phi_rad: f64,
    across: f64,
    /// Decoded mask pictures indexed alongside `pos.crops`.
    masks: Vec<Option<Arc<ArtworkPicture>>>,
}

impl<'a> PositionCrop<'a> {
    /// Load any custom mask images referenced by visible crops on `pos`.
    pub fn load(pos: &'a Position, outer_radius_mm: f64, max_edge: Option<u32>) -> Result<Self, String> {
        let mut masks = Vec::with_capacity(pos.crops.len());
        for c in &pos.crops {
            masks.push(match c {
                Crop::Mask { visible: true, path, .. } => Some(mask_picture(path, max_edge)?),
                _ => None,
            });
        }
        Ok(Self {
            pos,
            phi_rad: pos.phi_deg.to_radians(),
            across: (2.0 * outer_radius_mm).max(1e-6),
            masks,
        })
    }

    /// Whether the disc point (`x`, `y`), in mm on the solve grid, is kept by `pos`: its visible
    /// crops worked top down, in list order, each adding its shape to what is kept so far or
    /// cutting it out, so a later one has the last word. The first starts from nothing when it
    /// adds and from the whole ring when it cuts; with none, everything is kept.
    #[inline]
    pub fn kept(&self, x: f64, y: f64) -> bool {
        let at = turn([x, y, 0.0], -self.phi_rad);
        let (nx, ny) = (at[0] / self.across, at[1] / self.across);
        let mut kept: Option<bool> = None;
        for (i, c) in self.pos.crops.iter().enumerate() {
            if !c.visible() {
                continue;
            }
            let add = c.mode() == CropMode::Add;
            let was = *kept.get_or_insert(!add);
            // Adding to what is kept, or cutting from what is not, changes nothing.
            if was == add {
                continue;
            }
            let hit = match c {
                Crop::Sector { deg, side, offset_deg, .. } => kept_sector(nx, ny, *deg, *side, *offset_deg),
                Crop::Circle { x, y, size, stretch_x, stretch_y, rotation_deg, .. } => {
                    kept_circle(nx, ny, *x, *y, *size, *stretch_x, *stretch_y, *rotation_deg)
                }
                Crop::Polygon { sides, x, y, size, stretch_x, stretch_y, rotation_deg, .. } => {
                    kept_polygon(nx, ny, *sides, *x, *y, *size, *stretch_x, *stretch_y, *rotation_deg)
                }
                Crop::Mask { width, height, x, y, size, stretch_x, stretch_y, rotation_deg, channel, .. } => self.masks.get(i).and_then(|m| m.as_ref()).is_some_and(|pic| {
                    kept_mask(nx, ny, pic, *width, *height, *x, *y, *size, *stretch_x, *stretch_y, *rotation_deg, *channel)
                }),
            };
            if hit {
                kept = Some(add);
            }
        }
        kept.unwrap_or(true)
    }
}

/// Whether the disc point (`x`, `y`), in mm on the solve grid, is inside `pos`'s crop.
#[inline]
pub fn kept(x: f64, y: f64, pos: &Position) -> bool {
    PositionCrop::load(pos, 58.0, Some(512)).is_ok_and(|c| c.kept(x, y))
}

/// Whether a grid point in mm lies on the written ring of the disc.
#[inline]
pub fn on_ring(x: f64, y: f64, preset: &DiscGeometryPreset) -> bool {
    let r = x.hypot(y);
    r >= preset.inner_radius_mm && r <= preset.outer_radius_mm
}

/// The pictures where they own the disc, ready to sample.
pub struct Flat {
    pub owners: Arc<FlatOwners>,
    parts: Vec<Arc<Composition>>,
}

impl Flat {
    /// Reads each owning picture, its long edge cut to `max_edge` when given.
    pub fn load(owners: Arc<FlatOwners>, scene: &Scene, max_edge: Option<u32>) -> Result<Self, String> {
        let parts = owners
            .pictures
            .iter()
            .map(|(id, _)| {
                let image = scene.pictures().find(|i| &i.id == id).ok_or("图片已不在设计里")?;
                composition(std::slice::from_ref(&image.layer), max_edge)
            })
            .collect::<Result<_, String>>()?;
        Ok(Self { owners, parts })
    }

    /// Grey, 0 ..= 255, at the disc point (`x`, `y`), or none where no picture is drawn there.
    #[inline]
    pub fn sample(&self, x: f64, y: f64) -> Option<f32> {
        let p = self.owners.at(x, y)?;
        let [lx, ly, _] = turn([x, y, 0.0], -self.owners.pictures[p].1);
        self.parts[p].sample_covered(lx, ly)
    }

    /// One RGBA texel per solve-grid cell for the preview: the share of light bytes `tone` writes
    /// there, and 255 where a flat picture is drawn.
    pub fn preview_layer(&self, tone: crate::carver::Tone) -> Vec<u8> {
        let n = self.owners.grid;
        let mut out = vec![0u8; n * n * 4];
        for (c, px) in out.chunks_exact_mut(4).enumerate() {
            let x = ((c % n) as f64 + 0.5) / n as f64 - 0.5;
            let y = ((c / n) as f64 + 0.5) / n as f64 - 0.5;
            if let Some(g) = self.sample(x, y) {
                let light = if tone.servo_safe { g.max(tone.min_luma) } else if g >= 128.0 { 255.0 } else { 0.0 };
                px[0] = light.round().clamp(0.0, 255.0) as u8;
                px[1] = 255;
            }
        }
        out
    }
}

/// A composition of `layers`, kept for the next ask while the files are unchanged: the preview
/// asks again on every edit, and reading pictures is the slow part.
fn composition(layers: &[Layer], max_edge: Option<u32>) -> Result<Arc<Composition>, String> {
    const KEEP: usize = 64;
    static CACHE: Mutex<Vec<(String, Arc<Composition>)>> = Mutex::new(Vec::new());
    let modified: Vec<_> = layers.iter().map(|l| std::fs::metadata(&l.path).and_then(|m| m.modified()).ok()).collect();
    let key = serde_json::to_string(&(layers, &modified, max_edge)).map_err(|e| e.to_string())?;
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.0 == key) {
        return Ok(c.1.clone());
    }
    let c = Arc::new(Composition::load(layers, max_edge)?);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= KEEP {
        cache.remove(0);
    }
    cache.push((key, c.clone()));
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holo::design::{self, shared_codebook};
    use crate::holo::model3d::{Position, SceneImage};
    use crate::holo::turntable::{self, Options};
    use crate::preset::reference_preset;
    use std::sync::atomic::AtomicBool;

    /// A picture whose every spot differs: grey runs left to right, and a bar marks its top.
    fn picture(dir: &std::path::Path) -> String {
        let path = dir.join("p.png");
        let img = image::GrayImage::from_fn(64, 64, |x, y| image::Luma([if y < 8 { 0 } else { (x * 4) as u8 }]));
        img.save(&path).unwrap();
        path.to_string_lossy().into()
    }

    fn flat_pos(id: &str, phi_deg: f64, crop_deg: f64) -> Position {
        Position { id: id.into(), name: String::new(), phi_deg, crops: vec![Crop::sector(crop_deg, CropSide::Both, 0.0)], neutral: None, spin: false, items: vec![] }
    }

    fn image(path: &str) -> SceneImage {
        SceneImage {
            id: "i".into(), name: "p".into(), width: 64, height: 64, colour: false, exposure: None, text: None, frames: vec![], tilt_deg: 0.0,
            multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
            colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
            layer: Layer { path: path.into(), size: 0.8, ..Layer::plain() },
        }
    }

    fn solve(scene: &Scene) -> turntable::Solution {
        let shared = shared_codebook(0.1333);
        turntable::solve(scene, &Options::default(), &shared.0, &shared.1, &reference_preset()).unwrap()
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("holo-flat-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_flat_picture_reads_as_on_the_carve_page_turned_with_its_position() {
        let d = dir("frame");
        let path = picture(&d);
        let carve = Composition::load(&[Layer { path: path.clone(), size: 0.8, ..Layer::plain() }], None).unwrap();
        for phi_deg in [0.0f64, 90.0, 215.0] {
            let scene = Scene::of(vec![flat_pos("f", phi_deg, 30.0).holding(vec![Item::Picture(image(&path))])]);
            let s = solve(&scene);
            let f = Flat::load(s.flat.clone(), &scene, None).unwrap();
            // Up the position's axis, and square across it, in its own frame.
            let up = turn([0.0, -0.3, 0.0], phi_deg.to_radians());
            let across = turn([0.3, 0.0, 0.0], phi_deg.to_radians());
            assert!(f.sample(up[0], up[1]).is_some(), "phi {phi_deg}: the axis is kept");
            assert!(f.sample(across[0], across[1]).is_none(), "phi {phi_deg}: square across is not");
            // Where it is kept it reads the picture as the carve page lays it, turned with the position.
            let mut checked = 0;
            for i in 0..400 {
                let (x, y) = ((i % 20) as f64 / 20.0 - 0.5, (i / 20) as f64 / 20.0 - 0.5);
                if let Some(g) = f.sample(x, y) {
                    let [lx, ly, _] = turn([x, y, 0.0], -phi_deg.to_radians());
                    assert_eq!(g, carve.sample(lx, ly));
                    checked += 1;
                }
            }
            assert!(checked > 10, "phi {phi_deg}: {checked}");
        }
        // At 0° the top bar lies toward 12 o'clock, as the carve page shows it.
        let scene = Scene::of(vec![flat_pos("f", 0.0, 30.0).holding(vec![Item::Picture(image(&path))])]);
        let f = Flat::load(solve(&scene).flat, &scene, None).unwrap();
        assert_eq!(f.sample(0.0, -0.38), Some(0.0));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn bare_disc_around_a_picture_is_left_alone() {
        let d = dir("bare");
        let path = picture(&d);
        let small = SceneImage { layer: Layer { path: path.clone(), y: -0.3, size: 0.2, ..Layer::plain() }, ..image(&path) };
        let scene = Scene::of(vec![flat_pos("f", 0.0, 90.0).holding(vec![Item::Picture(small)])]);
        let s = solve(&scene);
        let f = Flat::load(s.flat.clone(), &scene, None).unwrap();
        assert!(f.sample(0.0, -0.3).is_some(), "under the picture");
        assert!(f.sample(0.0, 0.3).is_none(), "the other end of the kept area is bare");
        assert!(f.sample(0.3, -0.05).is_none(), "beside the picture is bare");
        let owned = s.flat.owner.iter().filter(|&&o| o != 0).count();
        assert!(owned > 0 && owned < s.flat.owner.len() / 20, "only what the picture covers: {owned}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_disc_of_only_pictures_burns_them_as_dark_and_light_bytes() {
        let d = dir("burn");
        let path = picture(&d);
        let scene = Scene::of(vec![flat_pos("f", 0.0, 90.0).holding(vec![Item::Picture(image(&path))])]);
        let total = 16 * 400;
        let preset = crate::preset::DiscGeometryPreset { total_sectors: total, ..reference_preset() };
        let shared = shared_codebook(0.1333);
        let s = turntable::solve(&scene, &Options::default(), &shared.0, &shared.1, &preset).unwrap();
        let f = Flat::load(s.flat.clone(), &scene, None).unwrap();
        let tone = crate::carver::Tone::from_duty(true, 0.65);
        let iso = d.join("f.iso");
        design::build_iso(&preset, total, &shared.0, &s.solved, Some((&f, tone)), None, iso.to_str().unwrap(), &AtomicBool::new(false), &|_| {}).unwrap();
        let bytes = std::fs::read(&iso).unwrap();
        // Undo the scrambler, and every run on a flat spot holds only the carve page's two bytes.
        let lut = crate::ecma267::build_scrambler_lut();
        let spiral = crate::spiral::Spiral::new(preset.spiral_params()).unwrap();
        let (mut carved, mut other) = (0, 0);
        for lba in (total / 2..total / 2 + 64).filter(|&l| !crate::iso9660::is_system_sector(l, total)) {
            let mut sector = bytes[lba as usize * crate::ecma267::SECTOR_BYTES..][..crate::ecma267::SECTOR_BYTES].to_vec();
            crate::ecma267::xor_sector(&lut, lba, &mut sector);
            crate::carver::for_each_sample(&spiral, lba, |r, x, y| {
                let run = crate::carver::run_of(&mut sector, r);
                if f.owners.at(x, y).is_some() {
                    assert!(run.iter().all(|&b| b == crate::ecma267::DARK_BYTE || b == crate::ecma267::LIGHT_BYTE), "lba {lba} run {r}: {run:?}");
                    carved += 1;
                } else {
                    other += 1;
                }
            });
        }
        assert!(carved > 1000, "carved {carved}, other {other}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_crop_keeps_the_ends_asked_for_around_a_turned_axis() {
        let at = |side: CropSide, offset: f64| Position { crops: vec![Crop::sector(30.0, side, offset)], ..flat_pos("0", 0.0, 30.0) };
        // 12 o'clock is -y on the solve grid, 3 o'clock +x.
        let (top, bottom, right) = ((0.0, -40.0), (0.0, 40.0), (40.0, 0.0));
        let k = |p: &Position, (x, y): (f64, f64)| kept(x, y, p);
        let both = at(CropSide::Both, 0.0);
        assert!(k(&both, top) && k(&both, bottom) && !k(&both, right));
        let up = at(CropSide::Up, 0.0);
        assert!(k(&up, top) && !k(&up, bottom));
        let down = at(CropSide::Down, 0.0);
        assert!(!k(&down, top) && k(&down, bottom));
        // Turned a quarter clockwise, the top end points at 3 o'clock.
        let up_right = at(CropSide::Up, 90.0);
        assert!(k(&up_right, right) && !k(&up_right, top) && !k(&up_right, (-40.0, 0.0)));
        // Both ends at 90° keep everything; one end at 90° keeps its half.
        let all = Position { crops: vec![Crop::sector(90.0, CropSide::Both, 0.0)], ..both.clone() };
        assert!(k(&all, right) && k(&all, bottom));
        let half = Position { crops: vec![Crop::sector(90.0, CropSide::Up, 0.0)], ..up.clone() };
        assert!(k(&half, (40.0, -1.0)) && !k(&half, (40.0, 1.0)));
        // The same as before for both ends without an offset.
        for &(x, y) in &[(10.0, -30.0), (25.0, 20.0), (-5.0, 50.0), (-40.0, -10.0)] {
            let old = super::super::model3d::scene_to_disc([x, y, 0.0]);
            assert_eq!(k(&both, (x, y)), old[0].abs().atan2(old[1].abs()) <= 30f64.to_radians());
        }
    }

    #[test]
    fn multi_shape_crops_combine_and_evaluate_mask_channels() {
        let d = dir("multishape");
        let across = 2.0 * 58.0;

        let empty_pos = Position { crops: vec![], ..flat_pos("0", 0.0, 10.0) };
        assert!(kept(40.0, 0.0, &empty_pos));

        let hidden_circle = Position {
            crops: vec![Crop::Circle {
                id: "c1".into(),
                name: String::new(),
                visible: false, mode: Default::default(),
                x: 0.0,
                y: -0.35,
                size: 0.2,
                stretch_x: 1.0,
                stretch_y: 1.0,
                rotation_deg: 0.0,
            }],
            ..flat_pos("0", 0.0, 10.0)
        };
        assert!(kept(40.0, 0.0, &hidden_circle), "no visible crops means uncropped");

        // Triangle at bottom (0, +0.35) + circle at right (+0.35, 0) union test.
        let triangle_and_circle = Position {
            crops: vec![
                Crop::Polygon {
                    id: "tri".into(),
                    name: String::new(),
                    visible: true, mode: Default::default(),
                    sides: 3,
                    x: 0.0,
                    y: 0.35,
                    size: 0.3,
                    stretch_x: 1.0,
                    stretch_y: 1.0,
                    rotation_deg: 0.0,
                },
                Crop::Circle {
                    id: "cir".into(),
                    name: String::new(),
                    visible: true, mode: Default::default(),
                    x: 0.35,
                    y: 0.0,
                    size: 0.24,
                    stretch_x: 1.0,
                    stretch_y: 1.0,
                    rotation_deg: 0.0,
                },
            ],
            ..flat_pos("0", 0.0, 30.0)
        };
        let pc = PositionCrop::load(&triangle_and_circle, 58.0, None).unwrap();
        assert!(pc.kept(0.0, 0.23 * across), "inside upper apex of triangle");
        assert!(!pc.kept(0.11 * across, 0.23 * across), "outside slanted upper corner of triangle");
        assert!(pc.kept(0.09 * across, 0.41 * across), "inside lower wing of triangle");
        assert!(pc.kept(0.35 * across, 0.0), "inside circle on right");
        assert!(!pc.kept(-0.35 * across, 0.0), "outside both shapes on left");

        // RGBA alpha mask and opaque luma mask (with invert toggled).
        let alpha_path = d.join("mask_alpha.png");
        image::RgbaImage::from_fn(8, 8, |x, _| {
            image::Rgba(if x < 4 { [255, 255, 255, 255] } else { [0, 0, 0, 0] })
        })
        .save(&alpha_path)
        .unwrap();
        let luma_path = d.join("mask_luma.png");
        image::RgbaImage::from_fn(8, 8, |x, _| {
            image::Rgba(if x < 4 { [255, 255, 255, 255] } else { [0, 0, 0, 255] })
        })
        .save(&luma_path)
        .unwrap();

        let make_mask_pos = |path: &std::path::Path, channel: MaskChannel, invert: bool| Position {
            crops: vec![Crop::Mask {
                id: "m".into(),
                name: "m".into(),
                visible: true, mode: Default::default(),
                path: path.to_string_lossy().into(),
                width: 8,
                height: 8,
                x: 0.0,
                y: 0.0,
                size: 1.0,
                stretch_x: 1.0,
                stretch_y: 1.0,
                rotation_deg: 0.0,
                channel,
                invert,
            }],
            ..flat_pos("0", 0.0, 30.0)
        };

        let alpha_pos = make_mask_pos(&alpha_path, MaskChannel::Alpha, false);
        let alpha_pc = PositionCrop::load(&alpha_pos, 58.0, None).unwrap();
        assert!(alpha_pc.kept(-0.25 * across, 0.0));
        assert!(!alpha_pc.kept(0.25 * across, 0.0));

        let alpha_inv_pos = make_mask_pos(&alpha_path, MaskChannel::Alpha, true);
        let alpha_inv_pc = PositionCrop::load(&alpha_inv_pos, 58.0, None).unwrap();
        assert!(!alpha_inv_pc.kept(-0.25 * across, 0.0));
        assert!(alpha_inv_pc.kept(0.25 * across, 0.0));

        let luma_pos = make_mask_pos(&luma_path, MaskChannel::Luma, false);
        let luma_pc = PositionCrop::load(&luma_pos, 58.0, None).unwrap();
        assert!(luma_pc.kept(-0.25 * across, 0.0));
        assert!(!luma_pc.kept(0.25 * across, 0.0));

        let luma_inv_pos = make_mask_pos(&luma_path, MaskChannel::Luma, true);
        let luma_inv_pc = PositionCrop::load(&luma_inv_pos, 58.0, None).unwrap();
        assert!(!luma_inv_pc.kept(-0.25 * across, 0.0));
        assert!(luma_inv_pc.kept(0.25 * across, 0.0));

        // An inverted mask cuts its white out: alone, outside its box it keeps everything, and
        // after another shape it keeps only what that shape keeps.
        let mut small = make_mask_pos(&luma_path, MaskChannel::Luma, true);
        if let Crop::Mask { size, .. } = &mut small.crops[0] {
            *size = 0.2;
        }
        let small_pc = PositionCrop::load(&small, 58.0, None).unwrap();
        assert!(!small_pc.kept(-0.05 * across, 0.0), "the white half is cut");
        assert!(small_pc.kept(0.05 * across, 0.0), "the black half stays");
        assert!(small_pc.kept(0.3 * across, 0.0) && small_pc.kept(-0.3 * across, 0.0), "outside the box stays");
        // Cut after the circle, so it cuts the circle: the circle comes first in the list.
        small.crops.insert(0, Crop::Circle { id: "c".into(), name: "c".into(), visible: true, mode: Default::default(), x: 0.0, y: 0.0, size: 0.4, stretch_x: 1.0, stretch_y: 1.0, rotation_deg: 0.0 });
        let both = PositionCrop::load(&small, 58.0, None).unwrap();
        assert!(!both.kept(-0.05 * across, 0.0) && both.kept(0.05 * across, 0.0) && both.kept(0.15 * across, 0.0));
        assert!(!both.kept(0.3 * across, 0.0), "outside the circle");

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn crops_are_worked_in_list_order_so_order_counts() {
        let circle = |id: &str, size: f64, mode: CropMode| Crop::Circle { id: id.into(), name: String::new(), visible: true, mode, x: 0.0, y: 0.0, size, stretch_x: 1.0, stretch_y: 1.0, rotation_deg: 0.0 };
        let ring = Crop::sector(90.0, CropSide::Both, 0.0);
        let with = |crops: Vec<Crop>| Position { crops, ..flat_pos("0", 0.0, 90.0) };
        let (island, moat, outside) = ((3.0, 0.0), (15.0, 0.0), (40.0, 0.0));
        let kept = |pos: &Position, (x, y): (f64, f64)| PositionCrop::load(pos, 58.0, None).unwrap().kept(x, y);
        // In list order: the whole ring, a hole cut from it, and an island added back in the hole.
        let back = with(vec![ring.clone(), circle("b", 0.4, CropMode::Subtract), circle("s", 0.1, CropMode::Add)]);
        assert!(kept(&back, island) && !kept(&back, moat) && kept(&back, outside));
        // The hole cut last takes the island with it.
        let cut = with(vec![ring, circle("s", 0.1, CropMode::Add), circle("b", 0.4, CropMode::Subtract)]);
        assert!(!kept(&cut, island) && !kept(&cut, moat) && kept(&cut, outside));
        // A cut first starts from the whole ring; an add first, from nothing.
        assert!(kept(&with(vec![circle("b", 0.4, CropMode::Subtract)]), outside));
        assert!(!kept(&with(vec![circle("b", 0.4, CropMode::Add)]), outside));
        // Saved as such, and read back the same way.
        let json = serde_json::to_string(&circle("b", 0.4, CropMode::Subtract)).unwrap();
        assert!(json.contains("\"mode\":\"subtract\""), "{json}");
    }

    #[test]
    fn a_later_position_covers_an_earlier_one() {
        let d = dir("later");
        let path = picture(&d);
        let scene = Scene::of(vec![flat_pos("a", 0.0, 90.0).holding(vec![Item::Picture(image(&path))]), flat_pos("b", 0.0, 90.0).holding(vec![Item::Picture(image(&path))])]);
        let s = solve(&scene);
        // Pictures are listed position by position: the second is b's.
        assert_eq!(s.flat.at(0.0, -0.3), Some(1));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
