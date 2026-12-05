//! Benchmark harness for the production DVD diffraction colour solver.
//!
//! Evaluates the production solver across the procedural test charts at 12h, 1h30, and 3h
//! over a +-3 deg tilt sweep plus binocular eye and vertical head-shift perturbations,
//! reporting Oklab dE, usable tilt width at 0.10 and 0.15 Oklab, white relative luminance,
//! solve timing, and contact-sheet PNGs. Future colour solver or codebook candidates can
//! implement [`ColourMethod`] and be passed alongside [`RobustOklab`] in `run_bench`.
//!
//! Run with:
//! `cargo test -p disc-core --release colour_bench -- --ignored --nocapture`
//!
//! Contact sheets and target PNGs are written to `$COLOUR_BENCH_OUT`
//! (default: `<crate>/target/colour-bench`).

use super::design::{self, Responses};
use super::flat;
use super::scene;
use super::testchart::{
    self, linear_srgb_to_oklab, linear_to_srgb_u8, save_png, srgb_u8_to_linear,
};
use super::turntable::{
    colour_poses, eye_and_lamp, solve_colour_cell, tilted_eye_and_lamp, Options,
    DEFAULT_PICTURE_EXPOSURE, EYE_HALF_MM, LAMP_MM, PLAIN_LEAK,
};
use crate::preset::reference_preset;
use image::{Rgba, RgbaImage};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Instant;

type V3 = [f64; 3];
type Pose = (V3, V3);

/// Cell grid per chart placement (64 x 64 = 4096 cells). Keeps full release bench
/// runtime to a few seconds while preserving fine lines/dots in contact sheets.
const CELL_GRID: usize = 64;

/// Nearest-neighbour upscale factor for contact-sheet tiles (64 * 2 = 128 px).
const TILE_SCALE: u32 = 2;

/// Border padding in pixels around and between contact-sheet tiles.
const TILE_PAD: u32 = 2;

/// Mid-radius of the DVD data ring (`reference_preset`: 24.17..57.88 mm).
const CHART_RING_RADIUS_MM: f64 = 41.0;

/// Physical square edge length of each placed chart on the disc, mm.
/// At 45 deg (1:30 o'clock), corners reach r in [26.86, 55.14] mm, staying strictly
/// inside `flat::on_ring` ([24.17, 57.88] mm).
const CHART_SIZE_MM: f64 = 20.0;

/// Disc tilt sweep in degrees (-3.0 to +3.0 in 0.5 deg steps; index 6 is 0.0 deg).
const TILT_DEGS: [f64; 13] = [-3.0, -2.5, -2.0, -1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0];

/// Index of the 0.0 deg (design) tilt in `TILT_DEGS`.
const DESIGN_TILT_IDX: usize = 6;

/// Vertical head-shift perturbation in mm (+-2 cm).
const HEAD_SHIFT_MM: f64 = 20.0;

/// Strict 90th-percentile Oklab deltaE threshold for "usable tilt width".
/// In Oklab (Ottosson 2020), L spans [0, 1] (~1/100 of CIELAB L*), so 1 JND is
/// roughly 0.02 Oklab units. 0.10 Oklab units (~5 JND, ~10 CIELAB deltaE) is a
/// strict threshold for colour reproduction on diffractive media.
const USABLE_P90_THRESHOLD: f64 = 0.10;

/// Looser 90th-percentile Oklab deltaE threshold (0.15 Oklab units, ~7.5 JND) so
/// tilt-stability differences show up cleanly on charts where 0.10 gives 0 deg.
const USABLE_P90_THRESHOLD_LOOSE: f64 = 0.15;

/// Relative luminance threshold for selecting white pixels in a chart (IEC 61966-2-1
/// linear luma; ColorChecker White 9.5 has Y = 0.896, pure white has Y = 1.0).
const WHITE_LUMA_MIN: f64 = 0.85;

/// A colour cell solver evaluated by the benchmark harness.
pub trait ColourMethod: Sync {
    fn name(&self) -> &str;

    /// Optional method-specific `Responses` table (for evaluating alternate codebooks on
    /// the same luminance scale). When `None`, the shared production `Responses` is used.
    fn custom_responses(&self) -> Option<&Responses> {
        None
    }

    /// Given cell position `(x_mm, y_mm)` in disc coordinates (+x right, +y down),
    /// target sRGB in `0.0..=255.0`, target brightness scale `exposure`, the design
    /// viewing pose `(eye_mm, lamp_mm)` in disc coordinates, and precomputed codebook
    /// `Responses`, return non-negative codebook weights summing to 1.
    fn solve_cell(
        &self,
        x_mm: f64,
        y_mm: f64,
        target_srgb: [f32; 3],
        exposure: f64,
        design_pose: Pose,
        resp: &Responses,
    ) -> Vec<f32>;
}

/// Production method: robust multi-pose Oklab Gauss-Newton solver on the production codebook.
pub struct RobustOklab {
    poses: [(Pose, f64); 7],
}

impl RobustOklab {
    pub fn new(opts: &Options, lamp_mm: V3) -> Self {
        Self { poses: colour_poses(opts, lamp_mm, 0.0) }
    }
}

impl ColourMethod for RobustOklab {
    fn name(&self) -> &str {
        "production"
    }

    fn solve_cell(
        &self,
        x_mm: f64,
        y_mm: f64,
        target_srgb: [f32; 3],
        exposure: f64,
        _design_pose: Pose,
        resp: &Responses,
    ) -> Vec<f32> {
        solve_colour_cell(x_mm, y_mm, target_srgb, exposure, &self.poses, resp)
    }
}

#[derive(Clone, Copy)]
struct DiscPlacement {
    label: &'static str,
    /// Clockwise angle from 12 o'clock, degrees.
    clock_deg: f64,
}

impl DiscPlacement {
    fn centre_mm(self) -> (f64, f64) {
        let a = self.clock_deg.to_radians();
        // Disc frame has +x right, +y down, so 12 o'clock is (0, -r) and 3 o'clock is (+r, 0).
        (CHART_RING_RADIUS_MM * a.sin(), -CHART_RING_RADIUS_MM * a.cos())
    }
}

const PLACEMENTS: [DiscPlacement; 3] = [
    DiscPlacement { label: "12h", clock_deg: 0.0 },
    DiscPlacement { label: "1h30", clock_deg: 45.0 },
    DiscPlacement { label: "3h", clock_deg: 90.0 },
];

/// Relative luminance from linear sRGB (Rec. 709 / IEC 61966-2-1).
#[inline]
fn linear_luma(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// Euclidean colour difference in Oklab.
#[inline]
fn oklab_delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    (dl * dl + da * da + db * db).sqrt()
}

/// Forward optical evaluation of one cell at `(eye, lamp)`, matching `turntable.rs`.
fn eval_cell_linear(x: f64, y: f64, weights: &[f32], (eye, lamp): Pose, resp: &Responses) -> [f64; 3] {
    let plain = resp.options - 1;
    let (gt, gr) = scene::g_at(
        &scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() },
        x,
        y,
    );
    let pl = resp.at(plain, gt, gr);
    let mut rgb = [0.0f64; 3];
    for (j, &wj) in weights.iter().enumerate() {
        if wj > 0.0 {
            let c = resp.at(j, gt, gr);
            let w = wj as f64;
            rgb[0] += w * c[0] as f64;
            rgb[1] += w * c[1] as f64;
            rgb[2] += w * c[2] as f64;
        }
    }
    for ch in 0..3 {
        rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
    }
    rgb
}

/// Sample a square `RgbaImage` onto a `CELL_GRID x CELL_GRID` grid using box-area
/// averaging in sRGB u8 (exact nearest-pixel for uniform patches, antialiases thin
/// features onto the cell grid).
fn sample_chart_grid(img: &RgbaImage, grid: usize) -> Vec<[u8; 3]> {
    let (w, h) = img.dimensions();
    let mut out = Vec::with_capacity(grid * grid);
    for gy in 0..grid {
        let y0 = (gy as u32 * h) / grid as u32;
        let y1 = (((gy + 1) as u32 * h) / grid as u32).max(y0 + 1).min(h);
        for gx in 0..grid {
            let x0 = (gx as u32 * w) / grid as u32;
            let x1 = (((gx + 1) as u32 * w) / grid as u32).max(x0 + 1).min(w);
            let mut sum = [0u64; 3];
            let mut cnt = 0u64;
            for py in y0..y1 {
                for px in x0..x1 {
                    let p = img.get_pixel(px, py);
                    sum[0] += p[0] as u64;
                    sum[1] += p[1] as u64;
                    sum[2] += p[2] as u64;
                    cnt += 1;
                }
            }
            let c = cnt.max(1);
            out.push([
                ((sum[0] + c / 2) / c) as u8,
                ((sum[1] + c / 2) / c) as u8,
                ((sum[2] + c / 2) / c) as u8,
            ]);
        }
    }
    out
}

/// Compute mean and 90th-percentile of a slice of non-negative values.
fn mean_and_p90(values: &[f64]) -> (f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0);
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = ((sorted.len() as f64 * 0.90).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    (mean, sorted[idx])
}

/// Contiguous tilt range around 0.0 deg where `p90 <= threshold`, in degrees.
fn usable_tilt_width_deg(tilt_p90: &[f64], threshold: f64) -> f64 {
    if tilt_p90[DESIGN_TILT_IDX] > threshold {
        return 0.0;
    }
    let mut lo = DESIGN_TILT_IDX;
    while lo > 0 && tilt_p90[lo - 1] <= threshold {
        lo -= 1;
    }
    let mut hi = DESIGN_TILT_IDX;
    while hi + 1 < TILT_DEGS.len() && tilt_p90[hi + 1] <= threshold {
        hi += 1;
    }
    TILT_DEGS[hi] - TILT_DEGS[lo]
}

struct BenchRow {
    method: String,
    chart: &'static str,
    pos: &'static str,
    design_mean_de: f64,
    design_p90_de: f64,
    sweep_mean_de: f64,
    sweep_p90_de: f64,
    usable_tilt_deg_10: f64,
    usable_tilt_deg_15: f64,
    white_rel_bright: f64,
    /// Simulated sRGB tiles for each of `TILT_DEGS` (length = `CELL_GRID * CELL_GRID`).
    tilt_tiles: Vec<Vec<[u8; 3]>>,
    /// Wall-clock time spent solving cells for this chart/placement, seconds.
    solve_secs: f64,
}

/// Build the 17-pose sweep for the production default viewing setup:
/// 13 disc tilts (-3..+3 deg in 0.5 deg steps) + 2 binocular eyes (+-EYE_HALF_MM)
/// + 2 vertical head shifts (+-HEAD_SHIFT_MM).
fn build_pose_sweep(opts: &Options, lamp_scene: V3) -> (Pose, Vec<Pose>) {
    let design_pose = eye_and_lamp(opts, lamp_scene, 0.0, 0.0);
    let mut poses = Vec::with_capacity(TILT_DEGS.len() + 4);
    for &deg in &TILT_DEGS {
        poses.push(tilted_eye_and_lamp(opts, lamp_scene, deg.to_radians(), 0.0));
    }
    // Left and right eye at half interpupillary distance.
    poses.push(eye_and_lamp(opts, lamp_scene, -EYE_HALF_MM, 0.0));
    poses.push(eye_and_lamp(opts, lamp_scene, EYE_HALF_MM, 0.0));
    // Small vertical head shift (+-20 mm; disc +y is down).
    let lamp_disc = design_pose.1;
    poses.push(([0.0, -HEAD_SHIFT_MM, opts.distance_mm], lamp_disc));
    poses.push(([0.0, HEAD_SHIFT_MM, opts.distance_mm], lamp_disc));
    (design_pose, poses)
}

/// Evaluate one `ColourMethod` on one chart at one disc placement.
fn eval_method_on_chart(
    method: &dyn ColourMethod,
    chart_name: &'static str,
    target_grid: &[[u8; 3]],
    placement: DiscPlacement,
    exposure: f64,
    design_pose: Pose,
    sweep_poses: &[Pose],
    resp: &Responses,
) -> BenchRow {
    let resp = method.custom_responses().unwrap_or(resp);
    let preset = reference_preset();
    let (cx, cy) = placement.centre_mm();
    let n = CELL_GRID;
    let inv_exp = 1.0 / exposure.max(1e-9);

    let coords: Vec<(f64, f64)> = (0..n * n)
        .map(|idx| {
            let gx = idx % n;
            let gy = idx / n;
            let x = cx + ((gx as f64 + 0.5) / n as f64 - 0.5) * CHART_SIZE_MM;
            let y = cy + ((gy as f64 + 0.5) / n as f64 - 0.5) * CHART_SIZE_MM;
            debug_assert!(
                flat::on_ring(x, y, &preset),
                "cell ({x:.2}, {y:.2}) at {} outside DVD data ring",
                placement.label
            );
            (x, y)
        })
        .collect();

    let target_lin: Vec<[f64; 3]> = target_grid
        .iter()
        .map(|p| [srgb_u8_to_linear(p[0]), srgb_u8_to_linear(p[1]), srgb_u8_to_linear(p[2])])
        .collect();
    let target_oklab: Vec<[f64; 3]> = target_lin.iter().map(|&c| linear_srgb_to_oklab(c)).collect();

    // Solve all cells in parallel.
    let t_solve = Instant::now();
    let weights: Vec<Vec<f32>> = (0..n * n)
        .into_par_iter()
        .map(|idx| {
            let (x, y) = coords[idx];
            let p = target_grid[idx];
            method.solve_cell(x, y, [p[0] as f32, p[1] as f32, p[2] as f32], exposure, design_pose, resp)
        })
        .collect();
    let solve_secs = t_solve.elapsed().as_secs_f64();

    // Evaluate all sweep poses in parallel.
    let pose_results: Vec<(f64, f64, Option<Vec<[u8; 3]>>)> = sweep_poses
        .par_iter()
        .enumerate()
        .map(|(pi, &pose)| {
            let mut des = Vec::with_capacity(n * n);
            let mut tile = if pi < TILT_DEGS.len() { Some(Vec::with_capacity(n * n)) } else { None };
            for idx in 0..n * n {
                let (x, y) = coords[idx];
                let seen = eval_cell_linear(x, y, &weights[idx], pose, resp);
                let norm = [seen[0] * inv_exp, seen[1] * inv_exp, seen[2] * inv_exp];
                let de = oklab_delta_e(linear_srgb_to_oklab(norm), target_oklab[idx]);
                des.push(de);
                if let Some(ref mut t) = tile {
                    t.push([
                        linear_to_srgb_u8(norm[0]),
                        linear_to_srgb_u8(norm[1]),
                        linear_to_srgb_u8(norm[2]),
                    ]);
                }
            }
            let (mean, p90) = mean_and_p90(&des);
            (mean, p90, tile)
        })
        .collect();

    let design_mean_de = pose_results[DESIGN_TILT_IDX].0;
    let design_p90_de = pose_results[DESIGN_TILT_IDX].1;
    let sweep_mean_de = pose_results.iter().map(|r| r.0).sum::<f64>() / pose_results.len() as f64;
    let sweep_p90_de = pose_results.iter().map(|r| r.1).sum::<f64>() / pose_results.len() as f64;

    let mut tilt_p90 = [0.0f64; TILT_DEGS.len()];
    let mut tilt_tiles = Vec::with_capacity(TILT_DEGS.len());
    for (i, res) in pose_results.into_iter().take(TILT_DEGS.len()).enumerate() {
        tilt_p90[i] = res.1;
        tilt_tiles.push(res.2.expect("tilt tile"));
    }
    let usable_tilt_deg_10 = usable_tilt_width_deg(&tilt_p90, USABLE_P90_THRESHOLD);
    let usable_tilt_deg_15 = usable_tilt_width_deg(&tilt_p90, USABLE_P90_THRESHOLD_LOOSE);

    // Mean relative brightness of white at design pose: average over chart pixels with
    // target linear luma >= WHITE_LUMA_MIN, falling back to a single white cell at centre.
    let mut white_sum = 0.0f64;
    let mut white_cnt = 0usize;
    for idx in 0..n * n {
        let ty = linear_luma(target_lin[idx]);
        if ty >= WHITE_LUMA_MIN {
            let (x, y) = coords[idx];
            let seen = eval_cell_linear(x, y, &weights[idx], design_pose, resp);
            white_sum += linear_luma(seen) / (ty * exposure.max(1e-9));
            white_cnt += 1;
        }
    }
    let white_rel_bright = if white_cnt > 0 {
        white_sum / white_cnt as f64
    } else {
        let w = method.solve_cell(cx, cy, [255.0, 255.0, 255.0], exposure, design_pose, resp);
        let seen = eval_cell_linear(cx, cy, &w, design_pose, resp);
        linear_luma(seen) / exposure.max(1e-9)
    };

    BenchRow {
        method: method.name().to_string(),
        chart: chart_name,
        pos: placement.label,
        design_mean_de,
        design_p90_de,
        sweep_mean_de,
        sweep_p90_de,
        usable_tilt_deg_10,
        usable_tilt_deg_15,
        white_rel_bright,
        tilt_tiles,
        solve_secs,
    }
}

/// Blit one `CELL_GRID x CELL_GRID` tile onto `sheet` at `(ox, oy)` with `TILE_SCALE`.
fn blit_tile(sheet: &mut RgbaImage, tile: &[[u8; 3]], ox: u32, oy: u32) {
    let n = CELL_GRID as u32;
    for gy in 0..n {
        for gx in 0..n {
            let c = tile[(gy * n + gx) as usize];
            let px = Rgba([c[0], c[1], c[2], 255]);
            for sy in 0..TILE_SCALE {
                for sx in 0..TILE_SCALE {
                    sheet.put_pixel(ox + gx * TILE_SCALE + sx, oy + gy * TILE_SCALE + sy, px);
                }
            }
        }
    }
}

/// Render a contact sheet: one row per method, first column = target, remaining columns
/// = simulated appearance across `TILT_DEGS` (-3.0 to +3.0 deg in 0.5 deg steps).
fn build_contact_sheet(target_grid: &[[u8; 3]], rows: &[&BenchRow]) -> RgbaImage {
    let cols = 1 + TILT_DEGS.len() as u32;
    let n_rows = rows.len() as u32;
    let tile_px = CELL_GRID as u32 * TILE_SCALE;
    let w = cols * tile_px + (cols + 1) * TILE_PAD;
    let h = n_rows * tile_px + (n_rows + 1) * TILE_PAD;
    let mut sheet = RgbaImage::from_pixel(w, h, Rgba([32, 32, 32, 255]));
    for (ri, row) in rows.iter().enumerate() {
        let oy = TILE_PAD + ri as u32 * (tile_px + TILE_PAD);
        blit_tile(&mut sheet, target_grid, TILE_PAD, oy);
        for (ti, tile) in row.tilt_tiles.iter().enumerate() {
            let ox = TILE_PAD + (ti as u32 + 1) * (tile_px + TILE_PAD);
            blit_tile(&mut sheet, tile, ox, oy);
        }
    }
    sheet
}

fn bench_output_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("COLOUR_BENCH_OUT") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("colour-bench")
}

/// Run the benchmark for a list of methods, write PNGs, and print the markdown report.
pub fn run_bench(methods: &[&dyn ColourMethod]) {
    let t0 = Instant::now();
    let preset = reference_preset();
    let bit_um = preset.channel_bit_length_nm * 1e-3;
    let shared = design::shared_codebook(bit_um);
    let resp = &shared.1;

    let opts = Options::default();
    let exposure = DEFAULT_PICTURE_EXPOSURE;
    let (design_pose, sweep_poses) = build_pose_sweep(&opts, LAMP_MM);

    let out_dir = bench_output_dir();
    std::fs::create_dir_all(&out_dir).expect("create colour-bench output dir");

    let charts = testchart::all();
    let mut all_rows: Vec<BenchRow> = Vec::new();
    let mut saved_paths: Vec<PathBuf> = Vec::new();

    for (chart_name, img) in &charts {
        let target_path = out_dir.join(format!("target_{chart_name}.png"));
        save_png(img, &target_path).expect("save target PNG");
        saved_paths.push(target_path);

        let target_grid = sample_chart_grid(img, CELL_GRID);
        for &placement in &PLACEMENTS {
            let start_idx = all_rows.len();
            for &method in methods {
                let row = eval_method_on_chart(
                    method,
                    chart_name,
                    &target_grid,
                    placement,
                    exposure,
                    design_pose,
                    &sweep_poses,
                    resp,
                );
                all_rows.push(row);
            }
            let sheet_rows: Vec<&BenchRow> = all_rows[start_idx..].iter().collect();
            let sheet = build_contact_sheet(&target_grid, &sheet_rows);
            let sheet_path = out_dir.join(format!("sheet_{chart_name}_{}.png", placement.label));
            save_png(&sheet, &sheet_path).expect("save contact sheet PNG");
            saved_paths.push(sheet_path);
        }
    }

    let elapsed = t0.elapsed().as_secs_f64();
    println!();
    println!(
        "Colour benchmark: grid={}x{}, chart={}mm at r={}mm, lamp={:?}, dist={}mm, exp={}, p90_thr={:.2}/{:.2} Oklab, poses={} ({} tilts -3..+3 deg, +-{}mm eyes, +-{}mm head shift)",
        CELL_GRID,
        CELL_GRID,
        CHART_SIZE_MM,
        CHART_RING_RADIUS_MM,
        LAMP_MM,
        opts.distance_mm,
        exposure,
        USABLE_P90_THRESHOLD,
        USABLE_P90_THRESHOLD_LOOSE,
        sweep_poses.len(),
        TILT_DEGS.len(),
        EYE_HALF_MM,
        HEAD_SHIFT_MM,
    );
    println!();
    println!("| Method | Chart | Pos | Design mean dE | Design p90 dE | Sweep mean dE | Sweep p90 dE | Usable @0.10 (deg) | Usable @0.15 (deg) | White rel Y |");
    println!("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for r in &all_rows {
        println!(
            "| {} | {} | {} | {:.4} | {:.4} | {:.4} | {:.4} | {:.1} | {:.1} | {:.3} |",
            r.method,
            r.chart,
            r.pos,
            r.design_mean_de,
            r.design_p90_de,
            r.sweep_mean_de,
            r.sweep_p90_de,
            r.usable_tilt_deg_10,
            r.usable_tilt_deg_15,
            r.white_rel_bright,
        );
    }

    println!();
    println!("Position averages (across all {} charts):", charts.len());
    println!();
    println!("| Method | Pos | Design mean dE | Design p90 dE | Sweep mean dE | Sweep p90 dE | Usable @0.10 (deg) | Usable @0.15 (deg) | White rel Y |");
    println!("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for &method in methods {
        for &placement in &PLACEMENTS {
            let matching: Vec<&BenchRow> = all_rows
                .iter()
                .filter(|r| r.method == method.name() && r.pos == placement.label)
                .collect();
            let m = matching.len() as f64;
            let avg = |f: fn(&BenchRow) -> f64| matching.iter().map(|r| f(r)).sum::<f64>() / m;
            println!(
                "| {} | {} | {:.4} | {:.4} | {:.4} | {:.4} | {:.1} | {:.1} | {:.3} |",
                method.name(),
                placement.label,
                avg(|r| r.design_mean_de),
                avg(|r| r.design_p90_de),
                avg(|r| r.sweep_mean_de),
                avg(|r| r.sweep_p90_de),
                avg(|r| r.usable_tilt_deg_10),
                avg(|r| r.usable_tilt_deg_15),
                avg(|r| r.white_rel_bright),
            );
        }
    }

    println!();
    println!("Solve timing (across {} cells per method, parallel):", charts.len() * PLACEMENTS.len() * CELL_GRID * CELL_GRID);
    println!();
    println!("| Method | Total solve (s) | Wall us/cell |");
    println!("| --- | ---: | ---: |");
    let cells_per_method = (charts.len() * PLACEMENTS.len() * CELL_GRID * CELL_GRID) as f64;
    for &method in methods {
        let total_s: f64 = all_rows.iter().filter(|r| r.method == method.name()).map(|r| r.solve_secs).sum();
        println!("| {} | {:.3} | {:.2} |", method.name(), total_s, (total_s * 1e6) / cells_per_method);
    }

    println!();
    println!("Output directory: {} ({} PNGs written in {:.2}s)", out_dir.display(), saved_paths.len(), elapsed);
}

#[test]
#[ignore]
fn colour_bench() {
    let preset = reference_preset();
    let bit_um = preset.channel_bit_length_nm * 1e-3;
    let shared = design::shared_codebook(bit_um);
    let (cb, resp) = (&shared.0, &shared.1);

    println!("Codebook entries: {} (+plain = {})", cb.entries.len(), resp.options);

    let opts = Options::default();
    let prod = RobustOklab::new(&opts, LAMP_MM);
    run_bench(&[&prod]);
}

#[test]
fn placements_stay_inside_dvd_data_ring() {
    let preset = reference_preset();
    let half = CHART_SIZE_MM * 0.5;
    for p in PLACEMENTS {
        let (cx, cy) = p.centre_mm();
        for dx in [-half, half] {
            for dy in [-half, half] {
                assert!(
                    flat::on_ring(cx + dx, cy + dy, &preset),
                    "corner ({:.2}, {:.2}) of {} outside ring",
                    cx + dx,
                    cy + dy,
                    p.label
                );
            }
        }
    }
}
