//! A still picture made into a tilt animation: a depth map is estimated from the picture, and the
//! picture, raised into a relief by it, is turned about the disc's upright and drawn at every turn,
//! as a transform model is by its own (`motion.ts` `spinY`). The frames then go the way any
//! animation's do (`turntable::solve_animation`).
//!
//! The depth comes from Depth Anything V2 Small (Apache-2.0), an ONNX file the user installs; it
//! runs here on the processor, and no picture leaves the machine.

use image::{imageops::FilterType, DynamicImage, Rgba, RgbaImage};
use rayon::prelude::*;
use std::path::Path;
use tract_onnx::prelude::*;

/// The model's file as published by onnx-community, and how to know it arrived whole.
pub const MODEL_FILE: &str = "depth-anything-v2-small.onnx";
pub const MODEL_BYTES: u64 = 99_060_839;
pub const MODEL_SHA256: &str = "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c";
/// Read at a fixed commit, so what is downloaded is what the checksum was taken of.
pub const MODEL_PATH: &str = "onnx-community/depth-anything-v2-small/resolve/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx/model.onnx";

/// The side of a square picture as the model sees it, which it was trained at.
const MODEL_SIDE: f64 = 518.0;
/// The model takes the picture in patches this wide.
const PATCH: usize = 14;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// A pixel fainter than this is not part of the picture and has no depth.
const FAINT: u8 = 8;
/// A slope this many times steeper than the line of sight is the side of something in front, not a
/// surface to be drawn out: past it the picture would be stretched to more than twice its size.
const CLIFF: f32 = 1.2;
/// How far near parts are grown, in the depth map's points.
const RIM: usize = 3;

/// How near each point of a picture is, 0 the farthest and 1 the nearest.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthMap {
    pub width: usize,
    pub height: usize,
    pub near: Vec<f32>,
}

impl DepthMap {
    /// Between the map's own points, at `x` and `y` as shares of the picture.
    fn at(&self, x: f32, y: f32) -> f32 {
        let fx = (x * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let fy = (y * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let v = |x: usize, y: usize| self.near[y * self.width + x];
        (v(x0, y0) * (1.0 - tx) + v(x1, y0) * tx) * (1.0 - ty) + (v(x0, y1) * (1.0 - tx) + v(x1, y1) * tx) * ty
    }
}

/// The size a `w` by `h` picture is shown to the model at: its own shape, in whole patches, and
/// about as many of them whatever the shape, so a long picture takes no longer.
fn model_size(w: u32, h: u32) -> (usize, usize) {
    let shape = (w.max(1) as f64 / h.max(1) as f64).clamp(0.25, 4.0).sqrt();
    let patches = |side: f64| ((side / PATCH as f64).round() as usize).max(1) * PATCH;
    (patches(MODEL_SIDE * shape), patches(MODEL_SIDE / shape))
}

/// Estimate how near each part of `picture` is with the model in the file `model`.
pub fn estimate(model: &Path, picture: &RgbaImage) -> Result<DepthMap, String> {
    let fail = |e: TractError| format!("深度模型无法运行：{e}");
    let (w, h) = model_size(picture.width(), picture.height());
    let runnable = tract_onnx::onnx()
        // The file's notes on shapes name them by symbols that a fixed size contradicts.
        .with_ignore_output_shapes(true)
        .with_ignore_value_info(true)
        .model_for_path(model)
        .and_then(|m| m.with_input_fact(0, f32::fact([1, 3, h, w]).into()))
        .and_then(|m| m.into_optimized())
        .and_then(|m| m.into_runnable())
        .map_err(fail)?;
    let small = image::imageops::resize(picture, w as u32, h as u32, FilterType::Triangle);
    let input = tract_ndarray::Array4::from_shape_fn((1, 3, h, w), |(_, c, y, x)| {
        let p = small.get_pixel(x as u32, y as u32);
        // What is see-through stands before grey.
        let a = p[3] as f32 / 255.0;
        let v = p[c] as f32 / 255.0 * a + 0.5 * (1.0 - a);
        (v - MEAN[c]) / STD[c]
    });
    let out = runnable.run(tvec!(Tensor::from(input).into())).map_err(fail)?;
    let values = out[0].to_plain_array_view::<f32>().map_err(fail)?;
    if values.len() != w * h || values.iter().any(|v| !v.is_finite()) {
        return Err("深度模型的输出无效，请重新安装模型".into());
    }
    let seen = |i: usize| small.as_raw()[i * 4 + 3] >= FAINT;
    // The model gives closeness already: larger is nearer.
    let (lo, hi) = values.iter().enumerate().filter(|(i, _)| seen(*i)).fold((f32::MAX, f32::MIN), |(l, h), (_, &v)| (l.min(v), h.max(v)));
    let span = (hi - lo).max(1e-6);
    let near = values.iter().enumerate().map(|(i, &v)| if seen(i) { ((v - lo) / span).clamp(0.0, 1.0) } else { 0.0 }).collect();
    Ok(DepthMap { width: w, height: h, near: widened(near, w, h) })
}

/// Near parts grown by `RIM` points all round. The map's edges are softer than the picture's and
/// fall inside them; left so, a rim of what stands in front stays behind on the far side, and is
/// drawn out with it into the gaps.
fn widened(near: Vec<f32>, w: usize, h: usize) -> Vec<f32> {
    let most = |v: &[f32], at: usize, step: usize, i: usize, n: usize| (i.saturating_sub(RIM)..=(i + RIM).min(n - 1)).map(|j| v[at + j * step]).fold(0.0, f32::max);
    let level: Vec<f32> = (0..w * h).map(|i| most(&near, i / w * w, 1, i % w, w)).collect();
    (0..w * h).map(|i| most(&level, i % w, w, i / w, h)).collect()
}

/// How the frames are drawn.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relief {
    /// How far the relief turns about the disc's upright from the first frame to the last, degrees.
    pub angle_deg: f32,
    /// How near the part is that stays in place, 0 to 1: nearer parts stand off the disc and
    /// farther ones lie behind it.
    pub focus: f32,
    pub frames: usize,
    /// How far the picture is turned on the disc, degrees clockwise: the disc tilts about its
    /// upright, so the parts slide level with the disc and not with the picture.
    pub rotation_deg: f32,
}

/// The widest turn drawn, degrees: past it most of what comes into sight was never pictured.
pub const MAX_ANGLE_DEG: f32 = 60.0;
/// How deep the relief is from its nearest part to its farthest, as a share of the picture's long
/// edge. The model tells only which part is nearer, so this is a choice: as deep as a small stage.
const THICKNESS: f32 = 0.3;

impl Relief {
    pub fn checked(self) -> Result<Self, String> {
        if ![self.angle_deg, self.focus, self.rotation_deg].iter().all(|v| v.is_finite()) || !(2..=super::holo::turntable::TRANSFORM_VIEWS).contains(&self.frames) {
            return Err("立体动画的参数无效".into());
        }
        Ok(Self { angle_deg: self.angle_deg.clamp(0.0, MAX_ANGLE_DEG), focus: self.focus.clamp(0.0, 1.0), ..self })
    }
}

/// `picture` as a relief `thick` pixels deep, turned by `turn` radians about the line through its
/// middle across `along` (x right, y down), and seen from far in front. The part at `focus` lies on
/// that line; with a turn above zero, what is nearer goes towards `along`.
///
/// Each pixel looks for the part that comes to lie on it, the nearest first, so what stands in front
/// hides what is behind. What a near part uncovers was never pictured: the far side beside the gap
/// is drawn out to fill it.
fn seen_from_side(picture: &RgbaImage, depth: &DepthMap, turn: f32, thick: f32, focus: f32, along: [f32; 2]) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let (sin, cos) = turn.sin_cos();
    // How far the nearest part slides against the farthest, in the picture's own pixels.
    let slide = thick * sin / cos;
    if slide.abs() < 0.05 {
        return picture.clone();
    }
    let (fw, fh) = (w as f32, h as f32);
    // Half a pixel a step: a finer one shows no more.
    let steps = (slide.abs() * 2.0).ceil().max(1.0) as usize;
    let mut out = RgbaImage::new(w, h);
    out.as_mut().par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Turned, the picture is narrower by the cosine: undone here.
            let across = (cx - fw / 2.0) * along[0] + (cy - fh / 2.0) * along[1];
            let narrowed = across - across / cos;
            // Where on the picture the part `near` would have to be to lie on this pixel.
            let from = |near: f32| {
                let d = slide * (near - focus) + narrowed;
                (cx - d * along[0], cy - d * along[1])
            };
            let height = |near: f32| {
                let (u, v) = from(near);
                depth.at(u / fw, v / fh)
            };
            let (mut before, mut before_h) = (1.0f32, height(1.0));
            let mut hit = if before_h >= 1.0 { 1.0 } else { 0.0 };
            if hit == 0.0 {
                let step = 1.0 / steps as f32;
                for i in 1..=steps {
                    let near = 1.0 - i as f32 * step;
                    let here = height(near);
                    if here >= near {
                        hit = if here - before_h > CLIFF * step {
                            // The side of something standing in front, which was never pictured:
                            // back to its foot, where the far side begins.
                            let (mut foot, mut foot_h) = (before, before_h);
                            while foot + step <= 1.0 {
                                let back = height(foot + step);
                                if foot_h - back <= CLIFF * step {
                                    break;
                                }
                                (foot, foot_h) = (foot + step, back);
                            }
                            foot
                        } else {
                            let (above, below) = (before - before_h, here - near);
                            before - step * (above / (above + below).max(1e-6))
                        };
                        break;
                    }
                    (before, before_h) = (near, here);
                }
            }
            let (u, v) = from(hit);
            px.copy_from_slice(&sample(picture, u, v).0);
        }
    });
    out
}

/// The picture between its pixels at (`u`, `v`), its edge going on outside it. Colour counts by how
/// solid it is, so a cut-out keeps a clean edge.
fn sample(p: &RgbaImage, u: f32, v: f32) -> Rgba<u8> {
    let (w, h) = p.dimensions();
    let fx = (u - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as u32, fy as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let mut sum = [0.0f32; 4];
    for (x, y, k) in [(x0, y0, (1.0 - tx) * (1.0 - ty)), (x1, y0, tx * (1.0 - ty)), (x0, y1, (1.0 - tx) * ty), (x1, y1, tx * ty)] {
        let q = p.get_pixel(x, y);
        let a = k * q[3] as f32;
        for c in 0..3 {
            sum[c] += a * q[c] as f32;
        }
        sum[3] += a;
    }
    let c = |v: f32| if sum[3] > 0.0 { (v / sum[3]).round() as u8 } else { 0 };
    Rgba([c(sum[0]), c(sum[1]), c(sum[2]), sum[3].round() as u8])
}

/// The animation's frame `k`, from the disc tilted all the way one way to all the way the other.
///
/// The disc's right side turns away as the tilt grows (`simulatedDisc`, `turntable::transform_tilt_at`),
/// so the eye moves to the disc's left, and what stands off the disc slides to its right.
pub fn frame(picture: &RgbaImage, depth: &DepthMap, r: &Relief, k: usize) -> RgbaImage {
    let t = if r.frames > 1 { k as f32 / (r.frames - 1) as f32 } else { 0.5 };
    let long = picture.width().max(picture.height()) as f32;
    let turn = r.rotation_deg.to_radians();
    // From the first frame to the last is the whole angle: half of it either way.
    seen_from_side(picture, depth, (r.angle_deg * (t - 0.5)).to_radians(), THICKNESS * long, r.focus, [turn.cos(), -turn.sin()])
}

/// The picture at `path`, no longer than `edge` on its long side.
pub fn open(path: &Path, edge: u32) -> Result<RgbaImage, String> {
    let img = crate::artwork::open_image(path)?;
    let img = if img.width().max(img.height()) > edge {
        let resized = img.resize(edge, edge, FilterType::Triangle);
        drop(img);
        resized
    } else {
        img
    };
    Ok(img.into_rgba8())
}

/// One frame as a file's bytes, and the file's extension: small as JPEG, or PNG when part of it is
/// see-through.
pub fn encode(frame: RgbaImage) -> Result<(Vec<u8>, &'static str), String> {
    let mut out = std::io::Cursor::new(Vec::new());
    if frame.pixels().all(|p| p[3] == 255) {
        let rgb = DynamicImage::ImageRgba8(frame).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode_image(&rgb).map_err(|e| e.to_string())?;
        return Ok((out.into_inner(), "jpg"));
    }
    frame.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok((out.into_inner(), "png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 120;

    /// A white square, near, on a ramp of greys, far.
    fn square() -> (RgbaImage, DepthMap) {
        let inside = |x: u32, y: u32| (45..75).contains(&x) && (45..75).contains(&y);
        let img = RgbaImage::from_fn(W, W, |x, y| if inside(x, y) { Rgba([255, 255, 255, 255]) } else { Rgba([x as u8, x as u8, x as u8, 255]) });
        let near = (0..W * W).map(|i| if inside(i % W, i / W) { 1.0 } else { 0.0 }).collect();
        (img, DepthMap { width: W as usize, height: W as usize, near })
    }

    /// The middle of the white in a frame.
    fn white_at(f: &RgbaImage) -> (f32, f32, usize) {
        let all: Vec<_> = f.enumerate_pixels().filter(|(_, _, p)| p[0] > 200).map(|(x, y, _)| (x as f32 + 0.5, y as f32 + 0.5)).collect();
        let n = all.len() as f32;
        (all.iter().map(|p| p.0).sum::<f32>() / n, all.iter().map(|p| p.1).sum::<f32>() / n, all.len())
    }

    fn relief(focus: f32, rotation_deg: f32) -> Relief {
        Relief { angle_deg: 40.0, focus, frames: 5, rotation_deg }
    }

    /// Where a part `z` off the turning line and `x` from the middle lies at the last frame.
    fn turned(x: f32, z: f32) -> f32 {
        let (sin, cos) = 20f32.to_radians().sin_cos();
        60.0 + x * cos + z * sin
    }
    const DEEP: f32 = THICKNESS * W as f32;

    /// As the tilt grows the near part goes right, as turning a real relief takes it there.
    #[test]
    fn near_parts_slide_right_as_the_tilt_grows() {
        let (img, depth) = square();
        let r = relief(0.0, 0.0);
        let at: Vec<_> = (0..5).map(|k| white_at(&frame(&img, &depth, &r, k))).collect();
        for p in at.windows(2) {
            assert!((p[1].0 - p[0].0 - 6.2).abs() < 1.0, "{at:?}");
        }
        assert!((at[4].0 - turned(0.0, DEEP)).abs() < 0.6, "{at:?}");
        // Turned away it is narrower, and no taller.
        for (p, deg) in at.iter().zip([-20f32, -10.0, 0.0, 10.0, 20.0]) {
            assert!((p.1 - 60.0).abs() < 0.6 && (p.2 as f32 - 900.0 * deg.to_radians().cos()).abs() < 31.0, "{at:?}");
        }
        assert_eq!(frame(&img, &depth, &r, 2), img);
        // The far side only narrows: the grey of column 20 is drawn where it was turned to.
        let to = turned(20.5 - 60.0, 0.0) as u32;
        assert!((frame(&img, &depth, &r, 4).get_pixel(to, 10)[0] as i32 - 20).abs() <= 1);
    }

    /// With the near part in focus it is the far side that moves, the other way.
    #[test]
    fn the_part_in_focus_stays() {
        let (img, depth) = square();
        let last = frame(&img, &depth, &relief(1.0, 0.0), 4);
        assert!((white_at(&last).0 - 60.0).abs() < 0.6);
        let to = turned(32.5 - 60.0, -DEEP) as u32;
        assert!((last.get_pixel(to, 10)[0] as i32 - 32).abs() <= 1, "{to}: {:?}", last.get_pixel(to, 10));
    }

    /// What the near part uncovers is filled from the far side, never with the near part.
    #[test]
    fn a_gap_is_filled_from_behind() {
        let (img, depth) = square();
        let last = frame(&img, &depth, &relief(0.0, 0.0), 4);
        for x in 40..54 {
            assert!(last.get_pixel(x, 60)[0] < 80, "{x}: {:?}", last.get_pixel(x, 60));
        }
    }

    /// Turned a quarter clockwise on the disc, the disc's right is the picture's up.
    #[test]
    fn a_turned_picture_slides_level_with_the_disc() {
        let (img, depth) = square();
        let (x, y, _) = white_at(&frame(&img, &depth, &relief(0.0, 90.0), 4));
        assert!((x - 60.0).abs() < 0.6 && (y - (120.0 - turned(0.0, DEEP))).abs() < 1.0, "{x} {y}");
    }

    #[test]
    fn near_parts_grow_all_round() {
        let mut near = vec![0.0; 15 * 11];
        near[5 * 15 + 7] = 1.0;
        let grown = widened(near, 15, 11);
        for (i, v) in grown.iter().enumerate() {
            let inside = (i % 15).abs_diff(7) <= RIM && (i / 15).abs_diff(5) <= RIM;
            assert_eq!(*v, if inside { 1.0 } else { 0.0 }, "{i}");
        }
    }

    #[test]
    fn the_model_sees_whole_patches_of_any_shape() {
        assert_eq!(model_size(1000, 1000), (518, 518));
        for (w, h) in [(1920, 1080), (300, 4000), (5000, 40), (1, 1)] {
            let (a, b) = model_size(w, h);
            assert!(a % PATCH == 0 && b % PATCH == 0 && a * b < 600 * 518, "{w}x{h}: {a}x{b}");
        }
    }

    #[test]
    fn frames_keep_what_is_see_through() {
        let mut img = RgbaImage::from_pixel(4, 4, Rgba([9, 9, 9, 255]));
        assert_eq!(encode(img.clone()).unwrap().1, "jpg");
        img.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        assert_eq!(encode(img).unwrap().1, "png");
        assert!(Relief { angle_deg: f32::NAN, focus: 0.5, frames: 9, rotation_deg: 0.0 }.checked().is_err());
        assert!(Relief { angle_deg: 15.0, focus: 0.5, frames: 1, rotation_deg: 0.0 }.checked().is_err());
    }

    /// Runs the real model: `DEPTH_MODEL=model.onnx DEPTH_PICTURE=photo.jpg DEPTH_OUT=dir`.
    #[test]
    fn the_real_model_when_given() {
        let (Ok(model), Ok(picture)) = (std::env::var("DEPTH_MODEL"), std::env::var("DEPTH_PICTURE")) else { return };
        let img = open(Path::new(&picture), 1024).unwrap();
        let began = std::time::Instant::now();
        let depth = estimate(Path::new(&model), &img).unwrap();
        eprintln!("{}x{} in {:?}", depth.width, depth.height, began.elapsed());
        let r = Relief { angle_deg: std::env::var("DEPTH_ANGLE").ok().and_then(|v| v.parse().ok()).unwrap_or(15.0), focus: 0.5, frames: 9, rotation_deg: 0.0 };
        let began = std::time::Instant::now();
        let all: Vec<_> = (0..r.frames).map(|k| frame(&img, &depth, &r, k)).collect();
        eprintln!("{} frames in {:?}", all.len(), began.elapsed());
        if let Ok(dir) = std::env::var("DEPTH_OUT") {
            let map = image::GrayImage::from_fn(depth.width as u32, depth.height as u32, |x, y| image::Luma([(depth.near[y as usize * depth.width + x as usize] * 255.0) as u8]));
            map.save(Path::new(&dir).join("depth.png")).unwrap();
            for (k, f) in all.into_iter().enumerate() {
                DynamicImage::ImageRgba8(f).to_rgb8().save(Path::new(&dir).join(format!("frame-{k}.jpg"))).unwrap();
            }
        }
    }
}
