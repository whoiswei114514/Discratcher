//! Source pictures: load, lay them out on the disc as layers, analyse.
//!
//! Positions are shares of the disc's diameter measured from its centre, with y pointing
//! down, so (0, 0) is the hub and ±0.5 the outer rim. The live preview in discRenderer.ts
//! reads layers the same way; keep the two in step.

use base64::Engine;
use image::{imageops::FilterType, GenericImageView};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

/// Reads a picture by what is in the file, whatever its name ends with: chat programs save PNG
/// pictures as `.jpg`.
pub fn open_image(path: &Path) -> Result<image::DynamicImage, String> {
    let read = || image::ImageReader::open(path)?.with_guessed_format()?.decode();
    read().map_err(|e| format!("无法读取图像 {}：{e}", path.display()))
}

/// One picture placed on the disc. Layers are listed bottom first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    pub path: String,
    /// Centre, as a share of the diameter from the disc centre; y points down.
    pub x: f64,
    pub y: f64,
    /// Long edge as a share of the diameter.
    pub size: f64,
    /// Clockwise as seen on screen.
    pub rotation_deg: f64,
    #[serde(default)]
    pub invert: bool,
    /// -100 ..= 100.
    #[serde(default)]
    pub contrast: f32,
    /// -100 ..= 100: shifts every grey by up to a full range, after the contrast.
    #[serde(default)]
    pub brightness: f32,
    /// Sample the nearest pixel instead of blending the neighbours, so pixel art stays sharp.
    #[serde(default)]
    pub pixelated: bool,
    /// Tile the picture over the whole disc.
    #[serde(default)]
    pub repeat: bool,
    /// How much of its grid cell a tile fills, in percent: 100 abuts, less leaves gaps.
    #[serde(default = "full_density")]
    pub repeat_density: f32,
    /// Turn of the tile grid, in degrees; the pictures keep the layer's own rotation.
    #[serde(default)]
    pub repeat_angle: f32,
    /// How far every other row slides along, in percent of a tile: 50 lays bricks.
    #[serde(default)]
    pub repeat_stagger: f32,
    /// Stretch across and along the picture's own width and height; 1 keeps its shape.
    #[serde(default = "one")]
    pub stretch_x: f64,
    #[serde(default = "one")]
    pub stretch_y: f64,
    /// Bend the picture into a ring round its own centre (see `ring_uv`); it is placed, sized and
    /// turned as any picture is.
    #[serde(default)]
    pub ring: bool,
    /// A ring's inner radius as a share of its outer one. 0, as a ring made before it, bends the
    /// picture as `ring_uv` does; more, as `RingBand` does.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub ring_inner: f64,
    /// Copies of the picture round a `RingBand`; 0 takes as many as keep its shape.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub ring_copies: u32,
    /// How far round a `RingBand` goes, degrees; 0 is the whole way.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub ring_span_deg: f64,
    /// A `RingBand` filled evenly from its inner to its outer edge, rather than keeping the
    /// picture's shape everywhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring_fill: bool,
    /// Every other copy mirrored, so neighbours meet edge to matching edge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring_mirror: bool,
    /// The picture's top towards the centre rather than outwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring_inward: bool,
    /// Round anticlockwise rather than clockwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring_ccw: bool,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn full_density() -> f32 {
    100.0
}

fn one() -> f64 {
    1.0
}

impl Layer {
    /// A layer with every effect off, for the rest to be filled in.
    pub fn plain() -> Self {
        Layer {
            path: String::new(),
            x: 0.0,
            y: 0.0,
            size: 1.0,
            rotation_deg: 0.0,
            invert: false,
            contrast: 0.0,
            brightness: 0.0,
            pixelated: false,
            repeat: false,
            repeat_density: 100.0,
            repeat_angle: 0.0,
            repeat_stagger: 0.0,
            stretch_x: 1.0,
            stretch_y: 1.0,
            ring: false,
            ring_inner: 0.0,
            ring_copies: 0,
            ring_span_deg: 0.0,
            ring_fill: false,
            ring_mirror: false,
            ring_inward: false,
            ring_ccw: false,
        }
    }
}

/// A decoded picture: luma, RGB and coverage per pixel, rows top first.
#[derive(Clone, Debug)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub luma: Vec<u8>,
    pub rgb: Vec<[u8; 3]>,
    pub alpha: Vec<u8>,
}

impl Picture {
    /// `max_edge` caps the long edge; `None` keeps the source size.
    pub fn load(path: &Path, max_edge: Option<u32>) -> Result<Self, String> {
        let img = open_image(path)?;
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return Err("图像是空的".into());
        }
        let img = match max_edge {
            Some(m) if w.max(h) > m => {
                let resized = img.resize(m, m, FilterType::Triangle);
                drop(img);
                resized
            }
            _ => img,
        };
        Ok(Self::from_dynamic(&img))
    }

    fn from_dynamic(img: &image::DynamicImage) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let mut luma = Vec::with_capacity(w * h);
        let mut rgb = Vec::with_capacity(w * h);
        let mut alpha = Vec::with_capacity(w * h);
        let mut push = |[r, g, b, a]: [u8; 4]| {
            // A fully clear pixel has no colour of its own; light keeps its edge from darkening.
            luma.push(if a == 0 { 255 } else { (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32).round() as u8 });
            rgb.push(if a == 0 { [255, 255, 255] } else { [r, g, b] });
            alpha.push(a);
        };
        match img {
            image::DynamicImage::ImageRgb8(buf) => {
                for p in buf.pixels() {
                    push([p.0[0], p.0[1], p.0[2], 255]);
                }
            }
            image::DynamicImage::ImageRgba8(buf) => {
                for p in buf.pixels() {
                    push(p.0);
                }
            }
            image::DynamicImage::ImageLuma8(buf) => {
                for p in buf.pixels() {
                    let y = p.0[0];
                    push([y, y, y, 255]);
                }
            }
            image::DynamicImage::ImageLumaA8(buf) => {
                for p in buf.pixels() {
                    let [y, a] = p.0;
                    push([y, y, y, a]);
                }
            }
            other => {
                for y in 0..h {
                    for x in 0..w {
                        push(other.get_pixel(x as u32, y as u32).0);
                    }
                }
            }
        }
        Self { width: w, height: h, luma, rgb, alpha }
    }

    /// An opaque picture from grey values, for tests and tools.
    pub fn from_luma(width: usize, height: usize, luma: Vec<u8>) -> Self {
        assert_eq!(luma.len(), width * height);
        let rgb = luma.iter().map(|&y| [y, y, y]).collect();
        Self { width, height, rgb, alpha: vec![255; luma.len()], luma }
    }

    /// The pixel `u`, `v` falls in, unblended.
    #[inline]
    fn nearest(&self, u: f64, v: f64) -> (f32, f32) {
        let x = ((u * self.width as f64) as usize).min(self.width - 1);
        let y = ((v * self.height as f64) as usize).min(self.height - 1);
        let i = y * self.width + x;
        (self.luma[i] as f32, self.alpha[i] as f32)
    }

    /// Luma and coverage, both 0 ..= 255, at `u`, `v` in [0, 1]. Edges clamp, as the GPU does.
    #[inline]
    fn bilinear(&self, u: f64, v: f64) -> (f32, f32) {
        let (w, h) = (self.width, self.height);
        let x = (u * w as f64 - 0.5).clamp(0.0, (w - 1) as f64);
        let y = (v * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
        let (ix, iy) = ((x as usize).min(w.saturating_sub(2)), (y as usize).min(h.saturating_sub(2)));
        let (fx, fy) = ((x - ix as f64) as f32, (y - iy as f64) as f32);
        let (dx, dy) = (usize::from(w > 1), if h > 1 { w } else { 0 });
        let i = iy * w + ix;
        let lerp = |d: &[u8]| {
            let (a, b, c, e) = (d[i] as f32, d[i + dx] as f32, d[i + dy] as f32, d[i + dy + dx] as f32);
            let top = a + (b - a) * fx;
            top + (c + (e - c) * fx - top) * fy
        };
        (lerp(&self.luma), lerp(&self.alpha))
    }

    /// RGB and coverage of the pixel `u`, `v` falls in, unblended.
    #[inline]
    fn nearest_rgb(&self, u: f64, v: f64) -> ([f32; 3], f32) {
        let x = ((u * self.width as f64) as usize).min(self.width - 1);
        let y = ((v * self.height as f64) as usize).min(self.height - 1);
        let i = y * self.width + x;
        let [r, g, b] = self.rgb[i];
        ([r as f32, g as f32, b as f32], self.alpha[i] as f32)
    }

    /// RGB and coverage, all 0 ..= 255, at `u`, `v` in [0, 1]. Edges clamp, as the GPU does.
    #[inline]
    fn bilinear_rgb(&self, u: f64, v: f64) -> ([f32; 3], f32) {
        let (w, h) = (self.width, self.height);
        let x = (u * w as f64 - 0.5).clamp(0.0, (w - 1) as f64);
        let y = (v * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
        let (ix, iy) = ((x as usize).min(w.saturating_sub(2)), (y as usize).min(h.saturating_sub(2)));
        let (fx, fy) = ((x - ix as f64) as f32, (y - iy as f64) as f32);
        let (dx, dy) = (usize::from(w > 1), if h > 1 { w } else { 0 });
        let i = iy * w + ix;
        let lerp_u8 = |a: u8, b: u8, c: u8, e: u8| {
            let top = a as f32 + (b as f32 - a as f32) * fx;
            top + (c as f32 + (e as f32 - c as f32) * fx - top) * fy
        };
        let (pa, pb, pc, pe) = (self.rgb[i], self.rgb[i + dx], self.rgb[i + dy], self.rgb[i + dy + dx]);
        let (rgb, alpha) = (
            [0, 1, 2].map(|ch| lerp_u8(pa[ch], pb[ch], pc[ch], pe[ch])),
            lerp_u8(self.alpha[i], self.alpha[i + dx], self.alpha[i + dy], self.alpha[i + dy + dx]),
        );
        (rgb, alpha)
    }

    /// Luma and coverage, both 0 ..= 255, at `u`, `v` in [0, 1]. Edges clamp, as the GPU does.
    #[inline]
    pub fn sample_luma_alpha(&self, u: f64, v: f64) -> (f32, f32) {
        self.bilinear(u, v)
    }

    /// Mask coverage 0 ..= 255 at `u`, `v` in [0, 1], evaluating the mask channel per texel
    /// before bilinear filtering so transparent RGB placeholders never bleed across seams.
    #[inline]
    pub fn sample_mask(&self, u: f64, v: f64, alpha_channel: bool, invert: bool) -> f32 {
        let (w, h) = (self.width, self.height);
        let x = (u * w as f64 - 0.5).clamp(0.0, (w - 1) as f64);
        let y = (v * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
        let (ix, iy) = ((x as usize).min(w.saturating_sub(2)), (y as usize).min(h.saturating_sub(2)));
        let (fx, fy) = ((x - ix as f64) as f32, (y - iy as f64) as f32);
        let (dx, dy) = (usize::from(w > 1), if h > 1 { w } else { 0 });
        let i = iy * w + ix;
        let val = |idx: usize| -> f32 {
            let a = self.alpha[idx] as f32;
            if alpha_channel {
                if invert { 255.0 - a } else { a }
            } else if a <= 0.0 {
                0.0
            } else {
                let l = self.luma[idx] as f32;
                let base = if invert { 255.0 - l } else { l };
                base * (a / 255.0)
            }
        };
        let (a, b, c, e) = (val(i), val(i + dx), val(i + dy), val(i + dy + dx));
        let top = a + (b - a) * fx;
        top + (c + (e - c) * fx - top) * fy
    }
}

/// Gain of the standard contrast curve; `contrast` is -100 ..= 100.
pub fn contrast_gain(contrast: f32) -> f32 {
    let c = contrast.clamp(-100.0, 100.0) * 2.55;
    259.0 * (c + 255.0) / (255.0 * (259.0 - c))
}

/// What `brightness` (-100 ..= 100) adds to a grey, in levels.
pub fn brightness_shift(brightness: f32) -> f32 {
    if brightness.is_finite() { brightness.clamp(-100.0, 100.0) * 2.55 } else { 0.0 }
}

struct Placed {
    picture: Arc<Picture>,
    cx: f64,
    cy: f64,
    cos: f64,
    sin: f64,
    /// The picture's width and height as shares of the diameter.
    w: f64,
    h: f64,
    gain: f32,
    /// In grey levels, 0 ..= 255 either way.
    shift: f32,
    invert: bool,
    pixelated: bool,
    grid: Option<Grid>,
    /// Bent into a ring round its centre.
    ring: bool,
    /// How, when the layer says (`Layer::ring_inner`), with its copies round the ring.
    band: Option<(RingBand, f64)>,
}

/// Where a point `(lx, ly)` from a ring layer's centre (shares of the diameter, unturned, y down)
/// falls on its picture: the picture's width runs clockwise round the circle whose length it
/// is, starting and ending at the bottom, and its height spans the band across that circle, its
/// top outwards. A `w` by `h` picture so makes a ring `w / π + h` across. Mirrored in
/// `src/ringMap.ts`.
pub fn ring_uv(lx: f64, ly: f64, w: f64, h: f64) -> (f64, f64) {
    let middle = w / std::f64::consts::TAU;
    let u = lx.atan2(-ly) / std::f64::consts::TAU + 0.5;
    let v = (middle + h / 2.0 - lx.hypot(ly)) / h;
    (u, v)
}

/// Half of how far across a ring layer of a `w` by `h` picture reaches.
pub fn ring_reach(w: f64, h: f64) -> f64 {
    w / std::f64::consts::TAU + h / 2.0
}

/// A ring that keeps the picture's shape. Its outer edge is half the picture's long side from
/// the centre (`band_reach`), its inner a share of that. Copies of the picture run round it
/// from the bottom, each across the share of the ring that keeps it unstretched: with `fill`
/// off the radius maps by its logarithm, so a small piece of the picture is as wide as it is
/// tall wherever it lands, only smaller nearer the centre. With `fill` on, the radius maps
/// evenly and only the middle of the band keeps the shape. Mirrored in `src/ringMap.ts`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingBand {
    /// Inner radius over outer, 0 < inner < 1.
    pub inner: f64,
    /// Copies round the ring; 0 takes as many as keep the shape.
    pub copies: u32,
    /// How far round it goes, radians, up to a full turn.
    pub span: f64,
    pub fill: bool,
    pub mirror: bool,
    pub inward: bool,
    pub ccw: bool,
}

impl RingBand {
    /// The band `l` asks for; none for a flat picture or a ring made before bands.
    pub fn of(l: &Layer) -> Option<Self> {
        let inner = if l.ring_inner.is_finite() { l.ring_inner.clamp(0.0, 0.99) } else { 0.0 };
        let span = if l.ring_span_deg.is_finite() && l.ring_span_deg > 0.0 { l.ring_span_deg.clamp(1.0, 360.0) } else { 360.0 };
        (l.ring && inner > 0.0).then_some(RingBand {
            inner,
            copies: l.ring_copies.min(MAX_RING_COPIES),
            span: span.to_radians(),
            fill: l.ring_fill,
            mirror: l.ring_mirror,
            inward: l.ring_inward,
            ccw: l.ring_ccw,
        })
    }

    /// Copies round the ring for a picture `aspect` times as wide as tall. Asked for none, as many
    /// as keep its shape: each then spans `aspect * ln(1 / inner)` radians, or with `fill` the
    /// angle that keeps it at the middle of the band. Mirrored copies all the way round come in
    /// pairs, so the last meets the first edge to matching edge.
    pub fn copies_for(&self, aspect: f64) -> f64 {
        if self.copies > 0 {
            return self.copies as f64;
        }
        let each = aspect.max(1e-3) * if self.fill { 2.0 * (1.0 - self.inner) / (1.0 + self.inner) } else { (1.0 / self.inner).ln() };
        let whole = self.span >= std::f64::consts::TAU - 1e-9;
        let n = if self.mirror && whole { 2.0 * (self.span / each / 2.0).round().max(1.0) } else { (self.span / each).round().max(1.0) };
        n.min(MAX_RING_COPIES as f64)
    }

    /// Where a point `(lx, ly)` from the centre (shares of the diameter, unturned, y down) falls on
    /// the picture, for a band `outer` from the centre with `copies` round it. Outside the band,
    /// or past the end of an arc, it falls off the picture.
    pub fn uv(&self, lx: f64, ly: f64, outer: f64, copies: f64) -> (f64, f64) {
        use std::f64::consts::{PI, TAU};
        // From the bottom, clockwise, as `ring_uv` goes.
        let mut a = lx.atan2(-ly) + PI;
        if self.ccw {
            a = TAU - a;
        }
        if a > self.span {
            return (-1.0, -1.0);
        }
        let s = a / self.span * copies;
        let k = s.floor();
        let mut u = s - k;
        if self.mirror && k.rem_euclid(2.0) >= 1.0 {
            u = 1.0 - u;
        }
        let rho = lx.hypot(ly).max(1e-9);
        let mut v = if self.fill { (outer - rho) / (outer * (1.0 - self.inner)) } else { (outer / rho).ln() / (1.0 / self.inner).ln() };
        if self.inward {
            v = 1.0 - v;
        }
        (u, v)
    }
}

/// Copies a ring takes at most.
pub const MAX_RING_COPIES: u32 = 64;

/// Half of how far across a `RingBand` layer of a `w` by `h` picture reaches.
pub fn band_reach(w: f64, h: f64) -> f64 {
    0.5 * w.max(h)
}

impl Placed {
    /// Where disc point (`x`, `y`) falls on the picture, 0 ..= 1 either way; none off it.
    #[inline]
    fn uv(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (dx, dy) = self.grid.as_ref().map_or((dx, dy), |g| g.tile_offset(dx, dy));
        // Undo the clockwise turn.
        let (lx, ly) = (self.cos * dx + self.sin * dy, -self.sin * dx + self.cos * dy);
        let (u, v) = match (self.ring, self.band) {
            (true, Some((band, copies))) => band.uv(lx, ly, band_reach(self.w, self.h), copies),
            (true, None) => ring_uv(lx, ly, self.w, self.h),
            (false, _) => (lx / self.w + 0.5, ly / self.h + 0.5),
        };
        ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u, v))
    }
}

/// A layer's tiles: where the cells fall around the layer's own centre.
struct Grid {
    /// One cell's width and height, as shares of the diameter.
    cell_w: f64,
    cell_h: f64,
    cos: f64,
    sin: f64,
    /// Share of a cell every odd row slides along.
    stagger: f64,
}

impl Grid {
    /// `(dx, dy)` from the layer's centre becomes the same offset from the centre of the tile it falls in.
    #[inline]
    fn tile_offset(&self, dx: f64, dy: f64) -> (f64, f64) {
        // Into the grid's own axes, where rows run along x.
        let (gx, gy) = (self.cos * dx + self.sin * dy, -self.sin * dx + self.cos * dy);
        let row = (gy / self.cell_h).round();
        let gx = gx - (row.rem_euclid(2.0)) * self.stagger * self.cell_w;
        let lx = gx - (gx / self.cell_w).round() * self.cell_w;
        let ly = gy - row * self.cell_h;
        (self.cos * lx - self.sin * ly, self.sin * lx + self.cos * ly)
    }
}

/// Layers ready to sample.
pub struct Composition {
    layers: Vec<Placed>,
}

impl Composition {
    pub fn new(layers: impl IntoIterator<Item = (Layer, Arc<Picture>)>) -> Self {
        let layers = layers
            .into_iter()
            .map(|(l, picture)| {
                let long = picture.width.max(picture.height) as f64;
                let size = if l.size.is_finite() && l.size > 0.0 { l.size } else { 1.0 };
                let (sin, cos) = l.rotation_deg.to_radians().sin_cos();
                let stretch = |s: f64| if s.is_finite() && s > 0.0 { s } else { 1.0 };
                let (w, h) = (size * stretch(l.stretch_x) * picture.width as f64 / long, size * stretch(l.stretch_y) * picture.height as f64 / long);
                let grid = l.repeat.then(|| {
                    let fill = if l.repeat_density.is_finite() { l.repeat_density.clamp(10.0, 100.0) as f64 / 100.0 } else { 1.0 };
                    let (gs, gc) = (if l.repeat_angle.is_finite() { l.repeat_angle as f64 } else { 0.0 }).to_radians().sin_cos();
                    let stagger = if l.repeat_stagger.is_finite() { l.repeat_stagger.clamp(0.0, 100.0) as f64 / 100.0 } else { 0.0 };
                    // A ring repeats as the square it fills.
                    let reach = if RingBand::of(&l).is_some() { band_reach(w, h) } else { ring_reach(w, h) };
                    let (cw, ch) = if l.ring { (2.0 * reach, 2.0 * reach) } else { (w, h) };
                    Grid { cell_w: cw / fill, cell_h: ch / fill, cos: gc, sin: gs, stagger }
                });
                Placed {
                    cx: l.x,
                    cy: l.y,
                    cos,
                    sin,
                    w,
                    h,
                    gain: contrast_gain(l.contrast),
                    shift: brightness_shift(l.brightness),
                    invert: l.invert,
                    pixelated: l.pixelated,
                    grid,
                    ring: l.ring,
                    band: RingBand::of(&l).map(|b| (b, b.copies_for(w / h))),
                    picture,
                }
            })
            .collect();
        Self { layers }
    }

    pub fn load(layers: &[Layer], max_edge: Option<u32>) -> Result<Self, String> {
        let mut out = Vec::with_capacity(layers.len());
        for l in layers {
            out.push((l.clone(), Arc::new(Picture::load(Path::new(&l.path), max_edge)?)));
        }
        Ok(Self::new(out))
    }

    /// Grey, 0 ..= 255, at a disc position (see the module note). Where no picture covers
    /// the disc it stays light, so empty space adds no write load.
    #[inline]
    pub fn sample(&self, x: f64, y: f64) -> f32 {
        self.sample_with_cover(x, y).0
    }

    /// Grey where pictures cover at least half of the spot, and none where they leave it bare:
    /// for carving only what is drawn and leaving the rest of the disc alone.
    #[inline]
    pub fn sample_covered(&self, x: f64, y: f64) -> Option<f32> {
        let (grey, cover) = self.sample_with_cover(x, y);
        (cover >= 0.5).then_some(grey)
    }

    /// RGB, each channel 0 ..= 255, where pictures cover at least half of the spot, and none
    /// where they leave it bare.
    #[inline]
    pub fn sample_rgb_covered(&self, x: f64, y: f64) -> Option<[f32; 3]> {
        let mut rgb = [255.0f32; 3];
        let mut cover = 0.0f32;
        for l in &self.layers {
            let Some((u, v)) = l.uv(x, y) else { continue };
            let (raw, alpha) = if l.pixelated { l.picture.nearest_rgb(u, v) } else { l.picture.bilinear_rgb(u, v) };
            let a = alpha / 255.0;
            for ch in 0..3 {
                let t = ((raw[ch] - 128.0) * l.gain + 128.0 + l.shift).clamp(0.0, 255.0);
                let t = if l.invert { 255.0 - t } else { t };
                rgb[ch] += (t - rgb[ch]) * a;
            }
            cover += (1.0 - cover) * a;
        }
        (cover >= 0.5).then_some(rgb)
    }

    /// Grey as `sample` gives it, and how much of the spot pictures cover, 0 ..= 1.
    #[inline]
    fn sample_with_cover(&self, x: f64, y: f64) -> (f32, f32) {
        let mut grey = 255.0f32;
        let mut cover = 0.0f32;
        for l in &self.layers {
            let Some((u, v)) = l.uv(x, y) else { continue };
            let (luma, alpha) = if l.pixelated { l.picture.nearest(u, v) } else { l.picture.bilinear(u, v) };
            let t = ((luma - 128.0) * l.gain + 128.0 + l.shift).clamp(0.0, 255.0);
            let t = if l.invert { 255.0 - t } else { t };
            grey += (t - grey) * alpha / 255.0;
            cover += (1.0 - cover) * alpha / 255.0;
        }
        (grey, cover)
    }
}

fn composite_luma(rgba: [u8; 4]) -> u8 {
    let [r, g, b, a] = rgba;
    let y = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    let a = a as f32 / 255.0;
    (y * a + 255.0 * (1.0 - a)).round().clamp(0.0, 255.0) as u8
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkAnalysis {
    pub width: u32,
    pub height: u32,
    /// Share of pixels with luma below 128.
    pub dark_ratio: f64,
    pub suggest_invert: bool,
    /// Whether the source image contains translucent or transparent pixels.
    #[serde(default)]
    pub has_alpha: bool,
    /// Longest horizontal run of solid black, a proxy for the wide lines that break tracking.
    pub max_black_run_px: u32,
    pub thumbnail: String,
}

pub const INVERT_SUGGEST_RATIO: f64 = 0.35;

fn scan_luma(img: &image::DynamicImage) -> (u64, bool, u32) {
    let mut dark = 0u64;
    let mut has_alpha = false;
    let mut max_run = 0u32;
    let mut step = |x: u32, rgba: [u8; 4], run: &mut u32| {
        if x == 0 {
            *run = 0;
        }
        if rgba[3] < 250 {
            has_alpha = true;
        }
        let y = composite_luma(rgba);
        dark += (y < 128) as u64;
        *run = if y < 16 { *run + 1 } else { 0 };
        max_run = max_run.max(*run);
    };
    let mut run = 0u32;
    match img {
        image::DynamicImage::ImageRgb8(buf) => {
            for (x, _, p) in buf.enumerate_pixels() {
                step(x, [p.0[0], p.0[1], p.0[2], 255], &mut run);
            }
        }
        image::DynamicImage::ImageRgba8(buf) => {
            for (x, _, p) in buf.enumerate_pixels() {
                step(x, p.0, &mut run);
            }
        }
        image::DynamicImage::ImageLuma8(buf) => {
            for (x, _, p) in buf.enumerate_pixels() {
                let y = p.0[0];
                step(x, [y, y, y, 255], &mut run);
            }
        }
        image::DynamicImage::ImageLumaA8(buf) => {
            for (x, _, p) in buf.enumerate_pixels() {
                let [y, a] = p.0;
                step(x, [y, y, y, a], &mut run);
            }
        }
        other => {
            let (w, h) = other.dimensions();
            for y in 0..h {
                run = 0;
                for x in 0..w {
                    step(x, other.get_pixel(x, y).0, &mut run);
                }
            }
        }
    }
    (dark, has_alpha, max_run)
}

pub fn analyze(path: &Path) -> Result<ArtworkAnalysis, String> {
    let img = open_image(path)?;
    let (width, height) = img.dimensions();
    let (dark, has_alpha, max_run) = scan_luma(&img);
    let dark_ratio = dark as f64 / (width as u64 * height as u64).max(1) as f64;
    let encode = |kind: &str, bytes: &[u8]| format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    // Only ever smaller: a small picture kept as it is, so pixel art is not smeared by the scaling.
    // Large enough for a picture bent round the whole disc to stay sharp in the 3D view.
    let small = width.max(height) <= 1024;
    let thumbnail = match small.then(|| plain_jpeg(path)).flatten() {
        Some(bytes) => encode("jpeg", &bytes),
        None => encode("png", &png_thumbnail(img, small)?),
    };
    Ok(ArtworkAnalysis {
        width,
        height,
        dark_ratio,
        suggest_invert: dark_ratio > INVERT_SUGGEST_RATIO,
        has_alpha,
        max_black_run_px: max_run,
        thumbnail,
    })
}

/// The file itself, when it is a JPEG the page shows just as it is read here: as a PNG it would be
/// several times the size, which adds up over an animation's frames. One with a turn or a colour
/// profile of its own is not, for a browser follows them.
fn plain_jpeg(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let has = |mark: &[u8]| bytes.windows(mark.len()).any(|w| w == mark);
    (bytes.starts_with(&[0xff, 0xd8, 0xff]) && !has(b"Exif\0") && !has(b"ICC_PROFILE") && !has(b"Adobe\0")).then_some(bytes)
}

fn png_thumbnail(img: image::DynamicImage, small: bool) -> Result<Vec<u8>, String> {
    let thumb = if small {
        img.into_rgba8()
    } else {
        let scaled = img.thumbnail(1024, 1024);
        drop(img);
        scaled.into_rgba8()
    };
    let mut buf = Vec::new();
    thumb
        .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An animation's frames are JPEGs: sent as they are. Anything a browser would turn or recolour is not.
    #[test]
    fn a_small_plain_jpeg_is_its_own_thumbnail() {
        let dir = std::env::temp_dir().join(format!("discratcher-jpeg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = |name: &str, w: u32| {
            let p = dir.join(name);
            image::RgbImage::from_fn(w, 40, |x, _| image::Rgb([x as u8; 3])).save(&p).unwrap();
            p
        };
        let kind = |p: &Path| analyze(p).unwrap().thumbnail.split(';').next().unwrap().to_string();
        let plain = save("a.jpg", 60);
        assert_eq!(kind(&plain), "data:image/jpeg");
        assert_eq!(kind(&save("wide.jpg", 1100)), "data:image/png");
        // The same with an orientation block after the start mark.
        let mut turned = std::fs::read(&plain).unwrap();
        turned.splice(2..2, [&[0xff, 0xe1, 0, 8][..], b"Exif\0\0"].concat());
        let p = dir.join("turned.jpg");
        std::fs::write(&p, turned).unwrap();
        assert_eq!(kind(&p), "data:image/png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_png(dir: &Path, name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> std::path::PathBuf {
        let p = dir.join(name);
        image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y))).save(&p).unwrap();
        p
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("disc-core-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_picture_is_read_by_what_it_holds_not_by_its_name() {
        let path = std::env::temp_dir().join(format!("disc-core-misnamed-{}.jpg", std::process::id()));
        image::GrayImage::from_pixel(4, 3, image::Luma([40])).save_with_format(&path, image::ImageFormat::Png).unwrap();
        let read = analyze(&path).map(|a| (a.width, a.height));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read, Ok((4, 3)));
    }

    #[test]
    fn a_stretched_layer_reaches_further_one_way_only() {
        let black = || Arc::new(Picture::from_luma(4, 4, vec![0; 16]));
        let at = |sx: f64, sy: f64| Composition::new([(Layer { size: 0.2, stretch_x: sx, stretch_y: sy, ..Layer::plain() }, black())]);
        let plain = at(1.0, 1.0);
        let wide = at(2.0, 1.0);
        // 0.15 across is past the plain picture's half width of 0.1, inside the stretched one's 0.2.
        assert_eq!(plain.sample(0.15, 0.0), 255.0);
        assert_eq!(wide.sample(0.15, 0.0), 0.0);
        assert_eq!(wide.sample(0.0, 0.15), 255.0, "not taller");
        let old: Layer = serde_json::from_str(r#"{"path":"p","x":0,"y":0,"size":1,"rotationDeg":0}"#).unwrap();
        assert_eq!((old.stretch_x, old.stretch_y), (1.0, 1.0));
    }

    /// A layer of `picture` covering the disc, centred and upright.
    pub(crate) fn whole(picture: Picture) -> Composition {
        let l = Layer { path: String::new(), x: 0.0, y: 0.0, size: 1.0, ..Layer::plain() };
        Composition::new([(l, Arc::new(picture))])
    }

    fn layer(x: f64, y: f64, size: f64, rotation_deg: f64) -> Layer {
        Layer { path: String::new(), x, y, size, rotation_deg, ..Layer::plain() }
    }

    #[test]
    fn dark_image_suggests_invert() {
        let d = tmp("dark");
        let p = write_png(&d, "a.png", 40, 40, |x, _| if x < 30 { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
        let a = analyze(&p).unwrap();
        assert!(a.suggest_invert);
        assert!((a.dark_ratio - 0.75).abs() < 1e-9);
        assert_eq!(a.max_black_run_px, 30);
    }

    #[test]
    fn empty_disc_and_clear_pixels_stay_light() {
        assert_eq!(Composition::new([]).sample(0.1, 0.2), 255.0);
        let d = tmp("alpha");
        let p = write_png(&d, "a.png", 8, 8, |_, _| [0, 0, 0, 0]);
        let mut l = layer(0.0, 0.0, 1.0, 0.0);
        l.path = p.to_string_lossy().into();
        l.invert = true;
        // Inverting does not turn a clear pixel dark: it is not part of the picture.
        assert_eq!(Composition::load(&[l], None).unwrap().sample(0.0, 0.0), 255.0);
    }

    #[test]
    fn wide_picture_keeps_its_shape() {
        // 2:1, so at size 1 it spans the whole width but only half the height.
        let c = Composition::new([(layer(0.0, 0.0, 1.0, 0.0), Arc::new(Picture::from_luma(2, 1, vec![0, 0])))]);
        assert_eq!(c.sample(0.45, 0.0), 0.0);
        assert_eq!(c.sample(0.0, 0.3), 255.0, "below the picture");
    }

    #[test]
    fn upper_layer_covers_lower() {
        let black = Arc::new(Picture::from_luma(1, 1, vec![0]));
        let grey = Arc::new(Picture::from_luma(1, 1, vec![100]));
        let c = Composition::new([(layer(0.0, 0.0, 1.0, 0.0), black), (layer(0.2, 0.0, 0.2, 0.0), grey)]);
        assert_eq!(c.sample(0.2, 0.0), 100.0);
        assert_eq!(c.sample(-0.2, 0.0), 0.0);
    }

    #[test]
    fn placement_moves_turns_and_scales() {
        // Left half black, right half white.
        let p = Arc::new(Picture::from_luma(2, 2, vec![0, 255, 0, 255]));
        let at = |l: Layer, x, y| Composition::new([(l, p.clone())]).sample(x, y);
        assert_eq!(at(layer(0.0, 0.0, 0.5, 0.0), -0.2, 0.0), 0.0);
        // Moved right by 0.2: its black half now sits where its centre was.
        assert_eq!(at(layer(0.2, 0.0, 0.5, 0.0), 0.05, 0.0), 0.0);
        // A quarter turn clockwise takes the left (black) half to the top, y < 0.
        assert_eq!(at(layer(0.0, 0.0, 0.5, 90.0), 0.0, -0.2), 0.0);
        assert_eq!(at(layer(0.0, 0.0, 0.5, 90.0), 0.0, 0.2), 255.0);
        // Twice the size reaches twice as far.
        assert_eq!(at(layer(0.0, 0.0, 0.5, 0.0), -0.4, 0.0), 255.0);
        assert_eq!(at(layer(0.0, 0.0, 1.0, 0.0), -0.4, 0.0), 0.0);
    }

    #[test]
    fn tone_follows_the_layer() {
        let p = Arc::new(Picture::from_luma(1, 1, vec![64]));
        let mut l = layer(0.0, 0.0, 1.0, 0.0);
        l.invert = true;
        assert_eq!(Composition::new([(l.clone(), p.clone())]).sample(0.0, 0.0), 191.0);
        l.invert = false;
        l.contrast = 100.0;
        assert_eq!(Composition::new([(l.clone(), p.clone())]).sample(0.0, 0.0), 0.0);
        l.contrast = 0.0;
        l.brightness = 50.0;
        assert_eq!(Composition::new([(l.clone(), p.clone())]).sample(0.0, 0.0), 64.0 + 127.5);
        l.brightness = -100.0;
        assert_eq!(Composition::new([(l, p)]).sample(0.0, 0.0), 0.0);
    }

    #[test]
    fn pixelated_keeps_each_pixel_whole() {
        let p = Arc::new(Picture::from_luma(2, 1, vec![0, 200]));
        let mut l = layer(0.0, 0.0, 1.0, 0.0);
        let at = |l: &Layer, x: f64| Composition::new([(l.clone(), p.clone())]).sample(x, 0.0);
        assert!((at(&l, 0.0) - 100.0).abs() < 1.0, "the seam blends");
        l.pixelated = true;
        assert_eq!(at(&l, -0.01), 0.0);
        assert_eq!(at(&l, 0.01), 200.0);
    }

    #[test]
    fn repeat_tiles_the_picture() {
        let p = Arc::new(Picture::from_luma(2, 1, vec![0, 255]));
        let mut l = layer(0.0, 0.0, 0.2, 0.0);
        let at = |l: &Layer, x: f64, y: f64| Composition::new([(l.clone(), p.clone())]).sample(x, y);
        assert_eq!(at(&l, 0.15, 0.0), 255.0, "off the picture, bare disc");
        l.repeat = true;
        assert_eq!(at(&l, 0.15, 0.0), 0.0, "the next tile over, left half");
        assert_eq!(at(&l, 0.25, 0.0), 255.0, "its right half");
        l.repeat_density = 50.0;
        assert_eq!(at(&l, 0.15, 0.0), 255.0, "a gap now");
        l.repeat_density = 100.0;
        l.repeat_angle = 90.0;
        assert!((at(&l, 0.12, 0.0) - 178.5).abs() < 1.0, "the grid has turned, the pictures have not");
        l.repeat_angle = 0.0;
        l.repeat_stagger = 50.0;
        // Row 1 slides half a tile: x = 0.1 is now a tile's centre.
        assert!((at(&l, 0.1, 0.1) - 127.5).abs() < 1.0);
    }

    #[test]
    fn a_ring_layer_bends_the_picture_round_its_centre() {
        // Left half black, right half white, four times as wide as tall.
        let p = Arc::new(Picture::from_luma(4, 1, vec![0, 0, 255, 255]));
        let at = |x: f64, y: f64, rotation_deg: f64| Layer { ring: true, rotation_deg, ..layer(x, y, 0.8, 0.0) };
        let middle = 0.8 / std::f64::consts::TAU;
        let c = Composition::new([(at(0.0, 0.0, 0.0), p.clone())]);
        assert_eq!(c.sample(-middle, 0.0), 0.0, "9 o'clock is the left half");
        assert_eq!(c.sample(middle, 0.0), 255.0, "3 o'clock the right");
        assert_eq!(c.sample_covered(0.0, 0.0), None, "the middle is open");
        assert_eq!(c.sample_covered(0.0, -(middle + 0.3)), None, "nothing past the ring");
        // Moved and turned with it, as any picture is.
        let moved = Composition::new([(at(0.1, 0.05, 90.0), p)]);
        assert_eq!(moved.sample(0.1, 0.05 - middle), 0.0, "turned a quarter, 12 o'clock is the left half");
        assert_eq!(moved.sample(0.1, 0.05 + middle), 255.0);
        assert!((ring_reach(0.8, 0.2) - (middle + 0.1)).abs() < 1e-12);
    }

    #[test]
    fn a_ring_band_keeps_the_picture_round_and_mirrors_into_its_seam() {
        use std::f64::consts::TAU;
        // Left half black, right half white, twice as wide as tall.
        let p = Arc::new(Picture::from_luma(2, 1, vec![0, 255]));
        let band = |inner: f64| Layer { ring: true, ring_inner: inner, ..layer(0.0, 0.0, 1.0, 0.0) };
        let l = band(0.4);
        let b = RingBand::of(&l).unwrap();
        // Each copy spans aspect * ln(1 / inner) radians: 2 * 0.916 = 1.83, so three and a bit.
        assert_eq!(b.copies_for(2.0), (TAU / (2.0 * (1.0f64 / 0.4).ln())).round());
        // A small piece of the picture keeps one shape wherever it lands: along the band and
        // across it the picture moves in the same proportion at every radius. That proportion is
        // 1 but for rounding to whole copies, which widens or narrows every copy alike.
        let n = b.copies_for(2.0);
        let rounding = n * 2.0 * (1.0f64 / 0.4).ln() / TAU;
        for rho in [0.22, 0.3, 0.45] {
            let (u0, v0) = b.uv(0.0, rho, 0.5, n);
            let d = 1e-5;
            let (u1, _) = b.uv(-d, rho, 0.5, n);
            let (_, v1) = b.uv(0.0, rho + d, 0.5, n);
            // u covers the picture's width (2 units), v its height (1 unit).
            let (along, across) = ((u1 - u0).abs() * 2.0, (v1 - v0).abs());
            assert!((along / across - rounding).abs() < 1e-3, "at {rho}: {along} along, {across} across");
        }
        let c = Composition::new([(l.clone(), p.clone())]);
        assert_eq!(c.sample_covered(0.0, 0.1), None, "inside the inner edge is open");
        assert_eq!(c.sample_covered(0.0, -0.55), None, "past the outer edge too");
        assert!(c.sample_covered(0.0, -0.3).is_some());
        // Mirrored all the way round, copies pair up, so the last ends as the first begins.
        let mirrored = Layer { ring_mirror: true, ..l.clone() };
        let m = RingBand::of(&mirrored).unwrap();
        assert_eq!(m.copies_for(2.0) % 2.0, 0.0);
        let mc = Composition::new([(mirrored, p.clone())]);
        let just = |a: f64| mc.sample(0.3 * a.sin(), 0.3 * a.cos());
        assert_eq!(just(0.01), just(-0.01), "either side of the bottom match");
        // A ring made before bands bends as it did.
        let old = Layer { ring: true, ..layer(0.0, 0.0, 0.8, 0.0) };
        assert!(RingBand::of(&old).is_none());
        // An arc leaves the rest of the ring bare.
        let arc = Composition::new([(Layer { ring_span_deg: 180.0, ..l }, p)]);
        assert!(arc.sample_covered(-0.3, 0.0).is_some(), "9 o'clock is in the first half turn");
        assert_eq!(arc.sample_covered(0.3, 0.0), None, "3 o'clock is past its end");
    }

    /// Text along an arc is one copy on a thin, short band (`src/holo/discText.ts`, `layText`): the
    /// line's middle falls on its radius at its angle, and its ends as far round as it is long.
    #[test]
    fn a_line_bent_along_an_arc_keeps_its_size() {
        for (radius, high, aspect, inward) in [(50.0f64, 6.0f64, 8.0f64, false), (57.0, 1.5, 0.8, false), (30.0, 4.0, 5.0, true)] {
            let span = high * aspect / radius;
            let l = Layer { ring: true, ring_inner: (-high / radius).exp(), ring_copies: 1, ring_span_deg: span.to_degrees(), ring_inward: inward, ring_ccw: inward, ..Layer::plain() };
            let b = RingBand::of(&l).unwrap();
            let outer = radius * (high / (2.0 * radius)).exp();
            // From the bottom, the way the band runs.
            let at = |rho: f64, a: f64| {
                let a = if inward { -a } else { a };
                b.uv(-rho * a.sin(), rho * a.cos(), outer, 1.0)
            };
            let near = |(u, v): (f64, f64), want: (f64, f64)| assert!((u - want.0).abs() < 1e-6 && (v - want.1).abs() < 1e-6, "{u} {v} {want:?}");
            near(at(radius, span / 2.0), (0.5, 0.5));
            near(at(radius, span / 4.0), (0.25, 0.5));
            let top = if inward { -high / 2.0 } else { high / 2.0 };
            near(at(radius * (top / radius).exp(), span / 2.0), (0.5, 0.0));
        }
    }

    #[test]
    fn layer_json_is_what_the_front_end_sends() {
        let l: Layer = serde_json::from_str(r#"{"id":"a","path":"/a.png","x":0.1,"y":-0.2,"size":0.8,"rotationDeg":15,"invert":true,"contrast":10,"brightness":-20,"width":10,"height":20}"#).unwrap();
        assert_eq!(l, Layer { path: "/a.png".into(), x: 0.1, y: -0.2, size: 0.8, rotation_deg: 15.0, invert: true, contrast: 10.0, brightness: -20.0, ..Layer::plain() });
    }

    #[test]
    fn sample_rgb_covered_keeps_colour_and_effects() {
        let d = tmp("rgb");
        let p = write_png(&d, "rb.png", 8, 8, |x, _| if x < 4 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
        let mut l = layer(0.0, 0.0, 0.5, 0.0);
        l.path = p.to_string_lossy().into();
        let comp = Composition::load(std::slice::from_ref(&l), None).unwrap();
        assert_eq!(comp.sample_rgb_covered(-0.15, 0.0), Some([255.0, 0.0, 0.0]));
        assert_eq!(comp.sample_rgb_covered(0.15, 0.0), Some([0.0, 0.0, 255.0]));
        assert_eq!(comp.sample_rgb_covered(0.4, 0.0), None);
        l.invert = true;
        let inv = Composition::load(std::slice::from_ref(&l), None).unwrap();
        assert_eq!(inv.sample_rgb_covered(-0.15, 0.0), Some([0.0, 255.0, 255.0]));
        assert_eq!(inv.sample_rgb_covered(0.15, 0.0), Some([255.0, 255.0, 0.0]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn analyze_and_load_handle_all_pixel_formats_without_rgba_copy() {
        let d = tmp("formats");

        // Rgb8: left 3 pixels black, right 1 white (4x2).
        let rgb_p = d.join("rgb8.png");
        image::RgbImage::from_fn(4, 2, |x, _| if x < 3 { image::Rgb([0, 0, 0]) } else { image::Rgb([255, 255, 255]) })
            .save(&rgb_p)
            .unwrap();
        let a = analyze(&rgb_p).unwrap();
        assert_eq!((a.width, a.height, a.has_alpha, a.max_black_run_px), (4, 2, false, 3));
        assert!((a.dark_ratio - 0.75).abs() < 1e-9);
        assert!(!a.thumbnail.is_empty());
        let pic = Picture::load(&rgb_p, None).unwrap();
        assert_eq!((pic.width, pic.height, pic.luma[0], pic.luma[3], pic.alpha[0]), (4, 2, 0, 255, 255));
        assert_eq!((pic.rgb[0], pic.rgb[3]), ([0, 0, 0], [255, 255, 255]));

        // Rgba8: (0,0) transparent black -> composites white, (1,0) opaque black, (2,0) opaque white, (3,0) translucent black (a=128).
        let rgba_p = write_png(&d, "rgba8.png", 4, 1, |x, _| match x {
            0 => [0, 0, 0, 0],
            1 => [0, 0, 0, 255],
            2 => [255, 255, 255, 255],
            _ => [0, 0, 0, 128],
        });
        let a = analyze(&rgba_p).unwrap();
        assert_eq!((a.width, a.height, a.has_alpha, a.max_black_run_px), (4, 1, true, 1));
        assert!((a.dark_ratio - 0.5).abs() < 1e-9); // x=1 (0) and x=3 (127) < 128
        assert!(!a.thumbnail.is_empty());
        let pic = Picture::load(&rgba_p, None).unwrap();
        assert_eq!((pic.luma[0], pic.rgb[0], pic.alpha[0]), (255, [255, 255, 255], 0));
        assert_eq!((pic.luma[1], pic.rgb[1], pic.alpha[1]), (0, [0, 0, 0], 255));
        assert_eq!((pic.luma[3], pic.rgb[3], pic.alpha[3]), (0, [0, 0, 0], 128));

        // Luma8: left 2 black, right 2 white (4x1).
        let luma_p = d.join("luma8.png");
        image::GrayImage::from_fn(4, 1, |x, _| if x < 2 { image::Luma([0]) } else { image::Luma([255]) })
            .save(&luma_p)
            .unwrap();
        let a = analyze(&luma_p).unwrap();
        assert_eq!((a.width, a.height, a.has_alpha, a.max_black_run_px), (4, 1, false, 2));
        assert!((a.dark_ratio - 0.5).abs() < 1e-9);
        assert!(!a.thumbnail.is_empty());
        let pic = Picture::load(&luma_p, None).unwrap();
        assert_eq!((pic.luma[0], pic.rgb[0], pic.alpha[0], pic.luma[3]), (0, [0, 0, 0], 255, 255));

        // LumaA8: (0,0) clear black, (1,0) opaque black, (2,0) opaque grey 200, (3,0) opaque white.
        let lumaa_p = d.join("lumaa8.png");
        image::GrayAlphaImage::from_fn(4, 1, |x, _| match x {
            0 => image::LumaA([0, 0]),
            1 => image::LumaA([0, 255]),
            2 => image::LumaA([200, 255]),
            _ => image::LumaA([255, 255]),
        })
        .save(&lumaa_p)
        .unwrap();
        let a = analyze(&lumaa_p).unwrap();
        assert_eq!((a.width, a.height, a.has_alpha, a.max_black_run_px), (4, 1, true, 1));
        assert!((a.dark_ratio - 0.25).abs() < 1e-9);
        assert!(!a.thumbnail.is_empty());
        let pic = Picture::load(&lumaa_p, None).unwrap();
        assert_eq!((pic.luma[0], pic.rgb[0], pic.alpha[0]), (255, [255, 255, 255], 0));
        assert_eq!((pic.luma[1], pic.rgb[1], pic.alpha[1]), (0, [0, 0, 0], 255));
        assert_eq!((pic.luma[2], pic.rgb[2], pic.alpha[2]), (200, [200, 200, 200], 255));

        // Rgb16 (fallback branch): left 2 black, right 2 white (4x2).
        let rgb16_p = d.join("rgb16.png");
        image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(4, 2, |x, _| {
            if x < 2 { image::Rgb([0, 0, 0]) } else { image::Rgb([65535, 65535, 65535]) }
        })
        .save(&rgb16_p)
        .unwrap();
        let a = analyze(&rgb16_p).unwrap();
        assert_eq!((a.width, a.height, a.has_alpha, a.max_black_run_px), (4, 2, false, 2));
        assert!((a.dark_ratio - 0.5).abs() < 1e-9);
        assert!(!a.thumbnail.is_empty());
        let pic = Picture::load(&rgb16_p, None).unwrap();
        assert_eq!((pic.width, pic.height, pic.luma[0], pic.luma[2], pic.alpha[0]), (4, 2, 0, 255, 255));
        assert_eq!((pic.rgb[0], pic.rgb[2]), ([0, 0, 0], [255, 255, 255]));

        std::fs::remove_dir_all(&d).unwrap();
    }
}

