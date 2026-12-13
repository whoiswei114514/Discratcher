//! A disc looked at from several positions: turned to each, it shows that position's objects.
//!
//! A position is an ordinary scene in front of one fixed lamp and eye, with the disc turned by
//! its own angle. Tracks run in circles, so depth works best near 12 and 6 o'clock of that
//! position, and those places lie elsewhere on the disc for every other one. Each position is
//! solved by itself; a cell of the disc belongs to one position only. Everything no object
//! covers is one dark sequence (`design::BACKGROUND_MOTIF`).

use super::codebook::Codebook;
use super::design::{self, Responses, Solved};
use super::flat;
#[cfg(test)]
use super::design::ViewSpec;
use super::ink;
use super::model3d::{self, Mesh, Position, Scene, SceneObject, Vertex};
use super::scene;
use super::testchart::{linear_srgb_to_oklab, OKLAB_M1, OKLAB_M2};
use crate::preset::DiscGeometryPreset;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Solved eye positions across the sweep (real parallax mode).
pub const VIEWS: usize = 24;
/// Solved disc-tilt poses across the sweep (transform animation mode).
pub const TRANSFORM_VIEWS: usize = 40;
/// The widest tilt either way allowed, degrees.
pub const MAX_TILT_DEG: f64 = 30.0;
/// Tilt either way used when the position does not choose one, degrees.
pub const DEFAULT_TRANSFORM_TILT_DEG: f64 = 3.5;
/// Fixed target exposure for transform animation (Winner A).
pub const TRANSFORM_EXPOSURE: f64 = 0.6;
/// Half the width of the head's sweep, mm.
pub const HEAD_HALF_SPAN_MM: f64 = 40.0;
/// Half of standard adult interpupillary distance (64 mm, Dodgson 2004), mm.
pub(crate) const EYE_HALF_MM: f64 = 32.0;
/// Symmetric tilt spread (degrees) for the robust colour-cell pose set.
/// Chosen by bench sweep over {0.5, 1.0, 1.5, 2.0} deg and off-design weights {0.05..0.50}:
/// t=1.0 deg with eye_w=0.05, tilt_w=0.25 cuts 12h sweep mean dE from 0.2493 to 0.1752 (-30%)
/// and 1h30 sweep mean dE from 0.2634 to 0.2097 (-20%), while keeping 12h design mean dE at
/// 0.1094 and 12h white rel Y at 0.888 (vs 0.1290 / 0.826 at t=1.5, ew=0.10, tw=0.25).
pub(crate) const COLOUR_TILT_DEG: f64 = 1.0;
/// Weight of each binocular eye pose (+-EYE_HALF_MM) relative to the design pose (1.0).
/// Kept smaller than `COLOUR_TILT_WEIGHT` because +-32 mm at 350 mm is a +-5.2 deg shift;
/// chosen by bench sweep (see `COLOUR_TILT_DEG`).
pub(crate) const COLOUR_EYE_WEIGHT: f64 = 0.05;
/// Weight of each symmetric tilt pose (+-COLOUR_TILT_DEG) relative to the design pose (1.0).
/// Chosen by bench sweep (see `COLOUR_TILT_DEG`).
pub(crate) const COLOUR_TILT_WEIGHT: f64 = 0.25;
/// Oklab chroma (a, b) weight relative to lightness L.
/// Bench sweep over {0.50, 0.75, 1.00, 1.25, 1.50, 2.00, 3.00} showed 1.00 (exact isotropic
/// Euclidean Oklab distance, Ottosson 2020) achieves the lowest 12h sweep mean dE (0.1729)
/// and sweep p90 (0.2777); higher chroma weights monotonically hurt both sweep dE and white Y.
pub(crate) const COLOUR_OKLAB_CHROMA_WEIGHT: f64 = 1.0;
/// Gauss-Newton iterations in Oklab after the linear-RGB warm start.
/// Bench sweep over {0, 1, 2, 3, 4, 6} showed gn=0 (linear RGB) -> gn=3 improves 12h sweep dE
/// from 0.1865 to 0.1729 and 1h30 white Y from 0.619 to 0.742, with gn=4..6 changing <= 0.0001.
pub(crate) const COLOUR_GN_ITERS: usize = 3;
/// Early-stop squared L2 weight-step tolerance for Oklab Gauss-Newton iterations.
/// `diff2 < 1e-4` (`||dw||_2 < 0.01`, a <1% frame-share shift) stops converged cells early
/// while leaving all `colour_bench` position averages unchanged to within 0.0001 Oklab dE.
const COLOUR_GN_TOL2: f64 = 1e-4;
/// FISTA squared-step tolerance for the linear-RGB warm start before Oklab Gauss-Newton
/// (`||dw||_2 < 1e-4`, refined immediately by GN).
const COLOUR_WARM_QP_TOL2: f64 = 1e-8;
/// FISTA squared-step tolerance for each Oklab Gauss-Newton QP subproblem (`||dw||_2 < 1e-5`,
/// well below single-frame quantization and leaving `colour_bench` unchanged at the 4th decimal).
const COLOUR_GN_QP_TOL2: f64 = 1e-10;
/// Default chroma weight for colour 3D models and colour sequences.
pub const DEFAULT_COLOUR_CHROMA: f64 = 2.5;
/// Default strip / hogel pitch in mm for H1-H2 spatial sequence multiplexing.
pub const DEFAULT_SEQUENCE_STRIP_MM: f64 = 0.25;
/// Default off-angle dark suppression weight for spatial/joint sequence multiplexing.
pub const DEFAULT_SEQUENCE_SUPPRESSION: f64 = 0.25;
/// Physical peak reflectance range over which dead-zone cells feather smoothly to background.
const DEAD_ZONE_REACH_LO: f64 = 0.02;
const DEAD_ZONE_REACH_HI: f64 = 0.08;
/// Nominal tangential diffraction parameter |g_t| range over which dead-zone cells feather to background.
const DEAD_ZONE_GT_LO: f64 = 0.022;
const DEAD_ZONE_GT_HI: f64 = 0.055;
/// Cross-pitch spread (+-deg) and weight to reject cells whose hue shifts rapidly with head pitch.
const ROBUST_PITCH_DEG: f64 = 0.5;
const ROBUST_PITCH_WEIGHT: f64 = 0.25;
/// Local tilt spread (+-deg) and weight for joint and spatial sequence solving.
const SPATIAL_ROBUST_TILT_DEG: f64 = 0.6;
const SPATIAL_ROBUST_WEIGHT: f64 = 0.25;
/// Maximum spatial partitions so each legacy spatial group keeps >= 33% fill factor.
const SPATIAL_MAX_GROUPS: usize = 3;

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-12)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn gt_ratio(a: f64, b: f64) -> f64 {
    let (aa, bb) = (a.abs(), b.abs());
    let (hi, lo) = if aa >= bb { (aa, bb) } else { (bb, aa) };
    if lo < 1e-4 {
        f64::INFINITY
    } else {
        hi / lo
    }
}

#[inline]
fn bg_onehot(k: usize, bg: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; k];
    if bg < k {
        v[bg] = 1.0;
    }
    v
}

#[derive(Default)]
struct GtTracker {
    nom: f64,
    all: f64,
    has_nom: bool,
}

impl GtTracker {
    #[inline]
    fn record(&mut self, gt: f64, weight: f64) {
        let abs_gt = gt.abs();
        self.all = self.all.max(abs_gt);
        if weight >= 0.5 {
            self.nom = self.nom.max(abs_gt);
            self.has_nom = true;
        }
    }

    #[inline]
    fn effective(&self) -> f64 {
        if self.has_nom { self.nom } else { self.all }
    }
}

#[inline]
fn dead_zone_beta(reach: f64, abs_gt: f64) -> f32 {
    (smoothstep(DEAD_ZONE_REACH_LO, DEAD_ZONE_REACH_HI, reach)
        * smoothstep(DEAD_ZONE_GT_LO, DEAD_ZONE_GT_HI, abs_gt)) as f32
}

#[inline]
fn resolve_dead_zone(
    fill: model3d::DeadZoneFill,
    bg: usize,
    mut fixed_w: Vec<f32>,
    beta: f32,
    solve_spin: impl FnOnce() -> Vec<f32>,
) -> Vec<f32> {
    if beta >= 1.0 - 1e-6 {
        return fixed_w;
    }
    match fill {
        model3d::DeadZoneFill::Background => {
            if beta <= 1e-6 {
                return bg_onehot(fixed_w.len(), bg);
            }
            for v in fixed_w.iter_mut() {
                *v *= beta;
            }
            if bg < fixed_w.len() {
                fixed_w[bg] += 1.0 - beta;
            }
            fixed_w
        }
        model3d::DeadZoneFill::SpinFill => {
            let spin_w = solve_spin();
            if beta <= 1e-6 {
                return spin_w;
            }
            let inv = 1.0 - beta;
            for (f, s) in fixed_w.iter_mut().zip(spin_w.iter()) {
                *f = beta * *f + inv * *s;
            }
            fixed_w
        }
    }
}

#[inline]
fn feather_to_bg(w: &mut [f32], bg: usize, reach: f64, abs_gt: f64) {
    let beta = dead_zone_beta(reach, abs_gt);
    if beta >= 1.0 || bg >= w.len() {
        return;
    }
    for v in w.iter_mut() {
        *v *= beta;
    }
    w[bg] += 1.0 - beta;
}

/// Aperiodic 2D R2 low-discrepancy assignment over `(bx, by)` micro-hogel coordinates so
/// spiral track curvature near the outer rim never beats with a regular periodic grid.
#[inline]
fn r2_group_index(bx: usize, by: usize, groups: usize) -> usize {
    if groups <= 1 {
        return 0;
    }
    const A1: f64 = 0.754_877_666_246_692_7;
    const A2: f64 = 0.569_840_290_998_053_2;
    let t = (0.5 + (A1 * bx as f64).fract() + (A2 * by as f64).fract()).fract();
    ((t * groups as f64).floor() as usize).min(groups - 1)
}
/// Default target brightness scale for colour pictures.
pub const DEFAULT_PICTURE_EXPOSURE: f64 = 1.0;
/// The lamp, in the viewer's frame: right, up, towards the viewer.
pub const LAMP_MM: [f64; 3] = [150.0, 0.0, 400.0];
/// Heads outside the window that are asked for evenness only, mm.
const WIDE_MM: [f64; 4] = [60.0, 85.0, 120.0, 170.0];
/// Share of a sector the drive writes itself, which shows as plain data.
pub(crate) const PLAIN_LEAK: f64 = 0.153;
/// A cell is an object's when some view asks for this much light of it.
const LIT: f32 = 0.004;
/// Depth kept either side of an object's own, mm.
const THICKNESS_MM: f64 = 3.0;

type V3 = [f64; 3];

/// How the disc is meant to be lit and looked at, in the viewer's frame (x right, y up, z
/// towards the viewer, origin at the disc centre).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    pub distance_mm: f64,
    pub chroma_weight: f64,
    pub exposure: f64,
    pub grid: usize,
    /// Every `stride`th cell of `grid` each way, for a quick look first: a grid `stride` times as
    /// coarse, whose colour cells are those of the full grid, so finer looks reuse them.
    pub stride: usize,
    /// Weight of keeping a subject even from outside the window, against the window itself.
    pub wide: f64,
    /// Optional viewer eye XY offset in scene space (mm), e.g. `[0.0, 70.0]` for co-located phone flash.
    #[serde(default)]
    pub eye_offset_mm: [f64; 2],
}

impl Default for Options {
    fn default() -> Self {
        Options {
            distance_mm: design::DEFAULT_DISTANCE_MM,
            chroma_weight: 1.0,
            exposure: 0.6,
            grid: 512,
            stride: 1,
            wide: 0.3,
            eye_offset_mm: [0.0, 0.0],
        }
    }
}

/// Turn a disc-frame point clockwise, as seen, by `t` radians. The disc picture has y down.
pub fn turn(p: V3, t: f64) -> V3 {
    let (s, c) = t.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

#[inline]
fn lamp_unit_xy(lamp_mm: V3) -> (f64, f64) {
    let r = lamp_mm[0].hypot(lamp_mm[1]);
    if r < 1e-6 {
        (1.0, 0.0)
    } else {
        (lamp_mm[0] / r, lamp_mm[1] / r)
    }
}

#[inline]
fn rodrigues(v: V3, axis: V3, angle: f64) -> V3 {
    let (s, c) = angle.sin_cos();
    let dot = axis[0] * v[0] + axis[1] * v[1] + axis[2] * v[2];
    let cross = [
        axis[1] * v[2] - axis[2] * v[1],
        axis[2] * v[0] - axis[0] * v[2],
        axis[0] * v[1] - axis[1] * v[0],
    ];
    [
        v[0] * c + cross[0] * s + axis[0] * dot * (1.0 - c),
        v[1] * c + cross[1] * s + axis[1] * dot * (1.0 - c),
        v[2] * c + cross[2] * s + axis[2] * dot * (1.0 - c),
    ]
}

/// Eye and lamp, in the disc frame, for a disc turned so that `angle` is at the top.
pub fn eye_and_lamp(opts: &Options, lamp_mm: V3, head_x_mm: f64, angle: f64) -> (V3, V3) {
    let eye_scene = [opts.eye_offset_mm[0] + head_x_mm, opts.eye_offset_mm[1], opts.distance_mm];
    (turn(model3d::scene_to_disc(eye_scene), angle), turn(model3d::scene_to_disc(lamp_mm), angle))
}

/// As `eye_and_lamp`, tilting the disc by `tilt` radians toward/away from the lamp azimuth
/// (axis perpendicular to the horizontal lamp vector: Y-roll for a side lamp, X-pitch for an
/// overhead lamp) so binocular eyes remain orthogonal to dispersion.
pub fn tilted_eye_and_lamp(opts: &Options, lamp_mm: V3, tilt: f64, angle: f64) -> (V3, V3) {
    let (ux, uy) = lamp_unit_xy(lamp_mm);
    let axis = [-uy, ux, 0.0];
    let eye_scene = [opts.eye_offset_mm[0], opts.eye_offset_mm[1], opts.distance_mm];
    let e_disc = model3d::scene_to_disc(rodrigues(eye_scene, axis, -tilt));
    let l_disc = model3d::scene_to_disc(rodrigues(lamp_mm, axis, -tilt));
    (turn(e_disc, angle), turn(l_disc, angle))
}

/// As `tilted_eye_and_lamp`, adding an orthogonal `cross_tilt` (radians) along the lamp axis to
/// test robustness near the dead diameter where pitch changes hue rapidly.
pub fn cross_tilted_eye_and_lamp(opts: &Options, lamp_mm: V3, tilt: f64, cross_tilt: f64, angle: f64) -> (V3, V3) {
    let (ux, uy) = lamp_unit_xy(lamp_mm);
    let tilt_axis = [-uy, ux, 0.0];
    let cross_axis = [ux, uy, 0.0];
    let eye_scene = [opts.eye_offset_mm[0], opts.eye_offset_mm[1], opts.distance_mm];
    let e_rot = rodrigues(rodrigues(eye_scene, tilt_axis, -tilt), cross_axis, -cross_tilt);
    let l_rot = rodrigues(rodrigues(lamp_mm, tilt_axis, -tilt), cross_axis, -cross_tilt);
    (turn(model3d::scene_to_disc(e_rot), angle), turn(model3d::scene_to_disc(l_rot), angle))
}

/// Number of solver views for a position's calculation mode.
pub fn views_for_mode(mode: model3d::Mode) -> usize {
    match mode {
        model3d::Mode::Real => VIEWS,
        model3d::Mode::Transform => TRANSFORM_VIEWS,
    }
}

/// The disc's tilt, degrees, at animation parameter `t` in `[0, 1]`: from `-tilt_deg` to `+tilt_deg`.
pub fn transform_tilt_at(tilt_deg: f64, t: f64) -> f64 {
    tilt_deg * (2.0 * t - 1.0)
}

/// Eye and lamp in the disc frame for a transform-mode position at animation parameter `t`.
pub fn transform_pose(opts: &Options, lamp_mm: V3, tilt_deg: f64, t: f64, angle: f64) -> (V3, V3) {
    tilted_eye_and_lamp(opts, lamp_mm, transform_tilt_at(tilt_deg, t).to_radians(), angle)
}

fn transform_poses(opts: &Options, lamp_mm: V3, tilt_deg: f64, angle: f64) -> Vec<(V3, V3)> {
    let denom = (TRANSFORM_VIEWS - 1).max(1) as f64;
    (0..TRANSFORM_VIEWS).map(|i| transform_pose(opts, lamp_mm, tilt_deg, i as f64 / denom, angle)).collect()
}

/// A model's tilt either way in transform mode, degrees: its own, or the default.
pub fn tilt_of(o: &SceneObject) -> f64 {
    tilt_or_default(o.tilt_deg)
}

/// A tilt either way as an item asks for it, degrees: its own when set, else the default.
fn tilt_or_default(deg: f64) -> f64 {
    if deg > 0.0 {
        deg.min(MAX_TILT_DEG)
    } else {
        DEFAULT_TRANSFORM_TILT_DEG
    }
}

/// How hard a mode holds views white when the position does not say: real parallax as the
/// scene's options ask, transform animation not at all.
pub fn default_neutral(mode: model3d::Mode, opts: &Options) -> f64 {
    match mode {
        model3d::Mode::Real => opts.chroma_weight,
        model3d::Mode::Transform => 0.0,
    }
}

fn position_options_for(pos: &Position, mode: model3d::Mode, colour: bool, opts: &Options) -> Options {
    let chroma_weight = pos
        .neutral
        .unwrap_or_else(|| if colour { DEFAULT_COLOUR_CHROMA } else { default_neutral(mode, opts) })
        .max(0.0);
    match mode {
        model3d::Mode::Real => Options { chroma_weight, ..opts.clone() },
        model3d::Mode::Transform => Options { chroma_weight, wide: 0.0, exposure: TRANSFORM_EXPOSURE, ..opts.clone() },
    }
}

/// Pick the codebook option (or plain data last) with the lowest peak rendered luminance over
/// `poses` across `crop`'s kept region on the written ring.
fn transform_background(crop: &flat::PositionCrop<'_>, poses: &[(V3, V3)], resp: &Responses, preset: &DiscGeometryPreset) -> (usize, f64) {
    let k = resp.options;
    let plain = k - 1;
    let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let sample_grid = |grid: usize| -> Vec<V3> {
        let mut pts = Vec::new();
        for iy in 0..grid {
            let y = ((iy as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
            for ix in 0..grid {
                let x = ((ix as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
                if flat::on_ring(x, y, preset) && crop.kept(x, y) {
                    pts.push([x, y, 0.0]);
                }
            }
        }
        pts
    };
    let mut pts = sample_grid(28);
    if pts.is_empty() {
        pts = sample_grid(64);
    }
    if pts.is_empty() {
        return (0, 0.0);
    }

    let mut max_y = vec![0.0f64; k];
    for &(eye, lamp) in poses {
        let sc = scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() };
        for &p in &pts {
            let (gt, gr) = scene::g_at(&sc, p[0], p[1]);
            let plain_y = luma(resp.at(plain, gt, gr));
            for j in 0..k {
                let y = (1.0 - PLAIN_LEAK) * luma(resp.at(j, gt, gr)) + PLAIN_LEAK * plain_y;
                if y > max_y[j] {
                    max_y[j] = y;
                }
            }
        }
    }

    let mut best = 0usize;
    let mut best_y = f64::INFINITY;
    for (j, &y) in max_y.iter().enumerate() {
        if y < best_y {
            best_y = y;
            best = j;
        }
    }
    (best, best_y)
}

fn place_normalized_with(norm: &Mesh, obj: &SceneObject, transform: Option<&[f64; 16]>, angle: f64, thickness_mm: f64) -> Mesh {
    let mut m = model3d::place_normalized_with(norm, obj, transform);
    let at_z = obj.position_mm[2] + transform.map_or(0.0, |t| t[11]);
    settle(&mut m, at_z, thickness_mm);
    let tris = m.tris.into_iter().map(|tri| tri.map(|v| Vertex { pos: turn(v.pos, angle), normal: turn(v.normal, angle), ..v })).collect();
    Mesh { tris, tri_tex: m.tri_tex, textures: m.textures }
}

/// An object's mesh in the disc frame, with an optional scene-space transform `T` applied about
/// the object's position before thickness easing (`settle`).
pub fn place_with(mesh: &Mesh, obj: &SceneObject, transform: Option<&[f64; 16]>, angle: f64, thickness_mm: f64) -> Result<Mesh, String> {
    let norm = model3d::normalize_mesh(mesh)?;
    Ok(place_normalized_with(&norm, obj, transform, angle, thickness_mm))
}

/// An object's mesh in the disc frame, for a position that has `angle` at the top.
///
/// Its depth is eased into `thickness_mm` either side of where the viewer mostly sees it, and
/// that place is put at the depth the object was given: what is near the disc's own surface is
/// sharp, and what is far from it smears.
pub fn place(mesh: &Mesh, obj: &SceneObject, angle: f64, thickness_mm: f64) -> Result<Mesh, String> {
    place_with(mesh, obj, None, angle, thickness_mm)
}

fn settle(m: &mut Mesh, at_mm: f64, thickness_mm: f64) {
    if thickness_mm <= 0.0 {
        return;
    }
    // The depth half of the surface seen from in front lies before, on a coarse grid.
    let Some((lo, hi)) = m.bounds() else { return };
    const N: usize = 96;
    let size = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6) / N as f64;
    let mut front = vec![f64::NEG_INFINITY; N * N];
    for tri in &m.tris {
        // A triangle is smaller than a cell in any model worth easing: its corners will do,
        // and its middle for those that are not.
        let mid = [0, 1, 2].map(|c| (tri[0].pos[c] + tri[1].pos[c] + tri[2].pos[c]) / 3.0);
        for p in tri.iter().map(|v| v.pos).chain([mid]) {
            let (x, y) = ((((p[0] - lo[0]) / size) as usize).min(N - 1), (((p[1] - lo[1]) / size) as usize).min(N - 1));
            front[y * N + x] = front[y * N + x].max(p[2]);
        }
    }
    let mut seen: Vec<f64> = front.into_iter().filter(|z| z.is_finite()).collect();
    seen.sort_by(|a, b| a.total_cmp(b));
    let focus = seen[seen.len() / 2];
    for v in m.tris.iter_mut().flatten() {
        let d = v.pos[2] - focus;
        v.pos[2] = at_mm + thickness_mm * (d / thickness_mm).tanh();
    }
}

/// The scene's positions, or one, not turned, when it has none.
pub(crate) fn positions(scene: &Scene) -> Vec<Position> {
    if !scene.positions.is_empty() {
        return scene.positions.clone();
    }
    vec![Position { id: String::new(), name: String::new(), phi_deg: 0.0, crops: vec![], neutral: None, spin: false, items: vec![] }]
}

/// The parameter that sets a model's sweep: its parallax boost, or its tilt.
fn shape_of(o: &SceneObject) -> f64 {
    match o.mode {
        model3d::Mode::Real => o.parallax,
        model3d::Mode::Transform => tilt_of(o),
    }
}

/// A position's visible models that are solved together: one mode, one parallax or tilt, one colour flag.
/// Within it the list order decides, view by view, which is in front.
struct Group<'a> {
    at: usize,
    mode: model3d::Mode,
    shape: f64,
    colour: bool,
    /// Top first.
    objects: Vec<&'a SceneObject>,
    /// Its top member's place in the position's list.
    rank: usize,
}

fn groups(positions: &[Position]) -> Vec<Group<'_>> {
    let mut out: Vec<Group> = vec![];
    for at in 0..positions.len() {
        for (rank, it) in positions[at].items.iter().enumerate() {
            let model3d::Item::Model(o) = it else { continue };
            if !o.visible || positions[at].spin {
                continue;
            }
            let shape = shape_of(o);
            match out.iter_mut().find(|g| g.at == at && g.mode == o.mode && g.shape == shape && g.colour == o.colour) {
                Some(g) => g.objects.push(o),
                None => out.push(Group { at, mode: o.mode, shape, colour: o.colour, objects: vec![o], rank }),
            }
        }
    }
    out
}

/// One position's share of the disc: the cells it lights in any view, and their weights.
pub struct Patch {
    cells: Vec<u32>,
    weights: Vec<f32>,
}

#[derive(Clone)]
pub struct Solution {
    pub solved: Arc<Solved>,
    /// The disc the pictures take.
    pub flat: Arc<flat::FlatOwners>,
}

/// What each view of `objects` (top first) should show: in `mode`, with `shape` its parallax boost.
#[allow(clippy::too_many_arguments)]
fn position_targets(pos: &Position, mode: model3d::Mode, shape: f64, objects: &[&SceneObject], lamp_mm: V3, opts: &Options, preset: &DiscGeometryPreset) -> Result<Vec<Vec<f32>>, String> {
    position_targets_n(pos, mode, shape, objects, lamp_mm, opts, preset, views_for_mode(mode))
}

#[allow(clippy::too_many_arguments)]
fn position_targets_n(pos: &Position, mode: model3d::Mode, shape: f64, objects: &[&SceneObject], lamp_mm: V3, opts: &Options, preset: &DiscGeometryPreset, views: usize) -> Result<Vec<Vec<f32>>, String> {
    render_group_views(pos, mode, shape, objects, lamp_mm, opts, preset, views, ink::draw, ink::draw_ortho)
}

#[allow(clippy::too_many_arguments)]
fn position_targets_rgb_n(pos: &Position, mode: model3d::Mode, shape: f64, objects: &[&SceneObject], lamp_mm: V3, opts: &Options, preset: &DiscGeometryPreset, views: usize) -> Result<Vec<Vec<[f32; 3]>>, String> {
    render_group_views(pos, mode, shape, objects, lamp_mm, opts, preset, views, ink::draw_rgb, ink::draw_ortho_rgb)
}

#[allow(clippy::too_many_arguments)]
fn render_group_views<T, F1, F2>(
    pos: &Position,
    mode: model3d::Mode,
    shape: f64,
    objects: &[&SceneObject],
    lamp_mm: V3,
    opts: &Options,
    preset: &DiscGeometryPreset,
    views: usize,
    draw_persp: F1,
    draw_ortho: F2,
) -> Result<Vec<Vec<T>>, String>
where
    T: Send,
    F1: Fn(&[(Mesh, ink::Style)], &[u32], V3, f64, usize, f64, f64) -> Vec<T> + Sync,
    F2: Fn(&[(Mesh, ink::Style)], &[u32], f64, usize, f64, f64) -> Vec<T> + Sync,
{
    let angle = pos.phi_deg.to_radians();
    let n = opts.grid;
    let denom = (views - 1).max(1) as f64;
    // Load and normalize each mesh once, even in transform mode where placement varies per view.
    let normalized: Vec<Mesh> = objects
        .iter()
        .map(|o| model3d::normalize_mesh(&*model3d::load_mesh_or_builtin(&o.path)?))
        .collect::<Result<Vec<_>, String>>()?;
    // Higher in the list draws over lower in every view; depth decides only between equals.
    let ranks: Vec<u32> = (0..objects.len()).map(|i| (objects.len() - i) as u32).collect();
    match mode {
        model3d::Mode::Real => {
            let mesh: Vec<(Mesh, ink::Style)> = objects
                .iter()
                .zip(&normalized)
                .map(|(o, norm)| (place_normalized_with(norm, o, None, angle, THICKNESS_MM), o.style))
                .collect();
            let drawn: Vec<V3> = (0..views)
                .map(|i| eye_and_lamp(opts, lamp_mm, shape * HEAD_HALF_SPAN_MM * (2.0 * i as f64 / denom - 1.0), angle).0)
                .collect();
            Ok(drawn
                .par_iter()
                .map(|e| draw_persp(&mesh, &ranks, *e, angle, n, preset.inner_radius_mm, preset.outer_radius_mm))
                .collect())
        }
        model3d::Mode::Transform => Ok((0..views)
            .into_par_iter()
            .map(|i| {
                let t = i as f64 / denom;
                let mesh: Vec<(Mesh, ink::Style)> = objects
                    .iter()
                    .zip(&normalized)
                    .map(|(o, norm)| {
                        let m = o.motion.sample(t);
                        (place_normalized_with(norm, o, Some(&m), angle, THICKNESS_MM), o.style)
                    })
                    .collect();
                draw_ortho(&mesh, &ranks, angle, n, preset.inner_radius_mm, preset.outer_radius_mm)
            })
            .collect()),
    }
}

#[allow(dead_code)]
fn solve_patch<S: AsRef<[f32]> + Sync>(
    poses: &[(V3, V3)],
    wide_poses: &[(V3, V3, usize)],
    sharp: &[S],
    blend: bool,
    opts: &Options,
    resp: &Responses,
    preset: &DiscGeometryPreset,
) -> Patch {
    solve_patch_with_bg(poses, wide_poses, sharp, blend, opts, resp, preset, None)
}

fn solve_patch_with_bg<S: AsRef<[f32]> + Sync>(
    poses: &[(V3, V3)],
    wide_poses: &[(V3, V3, usize)],
    sharp: &[S],
    blend: bool,
    opts: &Options,
    resp: &Responses,
    preset: &DiscGeometryPreset,
    bg: Option<usize>,
) -> Patch {
    let views = poses.len();
    assert_eq!(sharp.len(), views);
    let n = opts.grid;
    let k = resp.options;
    let plain = k - 1;
    // The disc cannot tell neighbouring views apart: blended, a point far from its surface is
    // one soft image rather than a row of copies.
    const BLEND: [f32; 5] = [0.1, 0.23, 0.34, 0.23, 0.1];
    let target = |v: usize, c: usize| -> f32 {
        if !blend {
            return sharp[v].as_ref()[c];
        }
        let (mut s, mut w) = (0.0, 0.0);
        for (d, wd) in BLEND.iter().enumerate() {
            let i = v as isize + d as isize - 2;
            if i >= 0 && (i as usize) < views {
                s += wd * sharp[i as usize].as_ref()[c];
                w += wd;
            }
        }
        s / w
    };
    let lit: Vec<u32> = (0..n * n).filter(|&c| sharp.iter().any(|v| v.as_ref()[c] > LIT)).map(|c| c as u32).collect();
    let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let colour = opts.chroma_weight.max(0.0).sqrt();
    let weights: Vec<f32> = lit
        .par_iter()
        .flat_map_iter(|&c| {
            let c = c as usize;
            let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
            let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
            let (mut g, mut h) = (vec![0.0f64; k * k], vec![0.0f64; k]);
            let mut row = vec![0.0f64; k];
            let mut add = |row: &[f64], b: f64| {
                for p in 0..k {
                    h[p] += row[p] * b;
                    let (a, g) = (row[p], &mut g[p * k + p..(p + 1) * k]);
                    for (g, r) in g.iter_mut().zip(&row[p..]) {
                        *g += a * r;
                    }
                }
            };
            let mut cell_max_reach = 0.0f64;
            let mut cell_max_abs_gt = 0.0f64;
            for (v, (eye, lamp)) in poses.iter().enumerate() {
                let (gt, gr) = scene::g_at(&scene::Scene { light_mm: *lamp, camera_mm: *eye, ..Default::default() }, x, y);
                cell_max_abs_gt = cell_max_abs_gt.max(gt.abs());
                let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
                let py = luma(cols[plain]);
                for &col in &cols {
                    cell_max_reach = cell_max_reach.max((1.0 - PLAIN_LEAK) * luma(col) + PLAIN_LEAK * py);
                }
                let t = target(v, c) as f64 * opts.exposure;
                for j in 0..k {
                    row[j] = (1.0 - PLAIN_LEAK) * luma(cols[j]);
                }
                add(&row, (t - PLAIN_LEAK * py).max(0.0));
                // Black has no colour to match. Elsewhere each channel is asked to equal the
                // brightness, so that a cell too dim to reach its target is still neutral.
                if colour > 0.0 && t > 1e-6 {
                    for ch in 0..3 {
                        for j in 0..k {
                            row[j] = colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                        }
                        add(&row, -colour * PLAIN_LEAK * (cols[plain][ch] as f64 - py));
                    }
                }
            }
            if opts.wide > 0.0 && !wide_poses.is_empty() {
                for &(eye, lamp, ref_v) in wide_poses {
                    let t = target(ref_v, c) as f64 * opts.exposure;
                    let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
                    let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
                    // Plain data is even from everywhere: be no brighter or dimmer than it.
                    let t = t.min(luma(cols[plain]));
                    for j in 0..k {
                        row[j] = opts.wide * (1.0 - PLAIN_LEAK) * luma(cols[j]);
                    }
                    add(&row, opts.wide * (t - PLAIN_LEAK * luma(cols[plain])).max(0.0));
                    if colour > 0.0 && t > 1e-6 {
                        for ch in 0..3 {
                            for j in 0..k {
                                row[j] = opts.wide * colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                            }
                            add(&row, -opts.wide * colour * PLAIN_LEAK * (cols[plain][ch] as f64 - luma(cols[plain])));
                        }
                    }
                }
            }
            if let Some(bg_idx) = bg {
                if cell_max_reach <= DEAD_ZONE_REACH_LO || cell_max_abs_gt <= DEAD_ZONE_GT_LO {
                    return bg_onehot(k, bg_idx);
                }
            }
            for p in 0..k {
                for q in 0..p {
                    g[p * k + q] = g[q * k + p];
                }
            }
            let mut w: Vec<f32> = design::solve_simplex_qp(&g, &h, k).into_iter().map(|v| v as f32).collect();
            if let Some(bg_idx) = bg {
                feather_to_bg(&mut w, bg_idx, cell_max_reach, cell_max_abs_gt);
            }
            w
        })
        .collect();
    Patch { cells: lit, weights }
}

#[allow(dead_code)]
fn solve_patch_rgb(
    poses: &[(V3, V3)],
    wide_poses: &[(V3, V3, usize)],
    sharp_rgb: &[Vec<[f32; 3]>],
    blend: bool,
    opts: &Options,
    resp: &Responses,
    preset: &DiscGeometryPreset,
) -> Patch {
    solve_patch_rgb_with_bg(poses, wide_poses, sharp_rgb, blend, opts, resp, preset, None)
}

fn solve_patch_rgb_with_bg(
    poses: &[(V3, V3)],
    wide_poses: &[(V3, V3, usize)],
    sharp_rgb: &[Vec<[f32; 3]>],
    blend: bool,
    opts: &Options,
    resp: &Responses,
    preset: &DiscGeometryPreset,
    bg: Option<usize>,
) -> Patch {
    let views = poses.len();
    assert_eq!(sharp_rgb.len(), views);
    let n = opts.grid;
    let k = resp.options;
    let plain = k - 1;
    const BLEND: [f32; 5] = [0.1, 0.23, 0.34, 0.23, 0.1];
    let target = |v: usize, c: usize| -> [f32; 3] {
        if !blend {
            return sharp_rgb[v][c];
        }
        let (mut s, mut w) = ([0.0f32; 3], 0.0f32);
        for (d, &wd) in BLEND.iter().enumerate() {
            let i = v as isize + d as isize - 2;
            if i >= 0 && (i as usize) < views {
                let px = sharp_rgb[i as usize][c];
                for ch in 0..3 {
                    s[ch] += wd * px[ch];
                }
                w += wd;
            }
        }
        [s[0] / w, s[1] / w, s[2] / w]
    };
    let lit: Vec<u32> = (0..n * n)
        .filter(|&c| sharp_rgb.iter().any(|v| v[c][0].max(v[c][1]).max(v[c][2]) > LIT))
        .map(|c| c as u32)
        .collect();
    let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let colour = opts.chroma_weight.max(0.0).sqrt();
    let weights: Vec<f32> = lit
        .par_iter()
        .flat_map_iter(|&c| {
            let c = c as usize;
            let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
            let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
            let (mut g, mut h) = (vec![0.0f64; k * k], vec![0.0f64; k]);
            let mut row = vec![0.0f64; k];
            let mut add = |row: &[f64], b: f64| {
                for p in 0..k {
                    h[p] += row[p] * b;
                    let (a, g) = (row[p], &mut g[p * k + p..(p + 1) * k]);
                    for (g, r) in g.iter_mut().zip(&row[p..]) {
                        *g += a * r;
                    }
                }
            };
            let mut cell_max_reach = 0.0f64;
            let mut cell_max_abs_gt = 0.0f64;
            for (v, (eye, lamp)) in poses.iter().enumerate() {
                let (gt, gr) = scene::g_at(&scene::Scene { light_mm: *lamp, camera_mm: *eye, ..Default::default() }, x, y);
                cell_max_abs_gt = cell_max_abs_gt.max(gt.abs());
                let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
                let plain_y = luma(cols[plain]);
                for &col in &cols {
                    cell_max_reach = cell_max_reach.max((1.0 - PLAIN_LEAK) * luma(col) + PLAIN_LEAK * plain_y);
                }
                let tgt = target(v, c);
                let tgt_lin = [tgt[0] as f64 * opts.exposure, tgt[1] as f64 * opts.exposure, tgt[2] as f64 * opts.exposure];
                let tgt_luma = 0.2126 * tgt_lin[0] + 0.7152 * tgt_lin[1] + 0.0722 * tgt_lin[2];
                for j in 0..k {
                    row[j] = (1.0 - PLAIN_LEAK) * luma(cols[j]);
                }
                add(&row, (tgt_luma - PLAIN_LEAK * plain_y).max(0.0));
                if colour > 0.0 && tgt_luma > 1e-6 {
                    for ch in 0..3 {
                        for j in 0..k {
                            row[j] = colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                        }
                        let tgt_chroma = tgt_lin[ch] - tgt_luma;
                        add(&row, colour * (tgt_chroma - PLAIN_LEAK * (cols[plain][ch] as f64 - plain_y)));
                    }
                }
            }
            if opts.wide > 0.0 && !wide_poses.is_empty() {
                for &(eye, lamp, ref_v) in wide_poses {
                    let tgt = target(ref_v, c);
                    let tgt_lin = [tgt[0] as f64 * opts.exposure, tgt[1] as f64 * opts.exposure, tgt[2] as f64 * opts.exposure];
                    let tgt_luma = 0.2126 * tgt_lin[0] + 0.7152 * tgt_lin[1] + 0.0722 * tgt_lin[2];
                    let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
                    let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
                    let plain_y = luma(cols[plain]);
                    let t = tgt_luma.min(plain_y);
                    for j in 0..k {
                        row[j] = opts.wide * (1.0 - PLAIN_LEAK) * luma(cols[j]);
                    }
                    add(&row, opts.wide * (t - PLAIN_LEAK * plain_y).max(0.0));
                    if colour > 0.0 && t > 1e-6 {
                        let scale = if tgt_luma > 1e-12 { t / tgt_luma } else { 0.0 };
                        for ch in 0..3 {
                            for j in 0..k {
                                row[j] = opts.wide * colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                            }
                            let tgt_chroma = (tgt_lin[ch] - tgt_luma) * scale;
                            add(&row, opts.wide * colour * (tgt_chroma - PLAIN_LEAK * (cols[plain][ch] as f64 - plain_y)));
                        }
                    }
                }
            }
            if let Some(bg_idx) = bg {
                if cell_max_reach <= DEAD_ZONE_REACH_LO || cell_max_abs_gt <= DEAD_ZONE_GT_LO {
                    return bg_onehot(k, bg_idx);
                }
            }
            for p in 0..k {
                for q in 0..p {
                    g[p * k + q] = g[q * k + p];
                }
            }
            let mut w: Vec<f32> = design::solve_simplex_qp(&g, &h, k).into_iter().map(|v| v as f32).collect();
            if let Some(bg_idx) = bg {
                feather_to_bg(&mut w, bg_idx, cell_max_reach, cell_max_abs_gt);
            }
            w
        })
        .collect();
    Patch { cells: lit, weights }
}

/// Solve `objects` (top first) of one position together, in `mode` with `shape` its parallax
/// boost or tilt.
#[allow(clippy::too_many_arguments)]
fn solve_position(pos: &Position, mode: model3d::Mode, shape: f64, objects: &[&SceneObject], lamp_mm: V3, opts: &Options, resp: &Responses, preset: &DiscGeometryPreset, bg: usize) -> Result<Patch, String> {
    let angle = pos.phi_deg.to_radians();
    let colour = objects.first().is_some_and(|o| o.colour);
    match mode {
        model3d::Mode::Real => {
            let poses: Vec<(V3, V3)> = (0..VIEWS)
                .map(|i| eye_and_lamp(opts, lamp_mm, HEAD_HALF_SPAN_MM * (2.0 * i as f64 / (VIEWS - 1) as f64 - 1.0), angle))
                .collect();
            let wide_poses: Vec<(V3, V3, usize)> = if opts.wide > 0.0 {
                WIDE_MM
                    .iter()
                    .flat_map(|&h| [(-h, 0usize), (h, VIEWS - 1)])
                    .map(|(head, rv)| {
                        let (eye, lamp) = eye_and_lamp(opts, lamp_mm, head, angle);
                        (eye, lamp, rv)
                    })
                    .collect()
            } else {
                vec![]
            };
            if colour {
                let sharp = position_targets_rgb_n(pos, mode, shape, objects, lamp_mm, opts, preset, VIEWS)?;
                Ok(solve_patch_rgb_with_bg(&poses, &wide_poses, &sharp, true, opts, resp, preset, Some(bg)))
            } else {
                let sharp = position_targets(pos, mode, shape, objects, lamp_mm, opts, preset)?;
                Ok(solve_patch_with_bg(&poses, &wide_poses, &sharp, true, opts, resp, preset, Some(bg)))
            }
        }
        model3d::Mode::Transform => {
            let poses = transform_poses(opts, lamp_mm, shape, angle);
            if colour {
                let sharp = position_targets_rgb_n(pos, mode, shape, objects, lamp_mm, opts, preset, TRANSFORM_VIEWS)?;
                Ok(solve_patch_rgb_with_bg(&poses, &[], &sharp, false, opts, resp, preset, Some(bg)))
            } else {
                let sharp = position_targets(pos, mode, shape, objects, lamp_mm, opts, preset)?;
                Ok(solve_patch_with_bg(&poses, &[], &sharp, false, opts, resp, preset, Some(bg)))
            }
        }
    }
}

#[inline]
fn srgb_to_linear(v: f32) -> f64 {
    let c = (v as f64 / 255.0).clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Where a spinning position is looked at, radians clockwise from 12 o'clock: a quarter turn on
/// from the lamp, 3 o'clock under a lamp straight above. Each place is solved for there, and a
/// place shows right only while the light along the track stays as it was. The eye is on the
/// disc's axis, so only the lamp gives light along the track, and across from it that is at its
/// most: turning barely changes it, and colour stays right over the widest turn, about 30 degrees
/// against a few elsewhere. Where the lamp stands right above the centre, 3 o'clock.
/// `usability.ts` `spinLookDeg` is the same.
pub fn spin_look(lamp_mm: V3) -> f64 {
    let azimuth = if lamp_mm[0].hypot(lamp_mm[1]) < 1e-6 { 0.0 } else { lamp_mm[0].atan2(lamp_mm[1]) };
    (azimuth + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::TAU)
}

/// How far the disc is turned when its solve-grid point (`x`, `y`) (mm, y down) is seen at
/// `look` radians, clockwise from 12 o'clock: `turn` moves a point clockwise as seen by its angle.
pub fn spin_angle(x: f64, y: f64, look: f64) -> f64 {
    x.atan2(-y) - look
}

/// Floor on LMS components when differentiating x^(1/3) in Oklab Gauss-Newton so dark cells
/// keep a finite, well-conditioned Jacobian (1e-4^(1/3) = 0.0464, derivative <= 155).
const OKLAB_LMS_JAC_FLOOR: f64 = 1e-4;

/// Analytical Jacobian d(L, a, b) / d(r, g, b) of `linear_srgb_to_oklab` at `rgb`.
fn oklab_jacobian(rgb: [f64; 3]) -> [[f64; 3]; 3] {
    let mut d = [0.0f64; 3];
    for i in 0..3 {
        let lms_i = OKLAB_M1[i][0] * rgb[0] + OKLAB_M1[i][1] * rgb[1] + OKLAB_M1[i][2] * rgb[2];
        let c = lms_i.max(OKLAB_LMS_JAC_FLOOR).cbrt();
        d[i] = 1.0 / (3.0 * c * c);
    }
    let mut jac = [[0.0f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            jac[r][c] = OKLAB_M2[r][0] * d[0] * OKLAB_M1[0][c]
                + OKLAB_M2[r][1] * d[1] * OKLAB_M1[1][c]
                + OKLAB_M2[r][2] * d[2] * OKLAB_M1[2][c];
        }
    }
    jac
}

/// Upstream Discratcher's original Y-roll tilt pose without cross-pitch protection.
fn tilted_eye_and_lamp_original(opts: &Options, lamp_mm: V3, tilt: f64, angle: f64) -> (V3, V3) {
    let (s, c) = tilt.sin_cos();
    let roll = |p: V3| [p[0] * c - p[2] * s, p[1], p[0] * s + p[2] * c];
    let eye_scene = [opts.eye_offset_mm[0], opts.eye_offset_mm[1], opts.distance_mm];
    (turn(roll(model3d::scene_to_disc(eye_scene)), angle), turn(roll(model3d::scene_to_disc(lamp_mm)), angle))
}

/// Upstream Discratcher's original 5-pose set (centre, binocular eyes, +-Y-roll tilt).
fn original_colour_poses(opts: &Options, lamp_mm: V3, angle: f64) -> [((V3, V3), f64); 5] {
    let t = COLOUR_TILT_DEG.to_radians();
    [
        (eye_and_lamp(opts, lamp_mm, 0.0, angle), 1.0),
        (eye_and_lamp(opts, lamp_mm, -EYE_HALF_MM, angle), COLOUR_EYE_WEIGHT),
        (eye_and_lamp(opts, lamp_mm, EYE_HALF_MM, angle), COLOUR_EYE_WEIGHT),
        (tilted_eye_and_lamp_original(opts, lamp_mm, -t, angle), COLOUR_TILT_WEIGHT),
        (tilted_eye_and_lamp_original(opts, lamp_mm, t, angle), COLOUR_TILT_WEIGHT),
    ]
}

/// Build the weighted pose set around the design pose for a colour picture turned by `angle` rad:
/// design pose (weight 1.0), left/right binocular eyes (`+-EYE_HALF_MM`), symmetric main-axis tilts
/// (`+-COLOUR_TILT_DEG`), and symmetric cross-pitch poses (`+-ROBUST_PITCH_DEG`) to reject unstable
/// hue-drifting cells near the dead axis.
pub(crate) fn colour_poses(opts: &Options, lamp_mm: V3, angle: f64) -> [((V3, V3), f64); 7] {
    let t = COLOUR_TILT_DEG.to_radians();
    let p = ROBUST_PITCH_DEG.to_radians();
    [
        (eye_and_lamp(opts, lamp_mm, 0.0, angle), 1.0),
        (eye_and_lamp(opts, lamp_mm, -EYE_HALF_MM, angle), COLOUR_EYE_WEIGHT),
        (eye_and_lamp(opts, lamp_mm, EYE_HALF_MM, angle), COLOUR_EYE_WEIGHT),
        (tilted_eye_and_lamp(opts, lamp_mm, -t, angle), COLOUR_TILT_WEIGHT),
        (tilted_eye_and_lamp(opts, lamp_mm, t, angle), COLOUR_TILT_WEIGHT),
        (cross_tilted_eye_and_lamp(opts, lamp_mm, 0.0, -p, angle), ROBUST_PITCH_WEIGHT),
        (cross_tilted_eye_and_lamp(opts, lamp_mm, 0.0, p, angle), ROBUST_PITCH_WEIGHT),
    ]
}

/// Solve one disc cell's codebook weights for a colour picture over a weighted pose set in Oklab.
///
/// Minimises the pose-weighted sum of squared Oklab errors (Ottosson 2020) via Gauss-Newton
/// iterations on the simplex (`design::solve_simplex_qp`), warm-started from a pose-weighted
/// linear-RGB solve and safeguarded by monotone backtracking on the exact Oklab objective.
///
/// Black and near-black targets use the exact same multi-pose Oklab objective so entries whose
/// narrow spectral lines enter the visible band under small tilts are rejected.
///
/// Per-cell lightness compression and constant-L chroma pre-clipping were ablated on the bench
/// and omitted: direct Oklab least-squares (`COLOUR_OKLAB_CHROMA_WEIGHT = 1.0`) outperformed both
/// `Clamp` and `LinearCompress` on every bench metric and holds edge-of-reach hues from washing
/// out directly.
#[allow(dead_code)]
pub(crate) fn solve_colour_cell(
    x: f64,
    y: f64,
    rgb: [f32; 3],
    exposure: f64,
    poses: &[((V3, V3), f64)],
    resp: &Responses,
) -> Vec<f32> {
    let target_lin = [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2])];
    let pose_targets: Vec<((V3, V3), f64, [f64; 3])> = poses
        .iter()
        .map(|&(pose, weight)| (pose, weight, target_lin))
        .collect();
    solve_colour_cell_poses_with_beta(x, y, exposure, &pose_targets, false, None, resp).0
}

pub(crate) fn solve_colour_cell_with_bg(
    x: f64,
    y: f64,
    rgb: [f32; 3],
    exposure: f64,
    poses: &[((V3, V3), f64)],
    bg: usize,
    resp: &Responses,
) -> Vec<f32> {
    let target_lin = [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2])];
    let pose_targets: Vec<((V3, V3), f64, [f64; 3])> = poses
        .iter()
        .map(|&(pose, weight)| (pose, weight, target_lin))
        .collect();
    let (w, beta) = solve_colour_cell_poses_with_beta(x, y, exposure, &pose_targets, true, None, resp);
    resolve_dead_zone(model3d::DeadZoneFill::Background, bg, w, beta, || unreachable!())
}

fn solve_colour_cell_original(
    x: f64,
    y: f64,
    rgb: [f32; 3],
    exposure: f64,
    poses: &[((V3, V3), f64)],
    active_idx: &[usize],
    resp: &Responses,
) -> Vec<f32> {
    let target_lin = [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2])];
    let pose_targets: Vec<((V3, V3), f64, [f64; 3])> = poses
        .iter()
        .map(|&(pose, weight)| (pose, weight, target_lin))
        .collect();
    solve_colour_cell_poses_with_beta(x, y, exposure, &pose_targets, false, Some(active_idx), resp).0
}

fn solve_colour_cell_hybrid(
    x: f64,
    y: f64,
    exposure: f64,
    lit_targets: &[((V3, V3), f64, [f64; 3])],
    dark_poses: &[((V3, V3), f64)],
    bg: usize,
    resp: &Responses,
) -> Vec<f32> {
    let (w, beta) = solve_colour_cell_hybrid_with_beta(x, y, exposure, lit_targets, dark_poses, resp);
    resolve_dead_zone(model3d::DeadZoneFill::Background, bg, w, beta, || unreachable!())
}

fn solve_colour_cell_hybrid_with_beta(
    x: f64,
    y: f64,
    exposure: f64,
    lit_targets: &[((V3, V3), f64, [f64; 3])],
    dark_poses: &[((V3, V3), f64)],
    resp: &Responses,
) -> (Vec<f32>, f32) {
    let k = resp.options;
    let plain = k - 1;
    let luma = |p: [f64; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let inv_exp = 1.0 / exposure.max(1e-9);
    let inv_exp_dark = 1.0 / exposure.max(0.25);

    let add_row = |g: &mut [f64], h: &mut [f64], row: &[f64], b: f64| {
        for p in 0..k {
            h[p] += row[p] * b;
            let (a, g_row) = (row[p], &mut g[p * k + p..(p + 1) * k]);
            for (g_cell, &r) in g_row.iter_mut().zip(&row[p..]) {
                *g_cell += a * r;
            }
        }
    };

    // Precompute per-RGB-channel dark suppression quadratic G_dark once per cell so both
    // luminance and residual blue/violet/red haze are suppressed against off-frame targets.
    let mut g_dark = vec![0.0f64; k * k];
    let mut h_dummy = vec![0.0f64; k];
    let mut row = vec![0.0f64; k];
    let mut dark_rows: Vec<(f64, Vec<[f64; 3]>)> = Vec::with_capacity(dark_poses.len());
    let mut dark_max_reach = 0.0f64;
    let mut dark_gt = GtTracker::default();
    for &(pose, weight) in dark_poses {
        if weight <= 1e-9 {
            continue;
        }
        let sc = scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() };
        let (gt, gr) = scene::g_at(&sc, x, y);
        dark_gt.record(gt, weight);
        let pl = resp.at(plain, gt, gr);
        let pl_f64 = [pl[0] as f64, pl[1] as f64, pl[2] as f64];
        let mut rgb_cols = Vec::with_capacity(k);
        let sw_ch = (weight / 3.0).sqrt();
        for j in 0..k {
            let c = resp.at(j, gt, gr);
            let raw_rgb = [
                (1.0 - PLAIN_LEAK) * c[0] as f64 + PLAIN_LEAK * pl_f64[0],
                (1.0 - PLAIN_LEAK) * c[1] as f64 + PLAIN_LEAK * pl_f64[1],
                (1.0 - PLAIN_LEAK) * c[2] as f64 + PLAIN_LEAK * pl_f64[2],
            ];
            dark_max_reach = dark_max_reach.max(luma(raw_rgb));
            rgb_cols.push([
                raw_rgb[0] * inv_exp_dark,
                raw_rgb[1] * inv_exp_dark,
                raw_rgb[2] * inv_exp_dark,
            ]);
        }
        for ch in 0..3 {
            for j in 0..k {
                row[j] = sw_ch * rgb_cols[j][ch];
            }
            add_row(&mut g_dark, &mut h_dummy, &row, 0.0);
        }
        dark_rows.push((weight / 3.0, rgb_cols));
    }
    for p in 0..k {
        for q in 0..p {
            g_dark[p * k + q] = g_dark[q * k + p];
        }
    }

    if lit_targets.is_empty() {
        let dark_beta = dead_zone_beta(dark_max_reach, dark_gt.effective());
        if dark_beta <= 1e-6 {
            return (vec![0.0f32; k], 0.0);
        }
        for j in 0..k {
            g_dark[j * k + j] += 1e-12;
        }
        let h_zero = vec![0.0f64; k];
        let w: Vec<f32> = design::solve_simplex_qp(&g_dark, &h_zero, k).into_iter().map(|v| v as f32).collect();
        return (w, dark_beta);
    }

    let n_lit = lit_targets.len();
    let mut cols: Vec<[f64; 3]> = Vec::with_capacity(n_lit * k);
    let mut eff_w: Vec<f64> = Vec::with_capacity(n_lit);
    let mut cell_max_reach = 0.0f64;
    let mut lit_gt = GtTracker::default();
    for &((eye, lamp), w_pose, _) in lit_targets {
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
        lit_gt.record(gt, w_pose);
        let pl = resp.at(plain, gt, gr);
        let mut max_reach = 0.0f64;
        for j in 0..k {
            let c = resp.at(j, gt, gr);
            let raw_rgb = [
                (1.0 - PLAIN_LEAK) * c[0] as f64 + PLAIN_LEAK * pl[0] as f64,
                (1.0 - PLAIN_LEAK) * c[1] as f64 + PLAIN_LEAK * pl[1] as f64,
                (1.0 - PLAIN_LEAK) * c[2] as f64 + PLAIN_LEAK * pl[2] as f64,
            ];
            max_reach = max_reach.max(luma(raw_rgb));
            cols.push([
                raw_rgb[0] * inv_exp,
                raw_rgb[1] * inv_exp,
                raw_rgb[2] * inv_exp,
            ]);
        }
        cell_max_reach = cell_max_reach.max(max_reach);
        // Down-weight low-reach poses without re-normalizing the attenuation factor away, so dead
        // cells never force best_j = 0 tie-breaks in FISTA.
        eff_w.push(w_pose * (max_reach / 0.12).clamp(0.0, 1.0));
    }

    let beta = dead_zone_beta(cell_max_reach, lit_gt.effective());
    if beta <= 1e-6 {
        return (vec![0.0f32; k], 0.0);
    }

    let raw_w_sum: f64 = lit_targets.iter().map(|p| p.1).sum::<f64>().max(1e-12);
    let alphas: Vec<f64> = eff_w.into_iter().map(|w| w / raw_w_sum).collect();
    if alphas.iter().sum::<f64>() <= 1e-12 {
        return (vec![0.0f32; k], 0.0);
    }
    let target_lins: Vec<[f64; 3]> = lit_targets.iter().map(|p| p.2).collect();
    let target_labs: Vec<[f64; 3]> = target_lins.iter().map(|&t| linear_srgb_to_oklab(t)).collect();

    let mut g = g_dark.clone();
    let mut h = vec![0.0f64; k];
    for (m, &am) in alphas.iter().enumerate() {
        let sw = am.sqrt();
        let p_cols = &cols[m * k..(m + 1) * k];
        let t_lin = target_lins[m];
        for ch in 0..3 {
            for j in 0..k {
                row[j] = sw * p_cols[j][ch];
            }
            add_row(&mut g, &mut h, &row, sw * t_lin[ch]);
        }
    }
    for p in 0..k {
        for q in 0..p {
            g[p * k + q] = g[q * k + p];
        }
    }
    let mut w = vec![0.0f64; k];
    design::solve_simplex_qp_warm_into(&g, &h, k, None, COLOUR_WARM_QP_TOL2, &mut w);

    let cw = COLOUR_OKLAB_CHROMA_WEIGHT;
    let cw2 = cw * cw;
    let eval_obj = |w: &[f64]| -> f64 {
        let mut total = 0.0;
        for (m, &am) in alphas.iter().enumerate() {
            let p_cols = &cols[m * k..(m + 1) * k];
            let mut c = [0.0f64; 3];
            for (j, &wj) in w.iter().enumerate() {
                if wj > 0.0 {
                    c[0] += wj * p_cols[j][0];
                    c[1] += wj * p_cols[j][1];
                    c[2] += wj * p_cols[j][2];
                }
            }
            let lab = linear_srgb_to_oklab(c);
            let t_lab = target_labs[m];
            let dl = lab[0] - t_lab[0];
            let da = lab[1] - t_lab[1];
            let db = lab[2] - t_lab[2];
            total += am * (dl * dl + cw2 * (da * da + db * db));
        }
        for (wd, rgb_cols) in &dark_rows {
            let mut c = [0.0f64; 3];
            for (j, &wj) in w.iter().enumerate() {
                if wj > 0.0 {
                    c[0] += wj * rgb_cols[j][0];
                    c[1] += wj * rgb_cols[j][1];
                    c[2] += wj * rgb_cols[j][2];
                }
            }
            total += wd * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]);
        }
        total
    };

    let mut f_cur = eval_obj(&w);
    let mut w_cand = vec![0.0f64; k];
    let mut w_try = vec![0.0f64; k];

    for _ in 0..COLOUR_GN_ITERS {
        g.copy_from_slice(&g_dark);
        h.fill(0.0);
        for (m, &am) in alphas.iter().enumerate() {
            let p_cols = &cols[m * k..(m + 1) * k];
            let mut c = [0.0f64; 3];
            for (j, &wj) in w.iter().enumerate() {
                if wj > 0.0 {
                    c[0] += wj * p_cols[j][0];
                    c[1] += wj * p_cols[j][1];
                    c[2] += wj * p_cols[j][2];
                }
            }
            let lab = linear_srgb_to_oklab(c);
            let t_lab = target_labs[m];
            let jac = oklab_jacobian(c);
            let sw_base = am.sqrt();
            for ch in 0..3 {
                let sw = if ch == 0 { sw_base } else { sw_base * cw };
                let jc = jac[ch][0] * c[0] + jac[ch][1] * c[1] + jac[ch][2] * c[2];
                let rhs_val = sw * (jc - lab[ch] + t_lab[ch]);
                for j in 0..k {
                    let col = p_cols[j];
                    row[j] = sw * (jac[ch][0] * col[0] + jac[ch][1] * col[1] + jac[ch][2] * col[2]);
                }
                add_row(&mut g, &mut h, &row, rhs_val);
            }
        }
        for p in 0..k {
            for q in 0..p {
                g[p * k + q] = g[q * k + p];
            }
        }
        design::solve_simplex_qp_warm_into(&g, &h, k, Some(&w), COLOUR_GN_QP_TOL2, &mut w_cand);
        let f_cand = eval_obj(&w_cand);
        let mut accepted = false;
        let mut diff2 = 0.0;
        if f_cand < f_cur {
            for j in 0..k {
                let d = w_cand[j] - w[j];
                diff2 += d * d;
            }
            w.copy_from_slice(&w_cand);
            f_cur = f_cand;
            accepted = true;
        } else {
            for &step in &[0.5f64, 0.25, 0.125] {
                for j in 0..k {
                    w_try[j] = (1.0 - step) * w[j] + step * w_cand[j];
                }
                let f_try = eval_obj(&w_try);
                if f_try < f_cur {
                    for j in 0..k {
                        let d = w_try[j] - w[j];
                        diff2 += d * d;
                    }
                    w.copy_from_slice(&w_try);
                    f_cur = f_try;
                    accepted = true;
                    break;
                }
            }
        }
        if !accepted || diff2 < COLOUR_GN_TOL2 {
            break;
        }
    }

    let out: Vec<f32> = w.into_iter().map(|v| v as f32).collect();
    (out, beta)
}

fn solve_colour_cell_poses_with_beta(
    x: f64,
    y: f64,
    exposure: f64,
    pose_targets: &[((V3, V3), f64, [f64; 3])],
    reach_gate: bool,
    active_idx: Option<&[usize]>,
    resp: &Responses,
) -> (Vec<f32>, f32) {
    let full_k = resp.options;
    let plain = full_k - 1;
    let fallback_idx: Vec<usize> = if active_idx.is_none() { (0..full_k).collect() } else { Vec::new() };
    let idxs = active_idx.unwrap_or(&fallback_idx);
    let k = idxs.len();
    let n_poses = pose_targets.len();
    let inv_exp = 1.0 / exposure.max(1e-9);
    let luma = |p: [f64; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];

    let target_lins: Vec<[f64; 3]> = pose_targets.iter().map(|p| p.2).collect();
    let target_labs: Vec<[f64; 3]> = target_lins.iter().map(|&t| linear_srgb_to_oklab(t)).collect();

    // Precompute exposure-normalised linear RGB (including PLAIN_LEAK) and physical reach per pose.
    let mut cols: Vec<[f64; 3]> = Vec::with_capacity(n_poses * k);
    let mut eff_w: Vec<f64> = Vec::with_capacity(n_poses);
    let mut cell_max_reach = 0.0f64;
    let mut pose_gt = GtTracker::default();
    for &((eye, lamp), w_pose, _) in pose_targets {
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
        pose_gt.record(gt, w_pose);
        let pl = resp.at(plain, gt, gr);
        let mut max_reach = 0.0f64;
        for &j in idxs {
            let c = resp.at(j, gt, gr);
            let raw_rgb = [
                (1.0 - PLAIN_LEAK) * c[0] as f64 + PLAIN_LEAK * pl[0] as f64,
                (1.0 - PLAIN_LEAK) * c[1] as f64 + PLAIN_LEAK * pl[1] as f64,
                (1.0 - PLAIN_LEAK) * c[2] as f64 + PLAIN_LEAK * pl[2] as f64,
            ];
            max_reach = max_reach.max(luma(raw_rgb));
            cols.push([
                raw_rgb[0] * inv_exp,
                raw_rgb[1] * inv_exp,
                raw_rgb[2] * inv_exp,
            ]);
        }
        cell_max_reach = cell_max_reach.max(max_reach);
        eff_w.push(if reach_gate {
            w_pose * (max_reach / 0.12).clamp(0.0, 1.0)
        } else {
            w_pose
        });
    }

    let beta = if reach_gate {
        dead_zone_beta(cell_max_reach, pose_gt.effective())
    } else {
        1.0
    };
    if reach_gate && beta <= 1e-6 {
        return (vec![0.0f32; full_k], 0.0);
    }

    let raw_w_sum: f64 = pose_targets.iter().map(|p| p.1).sum::<f64>().max(1e-12);
    let alphas: Vec<f64> = eff_w.into_iter().map(|w| w / raw_w_sum).collect();
    if reach_gate && alphas.iter().sum::<f64>() <= 1e-12 {
        return (vec![0.0f32; full_k], 0.0);
    }

    // Reusable buffers for QP construction.
    let mut g = vec![0.0f64; k * k];
    let mut h = vec![0.0f64; k];
    let mut row = vec![0.0f64; k];

    // Accumulate one weighted residual row (row . w - b)^2 into (G, h).
    let add_row = |g: &mut [f64], h: &mut [f64], row: &[f64], b: f64| {
        for p in 0..k {
            h[p] += row[p] * b;
            let (a, g_row) = (row[p], &mut g[p * k + p..(p + 1) * k]);
            for (g_cell, &r) in g_row.iter_mut().zip(&row[p..]) {
                *g_cell += a * r;
            }
        }
    };

    // Warm start: linear-RGB least squares across the weighted pose set.
    for (m, &am) in alphas.iter().enumerate() {
        let sw = am.sqrt();
        let p_cols = &cols[m * k..(m + 1) * k];
        let t_lin = target_lins[m];
        for ch in 0..3 {
            for j in 0..k {
                row[j] = sw * p_cols[j][ch];
            }
            add_row(&mut g, &mut h, &row, sw * t_lin[ch]);
        }
    }
    for p in 0..k {
        for q in 0..p {
            g[p * k + q] = g[q * k + p];
        }
    }
    let mut w = vec![0.0f64; k];
    design::solve_simplex_qp_warm_into(&g, &h, k, None, COLOUR_WARM_QP_TOL2, &mut w);

    let cw = COLOUR_OKLAB_CHROMA_WEIGHT;
    let cw2 = cw * cw;
    let eval_obj = |w: &[f64]| -> f64 {
        let mut total = 0.0;
        for (m, &am) in alphas.iter().enumerate() {
            let p_cols = &cols[m * k..(m + 1) * k];
            let mut c = [0.0f64; 3];
            for (j, &wj) in w.iter().enumerate() {
                if wj > 0.0 {
                    c[0] += wj * p_cols[j][0];
                    c[1] += wj * p_cols[j][1];
                    c[2] += wj * p_cols[j][2];
                }
            }
            let lab = linear_srgb_to_oklab(c);
            let t_lab = target_labs[m];
            let dl = lab[0] - t_lab[0];
            let da = lab[1] - t_lab[1];
            let db = lab[2] - t_lab[2];
            total += am * (dl * dl + cw2 * (da * da + db * db));
        }
        total
    };

    let mut f_cur = eval_obj(&w);
    let mut w_cand = vec![0.0f64; k];
    let mut w_try = vec![0.0f64; k];

    // Gauss-Newton iterations in Oklab.
    for _ in 0..COLOUR_GN_ITERS {
        g.fill(0.0);
        h.fill(0.0);
        for (m, &am) in alphas.iter().enumerate() {
            let p_cols = &cols[m * k..(m + 1) * k];
            let mut c = [0.0f64; 3];
            for (j, &wj) in w.iter().enumerate() {
                if wj > 0.0 {
                    c[0] += wj * p_cols[j][0];
                    c[1] += wj * p_cols[j][1];
                    c[2] += wj * p_cols[j][2];
                }
            }
            let lab = linear_srgb_to_oklab(c);
            let t_lab = target_labs[m];
            let jac = oklab_jacobian(c);
            let sw_base = am.sqrt();
            for ch in 0..3 {
                let sw = if ch == 0 { sw_base } else { sw_base * cw };
                let jc = jac[ch][0] * c[0] + jac[ch][1] * c[1] + jac[ch][2] * c[2];
                let rhs_val = sw * (jc - lab[ch] + t_lab[ch]);
                for j in 0..k {
                    let col = p_cols[j];
                    row[j] = sw * (jac[ch][0] * col[0] + jac[ch][1] * col[1] + jac[ch][2] * col[2]);
                }
                add_row(&mut g, &mut h, &row, rhs_val);
            }
        }
        for p in 0..k {
            for q in 0..p {
                g[p * k + q] = g[q * k + p];
            }
        }
        design::solve_simplex_qp_warm_into(&g, &h, k, Some(&w), COLOUR_GN_QP_TOL2, &mut w_cand);
        let f_cand = eval_obj(&w_cand);
        let mut accepted = false;
        let mut diff2 = 0.0;
        if f_cand < f_cur {
            for j in 0..k {
                let d = w_cand[j] - w[j];
                diff2 += d * d;
            }
            w.copy_from_slice(&w_cand);
            f_cur = f_cand;
            accepted = true;
        } else {
            for &step in &[0.5f64, 0.25, 0.125] {
                for j in 0..k {
                    w_try[j] = (1.0 - step) * w[j] + step * w_cand[j];
                }
                let f_try = eval_obj(&w_try);
                if f_try < f_cur {
                    for j in 0..k {
                        let d = w_try[j] - w[j];
                        diff2 += d * d;
                    }
                    w.copy_from_slice(&w_try);
                    f_cur = f_try;
                    accepted = true;
                    break;
                }
            }
        }
        if !accepted || diff2 < COLOUR_GN_TOL2 {
            break;
        }
    }

    let mut out = vec![0.0f32; full_k];
    for (local, &orig) in idxs.iter().enumerate() {
        out[orig] = w[local] as f32;
    }
    (out, beta)
}

fn solve_mono_cell_hybrid(
    x: f64,
    y: f64,
    exposure: f64,
    chroma_weight: f64,
    targets: &[((V3, V3), f64, f64)],
    dark_poses: &[((V3, V3), f64)],
    bg: usize,
    resp: &Responses,
) -> Vec<f32> {
    let (w, beta) = solve_mono_cell_hybrid_with_beta(x, y, exposure, chroma_weight, targets, dark_poses, resp);
    resolve_dead_zone(model3d::DeadZoneFill::Background, bg, w, beta, || unreachable!())
}

fn solve_mono_cell_hybrid_with_beta(
    x: f64,
    y: f64,
    exposure: f64,
    chroma_weight: f64,
    targets: &[((V3, V3), f64, f64)],
    dark_poses: &[((V3, V3), f64)],
    resp: &Responses,
) -> (Vec<f32>, f32) {
    let k = resp.options;
    let plain = k - 1;
    let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let colour = chroma_weight.max(0.0).sqrt();
    let mut g = vec![0.0f64; k * k];
    let mut h = vec![0.0f64; k];
    let mut row = vec![0.0f64; k];
    let mut add = |row: &[f64], b: f64| {
        for p in 0..k {
            h[p] += row[p] * b;
            let (a, g_row) = (row[p], &mut g[p * k + p..(p + 1) * k]);
            for (g_cell, r) in g_row.iter_mut().zip(&row[p..]) {
                *g_cell += a * r;
            }
        }
    };

    let w_sum: f64 = targets.iter().map(|t| t.1).sum::<f64>().max(1e-12);
    let mut cell_max_reach = 0.0f64;
    let mut target_gt = GtTracker::default();
    for &(pose, weight, target_lin) in targets {
        let sw = (weight / w_sum).sqrt();
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() }, x, y);
        target_gt.record(gt, weight);
        let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
        let py = luma(cols[plain]);
        for &col in &cols {
            cell_max_reach = cell_max_reach.max((1.0 - PLAIN_LEAK) * luma(col) + PLAIN_LEAK * py);
        }
        let t = target_lin * exposure;
        for j in 0..k {
            row[j] = sw * (1.0 - PLAIN_LEAK) * luma(cols[j]);
        }
        add(&row, sw * (t - PLAIN_LEAK * py).max(0.0));
        if colour > 0.0 && t > 1e-6 {
            for ch in 0..3 {
                for j in 0..k {
                    row[j] = sw * colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                }
                add(&row, -sw * colour * PLAIN_LEAK * (cols[plain][ch] as f64 - py));
            }
        }
    }

    let beta = dead_zone_beta(cell_max_reach, target_gt.effective());
    if beta <= 1e-6 {
        return (vec![0.0f32; k], 0.0);
    }

    for &(pose, weight) in dark_poses {
        if weight <= 1e-9 {
            continue;
        }
        let sw = weight.sqrt();
        let (ogt, ogr) = scene::g_at(&scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() }, x, y);
        let ocols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, ogt, ogr)).collect();
        for j in 0..k {
            row[j] = sw * (1.0 - PLAIN_LEAK) * luma(ocols[j]);
        }
        add(&row, 0.0);
    }

    for p in 0..k {
        for q in 0..p {
            g[p * k + q] = g[q * k + p];
        }
    }
    let w: Vec<f32> = design::solve_simplex_qp(&g, &h, k).into_iter().map(|w| w as f32).collect();
    (w, beta)
}

fn solve_mono_angle_cell_with_beta(
    x: f64,
    y: f64,
    view_poses: &[(V3, V3)],
    view_targets: &[f32],
    seq_opts: &Options,
    resp: &Responses,
) -> (Vec<f32>, f32) {
    let k = resp.options;
    let plain = k - 1;
    let luma = |p: [f32; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let colour = seq_opts.chroma_weight.max(0.0).sqrt();
    let (mut g, mut h) = (vec![0.0f64; k * k], vec![0.0f64; k]);
    let mut row = vec![0.0f64; k];
    let mut add = |row: &[f64], b: f64| {
        for p in 0..k {
            h[p] += row[p] * b;
            let (a, g_row) = (row[p], &mut g[p * k + p..(p + 1) * k]);
            for (g_cell, r) in g_row.iter_mut().zip(&row[p..]) {
                *g_cell += a * r;
            }
        }
    };
    let mut cell_max_reach = 0.0f64;
    let mut cell_max_abs_gt = 0.0f64;
    for (v, (eye, lamp)) in view_poses.iter().enumerate() {
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: *lamp, camera_mm: *eye, ..Default::default() }, x, y);
        cell_max_abs_gt = cell_max_abs_gt.max(gt.abs());
        let cols: Vec<[f32; 3]> = (0..k).map(|j| resp.at(j, gt, gr)).collect();
        let py = luma(cols[plain]);
        for &col in &cols {
            cell_max_reach = cell_max_reach.max((1.0 - PLAIN_LEAK) * luma(col) + PLAIN_LEAK * py);
        }
        let t = view_targets[v] as f64 * seq_opts.exposure;
        for j in 0..k {
            row[j] = (1.0 - PLAIN_LEAK) * luma(cols[j]);
        }
        add(&row, (t - PLAIN_LEAK * py).max(0.0));
        if colour > 0.0 && t > 1e-6 {
            for ch in 0..3 {
                for j in 0..k {
                    row[j] = colour * (1.0 - PLAIN_LEAK) * (cols[j][ch] as f64 - luma(cols[j]));
                }
                add(&row, -colour * PLAIN_LEAK * (cols[plain][ch] as f64 - py));
            }
        }
    }
    let beta = dead_zone_beta(cell_max_reach, cell_max_abs_gt);
    if beta <= 1e-6 {
        return (vec![0.0f32; k], 0.0);
    }
    for p in 0..k {
        for q in 0..p {
            g[p * k + q] = g[q * k + p];
        }
    }
    let w: Vec<f32> = design::solve_simplex_qp(&g, &h, k).into_iter().map(|v| v as f32).collect();
    (w, beta)
}

struct AnimationItem<'a> {
    at: usize,
    rank: usize,
    image: &'a model3d::SceneImage,
}

/// Collect animated `SceneImage` items from every position. Baseline upstream animations are
/// skipped on spinning positions (falling back to flat frame 0 carving), whereas animations that
/// request spin, colour, or H1-H2 spatial/sector multiplexing are always solved here.
fn animations(positions: &[Position]) -> Vec<AnimationItem<'_>> {
    let mut out = vec![];
    for (at, pos) in positions.iter().enumerate() {
        for (rank, it) in pos.items.iter().enumerate() {
            if let model3d::Item::Picture(image) = it {
                if image.animated() && (!pos.spin || image.uses_advanced_animation()) {
                    out.push(AnimationItem { at, rank, image });
                }
            }
        }
    }
    out
}

/// Solve a baseline monochrome tilt animation identically to upstream v0.3.8: each frame is sampled
/// with its own layer placement/toning and solved over `TRANSFORM_VIEWS` poses.
fn solve_animation(
    image: &model3d::SceneImage,
    pos: &Position,
    lamp_mm: V3,
    opts: &Options,
    resp: &Responses,
    preset: &DiscGeometryPreset,
) -> Result<Patch, String> {
    let angle = pos.phi_deg.to_radians();
    let frames: Vec<Vec<f32>> = image
        .all_frames()
        .map(|layer| flat::frame_targets(layer, angle, opts.grid, preset))
        .collect::<Result<_, _>>()?;
    let m = frames.len();
    let sharp: Vec<&[f32]> = (0..TRANSFORM_VIEWS)
        .map(|v| frames[(v * m / TRANSFORM_VIEWS).min(m - 1)].as_slice())
        .collect();
    let poses = transform_poses(opts, lamp_mm, tilt_or_default(image.tilt_deg), angle);
    Ok(solve_patch(&poses, &[], &sharp, false, opts, resp, preset))
}

fn solve_sequence_patch(
    pos: &Position,
    seq: &model3d::SceneImage,
    poses: &[(V3, V3)],
    seq_opts: &Options,
    lamp: V3,
    tilt: f64,
    bg: usize,
    resp: &Responses,
    preset: &DiscGeometryPreset,
) -> Result<Patch, String> {
    let comps = flat::load_frame_compositions(seq, Some(1024))?;
    let m = comps.len();
    let n = seq_opts.grid;
    let phi_rad = pos.phi_deg.to_radians();
    let across = 2.0 * preset.outer_radius_mm;
    let use_spin = pos.spin || seq.spin;
    let look = spin_look(lamp);
    let dz_fill = seq.dead_zone_fill;

    match seq.multiplex {
        model3d::SequenceMultiplex::Angle => {
            if !seq.colour {
                let frame_lumas: Vec<Vec<f32>> = comps
                    .par_iter()
                    .map(|comp| {
                        let mut buf = vec![0.0f32; n * n];
                        for c in 0..n * n {
                            let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * across;
                            let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * across;
                            if !flat::on_ring(x, y, preset) {
                                continue;
                            }
                            let [lx_mm, ly_mm, _] = turn([x, y, 0.0], -phi_rad);
                            let (g, cov) = comp.sample_luma_alpha(lx_mm / across, ly_mm / across);
                            let lin = (g / 255.0).clamp(0.0, 1.0).powf(2.2);
                            buf[c] = lin * cov.clamp(0.0, 1.0);
                        }
                        buf
                    })
                    .collect();
                let views = poses.len();
                let denom = (views - 1).max(1) as f64;
                let view_frames: Vec<usize> = (0..views)
                    .map(|v| if views <= 1 { 0 } else { ((v * m) / views).min(m - 1) })
                    .collect();
                const LIT: f32 = 1e-4;
                let lit: Vec<u32> = (0..n * n)
                    .filter(|&c| frame_lumas.iter().any(|fb| fb[c] > LIT))
                    .map(|c| c as u32)
                    .collect();
                let weights: Vec<f32> = lit
                    .par_iter()
                    .flat_map_iter(|&c_u32| {
                        let c = c_u32 as usize;
                        let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * across;
                        let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * across;
                        let view_targets: Vec<f32> = view_frames.iter().map(|&fi| frame_lumas[fi][c]).collect();
                        let solve_spin_cell = || {
                            let spin_ang = spin_angle(x, y, look);
                            let spin_poses: Vec<(V3, V3)> = (0..views)
                                .map(|v| transform_pose(seq_opts, lamp, tilt, v as f64 / denom, spin_ang))
                                .collect();
                            let (sw, sbeta) = solve_mono_angle_cell_with_beta(x, y, &spin_poses, &view_targets, seq_opts, resp);
                            resolve_dead_zone(model3d::DeadZoneFill::Background, bg, sw, sbeta, || unreachable!())
                        };
                        if use_spin {
                            solve_spin_cell()
                        } else {
                            let (fw, fbeta) = solve_mono_angle_cell_with_beta(x, y, poses, &view_targets, seq_opts, resp);
                            resolve_dead_zone(dz_fill, bg, fw, fbeta, solve_spin_cell)
                        }
                    })
                    .collect();
                Ok(Patch { cells: lit, weights })
            } else {
                // Joint per-cell multi-frame Oklab solve with per-RGB-channel ratio suppression,
                // local tilt spread, and cross-pitch robustness — achieves the physical optical
                // convex-hull optimum without spatial micro-hogel luminance grain.
                let suppression = seq.suppression.unwrap_or(DEFAULT_SEQUENCE_SUPPRESSION).clamp(0.0, 3.0);
                let frame_tilts: Vec<f64> = (0..m)
                    .map(|k| {
                        let t_k = if m <= 1 { 0.5 } else { k as f64 / (m - 1) as f64 };
                        transform_tilt_at(tilt, t_k)
                    })
                    .collect();
                let frame_poses: Vec<(V3, V3)> = frame_tilts
                    .iter()
                    .map(|&tk| tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), phi_rad))
                    .collect();

                struct JointCell {
                    cell: u32,
                    x: f64,
                    y: f64,
                    nx: f64,
                    ny: f64,
                }
                let mut active: Vec<JointCell> = Vec::new();
                for c in 0..n * n {
                    let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * across;
                    let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * across;
                    if !flat::on_ring(x, y, preset) {
                        continue;
                    }
                    let [lx_mm, ly_mm, _] = turn([x, y, 0.0], -phi_rad);
                    let (nx, ny) = (lx_mm / across, ly_mm / across);
                    if comps.iter().any(|comp| comp.sample_rgb_alpha(nx, ny).1 > 1e-3) {
                        active.push(JointCell { cell: c as u32, x, y, nx, ny });
                    }
                }
                let pitch_rad = ROBUST_PITCH_DEG.to_radians();
                let tilt_rob_rad = SPATIAL_ROBUST_TILT_DEG;
                let weights: Vec<f32> = active
                    .par_iter()
                    .flat_map_iter(|jc| {
                        let solve_at_angle = |angle_rad: f64, precomputed: Option<&[(V3, V3)]>| -> (Vec<f32>, f32) {
                            let local_poses: Vec<(V3, V3)>;
                            let fposes: &[(V3, V3)] = match precomputed {
                                Some(p) => p,
                                None => {
                                    local_poses = frame_tilts
                                        .iter()
                                        .map(|&tk| tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), angle_rad))
                                        .collect();
                                    &local_poses
                                }
                            };
                            let mut lit_targets: Vec<((V3, V3), f64, [f64; 3])> = Vec::new();
                            let mut own_dark_poses: Vec<(V3, V3)> = Vec::new();
                            let mut dark_poses: Vec<((V3, V3), f64)> = Vec::new();
                            let mut lit_gts: Vec<f64> = Vec::new();
                            for fi in 0..m {
                                let pose = fposes[fi];
                                let (rgb, cov) = comps[fi].sample_rgb_alpha(jc.nx, jc.ny);
                                let cov_clamped = cov.clamp(0.0, 1.0) as f64;
                                let rgb_lin = if cov_clamped > 1e-3 {
                                    [0, 1, 2].map(|ch| srgb_to_linear(rgb[ch]) * cov_clamped)
                                } else {
                                    [0.0; 3]
                                };
                                let lum = 0.2126 * rgb_lin[0] + 0.7152 * rgb_lin[1] + 0.0722 * rgb_lin[2];
                                if lum > 1e-3 {
                                    let (gt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        jc.x,
                                        jc.y,
                                    );
                                    lit_gts.push(gt);
                                    let tk = frame_tilts[fi];
                                    lit_targets.push((pose, 1.0, rgb_lin));
                                    lit_targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk - tilt_rob_rad).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk + tilt_rob_rad).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        cross_tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), -pitch_rad, angle_rad),
                                        ROBUST_PITCH_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        cross_tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), pitch_rad, angle_rad),
                                        ROBUST_PITCH_WEIGHT,
                                        rgb_lin,
                                    ));
                                } else {
                                    own_dark_poses.push(pose);
                                }
                            }
                            if lit_targets.is_empty() {
                                for pose in own_dark_poses {
                                    dark_poses.push((pose, 1.0));
                                }
                            } else if !own_dark_poses.is_empty() {
                                let n_dark = own_dark_poses.len() as f64;
                                let base_w = 0.75 / m.max(1) as f64 + suppression / n_dark;
                                for pose in own_dark_poses {
                                    let (ogt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        jc.x,
                                        jc.y,
                                    );
                                    let min_ratio = lit_gts.iter().map(|&lg| gt_ratio(ogt, lg)).fold(f64::INFINITY, f64::min);
                                    let sep = smoothstep(1.22, 1.55, min_ratio);
                                    if sep > 0.01 {
                                        dark_poses.push((pose, sep * base_w));
                                    }
                                }
                            }
                            solve_colour_cell_hybrid_with_beta(
                                jc.x,
                                jc.y,
                                seq_opts.exposure,
                                &lit_targets,
                                &dark_poses,
                                resp,
                            )
                        };
                        let solve_spin_cell = || {
                            let (sw, sbeta) = solve_at_angle(spin_angle(jc.x, jc.y, look), None);
                            resolve_dead_zone(model3d::DeadZoneFill::Background, bg, sw, sbeta, || unreachable!())
                        };
                        if use_spin {
                            solve_spin_cell()
                        } else {
                            let (fw, fbeta) = solve_at_angle(phi_rad, Some(&frame_poses));
                            resolve_dead_zone(dz_fill, bg, fw, fbeta, solve_spin_cell)
                        }
                    })
                    .collect();
                let cells: Vec<u32> = active.into_iter().map(|jc| jc.cell).collect();
                Ok(Patch { cells, weights })
            }
        }
        model3d::SequenceMultiplex::RadialStrips | model3d::SequenceMultiplex::HogelGrid => {
            let cell_mm = across / n as f64;
            let pitch = seq.strip_width_mm.unwrap_or(DEFAULT_SEQUENCE_STRIP_MM).clamp(0.20, 4.0);
            let block_cells = (pitch / cell_mm).round().max(1.0) as usize;
            // Snap radial strip pitch to an integer multiple of cell_mm so rings have uniform
            // cell thickness and never create 1-cell/2-cell beat moiré.
            let radial_pitch = block_cells as f64 * cell_mm;
            let suppression = seq.suppression.unwrap_or(DEFAULT_SEQUENCE_SUPPRESSION).clamp(0.0, 3.0);
            // Keep at most 3 spatial groups so fill factor stays >= 33% (50% for 2f/4f) and
            // frames sharing one cell keep maximum angular separation across the tilt sweep.
            let groups = if m <= SPATIAL_MAX_GROUPS {
                m
            } else if m == 4 {
                2
            } else {
                SPATIAL_MAX_GROUPS
            };
            let eff_exposure = if seq.exposure.is_none() && groups > 1 {
                seq_opts.exposure * (1.0 + 0.2 * (groups - 1) as f64).min(1.4)
            } else {
                seq_opts.exposure
            };
            // Contiguous-band spatial partition ensures different spatial groups occupy opposite
            // ends of the |g_t| sweep so ratio-based off-angle suppression stays active.
            let zone_frames: Vec<Vec<usize>> = (0..groups)
                .map(|g| (0..m).filter(|&i| (i * groups) / m == g).collect())
                .collect();
            let other_indices_per_group: Vec<Vec<usize>> = (0..groups)
                .map(|g| {
                    let mut others: Vec<usize> = (0..m).filter(|&i| (i * groups) / m != g).collect();
                    if others.len() > 8 {
                        let step = others.len() as f64 / 8.0;
                        others = (0..8)
                            .map(|j| others[((j as f64 * step).floor() as usize).min(others.len() - 1)])
                            .collect();
                    }
                    others
                })
                .collect();
            let frame_tilts: Vec<f64> = (0..m)
                .map(|k| {
                    let t_k = if m <= 1 { 0.5 } else { k as f64 / (m - 1) as f64 };
                    transform_tilt_at(tilt, t_k)
                })
                .collect();
            let frame_poses: Vec<(V3, V3)> = frame_tilts
                .iter()
                .map(|&tk| tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), phi_rad))
                .collect();

            struct SpatialCell {
                cell: u32,
                x: f64,
                y: f64,
                group_idx: usize,
                nx: f64,
                ny: f64,
            }

            let is_radial = seq.multiplex == model3d::SequenceMultiplex::RadialStrips;
            let mut active: Vec<SpatialCell> = Vec::new();
            for c in 0..n * n {
                let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * across;
                let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * across;
                if !flat::on_ring(x, y, preset) {
                    continue;
                }
                let group_idx = if is_radial {
                    let r = x.hypot(y);
                    (((r - preset.inner_radius_mm).max(0.0) / radial_pitch).floor() as usize) % groups
                } else {
                    let bx = (c % n) / block_cells;
                    let by = (c / n) / block_cells;
                    r2_group_index(bx, by, groups)
                };
                let [lx_mm, ly_mm, _] = turn([x, y, 0.0], -phi_rad);
                let (nx, ny) = (lx_mm / across, ly_mm / across);
                let any_covered = comps.iter().any(|comp| comp.sample_rgb_alpha(nx, ny).1 > 1e-3);
                if any_covered {
                    active.push(SpatialCell { cell: c as u32, x, y, group_idx, nx, ny });
                }
            }

            let pitch_rad = ROBUST_PITCH_DEG.to_radians();
            let weights: Vec<f32> = active
                .par_iter()
                .flat_map_iter(|sc| {
                    let zframes = &zone_frames[sc.group_idx];
                    let off_indices = &other_indices_per_group[sc.group_idx];

                    let solve_spatial_at_angle = |angle_rad: f64, precomputed: Option<&[(V3, V3)]>| -> (Vec<f32>, f32) {
                        let local_poses: Vec<(V3, V3)>;
                        let fposes: &[(V3, V3)] = match precomputed {
                            Some(p) => p,
                            None => {
                                local_poses = frame_tilts
                                    .iter()
                                    .map(|&tk| tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), angle_rad))
                                    .collect();
                                &local_poses
                            }
                        };

                        let filter_off_poses = |lit_gts: &[f64], max_lit_lum: f64| -> Vec<((V3, V3), f64)> {
                            if off_indices.is_empty() || suppression <= 1e-6 || lit_gts.is_empty() {
                                return Vec::new();
                            }
                            let ref_lum = max_lit_lum.max(0.1);
                            let mut kept: Vec<((V3, V3), f64)> = Vec::new();
                            for &oi in off_indices {
                                let pose = fposes[oi];
                                let (ogt, _) = scene::g_at(
                                    &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                    sc.x,
                                    sc.y,
                                );
                                let min_ratio = lit_gts.iter().map(|&lg| gt_ratio(ogt, lg)).fold(f64::INFINITY, f64::min);
                                let sep = if seq.colour {
                                    smoothstep(1.22, 1.55, min_ratio)
                                } else {
                                    smoothstep(1.15, 1.40, min_ratio)
                                };
                                if sep <= 0.01 {
                                    continue;
                                }
                                let other_lum = if seq.colour {
                                    let (orgb, ocov) = comps[oi].sample_rgb_alpha(sc.nx, sc.ny);
                                    let oc = ocov.clamp(0.0, 1.0) as f64;
                                    (0.2126 * srgb_to_linear(orgb[0])
                                        + 0.7152 * srgb_to_linear(orgb[1])
                                        + 0.0722 * srgb_to_linear(orgb[2]))
                                        * oc
                                } else {
                                    let (og, ocov) = comps[oi].sample_luma_alpha(sc.nx, sc.ny);
                                    (og / 255.0).clamp(0.0, 1.0).powf(2.2) as f64 * ocov.clamp(0.0, 1.0) as f64
                                };
                                // Content-aware suppression: only suppress poses where another frame is actually darker
                                // than this cell's target brightness, preserving continuous bright regions (faces/skin).
                                let dark_need = (1.0 - other_lum / ref_lum).clamp(0.0, 1.0) * sep;
                                if dark_need > 0.10 {
                                    kept.push((pose, dark_need));
                                }
                            }
                            if kept.is_empty() {
                                Vec::new()
                            } else {
                                let scale = suppression / kept.len() as f64;
                                kept.into_iter().map(|(p, need)| (p, need * scale)).collect()
                            }
                        };

                        if seq.colour {
                            let mut lit_targets: Vec<((V3, V3), f64, [f64; 3])> = Vec::new();
                            let mut own_dark_poses: Vec<(V3, V3)> = Vec::new();
                            let mut dark_poses: Vec<((V3, V3), f64)> = Vec::new();
                            let mut lit_gts: Vec<f64> = Vec::new();
                            let mut max_lit_lum = 0.0f64;
                            for &fi in zframes {
                                let pose = fposes[fi];
                                let (rgb, cov) = comps[fi].sample_rgb_alpha(sc.nx, sc.ny);
                                let cov_clamped = cov.clamp(0.0, 1.0) as f64;
                                let rgb_lin = if cov_clamped > 1e-3 {
                                    [0, 1, 2].map(|ch| srgb_to_linear(rgb[ch]) * cov_clamped)
                                } else {
                                    [0.0; 3]
                                };
                                let lum = 0.2126 * rgb_lin[0] + 0.7152 * rgb_lin[1] + 0.0722 * rgb_lin[2];
                                if lum > 1e-3 {
                                    max_lit_lum = max_lit_lum.max(lum);
                                    let (gt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        sc.x,
                                        sc.y,
                                    );
                                    lit_gts.push(gt);
                                    lit_targets.push((pose, 1.0, rgb_lin));
                                    let tk = frame_tilts[fi];
                                    lit_targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk - SPATIAL_ROBUST_TILT_DEG).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk + SPATIAL_ROBUST_TILT_DEG).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        cross_tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), -pitch_rad, angle_rad),
                                        ROBUST_PITCH_WEIGHT,
                                        rgb_lin,
                                    ));
                                    lit_targets.push((
                                        cross_tilted_eye_and_lamp(seq_opts, lamp, tk.to_radians(), pitch_rad, angle_rad),
                                        ROBUST_PITCH_WEIGHT,
                                        rgb_lin,
                                    ));
                                } else {
                                    own_dark_poses.push(pose);
                                }
                            }
                            if lit_targets.is_empty() {
                                for pose in own_dark_poses {
                                    dark_poses.push((pose, 1.0));
                                }
                            } else {
                                let own_w = 1.0 / zframes.len().max(1) as f64;
                                for pose in own_dark_poses {
                                    let (ogt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        sc.x,
                                        sc.y,
                                    );
                                    let min_ratio = lit_gts.iter().map(|&lg| gt_ratio(ogt, lg)).fold(f64::INFINITY, f64::min);
                                    let sep = smoothstep(1.22, 1.55, min_ratio);
                                    if sep > 0.01 {
                                        dark_poses.push((pose, own_w * sep));
                                    }
                                }
                            }
                            dark_poses.extend(filter_off_poses(&lit_gts, max_lit_lum));
                            solve_colour_cell_hybrid_with_beta(
                                sc.x,
                                sc.y,
                                eff_exposure,
                                &lit_targets,
                                &dark_poses,
                                resp,
                            )
                        } else {
                            let mut targets: Vec<((V3, V3), f64, f64)> = Vec::new();
                            let mut own_dark_poses: Vec<(V3, V3)> = Vec::new();
                            let mut lit_gts: Vec<f64> = Vec::new();
                            let mut max_lit_lum = 0.0f64;
                            for &fi in zframes {
                                let pose = fposes[fi];
                                let (g, cov) = comps[fi].sample_luma_alpha(sc.nx, sc.ny);
                                let cov_clamped = cov.clamp(0.0, 1.0) as f64;
                                let lin = if cov_clamped > 1e-3 {
                                    (g / 255.0).clamp(0.0, 1.0).powf(2.2) as f64 * cov_clamped
                                } else {
                                    0.0
                                };
                                if lin > 1e-3 {
                                    max_lit_lum = max_lit_lum.max(lin);
                                    let (gt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        sc.x,
                                        sc.y,
                                    );
                                    lit_gts.push(gt);
                                    targets.push((pose, 1.0, lin));
                                    let tk = frame_tilts[fi];
                                    targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk - SPATIAL_ROBUST_TILT_DEG).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        lin,
                                    ));
                                    targets.push((
                                        tilted_eye_and_lamp(seq_opts, lamp, (tk + SPATIAL_ROBUST_TILT_DEG).to_radians(), angle_rad),
                                        SPATIAL_ROBUST_WEIGHT,
                                        lin,
                                    ));
                                } else {
                                    own_dark_poses.push(pose);
                                }
                            }
                            let mut dark_poses = filter_off_poses(&lit_gts, max_lit_lum);
                            if lit_gts.is_empty() {
                                for pose in own_dark_poses {
                                    targets.push((pose, 1.0, 0.0));
                                }
                            } else {
                                let own_w = 1.0 / zframes.len().max(1) as f64;
                                for pose in own_dark_poses {
                                    let (ogt, _) = scene::g_at(
                                        &scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() },
                                        sc.x,
                                        sc.y,
                                    );
                                    let min_ratio = lit_gts.iter().map(|&lg| gt_ratio(ogt, lg)).fold(f64::INFINITY, f64::min);
                                    let sep = smoothstep(1.15, 1.40, min_ratio);
                                    if sep > 0.01 {
                                        dark_poses.push((pose, own_w * sep));
                                    }
                                }
                            }
                            solve_mono_cell_hybrid_with_beta(
                                sc.x,
                                sc.y,
                                eff_exposure,
                                seq_opts.chroma_weight,
                                &targets,
                                &dark_poses,
                                resp,
                            )
                        }
                    };
                    let solve_spin_cell = || {
                        let (sw, sbeta) = solve_spatial_at_angle(spin_angle(sc.x, sc.y, look), None);
                        resolve_dead_zone(model3d::DeadZoneFill::Background, bg, sw, sbeta, || unreachable!())
                    };
                    if use_spin {
                        solve_spin_cell()
                    } else {
                        let (fw, fbeta) = solve_spatial_at_angle(phi_rad, Some(&frame_poses));
                        resolve_dead_zone(dz_fill, bg, fw, fbeta, solve_spin_cell)
                    }
                })
                .collect();
            let cells: Vec<u32> = active.into_iter().map(|sc| sc.cell).collect();
            Ok(Patch { cells, weights })
        }
        model3d::SequenceMultiplex::Sectors => {
            let sector_span = std::f64::consts::TAU / m as f64;
            let suppression = seq.suppression.unwrap_or(DEFAULT_SEQUENCE_SUPPRESSION).clamp(0.0, 3.0);
            let sector_phis: Vec<f64> = (0..m).map(|k| phi_rad + k as f64 * sector_span).collect();
            // Auto-fit centered full-disc artwork upright into each sector wedge's sweet spot
            // unless the user explicitly positioned the layer inside a wedge.
            let r_mid = 0.5 * (preset.inner_radius_mm + preset.outer_radius_mm);
            let radial_h = (preset.outer_radius_mm - preset.inner_radius_mm) * 0.90;
            let chord_w = if m <= 2 {
                2.0 * preset.outer_radius_mm * 0.72
            } else {
                2.0 * r_mid * (0.5 * sector_span).sin() * 0.92
            };
            let sector_layers: Vec<crate::artwork::Layer> = seq
                .all_frames()
                .map(|fl| {
                    if fl.x.hypot(fl.y) < 0.15 {
                        let fit_size = (radial_h.min(chord_w).max(12.0) / across).min(fl.size);
                        crate::artwork::Layer { x: 0.0, y: -r_mid / across, size: fit_size, ..fl.clone() }
                    } else {
                        fl.clone()
                    }
                })
                .collect();
            let sector_image = model3d::SceneImage {
                layer: sector_layers[0].clone(),
                frames: seq
                    .frames
                    .iter()
                    .zip(sector_layers.iter().skip(1))
                    .map(|(f, fl)| model3d::Frame { layer: fl.clone(), ..f.clone() })
                    .collect(),
                ..seq.clone()
            };
            let comps = flat::load_frame_compositions(&sector_image, Some(1024))?;

            struct SectorCell {
                cell: u32,
                x: f64,
                y: f64,
                frame_idx: usize,
                sector_phi: f64,
                luma: f64,
                rgb_lin: [f64; 3],
            }

            let mut active: Vec<SectorCell> = Vec::new();
            for c in 0..n * n {
                let x = (((c % n) as f64 + 0.5) / n as f64 - 0.5) * across;
                let y = (((c / n) as f64 + 0.5) / n as f64 - 0.5) * across;
                if !flat::on_ring(x, y, preset) {
                    continue;
                }
                let [rx, ry, _] = turn([x, y, 0.0], -phi_rad);
                let ang = rx.atan2(-ry).rem_euclid(std::f64::consts::TAU);
                let frame_idx =
                    (((ang + 0.5 * sector_span).rem_euclid(std::f64::consts::TAU)) / sector_span).floor() as usize % m;
                let sector_phi = sector_phis[frame_idx];
                let [lx_mm, ly_mm, _] = turn([x, y, 0.0], -sector_phi);
                let (nx, ny) = (lx_mm / across, ly_mm / across);
                let (rgb, cov) = comps[frame_idx].sample_rgb_alpha(nx, ny);
                let cov_clamped = cov.clamp(0.0, 1.0) as f64;
                if cov_clamped > 1e-3 {
                    let (g, _) = comps[frame_idx].sample_luma_alpha(nx, ny);
                    let lin = (g / 255.0).clamp(0.0, 1.0).powf(2.2) as f64 * cov_clamped;
                    let rgb_lin = [0, 1, 2].map(|ch| srgb_to_linear(rgb[ch]) * cov_clamped);
                    active.push(SectorCell { cell: c as u32, x, y, frame_idx, sector_phi, luma: lin, rgb_lin });
                }
            }

            let robust_rad = SPATIAL_ROBUST_TILT_DEG.to_radians();
            let weights: Vec<f32> = active
                .par_iter()
                .flat_map_iter(|sc| {
                    let nominal_pose = eye_and_lamp(seq_opts, lamp, 0.0, sc.sector_phi);
                    let (target_gt, _) = scene::g_at(
                        &scene::Scene { light_mm: nominal_pose.1, camera_mm: nominal_pose.0, ..Default::default() },
                        sc.x,
                        sc.y,
                    );
                    let mut off_dark_poses: Vec<((V3, V3), f64)> = Vec::new();
                    if m > 1 && suppression > 1e-6 {
                        let mut others: Vec<usize> = (0..m).filter(|&k| k != sc.frame_idx).collect();
                        if others.len() > 8 {
                            let step = others.len() as f64 / 8.0;
                            others = (0..8)
                                .map(|j| others[((j as f64 * step).floor() as usize).min(others.len() - 1)])
                                .collect();
                        }
                        let mut kept: Vec<((V3, V3), f64)> = Vec::new();
                        for oi in others {
                            let opose = eye_and_lamp(seq_opts, lamp, 0.0, sector_phis[oi]);
                            let (ogt, _) = scene::g_at(
                                &scene::Scene { light_mm: opose.1, camera_mm: opose.0, ..Default::default() },
                                sc.x,
                                sc.y,
                            );
                            let sep = if seq.colour {
                                smoothstep(1.22, 1.55, gt_ratio(ogt, target_gt))
                            } else {
                                smoothstep(1.15, 1.40, gt_ratio(ogt, target_gt))
                            };
                            if sep > 0.01 {
                                kept.push((opose, sep));
                            }
                        }
                        if !kept.is_empty() {
                            let w_off = suppression / kept.len() as f64;
                            off_dark_poses.extend(kept.into_iter().map(|(p, sep)| (p, sep * w_off)));
                        }
                    }

                    if seq.colour {
                        let sector_poses = colour_poses(seq_opts, lamp, sc.sector_phi);
                        let lum = 0.2126 * sc.rgb_lin[0] + 0.7152 * sc.rgb_lin[1] + 0.0722 * sc.rgb_lin[2];
                        if lum > 1e-3 {
                            let lit_targets: Vec<((V3, V3), f64, [f64; 3])> = sector_poses
                                .iter()
                                .map(|&(pose, w)| (pose, w, sc.rgb_lin))
                                .collect();
                            solve_colour_cell_hybrid(sc.x, sc.y, seq_opts.exposure, &lit_targets, &off_dark_poses, bg, resp)
                        } else {
                            let mut dark_poses: Vec<((V3, V3), f64)> = sector_poses.to_vec();
                            dark_poses.extend(off_dark_poses);
                            solve_colour_cell_hybrid(sc.x, sc.y, seq_opts.exposure, &[], &dark_poses, bg, resp)
                        }
                    } else {
                        let targets = [
                            (nominal_pose, 1.0, sc.luma),
                            (tilted_eye_and_lamp(seq_opts, lamp, -robust_rad, sc.sector_phi), SPATIAL_ROBUST_WEIGHT, sc.luma),
                            (tilted_eye_and_lamp(seq_opts, lamp, robust_rad, sc.sector_phi), SPATIAL_ROBUST_WEIGHT, sc.luma),
                        ];
                        solve_mono_cell_hybrid(
                            sc.x,
                            sc.y,
                            seq_opts.exposure,
                            seq_opts.chroma_weight,
                            &targets,
                            &off_dark_poses,
                            bg,
                            resp,
                        )
                    }
                })
                .collect();
            let cells: Vec<u32> = active.into_iter().map(|sc| sc.cell).collect();
            Ok(Patch { cells, weights })
        }
    }
}

/// Solve every position and lay the patches out on the disc. Groups already solved, and not
/// changed since, are taken from the last few.
///
/// The patch solved from `on`, everything it depends on but the codebook, taken from the last few
/// when it is there. The codebook counts by its size: a design can ask for more entries than the
/// one before (`design::codebook_for`).
fn kept_patch(on: &impl serde::Serialize, resp: &Responses, solve: impl FnOnce() -> Result<Patch, String>) -> Result<Arc<Patch>, String> {
    const KEEP: usize = 16;
    static CACHE: Mutex<Vec<(String, Arc<Patch>)>> = Mutex::new(Vec::new());
    let key = serde_json::to_string(&(on, resp.options)).map_err(|e| e.to_string())?;
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.0 == key) {
        return Ok(c.1.clone());
    }
    let p = Arc::new(solve()?);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= KEEP {
        cache.remove(0);
    }
    cache.push((key, p.clone()));
    Ok(p)
}

/// Where two things want the same cell, the later position wins, and within a position the one
/// higher in its list; a group of models stands where its top member does.
pub fn solve(scene: &Scene, opts: &Options, cb: &Codebook, resp: &Responses, preset: &DiscGeometryPreset) -> Result<Solution, String> {
    // The design says where the lamp and the eye are; the options only fill in what it leaves out.
    let fine = opts.grid.clamp(64, 1024);
    let stride = if opts.stride > 1 && fine % opts.stride == 0 && fine / opts.stride >= 32 { opts.stride } else { 1 };
    let opts = Options {
        grid: fine / stride,
        stride: 1,
        distance_mm: scene.distance_mm.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(opts.distance_mm),
        eye_offset_mm: scene.eye_offset_mm.filter(|v| v[0].is_finite() && v[1].is_finite()).unwrap_or(opts.eye_offset_mm),
        ..opts.clone()
    };
    let lamp = scene.lamp_mm.unwrap_or(LAMP_MM);
    let positions = positions(scene);
    let pos_crops: Vec<flat::PositionCrop> = positions
        .iter()
        .map(|p| flat::PositionCrop::load(p, preset.outer_radius_mm, Some(1024)))
        .collect::<Result<_, _>>()?;
    let groups = groups(&positions);
    let animations = animations(&positions);
    // Pictures are looked at the solve grid's size.
    let pictures = flat::pictures(&positions, Some(1024))?;
    if groups.is_empty() && pictures.is_empty() && animations.is_empty() {
        return Err("场景中没有可见模型".into());
    }
    let (n, k) = (opts.grid, resp.options);
    let bg = design::background_entry(cb).ok_or("码本里没有背景序列")?;
    let mut patches = Vec::with_capacity(groups.len());
    for g in &groups {
        let pos = &positions[g.at];
        // Names, ids and places in other lists change nothing that is burned.
        let same: Vec<_> = g
            .objects
            .iter()
            .map(|o| {
                let modified = std::fs::metadata(&o.path).and_then(|m| m.modified()).ok();
                (SceneObject { id: String::new(), name: String::new(), source_key: None, ..(*o).clone() }, modified)
            })
            .collect();
        let p_opts = position_options_for(pos, g.mode, g.colour, &opts);
        let on = (pos.phi_deg, g.mode, g.shape, g.colour, &same, lamp, &p_opts, preset);
        patches.push(kept_patch(&on, resp, || solve_position(pos, g.mode, g.shape, &g.objects, lamp, &p_opts, resp, preset, bg))?);
    }

    let mut anim_patches = Vec::with_capacity(animations.len());
    let mut anim_poses_list = Vec::with_capacity(animations.len());
    for a in &animations {
        let pos = &positions[a.at];
        let img = a.image;
        let frame_count = 1 + img.frames.len();
        let frame_mtimes: Vec<Option<std::time::SystemTime>> = img
            .all_frames()
            .map(|f| std::fs::metadata(&f.path).and_then(|m| m.modified()).ok())
            .collect();
        let same_img = model3d::SceneImage {
            id: String::new(),
            name: String::new(),
            source_key: None,
            frames: img
                .frames
                .iter()
                .map(|f| model3d::Frame { id: String::new(), name: String::new(), ..f.clone() })
                .collect(),
            ..img.clone()
        };
        if !img.uses_advanced_animation() {
            let p_opts = position_options_for(pos, model3d::Mode::Transform, false, &opts);
            let poses = transform_poses(&p_opts, lamp, tilt_or_default(img.tilt_deg), pos.phi_deg.to_radians());
            let on = ("animation", pos.phi_deg, &same_img, &frame_mtimes, lamp, &p_opts, preset);
            anim_patches.push(kept_patch(&on, resp, || solve_animation(img, pos, lamp, &p_opts, resp, preset))?);
            anim_poses_list.push(poses);
        } else {
            let views = if img.multiplex == model3d::SequenceMultiplex::Angle {
                let reps = (TRANSFORM_VIEWS / frame_count).clamp(1, 4);
                (frame_count * reps).min(TRANSFORM_VIEWS).max(frame_count.min(TRANSFORM_VIEWS))
            } else {
                frame_count.clamp(8, TRANSFORM_VIEWS)
            };
            let tilt = if img.tilt_deg > 0.0 { img.tilt_deg.min(MAX_TILT_DEG) } else { 5.0 };
            let seq_opts = if img.colour {
                Options {
                    chroma_weight: pos.neutral.unwrap_or(DEFAULT_COLOUR_CHROMA).max(0.0),
                    wide: 0.0,
                    exposure: img.exposure.unwrap_or(DEFAULT_PICTURE_EXPOSURE).max(0.0),
                    ..opts.clone()
                }
            } else {
                Options {
                    chroma_weight: pos.neutral.unwrap_or(0.0).max(0.0),
                    wide: 0.0,
                    exposure: img.exposure.unwrap_or(TRANSFORM_EXPOSURE).max(0.0),
                    ..opts.clone()
                }
            };
            let denom = (views - 1).max(1) as f64;
            let phi_rad = pos.phi_deg.to_radians();
            let poses: Vec<(V3, V3)> = if img.multiplex == model3d::SequenceMultiplex::Sectors {
                let count = frame_count.max(12);
                (0..count)
                    .map(|k| eye_and_lamp(&seq_opts, lamp, 0.0, phi_rad + k as f64 * std::f64::consts::TAU / count as f64))
                    .collect()
            } else {
                (0..views)
                    .map(|v| transform_pose(&seq_opts, lamp, tilt, v as f64 / denom, phi_rad))
                    .collect()
            };
            let on = ("sequence", pos.phi_deg, pos.spin, pos.neutral, &(same_img, frame_mtimes), lamp, &seq_opts, preset);
            anim_patches.push(kept_patch(&on, resp, || solve_sequence_patch(pos, img, &poses, &seq_opts, lamp, tilt, bg, resp, preset))?);
            anim_poses_list.push(poses);
        }
    }

    let mut weights = vec![0.0f32; n * n * k];
    for cell in weights.chunks_exact_mut(k) {
        cell[bg] = 1.0;
    }
    // A cell stands where its first cell of the full grid does.
    let fine_cell = |c: usize| (c / n * stride) * fine + c % n * stride;
    let at_mm = |c: usize| {
        let f = fine_cell(c);
        let x = (((f % fine) as f64 + 0.5) / fine as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
        let y = (((f / fine) as f64 + 0.5) / fine as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
        (x, y)
    };
    let kept = |at: usize, x: f64, y: f64| pos_crops[at].kept(x, y);
    enum Claim {
        Group(usize),
        Picture(usize),
        Animation(usize),
    }
    let mut claims: Vec<(usize, usize, Claim)> = groups.iter().enumerate().map(|(i, g)| (g.at, g.rank, Claim::Group(i))).collect();
    claims.extend(pictures.iter().enumerate().map(|(i, p)| (p.at, p.rank, Claim::Picture(i))));
    claims.extend(animations.iter().enumerate().map(|(i, s)| (s.at, s.rank, Claim::Animation(i))));
    claims.sort_by_key(|c| (std::cmp::Reverse(c.0), c.1));
    let mut owner = vec![usize::MAX; n * n];
    let has_flat = pictures.iter().any(|p| !p.colour);
    let mut flat_owner = vec![0u8; if has_flat { n * n } else { 0 }];
    // The first to claim a cell keeps it: later positions cover earlier ones, by design.
    let mut take = |at: usize, c: usize| -> bool {
        if owner[c] == usize::MAX {
            owner[c] = at;
            return true;
        }
        false
    };
    let across = 2.0 * preset.outer_radius_mm;
    for (_, _, claim) in &claims {
        match *claim {
            Claim::Group(gi) => {
                let at = groups[gi].at;
                let p = &patches[gi];
                for (j, &c) in p.cells.iter().enumerate() {
                    let c = c as usize;
                    let (x, y) = at_mm(c);
                    if kept(at, x, y) && take(at, c) {
                        weights[c * k..(c + 1) * k].copy_from_slice(&p.weights[j * k..(j + 1) * k]);
                    }
                }
            }
            Claim::Animation(si) => {
                let at = animations[si].at;
                let p = &anim_patches[si];
                for (j, &c) in p.cells.iter().enumerate() {
                    let c = c as usize;
                    let (x, y) = at_mm(c);
                    if kept(at, x, y) && take(at, c) {
                        weights[c * k..(c + 1) * k].copy_from_slice(&p.weights[j * k..(j + 1) * k]);
                    }
                }
            }
            Claim::Picture(pi) => {
                let pic = &pictures[pi];
                if pic.colour {
                    let mut cells: Vec<(usize, f64, f64, [f32; 3])> = Vec::new();
                    for c in 0..n * n {
                        let (x, y) = at_mm(c);
                        if !flat::on_ring(x, y, preset) || !kept(pic.at, x, y) {
                            continue;
                        }
                        if let Some(rgb) = pic.colour_covered(x / across, y / across) {
                            if take(pic.at, c) {
                                cells.push((c, x, y, rgb));
                            }
                        }
                    }
                    let pos = &positions[pic.at];
                    let fixed_poses_enh = colour_poses(&opts, lamp, pos.phi_deg.to_radians());
                    let fixed_poses_orig = original_colour_poses(&opts, lamp, pos.phi_deg.to_radians());
                    let look = spin_look(lamp);
                    let exposure = pic.exposure.unwrap_or(DEFAULT_PICTURE_EXPOSURE).max(0.0);
                    let Some(model3d::Item::Picture(image)) = pos.items.get(pic.rank) else { return Err("图片不在它的观察组里".into()) };
                    let solver = image.colour_solver;
                    let dead_zone_fill = image.dead_zone_fill;
                    let orig_active_idx: Vec<usize> = if solver == model3d::PictureColourSolver::Original {
                        (0..k)
                            .filter(|&j| j == k - 1 || cb.entries.get(j).is_none_or(|e| e.f0 >= 0.29))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let known = colour_cells(image, pos, lamp, &opts, fine, preset, k)?;
                    let mut held = known.lock().unwrap_or_else(|e| e.into_inner());
                    let missing: Vec<_> = cells.iter().filter(|c| !held.contains_key(&(fine_cell(c.0) as u32))).copied().collect();
                    drop(held);
                    let solved_cells: Vec<(u32, Box<[(u16, f32)]>)> = missing
                        .par_iter()
                        .map(|&(c, x, y, rgb)| {
                            let w = match solver {
                                model3d::PictureColourSolver::Original => {
                                    if pos.spin {
                                        let sp = original_colour_poses(&opts, lamp, spin_angle(x, y, look));
                                        solve_colour_cell_original(x, y, rgb, exposure, &sp, &orig_active_idx, resp)
                                    } else {
                                        solve_colour_cell_original(x, y, rgb, exposure, &fixed_poses_orig, &orig_active_idx, resp)
                                    }
                                }
                                model3d::PictureColourSolver::Enhanced => {
                                    if pos.spin {
                                        let spin_poses = colour_poses(&opts, lamp, spin_angle(x, y, look));
                                        solve_colour_cell_with_bg(x, y, rgb, exposure, &spin_poses, bg, resp)
                                    } else {
                                        let target_lin = [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2])];
                                        let pose_targets: Vec<((V3, V3), f64, [f64; 3])> = fixed_poses_enh
                                            .iter()
                                            .map(|&(pose, weight)| (pose, weight, target_lin))
                                            .collect();
                                        let (fixed_w, beta) = solve_colour_cell_poses_with_beta(x, y, exposure, &pose_targets, true, None, resp);
                                        resolve_dead_zone(dead_zone_fill, bg, fixed_w, beta, || {
                                            let spin_poses = colour_poses(&opts, lamp, spin_angle(x, y, look));
                                            solve_colour_cell_with_bg(x, y, rgb, exposure, &spin_poses, bg, resp)
                                        })
                                    }
                                }
                            };
                            (fine_cell(c) as u32, w.iter().enumerate().filter(|(_, &v)| v != 0.0).map(|(i, &v)| (i as u16, v)).collect())
                        })
                        .collect();
                    held = known.lock().unwrap_or_else(|e| e.into_inner());
                    held.extend(solved_cells);
                    for &(c, ..) in &cells {
                        let cell = &mut weights[c * k..(c + 1) * k];
                        cell.fill(0.0);
                        for &(i, v) in held[&(fine_cell(c) as u32)].iter() {
                            cell[i as usize] = v;
                        }
                    }
                } else {
                    for c in 0..n * n {
                        let (x, y) = at_mm(c);
                        if flat::on_ring(x, y, preset) && kept(pic.at, x, y) && pic.covered(x / across, y / across).is_some() && take(pic.at, c) {
                            flat_owner[c] = pi as u8 + 1;
                        }
                    }
                }
            }
        }
    }
    // Unlit cells inside the kept sectors of a position with animated models or sequences use the
    // darkest option over its top animation's sweep (0xA7 glows at high g_t); others keep 0xA7.
    for (at, pos) in positions.iter().enumerate() {
        let best_group = groups.iter().filter(|g| g.at == at && g.mode == model3d::Mode::Transform).min_by_key(|g| g.rank);
        let best_seq = animations.iter().enumerate().filter(|(_, s)| s.at == at).min_by_key(|(_, s)| s.rank);
        let poses: Vec<(V3, V3)> = match (best_group, best_seq) {
            (Some(g), Some((si, s))) => {
                if s.rank < g.rank {
                    anim_poses_list[si].clone()
                } else {
                    transform_poses(&position_options_for(pos, g.mode, g.colour, &opts), lamp, g.shape, pos.phi_deg.to_radians())
                }
            }
            (Some(g), None) => {
                transform_poses(&position_options_for(pos, g.mode, g.colour, &opts), lamp, g.shape, pos.phi_deg.to_radians())
            }
            (None, Some((si, _))) => anim_poses_list[si].clone(),
            (None, None) => continue,
        };
        let (t_bg, _) = transform_background(&pos_crops[at], &poses, resp, preset);
        if t_bg == bg {
            continue;
        }
        for c in 0..n * n {
            let (x, y) = at_mm(c);
            if owner[c] == usize::MAX && kept(at, x, y) {
                let cell = &mut weights[c * k..(c + 1) * k];
                cell.fill(0.0);
                cell[t_bg] = 1.0;
            }
        }
    }
    // Optional outer-rim fiducial triangle pointing toward the design lamp azimuth (12h -> +lamp_xy)
    // so viewers and cameras never inspect the disc 90° rotated into its dead diameter.
    if scene.fiducial {
        let theta_lamp = if lamp[0].hypot(lamp[1]) < 1e-6 { 0.0 } else { lamp[0].atan2(lamp[1]) };
        let fid_bright = cb.entries.iter().position(|e| e.bytes.first() == Some(&0x83)).unwrap_or(0);
        let r_inner_fid = preset.outer_radius_mm - 2.6;
        let r_tip_fid = preset.outer_radius_mm - 0.5;
        let span_r = (r_tip_fid - r_inner_fid).max(0.5);
        for c in 0..n * n {
            let (x, y) = at_mm(c);
            if !flat::on_ring(x, y, preset) {
                continue;
            }
            let r = x.hypot(y);
            if r < r_inner_fid || r > preset.outer_radius_mm - 0.1 {
                continue;
            }
            let ang = x.atan2(-y);
            let d_ang = (ang - theta_lamp + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            if d_ang.abs() <= 3.4f64.to_radians() {
                let t_r = ((r - (r_inner_fid + 0.2)) / span_r).clamp(0.0, 1.0);
                let cell = &mut weights[c * k..(c + 1) * k];
                cell.fill(0.0);
                if d_ang.abs() <= (1.0 - t_r) * 2.1f64.to_radians() {
                    cell[fid_bright] = 1.0;
                } else {
                    cell[bg] = 1.0;
                }
            }
        }
    }
    let flat_pictures = if has_flat { pictures.iter().map(|p| (p.id.clone(), p.phi_rad)).collect() } else { vec![] };
    let flat = Arc::new(flat::FlatOwners { grid: n, owner: flat_owner, pictures: flat_pictures });
    Ok(Solution { solved: Arc::new(Solved { grid: n, options: k, weights, error: 0.0 }), flat })
}

/// A colour picture's solved cells, by cell of the full grid, kept between solves: they depend
/// on nothing but the picture, its position's turn and spin, the lamp, the eye and the disc, so a
/// crop, an order or another item changed leaves them as they are. Only what is solved is kept.
type ColourCells = Arc<Mutex<HashMap<u32, Box<[(u16, f32)]>>>>;

#[allow(clippy::too_many_arguments)]
fn colour_cells(image: &model3d::SceneImage, pos: &Position, lamp: V3, opts: &Options, fine: usize, preset: &DiscGeometryPreset, options: usize) -> Result<ColourCells, String> {
    const KEEP: usize = 4;
    static CACHE: Mutex<Vec<(String, ColourCells)>> = Mutex::new(Vec::new());
    let modified = std::fs::metadata(&image.layer.path).and_then(|m| m.modified()).ok();
    let same = model3d::SceneImage { id: String::new(), name: String::new(), source_key: None, ..image.clone() };
    let key = serde_json::to_string(&(same, modified, pos.phi_deg, pos.spin, lamp, opts.distance_mm, opts.eye_offset_mm, fine, preset, options)).map_err(|e| e.to_string())?;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = cache.iter().position(|c| c.0 == key) {
        // Most recently used last, so the oldest goes first.
        let hit = cache.remove(i);
        cache.push(hit.clone());
        return Ok(hit.1);
    }
    if cache.len() >= KEEP {
        cache.remove(0);
    }
    let cells = ColourCells::default();
    cache.push((key, cells.clone()));
    Ok(cells)
}

/// The solved weights for drawing on the graphics card: `[grid u32][options u32]`, then
/// `ceil(options / 4)` layers of `grid * grid` RGBA bytes, one byte per option.
/// After them one more layer: what `flat::Flat::preview_layer` gives, or nothing where it is
/// empty (no flat positions).
pub fn weight_layers(s: &Solved, flat: &[u8]) -> Vec<u8> {
    let (n, k) = (s.grid, s.options);
    let layers = k.div_ceil(4);
    let mut out = Vec::with_capacity(8 + layers * n * n * 4);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(k as u32).to_le_bytes());
    for l in 0..layers {
        for cell in s.weights.chunks_exact(k) {
            for c in 0..4 {
                out.push(cell.get(l * 4 + c).map_or(0, |w| (w * 255.0).round().clamp(0.0, 255.0) as u8));
            }
        }
    }
    if flat.len() == n * n * 4 {
        out.extend_from_slice(flat);
    } else {
        out.resize(out.len() + n * n * 4, 0);
    }
    out
}

/// What every option looks like, for drawing on the graphics card: `[options u32][gt u32][gr u32]
/// [groove u32][carve levels u32]` and `[g max f32][groove spread f32]`, the responses as RGB
/// floats ordered option, gt, gr, then the carve page's bytes at each level
/// (`design::carve_looks`) the same way, then the groove's rainbow by `|g_r|` at `g_t = 0`.
pub fn response_tables(resp: &Responses, carve: &[Vec<[f32; 3]>], pitch_um: f64) -> Vec<u8> {
    const GROOVE: usize = 512;
    let mut out = Vec::new();
    for v in [resp.options, resp.gt_bins, resp.gr_bins, GROOVE, carve.len()] {
        out.extend_from_slice(&(v as u32).to_le_bytes());
    }
    for v in [design::G_MAX as f32, design::GROOVE_SOURCE as f32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mut put = |p: [f32; 3]| p.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    resp.rgb.iter().flatten().for_each(|p| put(*p));
    carve.iter().flatten().for_each(|p| put(*p));
    (0..GROOVE).for_each(|i| put(design::groove_rainbow(i as f64 / (GROOVE - 1) as f64 * design::G_MAX, pitch_um)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::reference_preset;
    use model3d::{Item, SceneImage};

    #[test]
    fn colour_cells_are_kept_between_solves_and_coarse_looks_share_them() {
        let preset = reference_preset();
        let shared = design::shared_codebook(0.1333);
        let dir = std::env::temp_dir().join(format!("holo-colour-cells-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbImage::from_fn(32, 32, |x, y| image::Rgb([(x * 8) as u8, (y * 8) as u8, 200]));
        let (seen, fresh) = (dir.join("seen.png"), dir.join("fresh.png"));
        img.save(&seen).unwrap();
        img.save(&fresh).unwrap();
        let across = 2.0 * preset.outer_radius_mm;
        let picture = |path: &std::path::Path| SceneImage {
            id: "p".into(), name: "p".into(), width: 32, height: 32, colour: true, exposure: None, text: None,
            frames: vec![], tilt_deg: 0.0, multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
            colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
            layer: crate::artwork::Layer { path: path.to_string_lossy().into(), y: -40.0 / across, size: 40.0 / across, ..crate::artwork::Layer::plain() },
        };
        let at = |path: &std::path::Path, crop_deg: f64| Scene::of(vec![pos("0", 0.0, crop_deg).holding(vec![Item::Picture(picture(path))])]);
        let opts = |stride| Options { grid: 128, stride, ..Default::default() };
        let run = |sc: &Scene, stride| solve(sc, &opts(stride), &shared.0, &shared.1, &preset).unwrap().solved;

        // A coarse look is the full grid's every fourth cell.
        let coarse = run(&at(&seen, 20.0), 4);
        let full = run(&at(&seen, 20.0), 1);
        let k = full.options;
        assert_eq!(coarse.grid, 32);
        let mut compared = 0;
        for c in 0..32 * 32 {
            let f = (c / 32 * 4) * 128 + c % 32 * 4;
            let (a, b) = (&coarse.weights[c * k..(c + 1) * k], &full.weights[f * k..(f + 1) * k]);
            assert_eq!(a, b, "coarse cell {c} differs from full cell {f}");
            // The corner is off the disc, so bare.
            compared += usize::from(a != &coarse.weights[..k]);
        }
        assert!(compared > 20, "the picture must cover some coarse cells: {compared}");

        // A wider crop solves only what it opens, and comes out as a fresh solve does.
        let reused = run(&at(&seen, 60.0), 1);
        let solved = run(&at(&fresh, 60.0), 1);
        assert_eq!(reused.weights, solved.weights);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn make_anim_image(
        id: &str,
        name: &str,
        paths: &[String],
        width: u32,
        height: u32,
        tilt_deg: f64,
        colour: bool,
        exposure: Option<f64>,
        multiplex: model3d::SequenceMultiplex,
        strip_width_mm: Option<f64>,
        suppression: Option<f64>,
        spin: bool,
        dead_zone_fill: model3d::DeadZoneFill,
        layer: crate::artwork::Layer,
    ) -> SceneImage {
        let mut first_layer = layer.clone();
        if let Some(p0) = paths.first() {
            first_layer.path = p0.clone();
        }
        let frames = paths
            .iter()
            .skip(1)
            .enumerate()
            .map(|(i, p)| model3d::Frame {
                id: format!("{id}-f{}", i + 2),
                name: format!("f{}", i + 2),
                width,
                height,
                layer: crate::artwork::Layer { path: p.clone(), ..layer.clone() },
            })
            .collect();
        SceneImage {
            id: id.into(),
            name: name.into(),
            width,
            height,
            colour,
            exposure,
            text: None,
            frames,
            tilt_deg,
            multiplex,
            strip_width_mm,
            suppression,
            spin,
            colour_solver: Default::default(),
            dead_zone_fill,
            source_key: None,
            layer: first_layer,
        }
    }

    #[test]
    fn an_animation_shows_each_frame_at_its_own_end_of_the_tilt() {
        let preset = reference_preset();
        let shared = design::shared_codebook(0.1333);
        let dir = std::env::temp_dir().join(format!("holo-animation-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bar = |left: bool| image::GrayImage::from_fn(32, 32, |x, _| image::Luma([if (x < 16) == left { 255 } else { 0 }]));
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        bar(true).save(&a).unwrap();
        bar(false).save(&b).unwrap();
        let across = 2.0 * preset.outer_radius_mm;
        let first = crate::artwork::Layer { path: a.to_string_lossy().into(), y: -40.0 / across, size: 28.0 / across, ..crate::artwork::Layer::plain() };
        let second = crate::artwork::Layer { path: b.to_string_lossy().into(), ..first.clone() };
        let animation = SceneImage {
            id: "p".into(), name: "p".into(), width: 32, height: 32, colour: false, exposure: None, text: None, tilt_deg: 0.0,
            frames: vec![model3d::Frame { id: "f".into(), name: "b".into(), width: 32, height: 32, layer: second }],
            multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
            colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
            layer: first,
        };
        let sc = Scene::of(vec![pos("0", 0.0, 30.0).holding(vec![Item::Picture(animation)])]);
        let opts = Options { grid: 128, ..Default::default() };
        let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
        assert!(sol.flat.pictures.is_empty(), "an animation is not carved flat");
        let halves = |t: f64| {
            let (e, l) = transform_pose(&opts, LAMP_MM, DEFAULT_TRANSFORM_TILT_DEG, t, 0.0);
            let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, 128, false);
            let (mut left, mut right) = (0.0, 0.0);
            for iy in 0..16 {
                for ix in 0..32 {
                    let (x, y) = (-13.0 + 26.0 * ix as f64 / 31.0, -52.0 + 24.0 * iy as f64 / 15.0);
                    let (u, v) = (((x / across + 0.5) * 128.0) as usize, ((y / across + 0.5) * 128.0) as usize);
                    let l = super::super::lightfield::luma(px[v.min(127) * 128 + u.min(127)]) as f64;
                    if x < -1.0 { left += l } else if x > 1.0 { right += l }
                }
            }
            (left, right)
        };
        let (l0, r0) = halves(0.0);
        let (l1, r1) = halves(1.0);
        assert!(l0 > 1.5 * r0, "first frame at one end: left {l0:.2}, right {r0:.2}");
        assert!(r1 > 1.5 * l1, "last frame at the other: left {l1:.2}, right {r1:.2}");
        let mut spinning = sc.clone();
        spinning.positions[0].spin = true;
        let still = solve(&spinning, &opts, &shared.0, &shared.1, &preset).unwrap();
        assert_eq!(still.flat.pictures.len(), 1, "carved flat, not dropped");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_animation_frame_shows_where_it_is_placed_on_its_own() {
        let preset = reference_preset();
        let shared = design::shared_codebook(0.1333);
        let dir = std::env::temp_dir().join(format!("holo-frame-place-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let white = dir.join("w.png");
        image::GrayImage::from_pixel(16, 16, image::Luma([255])).save(&white).unwrap();
        let across = 2.0 * preset.outer_radius_mm;
        let first = crate::artwork::Layer { path: white.to_string_lossy().into(), x: -13.0 / across, y: -40.0 / across, size: 16.0 / across, ..crate::artwork::Layer::plain() };
        let second = crate::artwork::Layer { x: 13.0 / across, ..first.clone() };
        let animation = SceneImage {
            id: "p".into(), name: "p".into(), width: 16, height: 16, colour: false, exposure: None, text: None, tilt_deg: 0.0,
            frames: vec![model3d::Frame { id: "f".into(), name: "w".into(), width: 16, height: 16, layer: second }],
            multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
            colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
            layer: first,
        };
        let sc = Scene::of(vec![pos("0", 0.0, 30.0).holding(vec![Item::Picture(animation)])]);
        let opts = Options { grid: 128, ..Default::default() };
        let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
        let boxes = |t: f64| {
            let (e, l) = transform_pose(&opts, LAMP_MM, DEFAULT_TRANSFORM_TILT_DEG, t, 0.0);
            let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, 128, false);
            let light = |cx: f64| {
                let mut sum = 0.0;
                for iy in 0..12 {
                    for ix in 0..12 {
                        let (x, y) = (cx - 6.0 + ix as f64, -46.0 + iy as f64);
                        let (u, v) = (((x / across + 0.5) * 128.0) as usize, ((y / across + 0.5) * 128.0) as usize);
                        sum += super::super::lightfield::luma(px[v.min(127) * 128 + u.min(127)]) as f64;
                    }
                }
                sum
            };
            (light(-13.0), light(13.0))
        };
        let (a0, b0) = boxes(0.0);
        let (a1, b1) = boxes(1.0);
        assert!(a0 > 1.5 * b0, "first frame in its own place at one end: {a0:.2} against {b0:.2}");
        assert!(b1 > 1.5 * a1, "second frame in its own place at the other: {b1:.2} against {a1:.2}");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn star(x: f64, y: f64) -> SceneObject {
        SceneObject {
            id: format!("{x},{y}"), path: model3d::BUILTIN_SAMPLE_PATH.into(), name: "s".into(), visible: true,
            position_mm: [x, y, 6.0], rotation_deg: [0.0; 3], scale_mm: [22.0; 3], style: ink::Style::default(),
            motion: model3d::Motion::default(),
            mode: Default::default(),
            parallax: 2.0,
            tilt_deg: 0.0,
            colour: false,
            source_key: None,
        }
    }

    fn pos(id: &str, phi_deg: f64, crop_deg: f64) -> Position {
        Position {
            id: id.into(),
            name: String::new(),
            phi_deg,
            crops: vec![model3d::Crop::sector(crop_deg, model3d::CropSide::Both, 0.0)],
            neutral: None, spin: false,
            items: vec![],
        }
    }

    /// Positions "0", "1", ... at `phis`, each holding the models placed at it, top first.
    fn spread(phis: &[f64], placed: Vec<(&str, SceneObject)>) -> Scene {
        let positions = phis
            .iter()
            .enumerate()
            .map(|(i, &phi_deg)| {
                let id = i.to_string();
                let mine = placed.iter().filter(|(at, _)| *at == id).map(|(_, o)| Item::Model(o.clone())).collect();
                pos(&id, phi_deg, 30.0).holding(mine)
            })
            .collect();
        Scene::of(positions)
    }

    /// Every model at the first position.
    fn scene(phis: &[f64], objects: Vec<SceneObject>) -> Scene {
        spread(phis, objects.into_iter().map(|o| ("0", o)).collect())
    }

    #[test]
    fn overlapping_models_of_one_mode_are_solved_together_in_list_order() {
        let a = star(0.0, 41.0);
        let b = SceneObject { id: "b".into(), position_mm: [4.0, 44.0, 6.0], ..star(0.0, 41.0) };
        let sc = scene(&[0.0], vec![b.clone(), a.clone()]);
        let ps = positions(&sc);
        let gs = groups(&ps);
        assert_eq!(gs.len(), 1, "one joint solve, so they still share cells view by view");
        assert_eq!(gs[0].objects.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["b", a.id.as_str()]);
        // A different mode, or a different parallax, is a solve of its own.
        let anim = SceneObject { id: "c".into(), mode: model3d::Mode::Transform, position_mm: [0.0, -41.0, 6.0], ..star(0.0, -41.0) };
        let wider = SceneObject { id: "d".into(), parallax: 4.0, ..star(30.0, -41.0) };
        let mixed = scene(&[0.0], vec![a, b, anim, wider]);
        assert_eq!(groups(&positions(&mixed)).len(), 3);
        let shared = design::shared_codebook(0.1333);
        let opts = Options { grid: 96, ..Default::default() };
        solve(&mixed, &opts, &shared.0, &shared.1, &reference_preset()).unwrap();
    }

    #[test]
    fn the_higher_of_a_picture_and_a_model_takes_the_disc_they_share() {
        let dir = std::env::temp_dir().join(format!("holo-order-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        image::GrayImage::from_pixel(16, 16, image::Luma([40])).save(&path).unwrap();
        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let model = star(0.0, 41.0);
        let picture = SceneImage {
            id: "pic".into(), name: "p".into(), width: 16, height: 16, colour: false, exposure: None, text: None,
            frames: vec![], tilt_deg: 0.0, multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
            colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
            layer: crate::artwork::Layer { path: path.to_string_lossy().into(), y: -41.0 / across, size: 30.0 / across, ..crate::artwork::Layer::plain() },
        };
        let shared = design::shared_codebook(0.1333);
        let opts = Options { grid: 128, ..Default::default() };
        let owner_at_star = |items: Vec<Item>| {
            let sc = Scene::of(vec![pos("0", 0.0, 30.0).holding(items)]);
            let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
            sol.flat.at(0.0, -41.0 / across)
        };
        assert_eq!(owner_at_star(vec![Item::Picture(picture.clone()), Item::Model(model.clone())]), Some(0), "picture on top");
        assert_eq!(owner_at_star(vec![Item::Model(model.clone()), Item::Picture(picture.clone())]), None, "model on top");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The light's change of direction at `at` (mm, viewer's frame: right, up) under `lamp_mm`, seen
    /// from the head centre: its size along the track and along the radius. The eye is on the disc's
    /// axis, so its part runs along the radius only: along the track there is only the lamp's.
    fn centre_g(opts: &Options, lamp_mm: V3, at: [f64; 2]) -> (f64, f64) {
        let unit = |v: V3| {
            let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            [v[0] / n, v[1] / n, v[2] / n]
        };
        let len = at[0].hypot(at[1]);
        let r = [at[0] / len, at[1] / len];
        let (l, e) = (unit([lamp_mm[0] - at[0], lamp_mm[1] - at[1], lamp_mm[2]]), unit([-at[0], -at[1], opts.distance_mm]));
        let g = [l[0] + e[0], l[1] + e[1]];
        ((-g[0] * r[1] + g[1] * r[0]).abs(), (g[0] * r[0] + g[1] * r[1]).abs())
    }

    /// How well a colour picture shows at `at` (mm, viewer's frame: right, up) under `lamp_mm`, 0 to
    /// 1: seen from the head centre, as colour pictures are solved, within reach of the codebook,
    /// with little light along the radius. As `colourAt` in `usability.ts`.
    fn colour_suit(opts: &Options, lamp_mm: V3, at: [f64; 2]) -> f64 {
        let smooth = |e0: f64, e1: f64, x: f64| {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (gt, gr) = centre_g(opts, lamp_mm, at);
        let reach = smooth(0.14, 0.26, gt) * (1.0 - smooth(0.48, 0.60, gt));
        let along = (0.33 / gt.max(0.24)).powf(1.5).min(1.0);
        let radial = gr / 0.46;
        reach * along * (-0.5 * radial * radial).exp()
    }

    #[test]
    fn spin_look_follows_the_lamp() {
        let opts = Options::default();
        let look = |l: V3| spin_look(l).to_degrees().round();
        // A quarter turn on from the lamp: above, above right, right, left, below.
        for (lamp, want) in [([0.0, 150.0, 400.0], 90.0), ([106.1, 106.1, 400.0], 135.0), ([150.0, 0.0, 400.0], 180.0), ([-150.0, 0.0, 400.0], 0.0), ([0.0, -150.0, 400.0], 270.0)] {
            assert_eq!(look(lamp), want, "{lamp:?}");
            // And colour shows there.
            let a = spin_look(lamp);
            assert!(colour_suit(&opts, lamp, [41.0 * a.sin(), 41.0 * a.cos()]) > 0.8, "{lamp:?}");
        }
        assert_eq!(look([0.0, 0.0, 400.0]), 90.0);
    }

    /// What was solved with one codebook is never taken for the other: a model, an animation and a
    /// colour picture, with the dead-zone carriers turned on and off again.
    #[test]
    fn turning_dead_zone_carriers_on_and_off_solves_everything_afresh() {
        let preset = reference_preset();
        let dir = std::env::temp_dir().join(format!("holo-carriers-toggle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        image::RgbImage::from_fn(16, 16, |x, y| image::Rgb([(x * 16) as u8, (y * 16) as u8, 180])).save(&path).unwrap();
        let across = 2.0 * preset.outer_radius_mm;
        let layer = crate::artwork::Layer { path: path.to_string_lossy().into(), y: -40.0 / across, size: 28.0 / across, ..crate::artwork::Layer::plain() };
        let picture = |colour: bool, frames: Vec<model3d::Frame>| {
            Item::Picture(SceneImage {
                id: "p".into(), name: "p".into(), width: 16, height: 16, colour, exposure: None, text: None, tilt_deg: 0.0, frames,
                multiplex: Default::default(), strip_width_mm: None, suppression: None, spin: false,
                colour_solver: Default::default(), dead_zone_fill: Default::default(), source_key: None,
                layer: layer.clone(),
            })
        };
        let frame = model3d::Frame { id: "f".into(), name: "f".into(), width: 16, height: 16, layer: crate::artwork::Layer { invert: true, ..layer.clone() } };
        let off = Scene::of(vec![
            pos("0", 0.0, 30.0).holding(vec![Item::Model(star(0.0, 41.0))]),
            pos("1", 90.0, 30.0).holding(vec![picture(false, vec![frame])]),
            pos("2", 180.0, 30.0).holding(vec![picture(true, vec![])]),
        ]);
        let on = Scene { dead_zone_carriers: true, ..off.clone() };
        let opts = Options { grid: 64, ..Default::default() };
        let look = |sc: &Scene| {
            let cb = design::codebook_for(sc, 0.1333);
            let sol = solve(sc, &opts, &cb.0, &cb.1, &preset).unwrap();
            assert_eq!(sol.solved.weights.len(), 64 * 64 * cb.1.options);
            for cell in sol.solved.weights.chunks_exact(cb.1.options) {
                let sum: f32 = cell.iter().sum();
                assert!((sum - 1.0).abs() < 1e-3, "a cell's shares add up to {sum}");
            }
            sol.solved.weights.clone()
        };
        let before = look(&off);
        look(&on);
        assert!(look(&off) == before, "turned off again, the design is as it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn spin_angle_brings_the_point_to_the_look() {
        for (x, y) in [(0.0, -41.0), (30.0, 12.0), (-20.0, 35.0)] {
            for look_deg in [0.0f64, 90.0, 250.0] {
                let at = turn([x, y, 0.0], -spin_angle(x, y, look_deg.to_radians()));
                let seen = at[0].atan2(-at[1]).to_degrees().rem_euclid(360.0);
                assert!((seen - look_deg).abs() < 1e-9 || (seen - look_deg).abs() > 360.0 - 1e-9, "({x}, {y}) at {look_deg}: seen at {seen}");
            }
        }
    }

    #[test]
    fn spinning_colour_picture_is_right_wherever_it_passes_the_look() {
        let dir = std::env::temp_dir().join(format!("holo-spin-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rb.png");
        image::RgbImage::from_fn(16, 16, |x, _| if x < 8 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) }).save(&path).unwrap();
        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let (k, plain) = (resp.options, resp.options - 1);
        let top_lamp = [0.0, 150.0, 400.0];
        // The picture sits at 12 o'clock; the position is looked at where colour shows best.
        let picture = SceneImage {
            id: "pic".into(),
            name: "rb".into(),
            width: 16,
            height: 16,
            colour: true,
            exposure: None,
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver: Default::default(),
            dead_zone_fill: Default::default(),
            source_key: None,
            layer: crate::artwork::Layer { path: path.to_string_lossy().into(), x: 0.0, y: -41.0 / across, size: 28.0 / across, ..crate::artwork::Layer::plain() },
        };
        let spinning = Position { spin: true, ..pos("0", 0.0, 90.0) };
        let sc = Scene { lamp_mm: Some(top_lamp), ..Scene::of(vec![spinning.holding(vec![Item::Picture(picture)])]) };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let seen = |x: f64, y: f64, hx: f64, angle: f64| -> [f64; 3] {
            let (eye, lamp) = eye_and_lamp(&opts, top_lamp, hx, angle);
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            let w = sol.solved.cell(x / across + 0.5, y / across + 0.5).unwrap();
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            rgb.map(|v| v * (1.0 - PLAIN_LEAK)).iter().zip(pl).map(|(v, p)| v + PLAIN_LEAK * p as f64).collect::<Vec<_>>().try_into().unwrap()
        };
        let look = spin_look(top_lamp);
        for hx in [0.0] {
            let (red, blue) = (seen(-7.0, -41.0, hx, spin_angle(-7.0, -41.0, look)), seen(7.0, -41.0, hx, spin_angle(7.0, -41.0, look)));
            assert!(red[0] > red[1] && red[0] > red[2], "hx={hx}: red half turned to the look should be red: {red:?}");
            assert!(blue[2] > blue[0] && blue[2] > blue[1], "hx={hx}: blue half turned to the look should be blue: {blue:?}");
        }
    }

    #[test]
    fn spinning_colour_picture_shows_under_a_side_lamp() {
        let dir = std::env::temp_dir().join(format!("holo-spin-side-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rb.png");
        image::RgbImage::from_fn(16, 16, |x, _| if x < 8 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) }).save(&path).unwrap();
        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let (k, plain) = (resp.options, resp.options - 1);
        let right = [150.0, 0.0, 400.0];
        let picture = SceneImage {
            id: "pic".into(),
            name: "rb".into(),
            width: 16,
            height: 16,
            colour: true,
            exposure: None,
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver: Default::default(),
            dead_zone_fill: Default::default(),
            source_key: None,
            layer: crate::artwork::Layer { path: path.to_string_lossy().into(), x: 0.0, y: -41.0 / across, size: 28.0 / across, ..crate::artwork::Layer::plain() },
        };
        let spinning = Position { spin: true, ..pos("0", 0.0, 90.0) };
        let sc = Scene { lamp_mm: Some(right), ..Scene::of(vec![spinning.holding(vec![Item::Picture(picture)])]) };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let look = spin_look(right);
        let seen = |x: f64, y: f64| -> [f64; 3] {
            let (eye, lamp) = eye_and_lamp(&opts, right, 0.0, spin_angle(x, y, look));
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            let w = sol.solved.cell(x / across + 0.5, y / across + 0.5).unwrap();
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            std::array::from_fn(|ch| (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64)
        };
        let (red, blue) = (seen(-7.0, -41.0), seen(7.0, -41.0));
        assert!(red[0] > 2.0 * red[1] && red[0] > 2.0 * red[2], "red half at the look should be red: {red:?}");
        assert!(blue[2] > 2.0 * blue[0] && blue[2] > 2.0 * blue[1], "blue half at the look should be blue: {blue:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn oklab_jacobian_matches_finite_differences() {
        let eps = 1e-6;
        for rgb in [[0.5, 0.5, 0.5], [0.8, 0.2, 0.1], [0.05, 0.4, 0.9]] {
            let jac = oklab_jacobian(rgb);
            for col in 0..3 {
                let mut hi = rgb;
                let mut lo = rgb;
                hi[col] += eps;
                lo[col] -= eps;
                let d_lab = [
                    (linear_srgb_to_oklab(hi)[0] - linear_srgb_to_oklab(lo)[0]) / (2.0 * eps),
                    (linear_srgb_to_oklab(hi)[1] - linear_srgb_to_oklab(lo)[1]) / (2.0 * eps),
                    (linear_srgb_to_oklab(hi)[2] - linear_srgb_to_oklab(lo)[2]) / (2.0 * eps),
                ];
                for row in 0..3 {
                    assert!(
                        (jac[row][col] - d_lab[row]).abs() < 1e-5,
                        "rgb={rgb:?} ({row},{col}): jac={} fd={}",
                        jac[row][col],
                        d_lab[row]
                    );
                }
            }
        }
    }

    #[test]
    fn robust_colour_cell_keeps_black_dark_across_poses() {
        let shared = design::shared_codebook(0.1333);
        let resp = &shared.1;
        let opts = Options::default();
        let (k, plain) = (resp.options, resp.options - 1);
        let poses = colour_poses(&opts, LAMP_MM, 0.0);
        let (x, y) = (0.0, -41.0);

        let w = solve_colour_cell(x, y, [0.0, 0.0, 0.0], 1.0, &poses, resp);

        let eval_pose = |w: &[f32], (eye, lamp): (V3, V3)| -> (f64, f64) {
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            for ch in 0..3 {
                rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
            }
            let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            let lab = linear_srgb_to_oklab(rgb);
            let de = (lab[0] * lab[0] + lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            (luma, de)
        };

        let mut max_y = 0.0f64;
        let mut mean_de = 0.0f64;
        for &(pose, _) in &poses {
            let (y_val, de) = eval_pose(&w, pose);
            max_y = max_y.max(y_val);
            mean_de += de / poses.len() as f64;
        }
        assert!(max_y < 0.09, "robust black should stay dark across poses: max_y={max_y:.4}");
        assert!(mean_de < 0.45, "robust black should have low Oklab error across poses: mean_de={mean_de:.4}");
    }

    #[test]
    fn robust_colour_cell_keeps_mid_grey_sweep_error_low() {
        let shared = design::shared_codebook(0.1333);
        let resp = &shared.1;
        let opts = Options::default();
        let (k, plain) = (resp.options, resp.options - 1);
        let poses = colour_poses(&opts, LAMP_MM, 0.0);
        let (x, y) = (0.0, -41.0);
        let grey = [128.0f32, 128.0, 128.0];
        let target_lab = linear_srgb_to_oklab([srgb_to_linear(128.0); 3]);

        let w = solve_colour_cell(x, y, grey, 1.0, &poses, resp);

        let sweep: Vec<(V3, V3)> = [-2.0f64, -1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 2.0]
            .into_iter()
            .map(|deg| tilted_eye_and_lamp(&opts, LAMP_MM, deg.to_radians(), 0.0))
            .collect();

        let de: f64 = sweep
            .iter()
            .map(|&(eye, lamp)| {
                let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
                let pl = resp.at(plain, gt, gr);
                let mut rgb = [0.0f64; 3];
                for j in 0..k {
                    let c = resp.at(j, gt, gr);
                    for ch in 0..3 {
                        rgb[ch] += w[j] as f64 * c[ch] as f64;
                    }
                }
                for ch in 0..3 {
                    rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
                }
                let lab = linear_srgb_to_oklab(rgb);
                ((lab[0] - target_lab[0]).powi(2) + (lab[1] - target_lab[1]).powi(2) + (lab[2] - target_lab[2]).powi(2)).sqrt()
            })
            .sum::<f64>()
            / sweep.len() as f64;

        assert!(de < 0.15, "mid-grey sweep Oklab dE should stay low: de={de:.4}");
    }

    #[test]
    fn robust_colour_cell_holds_edge_of_reach_hue_without_washout() {
        let shared = design::shared_codebook(0.1333);
        let resp = &shared.1;
        let opts = Options::default();
        let (k, plain) = (resp.options, resp.options - 1);
        let poses = colour_poses(&opts, [150.0, 0.0, 400.0], 0.0);
        let pose = poses[0].0;
        let a = 140f64.to_radians();
        let (x, y) = (41.0 * a.sin(), -41.0 * a.cos());
        let green = [0.0, 255.0, 85.0];
        let asked = srgb_to_linear(255.0) * 0.7152 + srgb_to_linear(85.0) * 0.0722;

        let w = solve_colour_cell(x, y, green, 1.0, &poses, resp);
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: pose.1, camera_mm: pose.0, ..Default::default() }, x, y);
        let luma = |c: [f32; 3]| 0.2126 * c[0] as f64 + 0.7152 * c[1] as f64 + 0.0722 * c[2] as f64;
        let seen = (1.0 - PLAIN_LEAK) * (0..k).map(|j| w[j] as f64 * luma(resp.at(j, gt, gr))).sum::<f64>() + PLAIN_LEAK * luma(resp.at(plain, gt, gr));
        assert!(seen < 1.25 * asked, "robust Oklab solver washed out edge-of-reach green: seen={seen:.3} vs asked={asked:.3}");
    }

    #[test]
    fn colour_picture_solves_weights_into_matching_hues_without_flat_owner() {
        let dir = std::env::temp_dir().join(format!("holo-colour-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rb.png");
        let img = image::RgbImage::from_fn(16, 16, |x, _| {
            if x < 8 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) }
        });
        img.save(&path).unwrap();
        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let make_pic = |colour: bool| SceneImage {
            id: "pic".into(),
            name: "rb".into(),
            width: 16,
            height: 16,
            colour,
            exposure: None,
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver: Default::default(),
            dead_zone_fill: Default::default(),
            source_key: None,
            layer: crate::artwork::Layer {
                path: path.to_string_lossy().into(),
                x: 41.0 / across,
                y: 0.0,
                size: 28.0 / across,
                ..crate::artwork::Layer::plain()
            },
        };
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let k = resp.options;
        let plain = k - 1;
        let eval_pt = |sol: &Solution, lamp_mm: [f64; 3], hx: f64, x: f64, y: f64| -> [f64; 3] {
            let (eye, lamp) = eye_and_lamp(&opts, lamp_mm, hx, 0.0);
            let sc_view = scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() };
            let w = sol.solved.cell(x / across + 0.5, y / across + 0.5).unwrap();
            let (gt, gr) = scene::g_at(&sc_view, x, y);
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            for ch in 0..3 {
                rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
            }
            rgb
        };

        // (a) Colour picture at 3 o'clock under Top light: no flat owner cells; seen from the head
        // centre, red-dominant on the red half and blue-dominant on the blue half.
        let top_lamp = [0.0, 150.0, 400.0];
        let sc_colour = Scene { lamp_mm: Some(top_lamp), ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_pic(true))])]) };
        let sol_colour = solve(&sc_colour, &opts, cb, resp, &preset).unwrap();
        assert!(sol_colour.flat.owner.iter().all(|&o| o == 0), "colour picture must not claim flat_owner");
        for hx in [0.0] {
            let red = eval_pt(&sol_colour, top_lamp, hx, 34.0, 0.0);
            let blue = eval_pt(&sol_colour, top_lamp, hx, 48.0, 0.0);
            assert!(red[0] > red[1] && red[0] > red[2], "hx={hx}: red half should be red-dominant: {red:?}");
            assert!(blue[2] > blue[0] && blue[2] > blue[1], "hx={hx}: blue half should be blue-dominant: {blue:?}");
        }

        // (b) 4-quadrant RGBW picture at 3 o'clock under Top-right light at lower exposure (0.6):
        // exposure = 0.6 keeps red on SA[0] (0.420 /um) instead of pulling in [0x83] (0.469 /um).
        let rgbw_path = dir.join("rgbw.png");
        let rgbw = image::RgbImage::from_fn(16, 16, |x, y| match (x < 8, y < 8) {
            (true, true) => image::Rgb([255, 0, 0]),
            (false, true) => image::Rgb([0, 220, 0]),
            (true, false) => image::Rgb([0, 0, 255]),
            (false, false) => image::Rgb([240, 240, 240]),
        });
        rgbw.save(&rgbw_path).unwrap();
        let make_rgbw = |exposure: Option<f64>| SceneImage {
            id: "rgbw".into(),
            name: "rgbw".into(),
            width: 16,
            height: 16,
            colour: true,
            exposure,
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver: Default::default(),
            dead_zone_fill: Default::default(),
            source_key: None,
            layer: crate::artwork::Layer {
                path: rgbw_path.to_string_lossy().into(),
                x: 41.0 / across,
                y: 0.0,
                size: 28.0 / across,
                ..crate::artwork::Layer::plain()
            },
        };
        let top_right = [150.0, 150.0, 400.0];
        let sc_rgbw = Scene { lamp_mm: Some(top_right), ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_rgbw(Some(0.6)))])]) };
        let sol_rgbw = solve(&sc_rgbw, &opts, cb, resp, &preset).unwrap();
        for hx in [0.0] {
            let r = eval_pt(&sol_rgbw, top_right, hx, 34.0, -7.0);
            let g = eval_pt(&sol_rgbw, top_right, hx, 48.0, -7.0);
            let b = eval_pt(&sol_rgbw, top_right, hx, 34.0, 7.0);
            let w = eval_pt(&sol_rgbw, top_right, hx, 48.0, 7.0);
            assert!(r[0] > r[1] && r[0] > r[2], "hx={hx}: red quadrant not red-dominant: {r:?}");
            assert!(g[1] > g[0] && g[1] > g[2], "hx={hx}: green quadrant not green-dominant: {g:?}");
            assert!(b[2] > b[0] && b[2] > b[1], "hx={hx}: blue quadrant not blue-dominant: {b:?}");
            let mean = (w[0] + w[1] + w[2]) / 3.0;
            let spread = (w[0].max(w[1]).max(w[2]) - w[0].min(w[1]).min(w[2])) / mean.max(1e-9);
            assert!(spread < 0.25, "hx={hx}: white quadrant not neutral (spread={spread:.3}): {w:?}");
        }

        // (c) 4-quadrant RGBW picture at 3 o'clock under Top light at default exposure (1.0), plus
        // per-picture exposure brightness scaling (1.3 brighter than 0.5).
        let solve_top_rgbw = |exposure: Option<f64>| {
            let sc = Scene { lamp_mm: Some(top_lamp), ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_rgbw(exposure))])]) };
            solve(&sc, &opts, cb, resp, &preset).unwrap()
        };
        let sol_default = solve_top_rgbw(None);
        let sol_dim = solve_top_rgbw(Some(0.5));
        let sol_bright = solve_top_rgbw(Some(1.3));
        for hx in [0.0] {
            let r = eval_pt(&sol_default, top_lamp, hx, 34.0, -7.0);
            let g = eval_pt(&sol_default, top_lamp, hx, 48.0, -7.0);
            let b = eval_pt(&sol_default, top_lamp, hx, 34.0, 7.0);
            let w = eval_pt(&sol_default, top_lamp, hx, 48.0, 7.0);
            assert!(r[0] > r[1] && r[0] > r[2], "default exp hx={hx}: red not red-dominant: {r:?}");
            assert!(g[1] > g[0] && g[1] > g[2], "default exp hx={hx}: green not green-dominant: {g:?}");
            assert!(b[2] > b[0] && b[2] > b[1], "default exp hx={hx}: blue not blue-dominant: {b:?}");
            let mean = (w[0] + w[1] + w[2]) / 3.0;
            let spread = (w[0].max(w[1]).max(w[2]) - w[0].min(w[1]).min(w[2])) / mean.max(1e-9);
            assert!(spread < 0.25, "default exp hx={hx}: white not neutral (spread={spread:.3}): {w:?}");
        }
        let luma3 = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let y_dim = luma3(eval_pt(&sol_dim, top_lamp, 0.0, 48.0, -7.0));
        let y_bright = luma3(eval_pt(&sol_bright, top_lamp, 0.0, 48.0, -7.0));
        assert!(y_bright > y_dim * 1.3, "exposure=1.3 ({y_bright:.3}) should be brighter than 0.5 ({y_dim:.3})");

        // (d) Mono picture: flat owner set, weights untouched (background everywhere).
        let sc_mono = Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_pic(false))])]);
        let sol_mono = solve(&sc_mono, &opts, cb, resp, &preset).unwrap();
        assert_eq!(sol_mono.flat.at(34.0 / across, 0.0), Some(0));
        assert_eq!(sol_mono.flat.at(48.0 / across, 0.0), Some(0));
        let bg = design::background_entry(cb).unwrap();
        for cell in sol_mono.solved.weights.chunks_exact(k) {
            for (j, &w) in cell.iter().enumerate() {
                let want = if j == bg { 1.0 } else { 0.0 };
                assert_eq!(w, want, "mono picture must leave weights as background");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn run(scene: &Scene, grid: usize) -> Solution {
        let shared = design::shared_codebook(0.1333);
        solve(scene, &Options { grid, ..Default::default() }, &shared.0, &shared.1, &reference_preset()).unwrap()
    }

    fn look(scene: &Scene, angle: f64, head: f64) -> Vec<[f32; 3]> {
        let shared = design::shared_codebook(0.1333);
        let (e, l) = eye_and_lamp(&Options::default(), LAMP_MM, head, angle);
        super::super::lightfield::render_float(&run(scene, 128).solved, &shared.1, &reference_preset(), e, l, 128, false)
    }

    /// Mean luminance, and its centre along x, of a box round the top of the disc as the viewer
    /// has it: the disc is turned so that `angle` is at the top.
    fn at_top(px: &[[f32; 3]], angle: f64) -> (f64, f64, f64) {
        let ro = reference_preset().outer_radius_mm;
        let (mut s, mut sx, mut w, mut n) = (0.0, 0.0, 0.0, 0.0);
        for iy in 0..64 {
            for ix in 0..64 {
                let (x, y) = (-14.0 + 28.0 * ix as f64 / 63.0, -54.0 + 26.0 * iy as f64 / 63.0);
                let q = turn([x, y, 0.0], angle);
                let (u, v) = (((q[0] / (2.0 * ro) + 0.5) * 128.0) as usize, ((q[1] / (2.0 * ro) + 0.5) * 128.0) as usize);
                let p = px[v.min(127) * 128 + u.min(127)];
                let l = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                s += l;
                n += 1.0;
                let lit = (l - 0.12).max(0.0);
                sx += lit * x;
                w += lit;
            }
        }
        (s / n, sx / w.max(1e-9), w)
    }

    #[test]
    fn a_position_looks_the_same_whatever_its_angle_once_turned_to() {
        let top = at_top(&look(&scene(&[0.0], vec![star(0.0, 41.0)]), 0.0, 0.0), 0.0);
        assert!(top.2 > 1.0, "lit at the top: {top:?}");
        for deg in [90.0f64, 137.0, 180.0, 300.0] {
            let m = at_top(&look(&scene(&[deg], vec![star(0.0, 41.0)]), deg.to_radians(), 0.0), deg.to_radians());
            assert!((m.0 / top.0 - 1.0).abs() < 0.08, "{deg}: {m:?} against {top:?}");
            assert!((m.1 - top.1).abs() < 0.8, "{deg}: {m:?} against {top:?}");
        }
    }

    #[test]
    fn tilting_moves_the_eye_across_the_disc_and_keeps_the_lamp_to_the_right_of_it() {
        let o = Options::default();
        let (e, l) = tilted_eye_and_lamp(&o, LAMP_MM, 0.0, 0.0);
        assert_eq!((e, l), eye_and_lamp(&o, LAMP_MM, 0.0, 0.0));
        let (e, l) = tilted_eye_and_lamp(&o, LAMP_MM, 4f64.to_radians(), 0.0);
        assert!(e[0] < -20.0 && l[0] < LAMP_MM[0] && l[0] > e[0], "{e:?} {l:?}");
    }

    #[test]
    fn every_position_shows_its_own_objects_when_turned_to() {
        let s = spread(&[0.0, 120.0, 240.0], ["0", "1", "2"].map(|p| (p, star(0.0, 41.0))).to_vec());
        let seen = [0.0f64, 120.0, 240.0].map(|d| at_top(&look(&s, d.to_radians(), 0.0), d.to_radians()).0);
        assert!(seen.iter().all(|v| (v / seen[0] - 1.0).abs() < 0.08), "{seen:?}");
        // Turned to somewhere between two, the top of the disc is dark.
        let between = at_top(&look(&s, 60f64.to_radians(), 0.0), 60f64.to_radians()).0;
        assert!(between < 0.35 * seen[0], "{between} against {seen:?}");
    }

    #[test]
    fn a_turned_position_is_upright_and_not_mirrored() {
        let v = |pos| Vertex { pos, normal: [0.0, 0.0, 1.0], albedo: 1.0, color: [1.0; 3], uv: [0.0, 0.0] };
        let m = Mesh { tris: vec![[v([0.0, 1.0, 0.0]), v([1.0, 0.0, 0.0]), v([-1.0, -1.0, 0.0])]], tri_tex: vec![], textures: vec![] };
        for deg in [0.0f64, 90.0, 200.0] {
            let a = deg.to_radians();
            let p = place(&m, &star(0.0, 41.0), a, 0.0).unwrap();
            let (up, right) = (turn(p.tris[0][0].pos, -a), turn(p.tris[0][1].pos, -a));
            // The picture's y runs down: up is more negative.
            assert!(up[1] < -50.0 && up[0].abs() < 1e-6, "{deg}: {up:?}");
            assert!(right[0] > 5.0 && (right[1] + 41.0).abs() < 1e-6, "{deg}: {right:?}");
        }
    }

    #[test]
    fn depth_is_eased_round_where_the_object_is_put() {
        let o = SceneObject { position_mm: [0.0, 41.0, -2.0], scale_mm: [30.0; 3], ..star(0.0, 41.0) };
        let mesh = model3d::load_mesh_or_builtin(&o.path).unwrap();
        let z = |t: f64| -> Vec<f64> { place(&mesh, &o, 0.0, t).unwrap().tris.iter().flatten().map(|v| v.pos[2]).collect() };
        let (whole, eased) = (z(0.0), z(3.0));
        assert!(whole.iter().any(|v| (v + 2.0).abs() > 8.0), "deep to begin with");
        assert!(eased.iter().all(|v| (v + 2.0).abs() <= 3.0));
        // What was in front still is.
        for (a, b) in whole.iter().zip(&eased) { for (c, d) in whole.iter().zip(&eased) { assert!(a <= c || b >= d); } }
    }

    #[test]
    fn coloured_3d_model_solves_matching_hues_and_splits_groups() {
        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
        use std::io::Cursor;

        let dir = std::env::temp_dir().join(format!("holo-colour-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb_path = dir.join("rb.glb");

        // 2x1 PNG texture: left red, right blue.
        let tex_img = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) }
        });
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(tex_img).write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();

        let mut bin = Vec::new();
        for f in [-1.0f32, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let uv_off = bin.len();
        for f in [0.0f32, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let idx_off = bin.len();
        for idx in [0u16, 1, 2, 0, 2, 3] {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        let img_off = bin.len();
        bin.extend_from_slice(&png);
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let json_str = format!(
            r#"{{"asset":{{"version":"2.0"}},"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"indices":2,"material":0}}]}}],"materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"textures":[{{"source":0}}],"images":[{{"bufferView":3,"mimeType":"image/png"}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":48}},{{"buffer":0,"byteOffset":{},"byteLength":32}},{{"buffer":0,"byteOffset":{},"byteLength":12}},{{"buffer":0,"byteOffset":{},"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3"}},{{"bufferView":1,"componentType":5126,"count":4,"type":"VEC2"}},{{"bufferView":2,"componentType":5123,"count":6,"type":"SCALAR"}}]}}"#,
            bin.len(), uv_off, idx_off, img_off, png.len()
        );
        let mut json_bytes = json_str.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        glb.extend_from_slice(&bin);
        std::fs::write(&glb_path, &glb).unwrap();

        let mono_obj = SceneObject {
            id: "m1".into(),
            path: glb_path.to_string_lossy().into(),
            colour: false,
            ..star(41.0, 0.0)
        };
        let col_obj = SceneObject {
            id: "m2".into(),
            path: glb_path.to_string_lossy().into(),
            position_mm: [41.0, 0.0, 0.0],
            scale_mm: [28.0; 3],
            style: ink::Style { lines: 0.0, shading: 0.0, texture: 1.0 },
            colour: true,
            ..star(41.0, 0.0)
        };
        let split = Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Model(mono_obj), Item::Model(col_obj.clone())])]);
        assert_eq!(groups(&positions(&split)).len(), 2, "colour=true and colour=false must form separate groups");

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let top_lamp = [0.0, 150.0, 400.0];
        let sc = Scene {
            lamp_mm: Some(top_lamp),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Model(col_obj)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let (k, plain) = (resp.options, resp.options - 1);
        let (eye, lamp) = eye_and_lamp(&opts, top_lamp, 0.0, 0.0);
        let eval_at = |x: f64, y: f64| -> [f64; 3] {
            let w = sol.solved.cell(x / across + 0.5, y / across + 0.5).unwrap();
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            std::array::from_fn(|ch| (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64)
        };
        let red = eval_at(34.0, 0.0);
        let blue = eval_at(48.0, 0.0);
        assert!(red[0] > red[1] && red[0] > red[2], "red half of coloured 3D model should be red-dominant: {red:?}");
        assert!(blue[2] > blue[0] && blue[2] > blue[1], "blue half of coloured 3D model should be blue-dominant: {blue:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequence_item_solves_mono_and_colour_across_tilt_sweep() {
        let dir = std::env::temp_dir().join(format!("holo-seq-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mono_paths: Vec<String> = (0..4)
            .map(|i| {
                let p = dir.join(format!("m_{i}.png"));
                let img = image::RgbaImage::from_fn(16, 16, |x, _| {
                    // Bright vertical band slides left -> right across the 4 frames.
                    let in_band = (x >= i as u32 * 4) && (x < (i as u32 + 1) * 4);
                    if in_band { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 255]) }
                });
                img.save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let col_paths: Vec<String> = [
            [255u8, 0, 0, 255],
            [220, 120, 0, 255],
            [0, 180, 200, 255],
            [0, 0, 255, 255],
        ]
        .iter()
        .enumerate()
        .map(|(i, &rgba)| {
            let p = dir.join(format!("c_{i}.png"));
            image::RgbaImage::from_pixel(16, 16, image::Rgba(rgba)).save(&p).unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };

        // 1. Mono 4-frame sequence at 12 o'clock
        let mono_seq = make_anim_image(
            "seq-mono", "MonoSeq", &mono_paths, 16, 16, 10.0, false, None,
            model3d::SequenceMultiplex::Angle, None, None, false, Default::default(),
            crate::artwork::Layer {
                path: mono_paths[0].clone(),
                x: 0.0,
                y: -41.0 / across,
                size: 28.0 / across,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc_mono = Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(mono_seq)])]);
        let sol_mono = solve(&sc_mono, &opts, cb, resp, &preset).unwrap();
        let (e0, l0) = transform_pose(&opts, LAMP_MM, 10.0, 0.0, 0.0);
        let (e1, l1) = transform_pose(&opts, LAMP_MM, 10.0, 1.0, 0.0);
        let r0 = design::render(&sol_mono.solved, resp, &preset, &ViewSpec::lamp("", e0, l0), 96, 1.0);
        let r1 = design::render(&sol_mono.solved, resp, &preset, &ViewSpec::lamp("", e1, l1), 96, 1.0);
        assert_ne!(r0, r1, "mono sequence views at -tilt and +tilt must differ");

        // 2. Colour 4-frame sequence at 12 o'clock under side lamp: disc roll sweeps g_t from
        // +0.614 at -6° (red-reachable) to +0.215 at +6° (blue-reachable).
        let side_lamp = [185.0, 0.0, 400.0];
        let col_seq = make_anim_image(
            "seq-col", "ColSeq", &col_paths, 16, 16, 6.0, true, Some(1.0),
            model3d::SequenceMultiplex::Angle, None, None, false, Default::default(),
            crate::artwork::Layer {
                path: col_paths[0].clone(),
                x: 0.0,
                y: -41.0 / across,
                size: 24.0 / across,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc_col = Scene {
            lamp_mm: Some(side_lamp),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(col_seq)])])
        };
        let sol_col = solve(&sc_col, &opts, cb, resp, &preset).unwrap();
        let (k, plain) = (resp.options, resp.options - 1);
        let eval_pose = |t: f64| -> [f64; 3] {
            let (eye, lamp) = transform_pose(&opts, side_lamp, 6.0, t, 0.0);
            let w = sol_col.solved.cell(0.5, -41.0 / across + 0.5).unwrap();
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, 0.0, -41.0);
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..k {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            std::array::from_fn(|ch| (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64)
        };
        let start_rgb = eval_pose(0.0);
        let end_rgb = eval_pose(1.0);
        assert!(start_rgb[0] > start_rgb[1] && start_rgb[0] > start_rgb[2], "t=0 should be red: {start_rgb:?}");
        assert!(end_rgb[2] > end_rgb[0] && end_rgb[2] > end_rgb[1], "t=1 should be blue: {end_rgb:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequence_spatial_multiplex_radial_strips_and_hogel_grid() {
        // Default serde backwards compatibility (also upgrading legacy kind="sequence" JSON)
        let base_item: Item = serde_json::from_str(
            r#"{"kind":"sequence","id":"s0","frames":["a.png","b.png"],"x":0,"y":0,"size":1,"rotationDeg":0}"#,
        )
        .unwrap();
        let Item::Picture(parsed) = base_item else { panic!("expected upgraded Picture") };
        assert_eq!(parsed.multiplex, model3d::SequenceMultiplex::Angle);
        assert_eq!(parsed.strip_width_mm, None);
        assert_eq!(parsed.suppression, None);

        let dir = std::env::temp_dir().join(format!("discratcher-seq-spatial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cols = [[255u8, 40, 40, 255], [40, 90, 255, 255]];
        let col_paths: Vec<String> = cols
            .iter()
            .enumerate()
            .map(|(i, rgba)| {
                let p = dir.join(format!("col_{i}.png"));
                image::RgbaImage::from_fn(16, 16, |_, _| image::Rgba(*rgba)).save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };
        let side_lamp = [185.0, 0.0, 400.0];

        for mode in [model3d::SequenceMultiplex::RadialStrips, model3d::SequenceMultiplex::HogelGrid] {
            let seq = make_anim_image(
                "seq-sp", "SpatialSeq", &col_paths, 16, 16, 6.0, true, Some(1.0),
                mode, Some(2.0), Some(0.5), false, Default::default(),
                crate::artwork::Layer {
                    path: col_paths[0].clone(),
                    x: 0.0,
                    y: -41.0 / across,
                    size: 28.0 / across,
                    ..crate::artwork::Layer::plain()
                },
            );
            let sc = Scene {
                lamp_mm: Some(side_lamp),
                ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
            };
            let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
            let (e0, l0) = transform_pose(&opts, side_lamp, 6.0, 0.0, 0.0);
            let (e1, l1) = transform_pose(&opts, side_lamp, 6.0, 1.0, 0.0);
            let r0 = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", e0, l0), 96, 1.0);
            let r1 = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", e1, l1), 96, 1.0);
            assert_ne!(r0, r1, "mode={mode:?}: t=0 and t=1 renders must differ");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequence_spatial_multiplex_sectors_solves_each_wedge_at_full_colour() {
        let dir = std::env::temp_dir().join(format!("discratcher-seq-sectors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let palette = [
            [255u8, 40, 40, 255],
            [40, 220, 40, 255],
            [40, 90, 255, 255],
            [240, 210, 40, 255],
        ];
        let paths: Vec<String> = palette
            .iter()
            .enumerate()
            .map(|(i, rgba)| {
                let p = dir.join(format!("sec_{i}.png"));
                image::RgbaImage::from_fn(16, 16, |_, _| image::Rgba(*rgba)).save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };
        let lamp = [150.0, 0.0, 400.0];
        let seq = make_anim_image(
            "seq-sec", "SectorSeq", &paths, 16, 16, 6.0, true, Some(1.0),
            model3d::SequenceMultiplex::Sectors, None, None, false, Default::default(),
            crate::artwork::Layer {
                path: paths[0].clone(),
                x: 0.0,
                y: -41.0 / across,
                size: 26.0 / across,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc = Scene {
            lamp_mm: Some(lamp),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let bg = design::background_entry(cb).unwrap();
        let k = resp.options;
        // Check sectors placed at 0 deg (top), 90 deg (right), 180 deg (bottom), 270 deg (left) at r=41mm
        let sector_pts = [(0.0, -41.0), (-41.0, 0.0), (0.0, 41.0), (41.0, 0.0)];
        let mut lit_sectors = 0usize;
        for (px, py) in sector_pts {
            let cell = sol.solved.cell(px / across + 0.5, py / across + 0.5).unwrap();
            let is_bg = (0..k).all(|j| if j == bg { cell[j] == 1.0 } else { cell[j] == 0.0 });
            if !is_bg {
                lit_sectors += 1;
            }
        }
        assert_eq!(lit_sectors, 4, "all 4 sector wedges must receive solved weights");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h1h2_spatial_multiplex_preserves_image_contrast_and_colour() {
        let dir = std::env::temp_dir().join(format!("discratcher-h1h2-contrast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let make_split_frames = |count: usize, tag: &str| -> Vec<String> {
            (0..count)
                .map(|i| {
                    let path = dir.join(format!("{tag}_{i}.png"));
                    let img = image::RgbaImage::from_fn(32, 32, |x, y| {
                        let bright = match i % 4 {
                            0 => x < 16,
                            1 => x >= 16,
                            2 => y < 16,
                            _ => (x as i32 - 16).abs() < 7 && (y as i32 - 16).abs() < 7,
                        };
                        if !bright {
                            image::Rgba([0, 0, 0, 255])
                        } else {
                            match i % 4 {
                                0 => image::Rgba([255, 25, 25, 255]),
                                1 => image::Rgba([25, 235, 25, 255]),
                                2 => image::Rgba([30, 80, 255, 255]),
                                _ => image::Rgba([245, 245, 245, 255]),
                            }
                        }
                    });
                    img.save(&path).unwrap();
                    path.to_string_lossy().into_owned()
                })
                .collect()
        };

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let lamp = LAMP_MM;
        let srgb_to_lin = |v: u8| -> f64 {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };

        for (count, tag, min_contrast) in [(4usize, "f4", 2.0f64), (8usize, "f8", 1.8f64)] {
            let paths = make_split_frames(count, tag);
            for mode in [model3d::SequenceMultiplex::HogelGrid, model3d::SequenceMultiplex::RadialStrips] {
                let seq = make_anim_image(
                    &format!("seq-{tag}-{mode:?}"), "SpatialContrast", &paths, 32, 32, 5.0, true, None,
                    mode, None, None, false, Default::default(),
                    crate::artwork::Layer {
                        path: paths[0].clone(),
                        x: 0.0,
                        y: -41.0 / across,
                        size: 28.0 / across,
                        ..crate::artwork::Layer::plain()
                    },
                );
                let sc = Scene {
                    lamp_mm: Some(lamp),
                    ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
                };
                let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
                let mut total_contrast = 0.0;
                for fi in 0..count {
                    let t_k = fi as f64 / (count - 1) as f64;
                    let (eye, lmp) = transform_pose(&opts, lamp, 5.0, t_k, 0.0);
                    let px = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", eye, lmp), 128, 0.0);
                    let mut bright_y = 0.0f64;
                    let mut bright_n = 0usize;
                    let mut dark_y = 0.0f64;
                    let mut dark_n = 0usize;
                    let mut bright_rgb = [0.0f64; 3];
                    for py in 0..128usize {
                        for pxx in 0..128usize {
                            let x = ((pxx as f64 + 0.5) / 128.0 - 0.5) * across;
                            let y = ((py as f64 + 0.5) / 128.0 - 0.5) * across;
                            if (x - 0.0).abs() > 11.0 || (y + 41.0).abs() > 11.0 {
                                continue;
                            }
                            let idx = (py * 128 + pxx) * 4;
                            let rgb = [srgb_to_lin(px[idx]), srgb_to_lin(px[idx + 1]), srgb_to_lin(px[idx + 2])];
                            let lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                            let is_bright = match fi % 4 {
                                0 => x < -2.0,
                                1 => x > 2.0,
                                2 => y < -43.0,
                                _ => x.abs() < 4.5 && (y + 41.0).abs() < 4.5,
                            };
                            let is_dark = match fi % 4 {
                                0 => x > 2.0,
                                1 => x < -2.0,
                                2 => y > -39.0,
                                _ => x.abs() > 7.0 || (y + 41.0).abs() > 7.0,
                            };
                            if is_bright {
                                bright_y += lum;
                                bright_n += 1;
                                for ch in 0..3 {
                                    bright_rgb[ch] += rgb[ch];
                                }
                            } else if is_dark {
                                dark_y += lum;
                                dark_n += 1;
                            }
                        }
                    }
                    let b_mean = bright_y / bright_n.max(1) as f64;
                    let d_mean = dark_y / dark_n.max(1) as f64;
                    let contrast = b_mean / d_mean.max(1e-6);
                    total_contrast += contrast;
                    assert!(
                        b_mean > 0.005,
                        "count={count} mode={mode:?} frame={fi}: bright region crushed near black (b_mean={b_mean:.5})"
                    );
                    if count == 4 && fi == 0 {
                        assert!(
                            bright_rgb[0] > bright_rgb[1] && bright_rgb[0] > bright_rgb[2],
                            "count=4 mode={mode:?} frame=0 red hue lost: {bright_rgb:?}"
                        );
                    }
                    if count == 4 && fi == 2 {
                        assert!(
                            bright_rgb[2] > bright_rgb[0],
                            "count=4 mode={mode:?} frame=2 blue hue lost: {bright_rgb:?}"
                        );
                    }
                }
                let mean_contrast = total_contrast / count as f64;
                assert!(
                    mean_contrast >= min_contrast,
                    "count={count} mode={mode:?}: mean contrast {mean_contrast:.2}x < {min_contrast:.2}x"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h1h2_content_aware_preserves_continuous_bright_region() {
        let dir = std::env::temp_dir().join(format!("discratcher-h1h2-cont-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let paths: Vec<String> = (0..7)
            .map(|i| {
                let p = dir.join(format!("cont_{i}.png"));
                let cx = 6 + i * 3;
                let img = image::RgbaImage::from_fn(32, 32, |x, y| {
                    let static_face = (x as i32 - 16).abs() <= 5 && (y as i32 - 16).abs() <= 5;
                    let mover = (x as i32 - cx as i32).abs() <= 2 && y <= 8;
                    if static_face {
                        image::Rgba([245, 220, 210, 255])
                    } else if mover {
                        image::Rgba([60, 180, 255, 255])
                    } else {
                        image::Rgba([0, 0, 0, 255])
                    }
                });
                img.save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 128, ..Default::default() };
        let lamp = [180.0, 0.0, 350.0];
        let seq = make_anim_image(
            "seq-cont", "Cont", &paths, 32, 32, 7.0, true, None,
            model3d::SequenceMultiplex::HogelGrid, None, None, false, Default::default(),
            crate::artwork::Layer {
                path: paths[0].clone(),
                x: 0.0,
                y: -41.0 / across,
                size: 28.0 / across,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc = Scene {
            lamp_mm: Some(lamp),
            distance_mm: Some(300.0),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let srgb_to_lin = |v: u8| -> f64 {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let mut mean_center = 0.0f64;
        for fi in [0usize, 3, 6] {
            let (eye, lmp) = transform_pose(&Options { distance_mm: 300.0, ..opts.clone() }, lamp, 7.0, fi as f64 / 6.0, 0.0);
            let px = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", eye, lmp), 128, 0.0);
            let mut sum = 0.0;
            let mut n = 0usize;
            for py in 0..128usize {
                for pxx in 0..128usize {
                    let x = ((pxx as f64 + 0.5) / 128.0 - 0.5) * across;
                    let y = ((py as f64 + 0.5) / 128.0 - 0.5) * across;
                    if x.abs() <= 3.5 && (y + 41.0).abs() <= 3.5 {
                        let idx = (py * 128 + pxx) * 4;
                        sum += 0.2126 * srgb_to_lin(px[idx]) + 0.7152 * srgb_to_lin(px[idx + 1]) + 0.0722 * srgb_to_lin(px[idx + 2]);
                        n += 1;
                    }
                }
            }
            mean_center += sum / n.max(1) as f64;
        }
        mean_center /= 3.0;
        assert!(mean_center >= 0.10, "continuous bright face crushed: mean_center={mean_center:.4}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sectors_auto_fits_centered_artwork_and_suppresses_off_rotation() {
        let dir = std::env::temp_dir().join(format!("discratcher-sec-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let palette = [
            [255u8, 45, 45, 255],
            [45, 225, 45, 255],
            [45, 95, 255, 255],
            [245, 215, 45, 255],
        ];
        let paths: Vec<String> = palette
            .iter()
            .enumerate()
            .map(|(i, rgba)| {
                let p = dir.join(format!("sec_auto_{i}.png"));
                let img = image::RgbaImage::from_fn(32, 32, |x, y| {
                    let center = (x as i32 - 16).abs() <= 7 && (y as i32 - 16).abs() <= 7;
                    if center { image::Rgba(*rgba) } else { image::Rgba([0, 0, 0, 255]) }
                });
                img.save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };
        let lamp = [180.0, 0.0, 350.0];
        let seq = make_anim_image(
            "seq-sec-auto", "SectorAuto", &paths, 32, 32, 6.0, true, Some(1.0),
            model3d::SequenceMultiplex::Sectors, None, Some(0.5), false, Default::default(),
            crate::artwork::Layer {
                path: paths[0].clone(),
                x: 0.0,
                y: 0.0,
                size: 1.4,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc = Scene {
            lamp_mm: Some(lamp),
            distance_mm: Some(300.0),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let bg = design::background_entry(cb).unwrap();
        let k = resp.options;
        let sector_pts = [(0.0, -41.0), (-41.0, 0.0), (0.0, 41.0), (41.0, 0.0)];
        let mut lit_sectors = 0usize;
        for (px, py) in sector_pts {
            let cell = sol.solved.cell(px / across + 0.5, py / across + 0.5).unwrap();
            let is_bg = (0..k).all(|j| if j == bg { cell[j] == 1.0 } else { cell[j] == 0.0 });
            if !is_bg {
                lit_sectors += 1;
            }
        }
        assert_eq!(lit_sectors, 4, "all 4 auto-fitted sectors must receive non-background weights");

        let srgb_to_lin = |v: u8| -> f64 {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let patch_luma = |rot_deg: f64, wx: f64, wy: f64| -> f64 {
            let (eye, lmp) = eye_and_lamp(&Options { distance_mm: 300.0, ..opts.clone() }, lamp, 0.0, rot_deg.to_radians());
            let px = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", eye, lmp), 96, 0.0);
            let mut sum = 0.0;
            let mut n = 0usize;
            for py_i in 0..96usize {
                for px_i in 0..96usize {
                    let x = ((px_i as f64 + 0.5) / 96.0 - 0.5) * across;
                    let y = ((py_i as f64 + 0.5) / 96.0 - 0.5) * across;
                    if (x - wx).abs() <= 4.0 && (y - wy).abs() <= 4.0 {
                        let idx = (py_i * 96 + px_i) * 4;
                        sum += 0.2126 * srgb_to_lin(px[idx]) + 0.7152 * srgb_to_lin(px[idx + 1]) + 0.0722 * srgb_to_lin(px[idx + 2]);
                        n += 1;
                    }
                }
            }
            sum / n.max(1) as f64
        };
        let own_top = patch_luma(0.0, 0.0, -41.0);
        let ortho_top = patch_luma(90.0, 0.0, -41.0);
        assert!(
            own_top > ortho_top * 1.5 && own_top > 0.01,
            "sector 0 must stay bright at own rotation and suppressed at orthogonal rotation: own={own_top:.4} ortho={ortho_top:.4}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h1h2_mono_radial_and_hogel_preserve_contrast() {
        let dir = std::env::temp_dir().join(format!("discratcher-h1h2-mono-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = (0..4)
            .map(|i| {
                let p = dir.join(format!("m_{i}.png"));
                let img = image::RgbaImage::from_fn(32, 32, |x, _| {
                    let lit = if i % 2 == 0 { x < 16 } else { x >= 16 };
                    if lit { image::Rgba([245, 245, 245, 255]) } else { image::Rgba([0, 0, 0, 255]) }
                });
                img.save(&p).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };
        let lamp = LAMP_MM;
        let srgb_to_lin = |v: u8| -> f64 {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };

        for mode in [model3d::SequenceMultiplex::RadialStrips, model3d::SequenceMultiplex::HogelGrid] {
            let seq = make_anim_image(
                &format!("seq-mono-{mode:?}"), "MonoSpatial", &paths, 32, 32, 6.0, false, None,
                mode, None, None, false, Default::default(),
                crate::artwork::Layer {
                    path: paths[0].clone(),
                    x: 0.0,
                    y: -41.0 / across,
                    size: 28.0 / across,
                    ..crate::artwork::Layer::plain()
                },
            );
            let sc = Scene {
                lamp_mm: Some(lamp),
                ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
            };
            let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
            let mut total_contrast = 0.0;
            for fi in 0..4usize {
                let (eye, lmp) = transform_pose(&opts, lamp, 6.0, fi as f64 / 3.0, 0.0);
                let px = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", eye, lmp), 96, 0.0);
                let (mut by, mut bn, mut dy, mut dn) = (0.0, 0usize, 0.0, 0usize);
                for py_i in 0..96usize {
                    for px_i in 0..96usize {
                        let x = ((px_i as f64 + 0.5) / 96.0 - 0.5) * across;
                        let y = ((py_i as f64 + 0.5) / 96.0 - 0.5) * across;
                        if x.abs() > 10.0 || (y + 41.0).abs() > 10.0 {
                            continue;
                        }
                        let idx = (py_i * 96 + px_i) * 4;
                        let lum = 0.2126 * srgb_to_lin(px[idx]) + 0.7152 * srgb_to_lin(px[idx + 1]) + 0.0722 * srgb_to_lin(px[idx + 2]);
                        let is_left = x < -2.0;
                        let is_right = x > 2.0;
                        if (fi % 2 == 0 && is_left) || (fi % 2 == 1 && is_right) {
                            by += lum;
                            bn += 1;
                        } else if (fi % 2 == 0 && is_right) || (fi % 2 == 1 && is_left) {
                            dy += lum;
                            dn += 1;
                        }
                    }
                }
                let bm = by / bn.max(1) as f64;
                let dm = dy / dn.max(1) as f64;
                assert!(bm > 0.005, "mono mode={mode:?} frame={fi}: bright crushed ({bm:.5})");
                total_contrast += bm / dm.max(1e-6);
            }
            let mean_c = total_contrast / 4.0;
            assert!(mean_c >= 1.8, "mono mode={mode:?}: mean contrast {mean_c:.2}x < 1.8x");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn position_crop_keeps_only_sectors_and_90_is_uncropped() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let bg = design::background_entry(&shared.0).unwrap();
        let grid = 96usize;
        let opts = Options { grid, ..Default::default() };
        let k = shared.1.options;
        let is_bg = |cell: &[f32]| cell.iter().enumerate().all(|(i, &w)| if i == bg { w == 1.0 } else { w == 0.0 });

        for phi_deg in [0.0f64, 55.0] {
            // Centred near 33 deg off 12 o'clock so part lies inside ±30° and part outside.
            let obj = SceneObject { scale_mm: [28.0; 3], ..star(22.0, 34.0) };
            let make = |crop_deg: f64| Scene::of(vec![pos("0", phi_deg, crop_deg).holding(vec![Item::Model(obj.clone())])]);
            let sol30 = solve(&make(30.0), &opts, &shared.0, &shared.1, &preset).unwrap();
            let sol90 = solve(&make(90.0), &opts, &shared.0, &shared.1, &preset).unwrap();

            // 90° equals the raw uncropped patch written over background.
            let raw = solve_position(&pos("0", phi_deg, 90.0), model3d::Mode::Real, obj.parallax, &[&obj], LAMP_MM, &opts, &shared.1, &preset, bg).unwrap();
            let mut uncropped = vec![0.0f32; grid * grid * k];
            for cell in uncropped.chunks_exact_mut(k) {
                cell[bg] = 1.0;
            }
            for (j, &c) in raw.cells.iter().enumerate() {
                let c = c as usize;
                uncropped[c * k..(c + 1) * k].copy_from_slice(&raw.weights[j * k..(j + 1) * k]);
            }
            assert_eq!(sol90.solved.weights, uncropped, "phi={phi_deg}: crop 90 must equal uncropped");

            let phi_rad = phi_deg.to_radians();
            let crop_rad = 30.0f64.to_radians();
            let (mut inside_lit, mut outside_lit_in_90) = (0usize, 0usize);
            for c in 0..grid * grid {
                let x = (((c % grid) as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
                let y = (((c / grid) as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * preset.outer_radius_mm;
                let at = model3d::scene_to_disc(turn([x, y, 0.0], -phi_rad));
                let outside = at[0].abs().atan2(at[1].abs()) > crop_rad;
                let cell30 = &sol30.solved.weights[c * k..(c + 1) * k];
                let cell90 = &sol90.solved.weights[c * k..(c + 1) * k];
                if outside {
                    assert!(is_bg(cell30), "phi={phi_deg}: outside cell {c} must stay background");
                    if !is_bg(cell90) {
                        outside_lit_in_90 += 1;
                    }
                } else if !is_bg(cell30) {
                    inside_lit += 1;
                }
            }
            assert!(inside_lit > 0, "phi={phi_deg}: crop 30 should keep cells inside ±30°");
            assert!(outside_lit_in_90 > 0, "phi={phi_deg}: object should extend past ±30° when uncropped");
        }
    }

    #[test]
    fn transform_mode_identity_motion_gives_constant_targets_and_ignores_distance() {
        let preset = reference_preset();
        let opts = Options { grid: 96, ..Default::default() };
        let obj = SceneObject { position_mm: [0.0, 41.0, 0.0], ..star(0.0, 41.0) };
        let p_transform = pos("0", 0.0, 30.0);
        let anim = model3d::Mode::Transform;
        let t_targets = position_targets(&p_transform, anim, DEFAULT_TRANSFORM_TILT_DEG, &[&obj], LAMP_MM, &opts, &preset).unwrap();
        assert_eq!(t_targets.len(), TRANSFORM_VIEWS);
        for v in 0..TRANSFORM_VIEWS {
            assert_eq!(t_targets[v], t_targets[0], "view {v} should match view 0 for identity motion");
        }
        // Viewing distance must not affect orthographic transform targets.
        let near = position_targets(&p_transform, anim, DEFAULT_TRANSFORM_TILT_DEG, &[&obj], LAMP_MM, &Options { distance_mm: 180.0, ..opts.clone() }, &preset).unwrap();
        let far = position_targets(&p_transform, anim, DEFAULT_TRANSFORM_TILT_DEG, &[&obj], LAMP_MM, &Options { distance_mm: 600.0, ..opts.clone() }, &preset).unwrap();
        assert_eq!(near, far, "transform targets must be independent of viewing distance");

        // Non-identity motion must shift targets between t=0 and t=1.
        let mut moved = obj.clone();
        moved.motion = model3d::Motion {
            preset: "slideX".into(),
            matrix: vec![],
            samples: vec![
                [1.0, 0.0, 0.0, -10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            ],
            vars: vec![],
        };
        let anim_targets = position_targets(&p_transform, anim, DEFAULT_TRANSFORM_TILT_DEG, &[&moved], LAMP_MM, &opts, &preset).unwrap();
        assert_ne!(anim_targets[0], anim_targets[TRANSFORM_VIEWS - 1], "sliding motion should change target across views");
    }

    #[test]
    fn transform_mode_spinning_star_separates_start_and_end_frames() {
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let preset = reference_preset();
        let grid = 192usize;
        let samples: Vec<[f64; 16]> = (0..=64)
            .map(|i| {
                // A half turn looks much the same at both ends, so the star also slides across.
                let t = i as f64 / 64.0;
                let (s, c) = (t * 180.0).to_radians().sin_cos();
                let x = 16.0 * (2.0 * t - 1.0);
                [c, 0.0, s, x, 0.0, 1.0, 0.0, 0.0, -s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0]
            })
            .collect();
        let obj = SceneObject {
            id: "star".into(),
            path: model3d::BUILTIN_SAMPLE_PATH.into(),
            name: "star".into(),
            visible: true,
            position_mm: [0.0, 41.0, 0.0],
            rotation_deg: [0.0; 3],
            scale_mm: [30.0; 3],
                        style: ink::Style::default(),
            motion: model3d::Motion { preset: "spinY".into(), matrix: vec![], samples, vars: vec![] },
            mode: model3d::Mode::Transform,
            parallax: 2.0,
            tilt_deg: 0.0,
            colour: false,
            source_key: None,
        };
        let p0 = pos("0", 0.0, 30.0);
        let lamp = [225.0, 0.0, 400.0];
        let sc = Scene { lamp_mm: Some(lamp), ..Scene::of(vec![p0.clone().holding(vec![Item::Model(obj.clone())])]) };
        let opts = Options { grid, chroma_weight: 1.0, exposure: 1.0, wide: 0.3, ..Default::default() };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let tilt = tilt_of(&obj);

        let targets = position_targets(&p0, obj.mode, tilt, &[&obj], lamp, &opts, &preset).unwrap();
        let region: Vec<usize> = (0..grid * grid).filter(|&c| targets.iter().any(|t| t[c] > LIT)).collect();
        let pearson = |a: &[f64], b: &[f32]| -> f64 {
            let n = region.len() as f64;
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for &c in &region {
                let (x, y) = (a[c], b[c] as f64);
                sa += x; sb += y; saa += x * x; sbb += y * y; sab += x * y;
            }
            let d = ((saa - sa * sa / n).max(0.0) * (sbb - sb * sb / n).max(0.0)).sqrt();
            if d < 1e-12 { 0.0 } else { (sab - sa * sb / n) / d }
        };
        let render_at = |t: f64| -> Vec<f64> {
            let (e, l) = transform_pose(&opts, lamp, tilt, t, 0.0);
            super::super::lightfield::render_float(&sol.solved, resp, &preset, e, l, grid, true)
                .into_iter()
                .map(super::super::lightfield::luma)
                .collect()
        };
        let r0 = render_at(0.0);
        let r_mid = render_at(0.5);
        let r1 = render_at(1.0);
        let mid_v = TRANSFORM_VIEWS / 2;
        let (c00, c01, c0m) = (pearson(&r0, &targets[0]), pearson(&r0, &targets[TRANSFORM_VIEWS - 1]), pearson(&r0, &targets[mid_v]));
        let (c11, c10, c1m) = (pearson(&r1, &targets[TRANSFORM_VIEWS - 1]), pearson(&r1, &targets[0]), pearson(&r1, &targets[mid_v]));
        let (cmm, cm0, cm1) = (pearson(&r_mid, &targets[mid_v]), pearson(&r_mid, &targets[0]), pearson(&r_mid, &targets[TRANSFORM_VIEWS - 1]));

        // Unlit cell inside the kept sector uses the darkest transform background.
        let bg_default = design::background_entry(cb).unwrap();
        let poses = transform_poses(&opts, lamp, tilt, 0.0);
        let crop0 = flat::PositionCrop::load(&p0, preset.outer_radius_mm, None).unwrap();
        let (t_bg, t_bg_max) = transform_background(&crop0, &poses, resp, &preset);
        let mut default_max = 0.0f64;
        let ro = preset.outer_radius_mm;
        for &(eye, lamp) in &poses {
            let s = scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() };
            let (gt, gr) = scene::g_at(&s, 0.0, -41.0);
            let y = (1.0 - PLAIN_LEAK) * super::super::lightfield::luma(resp.at(bg_default, gt, gr))
                + PLAIN_LEAK * super::super::lightfield::luma(resp.at(resp.options - 1, gt, gr));
            default_max = default_max.max(y);
        }
        println!(
            "transform_star: t=0(own={c00:.3}, t1={c01:.3}, mid={c0m:.3}) t=0.5(own={cmm:.3}, t0={cm0:.3}, t1={cm1:.3}) t=1(own={c11:.3}, t0={c10:.3}, mid={c1m:.3}) | bg_opt={t_bg} (plain={}) max_y={t_bg_max:.4} vs default_bg(opt {bg_default}) max_y={default_max:.4}",
            t_bg == cb.entries.len(),
        );
        assert!(c00 > c01, "t=0 render must correlate better with t=0 target than t=1: own={c00:.3} other={c01:.3}");
        assert!(c11 > c10, "t=1 render must correlate better with t=1 target than t=0: own={c11:.3} other={c10:.3}");
        assert!(c00 > c0m + 0.15, "t=0 (face-on) must clearly beat t=0.5 (edge-on): own={c00:.3} mid={c0m:.3}");
        assert!(cmm > cm0.max(cm1) + 0.15, "t=0.5 (edge-on) must clearly beat face-on endpoints: own={cmm:.3} t0={cm0:.3} t1={cm1:.3}");
        assert!(c11 > c1m + 0.15, "t=1 (face-on) must clearly beat t=0.5 (edge-on): own={c11:.3} mid={c1m:.3}");
        assert!(t_bg_max <= default_max + 1e-6, "transform background opt {t_bg} ({t_bg_max:.3}) must be at least as dark as default bg ({default_max:.3})");
        // Check an unlit cell at 6 o'clock (0, +41 mm), inside +-30 deg crop sector.
        let unlit_u = 0.5;
        let unlit_v = 0.5 + 41.0 / (2.0 * ro);
        let w = sol.solved.cell(unlit_u, unlit_v).unwrap();
        assert_eq!(w[t_bg], 1.0, "unlit cell inside transform crop sector must use opt {t_bg}");
        // Check an unlit cell at 3 o'clock (+41, 0 mm), outside +-30 deg crop sector, keeps default background.
        let out_w = sol.solved.cell(0.5 + 41.0 / (2.0 * ro), 0.5).unwrap();
        assert_eq!(out_w[bg_default], 1.0, "unlit cell outside transform crop sector must keep default background");
    }

    #[test]
    fn dead_zone_cells_fall_back_smoothly_to_background_not_entry_zero() {
        let dir = std::env::temp_dir().join(format!("discratcher-f1-deadzone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let red_path = dir.join("red.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 60, 60, 255])).save(&red_path).unwrap();
        let red_str = red_path.to_string_lossy().into_owned();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let bg = design::background_entry(cb).unwrap();
        let opts = Options { grid: 96, ..Default::default() };
        let seq = make_anim_image(
            "seq-dz", "DeadZone", &[red_str.clone(), red_str.clone()], 16, 16, 4.5, true, Some(1.0),
            model3d::SequenceMultiplex::Angle, None, None, false, Default::default(),
            crate::artwork::Layer {
                path: red_str,
                x: 0.0,
                y: 0.0,
                size: 1.0,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc = Scene {
            lamp_mm: Some([170.0, 0.0, 350.0]),
            distance_mm: Some(300.0),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        // Right at 3 o'clock (41, 0), g_t == 0 identically: must select DARK_MOTIFS[0] background, NOT entry 0!
        let cell_3h = sol.solved.cell(41.0 / across + 0.5, 0.5).unwrap();
        assert!(cell_3h[bg] > 0.99, "core dead zone at 3h must hold background entry {bg}, got {:?}", &cell_3h[..4]);
        assert!(cell_3h[0] < 0.01, "core dead zone must not collapse to entry 0: {}", cell_3h[0]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overhead_lamp_pitch_tilt_preserves_binocular_symmetry() {
        let opts = Options { distance_mm: 300.0, ..Default::default() };
        let overhead_lamp = [0.0, 150.0, 350.0];
        let (e_neg, l_neg) = tilted_eye_and_lamp(&opts, overhead_lamp, (-5.0f64).to_radians(), 0.0);
        let (e_pos, l_pos) = tilted_eye_and_lamp(&opts, overhead_lamp, 5.0f64.to_radians(), 0.0);
        // Pitch around X preserves x = 0 symmetry while sweeping disc y and |g_t| at 3h (41, 0).
        assert!(e_neg[0].abs() < 1e-6 && e_pos[0].abs() < 1e-6, "overhead tilt must stay in yz plane");
        let (gt_neg, _) = scene::g_at(&scene::Scene { light_mm: l_neg, camera_mm: e_neg, ..Default::default() }, 41.0, 0.0);
        let (gt_pos, _) = scene::g_at(&scene::Scene { light_mm: l_pos, camera_mm: e_pos, ..Default::default() }, 41.0, 0.0);
        assert!(
            (gt_neg.abs() - gt_pos.abs()).abs() > 0.15,
            "overhead pitch must sweep |g_t| along 3h/9h: neg={gt_neg:.3} pos={gt_pos:.3}"
        );
        // And left/right binocular offsets at 3h must have identical |g_t|!
        let (e_l, l_l) = eye_and_lamp(&opts, overhead_lamp, -EYE_HALF_MM, 0.0);
        let (e_r, l_r) = eye_and_lamp(&opts, overhead_lamp, EYE_HALF_MM, 0.0);
        let (gt_l, _) = scene::g_at(&scene::Scene { light_mm: l_l, camera_mm: e_l, ..Default::default() }, 41.0, 0.0);
        let (gt_r, _) = scene::g_at(&scene::Scene { light_mm: l_r, camera_mm: e_r, ..Default::default() }, 41.0, 0.0);
        assert!((gt_l.abs() - gt_r.abs()).abs() < 0.02, "overhead binocular |g_t| must match at 3h: L={gt_l:.3} R={gt_r:.3}");
    }

    #[test]
    fn joint_colour_angle_sequence_separates_frames_and_suppresses_violet_haze() {
        let dir = std::env::temp_dir().join(format!("discratcher-joint-angle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f0_path = dir.join("f0.png");
        let f1_path = dir.join("f1.png");
        image::RgbaImage::from_fn(32, 32, |x, _| {
            if x < 16 { image::Rgba([255, 45, 45, 255]) } else { image::Rgba([0, 0, 0, 255]) }
        })
        .save(&f0_path)
        .unwrap();
        image::RgbaImage::from_fn(32, 32, |x, _| {
            if x >= 16 { image::Rgba([45, 225, 90, 255]) } else { image::Rgba([0, 0, 0, 255]) }
        })
        .save(&f1_path)
        .unwrap();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: 96, ..Default::default() };
        let lamp = [170.0, 0.0, 350.0];
        let seq = make_anim_image(
            "seq-joint", "Joint", &[f0_path.to_string_lossy().into_owned(), f1_path.to_string_lossy().into_owned()],
            32, 32, 5.5, true, Some(1.0),
            model3d::SequenceMultiplex::Angle, None, Some(0.4), false, Default::default(),
            crate::artwork::Layer {
                path: f0_path.to_string_lossy().into_owned(),
                x: 0.0,
                y: -41.0 / across,
                size: 26.0 / across,
                ..crate::artwork::Layer::plain()
            },
        );
        let sc = Scene {
            lamp_mm: Some(lamp),
            distance_mm: Some(300.0),
            ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(seq)])])
        };
        let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
        let srgb_to_lin = |v: u8| -> f64 {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        for (fi, expect_left) in [(0usize, true), (1usize, false)] {
            let (eye, lmp) = transform_pose(&Options { distance_mm: 300.0, ..opts.clone() }, lamp, 5.5, fi as f64, 0.0);
            let px = design::render(&sol.solved, resp, &preset, &ViewSpec::lamp("", eye, lmp), 96, 0.0);
            let (mut ly, mut ln, mut ry, mut rn) = (0.0, 0usize, 0.0, 0usize);
            for py_i in 0..96usize {
                for px_i in 0..96usize {
                    let x = ((px_i as f64 + 0.5) / 96.0 - 0.5) * across;
                    let y = ((py_i as f64 + 0.5) / 96.0 - 0.5) * across;
                    if x.abs() > 10.0 || (y + 41.0).abs() > 10.0 {
                        continue;
                    }
                    let idx = (py_i * 96 + px_i) * 4;
                    let lum = 0.2126 * srgb_to_lin(px[idx]) + 0.7152 * srgb_to_lin(px[idx + 1]) + 0.0722 * srgb_to_lin(px[idx + 2]);
                    if x < -2.0 {
                        ly += lum;
                        ln += 1;
                    } else if x > 2.0 {
                        ry += lum;
                        rn += 1;
                    }
                }
            }
            let (lm, rm) = (ly / ln.max(1) as f64, ry / rn.max(1) as f64);
            let (bright, dark) = if expect_left { (lm, rm) } else { (rm, lm) };
            assert!(
                bright > dark * 2.5 && bright > 0.02,
                "joint solve frame {fi}: bright={bright:.4} dark={dark:.4}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fiducial_writes_rim_marker_only_when_enabled() {
        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let bg = design::background_entry(cb).unwrap();
        let obj = SceneObject { position_mm: [0.0, 41.0, 0.0], ..star(0.0, 41.0) };
        let opts = Options { grid: 96, ..Default::default() };

        // Overhead lamp +Y (12h -> x=0, y=-(outer-1.5) in disc frame)
        let sc_off = Scene { lamp_mm: Some([0.0, 150.0, 350.0]), fiducial: false, ..Scene::of(vec![pos("0", 0.0, 30.0).holding(vec![Item::Model(obj.clone())])]) };
        let sc_on = Scene { fiducial: true, ..sc_off.clone() };
        let sol_off = solve(&sc_off, &opts, cb, resp, &preset).unwrap();
        let sol_on = solve(&sc_on, &opts, cb, resp, &preset).unwrap();

        let r_mark = preset.outer_radius_mm - 1.5;
        let w_off = sol_off.solved.cell(0.5, -r_mark / across + 0.5).unwrap();
        let w_on = sol_on.solved.cell(0.5, -r_mark / across + 0.5).unwrap();
        assert_eq!(w_off[bg], 1.0, "fiducial=false leaves outer rim as background");
        assert!(w_on[0] > 0.99 || w_on[bg] < 0.01, "fiducial=true must write rim indicator at 12h");
    }

    #[test]
    fn scene_json_without_mode_motion_parallax_deserializes_with_defaults() {
        let json = r#"{
            "version": 3,
            "positions": [{"id": "p0", "name": "", "phiDeg": 15.0, "items": [{
                "kind": "model",
                "id": "o0",
                "path": "a.obj",
                "name": "a",
                "positionMm": [0, 41, 6],
                "rotationDeg": [0, 0, 0],
                "scaleMm": 22
            }]}]
        }"#;
        let s: Scene = serde_json::from_str(json).unwrap();
        assert_eq!(s.positions.len(), 1);
        let o = s.models().next().unwrap();
        assert_eq!(o.mode, model3d::Mode::Real);
        assert_eq!(o.parallax, 2.0);
        assert_eq!(o.scale_mm, [22.0; 3], "one size is the same on all three axes");
        assert!(s.positions[0].crops.is_empty(), "a position without crops keeps the whole ring");
        assert_eq!(o.motion.sample(0.5), model3d::IDENTITY_MAT4);
        assert!(o.motion.samples.is_empty());
    }

    /// Three positions, the last of two models, as seen turning the disc.
    #[test]
    #[ignore]
    fn look_positions() {
        let girl = |x: f64, y: f64, rot: [f64; 3], size: f64| SceneObject { path: std::env::var("MODEL").unwrap(), rotation_deg: rot, scale_mm: [size; 3], position_mm: [x, y, 0.0], ..star(x, y) };
        let s = spread(&[0.0, 120.0, 240.0], vec![("0", girl(0.0, 41.0, [0.0; 3], 32.0)), ("1", star(0.0, 41.0)), ("2", girl(-10.0, 41.0, [0.0, 40.0, 0.0], 28.0)), ("2", star(10.0, 41.0))]);
        let shared = design::shared_codebook(0.1333);
        let t0 = std::time::Instant::now();
        let solved = run(&s, 384);
        println!("{:?}", t0.elapsed());
        let _ = solved;
        let n = 300usize;
        let mut out = image::RgbaImage::new((n * 6) as u32, n as u32);
        for (i, (deg, head)) in [(0.0f64, -30.0), (0.0, 30.0), (60.0, 0.0), (120.0, 0.0), (240.0, -30.0), (240.0, 30.0)].into_iter().enumerate() {
            let a = deg.to_radians();
            let (e, l) = eye_and_lamp(&Options::default(), LAMP_MM, head, a);
            let px = design::render(&solved.solved, &shared.1, &reference_preset(), &ViewSpec::lamp("", e, l), n, 1.0);
            for j in 0..n * n {
                let q = turn([(j % n) as f64 + 0.5 - n as f64 / 2.0, (j / n) as f64 + 0.5 - n as f64 / 2.0, 0.0], a);
                let (u, v) = ((q[0] + n as f64 / 2.0) as usize, (q[1] + n as f64 / 2.0) as usize);
                let o = (v.min(n - 1) * n + u.min(n - 1)) * 4;
                out.put_pixel((i * n + j % n) as u32, (j / n) as u32, image::Rgba([px[o], px[o + 1], px[o + 2], px[o + 3]]));
            }
        }
        out.save(std::env::var("HOLO_OUT").unwrap()).unwrap();
    }

    /// Where the time goes, for a scene of three positions.
    #[test]
    #[ignore]
    fn time_solve() {
        let path = std::env::var("MODEL").unwrap();
        let _ = model3d::load_mesh_or_builtin(&path).unwrap();
        let shared = design::shared_codebook(0.1333);
        let girl = |size: f64| SceneObject { path: path.clone(), scale_mm: [size; 3], position_mm: [0.0, 41.0, 0.0], ..star(0.0, 41.0) };
        for grid in [128usize, 192, 256, 384, 512] {
            for n in [1usize, 3] {
                let s = spread(&[0.0, 90.0, 225.0][..n], ["0", "1", "2"][..n].iter().map(|&p| (p, girl(32.0 + grid as f64 * 1e-4))).collect());
                let t = std::time::Instant::now();
                let sol = run(&s, grid);
                let solved = t.elapsed();
                let t = std::time::Instant::now();
                let (e, l) = eye_and_lamp(&Options::default(), LAMP_MM, 0.0, 0.0);
                design::render(&sol.solved, &shared.1, &reference_preset(), &ViewSpec::lamp("", e, l), 576, 1.0);
                let most: usize = sol.solved.weights.chunks_exact(sol.solved.options).map(|w| w.iter().filter(|&&v| v > 1e-3).count()).max().unwrap();
                println!("grid {grid} positions {n}: solve {solved:?} render {:?} most weights in a cell {most}", t.elapsed());
            }
        }
    }

    /// How much of the parallax asked for a disc delivers. The shift is found by sliding the
    /// middle picture to match, per row, so uneven colour and background do not pass for motion.
    #[test]
    #[ignore]
    fn measure_parallax() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let n = 512usize;
        let mm = 2.0 * preset.outer_radius_mm / n as f64;
        for (chroma, gain) in [(0.3, 1.0), (0.0, 1.0), (0.3, 1.5), (0.3, 2.0), (0.1, 2.0), (0.3, 3.0)] {
            let mut line = String::new();
            for z in [-12.0f64, -6.0, 6.0, 12.0] {
                let o = SceneObject { position_mm: [0.0, 41.0, z], ..star(0.0, 41.0) };
                let opts = Options { grid: 384, chroma_weight: chroma, ..Default::default() };
                let sc = scene(&[0.0], vec![SceneObject { parallax: gain, ..o.clone() }]);
                let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
                let view = |h: f64| -> Vec<f64> {
                    let (e, l) = eye_and_lamp(&opts, LAMP_MM, h, 0.0);
                    super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, n, false).iter().map(|p| (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]) as f64).collect()
                };
                // What a window would show, drawn sharp from the same place.
                let mesh = [place(&model3d::load_mesh_or_builtin(&o.path).unwrap(), &o, 0.0, 0.0).unwrap()];
                let ideal = |h: f64| -> Vec<f64> {
                    let (e, l) = eye_and_lamp(&opts, LAMP_MM, h, 0.0);
                    model3d::render_scene_light(&mesh, &ViewSpec::lamp("", e, l), 0.0, n, preset.inner_radius_mm, preset.outer_radius_mm).iter().map(|&v| v as f64).collect()
                };
                // Where along x the sharp star, seen from the middle, best matches the picture.
                let mid = ideal(0.0);
                let find = |p: &[f64]| -> (f64, f64) {
                    let (mut best, mut at) = (f64::NEG_INFINITY, 0.0);
                    for d in -60i32..=60 {
                        let (mut ab, mut a, mut b, mut aa, mut bb, mut c) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                        for y in 20..140usize { for x in 180..332usize {
                            let (q, m) = (p[y * n + x], mid[y * n + (x as i32 - d) as usize]);
                            ab += q * m; a += q; b += m; aa += q * q; bb += m * m; c += 1.0;
                        } }
                        let r = (ab - a * b / c) / ((aa - a * a / c) * (bb - b * b / c)).sqrt().max(1e-9);
                        if r > best { best = r; at = d as f64 * mm; }
                    }
                    (at, best)
                };
                let (lo, hi, il, ih) = (find(&view(-32.0)), find(&view(32.0)), find(&ideal(-32.0)), find(&ideal(32.0)));
                line += &format!("  z{z:+}: {:+.2}/{:+.2} ({:.0}%) match {:.2}", hi.0 - lo.0, ih.0 - il.0, 100.0 * (hi.0 - lo.0) / (ih.0 - il.0), (lo.1 + hi.1) / 2.0);
            }
            println!("chroma {chroma} gain {gain}:{line}");
        }
    }

    /// Writes what the graphics card is given and what `design::render` makes of the same scene.
    #[test]
    #[ignore]
    fn dump_for_the_graphics_card() {
        let out = std::env::var("HOLO_OUT").unwrap();
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let s = run(&spread(&[0.0, 120.0], vec![("0", star(0.0, 41.0)), ("1", star(0.0, 41.0))]), 256);
        std::fs::write(format!("{out}/weights.bin"), weight_layers(&s.solved, &[])).unwrap();
        std::fs::write(format!("{out}/tables.bin"), response_tables(&shared.1, &[], preset.base_pitch_um)).unwrap();
        for (i, (tilt, angle)) in [(0.0f64, 0.0f64), (3.0, 0.0), (-3.0, 120.0)].into_iter().enumerate() {
            let (e, l) = tilted_eye_and_lamp(&Options::default(), LAMP_MM, tilt.to_radians(), angle.to_radians());
            let px = design::render(&s.solved, &shared.1, &preset, &ViewSpec::lamp("", e, l), 512, 1.0);
            std::fs::write(format!("{out}/ref{i}.bin"), px).unwrap();
        }
    }

    /// How white the subject is, by what is asked for and where it is seen from.
    #[test]
    #[ignore]
    fn measure_white() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let o = star(0.0, 41.0);
        for (parallax, chroma) in [(2.0, 0.0), (2.0, 0.1), (2.0, 0.3), (2.0, 1.0), (2.0, 3.0), (1.0, 1.0)] {
            let opts = Options { grid: 256, chroma_weight: chroma, ..Default::default() };
            let sc = scene(&[0.0], vec![SceneObject { parallax: parallax, ..o.clone() }]);
            let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
            let mut line = String::new();
            for (name, h, lamp) in [("head -30", -30.0, LAMP_MM), ("head 0", 0.0, LAMP_MM), ("head 30", 30.0, LAMP_MM)] {
                let (e, l) = eye_and_lamp(&opts, lamp, h, 0.0);
                let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, 256, true);
                let mut c = [0.0f64; 3];
                let (mut sat, mut n) = (0.0, 0.0);
                for (i, p) in px.iter().enumerate() {
                    let x = ((i % 256) as f64 + 0.5 - 128.0) / 256.0 * 2.0 * preset.outer_radius_mm;
                    let y = ((i / 256) as f64 + 0.5 - 128.0) / 256.0 * 2.0 * preset.outer_radius_mm;
                    if x.hypot(y + 41.0) < 6.0 {
                        for k in 0..3 { c[k] += p[k] as f64; }
                        let m = p.iter().cloned().fold(0.0f32, f32::max);
                        sat += ((m - p.iter().cloned().fold(9.0f32, f32::min)) / m.max(1e-6)) as f64;
                        n += 1.0;
                    }
                }
                line += &format!("  {name}: rgb {:.2} {:.2} {:.2} sat {:.2}", c[0] / n, c[1] / n, c[2] / n, sat / n);
            }
            println!("parallax {parallax} chroma {chroma}:{line}");
        }
    }

    /// The drawing, and the disc it makes, against Lambert grey, from in and outside the window.
    #[test]
    #[ignore]
    fn look_ink() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let out_dir = std::env::var("HOLO_OUT").unwrap();
        let (n, crop) = (900usize, 300u32);
        for (mi, path) in std::env::var("MODELS").unwrap().split(':').enumerate() {
            let o = SceneObject { path: path.into(), scale_mm: [34.0; 3], position_mm: [0.0, 41.0, 0.0], ..star(0.0, 41.0) };
            let mut sheet = image::RgbaImage::new(crop * 7, crop * 5);
            let mut put = |px: &dyn Fn(usize) -> [u8; 3], col: u32, row: u32| {
                for y in 0..crop { for x in 0..crop {
                    let c = px(y as usize * n + x as usize + (n - crop as usize) / 2);
                    sheet.put_pixel(col * crop + x, row * crop + y, image::Rgba([c[0], c[1], c[2], 255]));
                } }
            };
            let enc = |v: f64| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
            let flat = ink::Style { lines: 0.0, shading: 0.75, texture: 0.0 };
            let _ = flat;
            for (row, (thickness_mm, parallax)) in [(0.0, 2.0), (6.0, 2.0), (3.0, 2.0), (3.0, 3.0), (1.5, 3.0)].into_iter().enumerate() {
                let style = ink::Style::default();
                let mesh = [(place(&model3d::load_mesh_or_builtin(path).unwrap(), &o, 0.0, thickness_mm).unwrap(), style)];
                let opts = Options::default();
                let drawn = ink::draw(&mesh, &[], [0.0, 0.0, 350.0], 0.0, n, preset.inner_radius_mm, preset.outer_radius_mm);
                put(&|i| [enc(drawn[i] as f64); 3], 0, row as u32);
                let t = std::time::Instant::now();
                let sc = scene(&[0.0], vec![SceneObject { parallax: parallax, ..o.clone() }]);
                let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
                println!("{mi} row {row}: {:?}", t.elapsed());
                for (col, h) in [0.0, -35.0, 35.0, -90.0, 90.0].into_iter().enumerate() {
                    let (e, l) = eye_and_lamp(&opts, LAMP_MM, h, 0.0);
                    let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, n, true);
                    put(&|i| px[i].map(|v| enc(v as f64 * 1.6)), col as u32 + 1, row as u32);
                }
                let a = 9f64.to_radians();
                let e = [350.0 * a.sin(), 0.0, 350.0 * a.cos()];
                let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, [e[0] + 12.0, e[1] - 8.0, e[2]], n, true);
                put(&|i| px[i].map(|v| enc(v as f64 * 1.6)), 6, row as u32);
            }
            sheet.save(format!("{out_dir}/ink{mi}.png")).unwrap();
        }
    }
    /// A model that turns as the disc turns: N positions round the disc, each the model turned on
    /// by 360/N, seen across a sweep of disc angles at 1x, full disc, default lamp.
    #[test]
    #[ignore]
    fn look_turntable() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let out_dir = std::env::var("HOLO_OUT").unwrap();
        let path = std::env::var("MODEL").unwrap();
        let n_pos: usize = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let scale: f64 = std::env::var("SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(45.0);
        let parallax: f64 = std::env::var("PARALLAX").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let phis: Vec<f64> = (0..n_pos).map(|k| k as f64 * 360.0 / n_pos as f64).collect();
        let objects = phis.iter().enumerate().map(|(k, &phi)| SceneObject {
            id: format!("m{k}"), path: path.clone(), name: "m".into(), visible: true,
            position_mm: [0.0, 41.0, 0.0], rotation_deg: [0.0, phi, 0.0], scale_mm: [scale; 3], style: ink::Style::default(),
            motion: model3d::Motion::default(),
            mode: Default::default(),
            parallax,
            tilt_deg: 0.0,
            colour: false,
            source_key: None,
        }).collect::<Vec<_>>();
        let ids: Vec<String> = (0..n_pos).map(|k| k.to_string()).collect();
        let opts = Options { grid: 384, ..Default::default() };
        let sc = spread(&phis, ids.iter().map(String::as_str).zip(objects).collect());
        let t = std::time::Instant::now();
        let sol = solve(&sc, &opts, &shared.0, &shared.1, &preset).unwrap();
        println!("solve {:?}", t.elapsed());
        let n = 320usize;
        let sweep: Vec<f64> = (0..12).map(|i| i as f64 * 7.5).collect();
        let mut sheet = image::RgbaImage::new(n as u32 * 6, n as u32 * 2);
        let enc = |v: f64| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        for (i, &psi) in sweep.iter().enumerate() {
            let (e, l) = eye_and_lamp(&opts, LAMP_MM, 0.0, psi.to_radians());
            let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, n, true);
            // Turn the picture back so the viewer's up is up.
            let (c, s) = (psi.to_radians().cos(), psi.to_radians().sin());
            for y in 0..n { for x in 0..n {
                let (dx, dy) = (x as f64 + 0.5 - n as f64 / 2.0, y as f64 + 0.5 - n as f64 / 2.0);
                let (sx, sy) = (c * dx + s * dy + n as f64 / 2.0, -s * dx + c * dy + n as f64 / 2.0);
                let col = if sx >= 0.0 && sy >= 0.0 && (sx as usize) < n && (sy as usize) < n {
                    px[sy as usize * n + sx as usize].map(|v| enc(v as f64))
                } else { [0, 0, 0] };
                sheet.put_pixel((i % 6) as u32 * n as u32 + x as u32, (i / 6) as u32 * n as u32 + y as u32, image::Rgba([col[0], col[1], col[2], 255]));
            } }
        }
        sheet.save(format!("{out_dir}/turntable-{n_pos}.png")).unwrap();
    }
    /// One model as the app would have it, for the graphics card and for `render_float`, to compare.
    #[test]
    #[ignore]
    fn dump_model_for_the_graphics_card() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let out = std::env::var("HOLO_OUT").unwrap();
        let o = SceneObject { path: std::env::var("MODEL").unwrap(), scale_mm: [45.0; 3], position_mm: [0.0, 41.0, 0.0], ..star(0.0, 41.0) };
        let opts = Options::default();
        let sol = solve(&scene(&[0.0], vec![o]), &opts, &shared.0, &shared.1, &preset).unwrap();
        std::fs::write(format!("{out}/weights.bin"), weight_layers(&sol.solved, &[])).unwrap();
        std::fs::write(format!("{out}/tables.bin"), response_tables(&shared.1, &[], preset.base_pitch_um)).unwrap();
        let (e, l) = eye_and_lamp(&opts, LAMP_MM, 0.0, 0.0);
        let n = 512;
        let px = super::super::lightfield::render_float(&sol.solved, &shared.1, &preset, e, l, n, true);
        let enc = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        let img = image::RgbImage::from_fn(n as u32, n as u32, |x, y| image::Rgb(px[y as usize * n + x as usize].map(enc)));
        img.save(format!("{out}/cpu-1x.png")).unwrap();
        let px = design::render(&sol.solved, &shared.1, &preset, &ViewSpec::lamp("", e, l), n, 1.0);
        let img = image::RgbImage::from_fn(n as u32, n as u32, |x, y| { let i = (y as usize * n + x as usize) * 4; image::Rgb([px[i], px[i + 1], px[i + 2]]) });
        img.save(format!("{out}/design-render.png")).unwrap();
    }
    /// Frames by turn: frame k is the model turned by k * 360/F, seen with the disc turned by the
    /// same, the whole top half of the disc. Solved jointly, then swept in finer steps.
    #[test]
    #[ignore]
    fn look_frames() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let out = std::env::var("HOLO_OUT").unwrap();
        let path = std::env::var("MODEL").unwrap();
        let frames: usize = std::env::var("F").ok().and_then(|v| v.parse().ok()).unwrap_or(24);
        let span: f64 = std::env::var("SPAN").ok().and_then(|v| v.parse().ok()).unwrap_or(360.0);
        let scale: f64 = std::env::var("SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(60.0);
        let grid = 384;
        let opts = Options::default();
        let lamp: V3 = std::env::var("LAMP").ok().map(|v| { let p: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect(); [p[0], p[1], p[2]] }).unwrap_or(LAMP_MM);
        let mesh = model3d::load_mesh_or_builtin(&path).unwrap();
        let mut views = Vec::new();
        for k in 0..frames {
            let psi = k as f64 * 360.0 / frames as f64;
            let o = SceneObject { path: path.clone(), scale_mm: [scale; 3], position_mm: [0.0, 36.0, 0.0], rotation_deg: [0.0, k as f64 * span / frames as f64, 0.0], ..star(0.0, 36.0) };
            let m = [(place(&mesh, &o, psi.to_radians(), 1.0).unwrap(), ink::Style::default())];
            let (e, l) = eye_and_lamp(&opts, lamp, 0.0, psi.to_radians());
            let drawn = ink::draw(&m, &[], e, psi.to_radians(), grid, preset.inner_radius_mm, preset.outer_radius_mm);
            let img = image::GrayImage::from_fn(grid as u32, grid as u32, |x, y| image::Luma([(drawn[y as usize * grid + x as usize].clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8]));
            let f = format!("{out}/frame{k}.png");
            img.save(&f).unwrap();
            views.push(ViewSpec::lamp(f, e, l));
        }
        let t = std::time::Instant::now();
        let solved = design::solve(&design::DesignInput { views, chroma_weight: 1.0, exposure: 0.6, grid }, &shared.1, &preset).unwrap();
        println!("solve {:?}", t.elapsed());
        let n = 300usize;
        let step = 360.0 / frames as f64;
        let sweep: Vec<f64> = (0..12).map(|i| i as f64 * step / 2.0).collect();
        let mut sheet = image::RgbaImage::new(n as u32 * 6, n as u32 * 2);
        let enc = |v: f64| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        for (i, &psi) in sweep.iter().enumerate() {
            let (e, l) = eye_and_lamp(&opts, lamp, 0.0, psi.to_radians());
            let px = super::super::lightfield::render_float(&solved, &shared.1, &preset, e, l, n, true);
            let (c, s) = (psi.to_radians().cos(), psi.to_radians().sin());
            for y in 0..n { for x in 0..n {
                let (dx, dy) = (x as f64 + 0.5 - n as f64 / 2.0, y as f64 + 0.5 - n as f64 / 2.0);
                let (sx, sy) = (c * dx - s * dy + n as f64 / 2.0, s * dx + c * dy + n as f64 / 2.0);
                let col = if sx >= 0.0 && sy >= 0.0 && (sx as usize) < n && (sy as usize) < n { px[sy as usize * n + sx as usize].map(|v| enc(v as f64)) } else { [0, 0, 0] };
                sheet.put_pixel((i % 6) as u32 * n as u32 + x as u32, (i / 6) as u32 * n as u32 + y as u32, image::Rgba([col[0], col[1], col[2], 255]));
            } }
        }
        sheet.save(format!("{out}/frames-{frames}-{}.png", std::env::var("LAMP").unwrap_or_default())).unwrap();
    }

    #[test]
    fn sequence_spin_and_dead_zone_fill_serde_roundtrip() {
        let default_seq = make_anim_image(
            "s1", "", &["a.png".into(), "b.png".into()], 16, 16, 8.0, false, None,
            model3d::SequenceMultiplex::Angle, None, None, false, model3d::DeadZoneFill::Background,
            crate::artwork::Layer::plain(),
        );
        let serialized = serde_json::to_value(Item::Picture(default_seq)).unwrap();
        assert!(serialized.get("spin").is_none(), "default spin=false should be skipped: {serialized}");
        assert!(serialized.get("deadZoneFill").is_none(), "default deadZoneFill should be skipped: {serialized}");
        let parsed: Item = serde_json::from_value(serialized).unwrap();
        let Item::Picture(seq) = parsed else { panic!("expected animated picture") };
        assert!(!seq.spin);
        assert_eq!(seq.dead_zone_fill, model3d::DeadZoneFill::Background);

        let custom = SceneImage {
            spin: true,
            dead_zone_fill: model3d::DeadZoneFill::SpinFill,
            ..seq
        };
        let encoded = serde_json::to_string(&Item::Picture(custom.clone())).unwrap();
        assert!(encoded.contains("\"spin\":true"), "{encoded}");
        assert!(encoded.contains("\"deadZoneFill\":\"spinFill\""), "{encoded}");
        let roundtrip: Item = serde_json::from_str(&encoded).unwrap();
        assert_eq!(roundtrip, Item::Picture(custom));
    }

    #[test]
    fn picture_solver_and_dead_zone_fill_serde_roundtrip() {
        let default_pic = SceneImage {
            id: "p1".into(),
            name: String::new(),
            width: 16,
            height: 16,
            colour: true,
            exposure: None,
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver: model3d::PictureColourSolver::Enhanced,
            dead_zone_fill: model3d::DeadZoneFill::Background,
            source_key: None,
            layer: crate::artwork::Layer::plain(),
        };
        let serialized = serde_json::to_value(Item::Picture(default_pic.clone())).unwrap();
        assert!(serialized.get("colourSolver").is_none(), "default solver should be skipped: {serialized}");
        assert!(serialized.get("deadZoneFill").is_none(), "default deadZoneFill should be skipped: {serialized}");
        let parsed: Item = serde_json::from_value(serialized).unwrap();
        let Item::Picture(pic) = parsed else { panic!("expected picture") };
        assert_eq!(pic.colour_solver, model3d::PictureColourSolver::Enhanced);
        assert_eq!(pic.dead_zone_fill, model3d::DeadZoneFill::Background);

        let custom = SceneImage {
            colour_solver: model3d::PictureColourSolver::Original,
            dead_zone_fill: model3d::DeadZoneFill::SpinFill,
            ..pic
        };
        let encoded = serde_json::to_string(&Item::Picture(custom.clone())).unwrap();
        assert!(encoded.contains("\"colourSolver\":\"original\""), "{encoded}");
        assert!(encoded.contains("\"deadZoneFill\":\"spinFill\""), "{encoded}");
        let roundtrip: Item = serde_json::from_str(&encoded).unwrap();
        assert_eq!(roundtrip, Item::Picture(custom));
    }

    #[test]
    fn sequence_spin_solves_360_without_dead_zone_across_angle_hogel_radial_and_mono() {
        let dir = std::env::temp_dir().join(format!("discratcher-seq-spin-360-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f0_path = dir.join("f0.png");
        let f1_path = dir.join("f1.png");
        image::RgbaImage::from_fn(24, 24, |_, _| image::Rgba([255, 50, 50, 255])).save(&f0_path).unwrap();
        image::RgbaImage::from_fn(24, 24, |_, _| image::Rgba([255, 220, 40, 255])).save(&f1_path).unwrap();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let bg = design::background_entry(cb).unwrap();
        let opts = Options { grid: 96, ..Default::default() };
        let overhead_lamp = [0.0, 150.0, 400.0];
        let look = spin_look(overhead_lamp);

        let cases = [
            (false, true, model3d::SequenceMultiplex::Angle, true, "seq_spin_angle_colour"),
            (false, true, model3d::SequenceMultiplex::Angle, false, "seq_spin_angle_mono"),
            (false, true, model3d::SequenceMultiplex::HogelGrid, true, "seq_spin_hogel_colour"),
            (false, true, model3d::SequenceMultiplex::RadialStrips, false, "seq_spin_radial_mono"),
            (true, false, model3d::SequenceMultiplex::Angle, true, "pos_spin_angle_colour"),
        ];

        let eval_at_spin = |sol: &Solution, x: f64, y: f64| -> [f64; 3] {
            let (eye, lmp) = eye_and_lamp(&opts, overhead_lamp, 0.0, spin_angle(x, y, look));
            let w = sol.solved.cell(x / across + 0.5, y / across + 0.5).unwrap();
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lmp, camera_mm: eye, ..Default::default() }, x, y);
            let plain = resp.options - 1;
            let pl = resp.at(plain, gt, gr);
            let mut rgb = [0.0f64; 3];
            for j in 0..resp.options {
                let c = resp.at(j, gt, gr);
                for ch in 0..3 {
                    rgb[ch] += w[j] as f64 * c[ch] as f64;
                }
            }
            std::array::from_fn(|ch| (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64)
        };

        for (pos_spin, seq_spin, mode, colour, tag) in cases {
            let seq = make_anim_image(
                tag, tag, &[f0_path.to_string_lossy().into_owned(), f1_path.to_string_lossy().into_owned()],
                24, 24, 5.5, colour, Some(1.0), mode, Some(2.0), Some(0.25), seq_spin,
                model3d::DeadZoneFill::Background,
                crate::artwork::Layer {
                    path: f0_path.to_string_lossy().into_owned(),
                    x: 0.0,
                    y: 0.0,
                    size: 1.0,
                    ..crate::artwork::Layer::plain()
                },
            );
            let position = Position { spin: pos_spin, ..pos("0", 0.0, 90.0) };
            let sc = Scene {
                lamp_mm: Some(overhead_lamp),
                ..Scene::of(vec![position.holding(vec![Item::Picture(seq)])])
            };
            let sol = solve(&sc, &opts, cb, resp, &preset).unwrap();
            for (px, py) in [(41.0, 0.0), (-41.0, 0.0), (0.0, -41.0), (0.0, 41.0)] {
                let w = sol.solved.cell(px / across + 0.5, py / across + 0.5).unwrap();
                assert!(w[bg] < 0.90, "{tag}: ({px}, {py}) collapsed to bg={}: w[bg]={}", bg, w[bg]);
                let rgb = eval_at_spin(&sol, px, py);
                let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                assert!(luma > 0.03, "{tag}: ({px}, {py}) spin luma too dark: {luma:.4} ({rgb:?})");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequence_fixed_angle_spin_fill_replaces_dead_zone_without_altering_sweet_spot() {
        let dir = std::env::temp_dir().join(format!("discratcher-seq-spinfill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let red_path = dir.join("red.png");
        image::RgbaImage::from_fn(24, 24, |_, _| image::Rgba([255, 40, 40, 255])).save(&red_path).unwrap();
        let red_str = red_path.to_string_lossy().into_owned();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let bg = design::background_entry(cb).unwrap();
        let opts = Options { grid: 96, ..Default::default() };
        let overhead_lamp = [0.0, 150.0, 400.0];
        let look = spin_look(overhead_lamp);

        for mode in [model3d::SequenceMultiplex::Angle, model3d::SequenceMultiplex::HogelGrid] {
            let make_seq = |fill: model3d::DeadZoneFill| make_anim_image(
                &format!("seq-{mode:?}"), "SpinFillSeq", &[red_str.clone(), red_str.clone()],
                24, 24, 5.0, true, Some(1.0), mode, Some(2.0), Some(0.25), false, fill,
                crate::artwork::Layer {
                    path: red_str.clone(),
                    x: 0.0,
                    y: 0.0,
                    size: 1.0,
                    ..crate::artwork::Layer::plain()
                },
            );
            let sc_bg = Scene {
                lamp_mm: Some(overhead_lamp),
                ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_seq(model3d::DeadZoneFill::Background))])])
            };
            let sc_fill = Scene {
                lamp_mm: Some(overhead_lamp),
                ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_seq(model3d::DeadZoneFill::SpinFill))])])
            };
            let sol_bg = solve(&sc_bg, &opts, cb, resp, &preset).unwrap();
            let sol_fill = solve(&sc_fill, &opts, cb, resp, &preset).unwrap();

            // Sweet spot (41, 0) under overhead lamp must remain identical.
            let w_sweet_bg = sol_bg.solved.cell(41.0 / across + 0.5, 0.5).unwrap();
            let w_sweet_fill = sol_fill.solved.cell(41.0 / across + 0.5, 0.5).unwrap();
            let max_diff = w_sweet_bg.iter().zip(w_sweet_fill.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(max_diff < 1e-6, "mode={mode:?}: sweet spot altered by spinFill: max_diff={max_diff}");

            // Dead axis (0, -41) under overhead lamp: Background collapses to bg, SpinFill solves active red at spin_angle.
            let w_dead_bg = sol_bg.solved.cell(0.5, -41.0 / across + 0.5).unwrap();
            let w_dead_fill = sol_fill.solved.cell(0.5, -41.0 / across + 0.5).unwrap();
            assert!(w_dead_bg[bg] > 0.99, "mode={mode:?}: expected dead axis Background to use bg={bg}, got {}", w_dead_bg[bg]);
            assert!(w_dead_fill[bg] < 0.90, "mode={mode:?}: expected SpinFill to replace dead axis bg, got {}", w_dead_fill[bg]);

            let frame_tilts = [transform_tilt_at(5.0, 0.0), transform_tilt_at(5.0, 1.0)];
            let eval_tilts: Vec<[f64; 3]> = frame_tilts
                .iter()
                .map(|&tk| {
                    let (eye, lmp) = tilted_eye_and_lamp(&opts, overhead_lamp, tk.to_radians(), spin_angle(0.0, -41.0, look));
                    let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lmp, camera_mm: eye, ..Default::default() }, 0.0, -41.0);
                    let plain = resp.options - 1;
                    let pl = resp.at(plain, gt, gr);
                    let mut rgb = [0.0f64; 3];
                    for j in 0..resp.options {
                        let c = resp.at(j, gt, gr);
                        for ch in 0..3 {
                            rgb[ch] += w_dead_fill[j] as f64 * c[ch] as f64;
                        }
                    }
                    for ch in 0..3 {
                        rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
                    }
                    rgb
                })
                .collect();
            if mode == model3d::SequenceMultiplex::Angle {
                for (fi, rgb) in eval_tilts.iter().enumerate() {
                    assert!(rgb[0] > rgb[1] && rgb[0] > rgb[2], "mode={mode:?} frame={fi}: SpinFill dead axis at spin_angle should be red: {rgb:?}");
                }
            } else {
                assert!(
                    eval_tilts.iter().any(|rgb| rgb[0] > rgb[1] && rgb[0] > rgb[2]),
                    "mode={mode:?}: SpinFill dead axis should show red for its active frame pose: {eval_tilts:?}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn colour_picture_original_vs_enhanced_and_spin_fill_behave_distinctly() {
        let dir = std::env::temp_dir().join(format!("discratcher-pic-solvers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let red_path = dir.join("red.png");
        image::RgbImage::from_pixel(24, 24, image::Rgb([255, 30, 30])).save(&red_path).unwrap();
        let red_str = red_path.to_string_lossy().into_owned();

        let preset = reference_preset();
        let across = 2.0 * preset.outer_radius_mm;
        let shared = design::shared_codebook(0.1333);
        let (cb, resp) = (&shared.0, &shared.1);
        let bg = design::background_entry(cb).unwrap();
        let opts = Options { grid: 96, ..Default::default() };
        let overhead_lamp = [0.0, 150.0, 400.0];
        let look = spin_look(overhead_lamp);

        let make_pic = |colour_solver: model3d::PictureColourSolver, dead_zone_fill: model3d::DeadZoneFill| SceneImage {
            id: "pic".into(),
            name: "Red".into(),
            width: 24,
            height: 24,
            colour: true,
            exposure: Some(1.0),
            text: None,
            frames: vec![],
            tilt_deg: 0.0,
            multiplex: Default::default(),
            strip_width_mm: None,
            suppression: None,
            spin: false,
            colour_solver,
            dead_zone_fill,
            source_key: None,
            layer: crate::artwork::Layer {
                path: red_str.clone(),
                x: 0.0,
                y: 0.0,
                size: 1.0,
                ..crate::artwork::Layer::plain()
            },
        };
        let run = |solver, fill| {
            let sc = Scene {
                lamp_mm: Some(overhead_lamp),
                ..Scene::of(vec![pos("0", 0.0, 90.0).holding(vec![Item::Picture(make_pic(solver, fill))])])
            };
            solve(&sc, &opts, cb, resp, &preset).unwrap()
        };

        let sol_orig = run(model3d::PictureColourSolver::Original, model3d::DeadZoneFill::Background);
        let sol_enh_bg = run(model3d::PictureColourSolver::Enhanced, model3d::DeadZoneFill::Background);
        let sol_enh_spin = run(model3d::PictureColourSolver::Enhanced, model3d::DeadZoneFill::SpinFill);

        let lfc_indices: Vec<usize> = cb.entries.iter().enumerate().filter(|(_, e)| e.f0 < 0.29).map(|(j, _)| j).collect();
        assert!(!lfc_indices.is_empty(), "codebook should contain LFC entries");
        for (px, py) in [(41.0, 0.0), (0.0, -41.0)] {
            let w_orig = sol_orig.solved.cell(px / across + 0.5, py / across + 0.5).unwrap();
            let sum: f32 = w_orig.iter().sum();
            assert!((sum - 1.0).abs() < 1e-3, "Original weights at ({px}, {py}) must lie on simplex: sum={sum}");
            for &lj in &lfc_indices {
                assert_eq!(w_orig[lj], 0.0, "Original solver must never allocate LFC entry {lj} at ({px}, {py})");
            }
        }

        // Enhanced + Background vs Enhanced + SpinFill: sweet spot matches, dead axis differs.
        let w_sweet_bg = sol_enh_bg.solved.cell(41.0 / across + 0.5, 0.5).unwrap();
        let w_sweet_spin = sol_enh_spin.solved.cell(41.0 / across + 0.5, 0.5).unwrap();
        let sweet_diff = w_sweet_bg.iter().zip(w_sweet_spin.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(sweet_diff < 1e-6, "Picture SpinFill altered sweet spot: max_diff={sweet_diff}");

        let w_dead_bg = sol_enh_bg.solved.cell(0.5, -41.0 / across + 0.5).unwrap();
        let w_dead_spin = sol_enh_spin.solved.cell(0.5, -41.0 / across + 0.5).unwrap();
        assert!(w_dead_bg[bg] > 0.99, "Enhanced + Background dead axis should use bg={bg}, got {}", w_dead_bg[bg]);
        assert!(w_dead_spin[bg] < 0.90, "Enhanced + SpinFill dead axis should fill with artwork, got bg weight {}", w_dead_spin[bg]);

        let (eye, lmp) = eye_and_lamp(&opts, overhead_lamp, 0.0, spin_angle(0.0, -41.0, look));
        let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lmp, camera_mm: eye, ..Default::default() }, 0.0, -41.0);
        let plain = resp.options - 1;
        let pl = resp.at(plain, gt, gr);
        let mut rgb = [0.0f64; 3];
        for j in 0..resp.options {
            let c = resp.at(j, gt, gr);
            for ch in 0..3 {
                rgb[ch] += w_dead_spin[j] as f64 * c[ch] as f64;
            }
        }
        for ch in 0..3 {
            rgb[ch] = (1.0 - PLAIN_LEAK) * rgb[ch] + PLAIN_LEAK * pl[ch] as f64;
        }
        assert!(rgb[0] > rgb[1] && rgb[0] > rgb[2], "Picture SpinFill dead axis at spin_angle should be red: {rgb:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod frames_study {
    use super::*;
    use crate::holo::{codebook, design, lightfield, model3d, scene};
    use crate::preset::reference_preset;
    use crate::rng::SplitMix64;

    const GRID: usize = 256;
    const OBJ_Y_SCENE: f64 = 41.0;
    const OBJ_Y_DISC: f64 = -41.0;

    fn out_dir() -> String {
        let dir = std::env::var("HOLO_OUT").unwrap_or_else(|_| std::env::temp_dir().join("frames-study").to_string_lossy().into());
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sway_poses(opts: &Options, lamp_mm: V3, views: usize, half_span_mm: f64) -> Vec<(V3, V3)> {
        let denom = (views - 1).max(1) as f64;
        (0..views)
            .map(|i| eye_and_lamp(opts, lamp_mm, half_span_mm * (2.0 * i as f64 / denom - 1.0), 0.0))
            .collect()
    }

    fn sway_wide_poses(opts: &Options, lamp_mm: V3, views: usize) -> Vec<(V3, V3, usize)> {
        WIDE_MM
            .iter()
            .flat_map(|&h| [(-h, 0usize), (h, views - 1)])
            .map(|(head, rv)| {
                let (e, l) = eye_and_lamp(opts, lamp_mm, head, 0.0);
                (e, l, rv)
            })
            .collect()
    }

    fn tilt_poses(opts: &Options, lamp_mm: V3, views: usize, start_deg: f64, end_deg: f64) -> Vec<(V3, V3)> {
        let denom = (views - 1).max(1) as f64;
        (0..views)
            .map(|i| {
                let deg = start_deg + (end_deg - start_deg) * (i as f64 / denom);
                tilted_eye_and_lamp(opts, lamp_mm, deg.to_radians(), 0.0)
            })
            .collect()
    }

    fn tilt_wide_poses(opts: &Options, lamp_mm: V3, views: usize, start_deg: f64, end_deg: f64) -> Vec<(V3, V3, usize)> {
        let step = (end_deg - start_deg).signum();
        let mut out = Vec::new();
        for &d in &[3.0f64, 6.0, 10.0, 15.0] {
            let (e0, l0) = tilted_eye_and_lamp(opts, lamp_mm, (start_deg - step * d).to_radians(), 0.0);
            let (e1, l1) = tilted_eye_and_lamp(opts, lamp_mm, (end_deg + step * d).to_radians(), 0.0);
            if e0[2] > 5.0 && l0[2] > 5.0 {
                out.push((e0, l0, 0));
            }
            if e1[2] > 5.0 && l1[2] > 5.0 {
                out.push((e1, l1, views - 1));
            }
        }
        out
    }

    fn gt_stats(poses: &[(V3, V3)], x: f64, y: f64) -> (f64, f64, bool, f64) {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut min_lamp_z = f64::INFINITY;
        for &(eye, lamp) in poses {
            let (gt, _) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            lo = lo.min(gt);
            hi = hi.max(gt);
            min_lamp_z = min_lamp_z.min(lamp[2]).min(eye[2]);
        }
        let crosses_zero = lo < 0.0 && hi > 0.0;
        (lo, hi, crosses_zero, min_lamp_z)
    }

    fn svd_independent_views(poses: &[(V3, V3)], resp: &Responses, x: f64, y: f64) -> (usize, usize, Vec<f64>) {
        let rows = poses.len();
        let k = resp.options;
        let mut a = Vec::with_capacity(rows * k);
        for &(eye, lamp) in poses {
            let (gt, gr) = scene::g_at(&scene::Scene { light_mm: lamp, camera_mm: eye, ..Default::default() }, x, y);
            let mut row: Vec<f64> = (0..k).map(|j| lightfield::luma(resp.at(j, gt, gr))).collect();
            let mean = row.iter().sum::<f64>() / k as f64;
            for v in &mut row {
                *v = (*v - mean) * (1.0 - PLAIN_LEAK);
            }
            a.extend(row);
        }
        let sv = lightfield::singular_values(&a, rows, k);
        let rms: Vec<f64> = sv.iter().map(|s| s / (rows as f64).sqrt()).collect();
        let top = rms.first().copied().unwrap_or(0.0).max(1e-12);
        let n5 = rms.iter().filter(|&&s| s >= 0.05 * top).count();
        let n3 = rms.iter().filter(|&&s| s >= 0.03 * top).count();
        (n5, n3, rms)
    }

    /// Correlated target: builtin star at [0, 41, 0], scale 30 mm, spinning 180 deg around Y.
    fn make_star_targets(views: usize, grid: usize, preset: &DiscGeometryPreset, flat_bw: bool) -> Vec<Vec<f32>> {
        let samples: Vec<[f64; 16]> = (0..=64)
            .map(|i| {
                let rad = (i as f64 / 64.0 * 180.0).to_radians();
                let (s, c) = rad.sin_cos();
                [
                    c, 0.0, s, 0.0,
                    0.0, 1.0, 0.0, 0.0,
                    -s, 0.0, c, 0.0,
                    0.0, 0.0, 0.0, 1.0,
                ]
            })
            .collect();
        let style = if flat_bw {
            ink::Style { lines: 0.0, shading: 0.0, texture: 0.0 }
        } else {
            ink::Style::default()
        };
        let obj = SceneObject {
            id: "star".into(),
            path: model3d::BUILTIN_SAMPLE_PATH.into(),
            name: "star".into(),
            visible: true,
            position_mm: [0.0, OBJ_Y_SCENE, 0.0],
            rotation_deg: [0.0, 0.0, 0.0],
            scale_mm: [30.0; 3],
                        style,
            motion: model3d::Motion { preset: "spinY".into(), matrix: vec![], samples, vars: vec![] },
            mode: model3d::Mode::Transform,
            parallax: 2.0,
            tilt_deg: 0.0,
            colour: false,
            source_key: None,
        };
        let pos = Position {
            id: "0".into(),
            name: String::new(),
            phi_deg: 0.0,
            crops: vec![],
            neutral: None, spin: false,
            items: vec![],
        };
        let opts = Options { grid, ..Default::default() };
        position_targets_n(&pos, obj.mode, tilt_of(&obj), &[&obj], LAMP_MM, &opts, preset, views).unwrap()
    }

    /// Uncorrelated target A: `views` low-correlation 5x5 binary block glyphs in a 28x28 mm box at (0, -41).
    /// Every frame lights exactly 6 of 25 tiles; any two frames share <= 2 tiles (pairwise corr <= 0.123).
    fn make_uncorrelated_glyphs(views: usize, grid: usize, preset: &DiscGeometryPreset) -> Vec<Vec<f32>> {
        let mut rng = SplitMix64(0x1234_5678_9ABC_DEF0);
        let mut patterns: Vec<u32> = Vec::with_capacity(views);
        for max_overlap in [2u32, 3, 4] {
            let mut tries = 0usize;
            while patterns.len() < views && tries < 200_000 {
                tries += 1;
                let mut mask = 0u32;
                while mask.count_ones() < 6 {
                    let bit = (rng.next_u64() % 25) as u32;
                    mask |= 1u32 << bit;
                }
                if patterns.iter().all(|&p| (p & mask).count_ones() <= max_overlap) {
                    patterns.push(mask);
                }
            }
            if patterns.len() >= views {
                break;
            }
        }
        let ro = preset.outer_radius_mm;
        let half = 14.0f64;
        patterns
            .iter()
            .map(|&mask| {
                let mut img = vec![0.0f32; grid * grid];
                for cy in 0..grid {
                    let y = ((cy as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * ro;
                    let ty = (y - (OBJ_Y_DISC - half)) / (2.0 * half);
                    if !(0.0..1.0).contains(&ty) {
                        continue;
                    }
                    let gy = (ty * 5.0).floor() as usize;
                    for cx in 0..grid {
                        let x = ((cx as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * ro;
                        let tx = (x + half) / (2.0 * half);
                        if !(0.0..1.0).contains(&tx) {
                            continue;
                        }
                        let gx = (tx * 5.0).floor() as usize;
                        let bit = (gy.min(4) * 5 + gx.min(4)) as u32;
                        if (mask >> bit) & 1 != 0 {
                            let m = model3d::radial_mask(x, y, preset.inner_radius_mm, ro) as f32;
                            img[cy * grid + cx] = m;
                        }
                    }
                }
                img
            })
            .collect()
    }

    /// 24 recognizable bold 7x7 shapes & digits/letters, ordered so neighbours are dissimilar.
    const SHAPES_7X7: [&[&str; 7]; 24] = [
        // 0: big '+'
        &["..###..", "..###..", "#######", "#######", "#######", "..###..", "..###.."],
        // 1: '0' / hollow box
        &["#######", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", "#######"],
        // 2: '1'
        &["...##..", "..###..", ".####..", "...##..", "...##..", "...##..", ".######"],
        // 3: 'X'
        &["##...##", ".##.##.", "..###..", "...#...", "..###..", ".##.##.", "##...##"],
        // 4: top-left / bottom-right blocks
        &["####...", "####...", "####...", ".......", "...####", "...####", "...####"],
        // 5: '2'
        &[".#####.", "##...##", ".....##", "..####.", ".##....", "##.....", "#######"],
        // 6: vertical bars
        &["##...##", "##...##", "##...##", "##...##", "##...##", "##...##", "##...##"],
        // 7: '3'
        &[".#####.", ".....##", ".....##", "..####.", ".....##", ".....##", ".#####."],
        // 8: up triangle
        &["...#...", "..###..", "..###..", ".#####.", ".#####.", "#######", "#######"],
        // 9: '4'
        &["##...##", "##...##", "##...##", "#######", ".....##", ".....##", ".....##"],
        // 10: horizontal bars
        &["#######", "#######", ".......", ".......", ".......", "#######", "#######"],
        // 11: '7'
        &["#######", ".....##", "....##.", "...##..", "..##...", "..##...", "..##..."],
        // 12: diamond
        &["...#...", "..###..", ".#####.", "#######", ".#####.", "..###..", "...#..."],
        // 13: 'L'
        &["##.....", "##.....", "##.....", "##.....", "##.....", "#######", "#######"],
        // 14: bottom-left / top-right blocks
        &["...####", "...####", "...####", ".......", "####...", "####...", "####..."],
        // 15: 'T'
        &["#######", "#######", "..###..", "..###..", "..###..", "..###..", "..###.."],
        // 16: down triangle
        &["#######", "#######", ".#####.", ".#####.", "..###..", "..###..", "...#..."],
        // 17: 'A'
        &["..###..", ".##.##.", "##...##", "#######", "##...##", "##...##", "##...##"],
        // 18: 4 corners
        &["##...##", "##...##", ".......", ".......", ".......", "##...##", "##...##"],
        // 19: 'Z'
        &["#######", "....##.", "...##..", "..##...", ".##....", "##.....", "#######"],
        // 20: center square
        &[".......", ".#####.", ".#####.", ".#####.", ".#####.", ".#####.", "......."],
        // 21: 'U'
        &["##...##", "##...##", "##...##", "##...##", "##...##", "##...##", ".#####."],
        // 22: diagonal slash
        &[".....##", "....###", "...###.", "..###..", ".###...", "###....", "##....."],
        // 23: 'H'
        &["##...##", "##...##", "##...##", "#######", "##...##", "##...##", "##...##"],
    ];

    fn make_shapes_digits(views: usize, grid: usize, preset: &DiscGeometryPreset) -> Vec<Vec<f32>> {
        let ro = preset.outer_radius_mm;
        let half = 14.0f64;
        (0..views)
            .map(|k| {
                let pat = SHAPES_7X7[k % SHAPES_7X7.len()];
                let mut img = vec![0.0f32; grid * grid];
                for cy in 0..grid {
                    let y = ((cy as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * ro;
                    let ty = (y - (OBJ_Y_DISC - half)) / (2.0 * half);
                    if !(0.0..1.0).contains(&ty) {
                        continue;
                    }
                    let gy = ((ty * 7.0).floor() as usize).min(6);
                    let row = pat[gy].as_bytes();
                    for cx in 0..grid {
                        let x = ((cx as f64 + 0.5) / grid as f64 - 0.5) * 2.0 * ro;
                        let tx = (x + half) / (2.0 * half);
                        if !(0.0..1.0).contains(&tx) {
                            continue;
                        }
                        let gx = ((tx * 7.0).floor() as usize).min(6);
                        if row[gx] == b'#' {
                            let m = model3d::radial_mask(x, y, preset.inner_radius_mm, ro) as f32;
                            img[cy * grid + cx] = m;
                        }
                    }
                }
                img
            })
            .collect()
    }

    fn make_flipbook(keyframes: &[Vec<f32>], views: usize) -> Vec<Vec<f32>> {
        let m = keyframes.len();
        (0..views).map(|v| keyframes[(v * m) / views].clone()).collect()
    }

    fn patch_to_solved(patch: &Patch, grid: usize, cb: &Codebook, resp: &Responses, bg_override: Option<usize>) -> Solved {
        let k = resp.options;
        let plain = k - 1;
        let bg = bg_override
            .or_else(|| design::background_entry(cb))
            .unwrap_or_else(|| {
                (0..plain)
                    .min_by(|&a, &b| {
                        let ea: f64 = resp.rgb[a].iter().map(|&p| lightfield::luma(p).powi(2)).sum();
                        let eb: f64 = resp.rgb[b].iter().map(|&p| lightfield::luma(p).powi(2)).sum();
                        ea.total_cmp(&eb)
                    })
                    .unwrap_or(0)
            });
        let mut weights = vec![0.0f32; grid * grid * k];
        for cell in weights.chunks_exact_mut(k) {
            cell[bg] = 1.0;
        }
        for (j, &c) in patch.cells.iter().enumerate() {
            let c = c as usize;
            weights[c * k..(c + 1) * k].copy_from_slice(&patch.weights[j * k..(j + 1) * k]);
        }
        Solved { grid, options: k, weights, error: 0.0 }
    }

    fn pearson(a: &[f64], b: &[f32], region: &[usize]) -> f64 {
        let n = region.len() as f64;
        if n < 2.0 {
            return 0.0;
        }
        let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for &c in region {
            let (x, y) = (a[c], b[c] as f64);
            sa += x;
            sb += y;
            saa += x * x;
            sbb += y * y;
            sab += x * y;
        }
        let va = (saa - sa * sa / n).max(0.0);
        let vb = (sbb - sb * sb / n).max(0.0);
        let denom = (va * vb).sqrt();
        if denom < 1e-12 {
            0.0
        } else {
            (sab - sa * sb / n) / denom
        }
    }

    #[derive(Clone, Debug)]
    struct Metrics {
        mean_own: f64,
        mean_ghost: f64,
        mean_contrast: f64,
        distinct: usize,
        total: usize,
        gt_lo: f64,
        gt_hi: f64,
        crosses_zero: bool,
        max_bg_luma: f64,
    }

    fn eval_and_save(
        name: &str,
        solved: &Solved,
        resp: &Responses,
        preset: &DiscGeometryPreset,
        poses: &[(V3, V3)],
        targets: &[Vec<f32>],
        save_png: Option<&str>,
    ) -> Metrics {
        let views = poses.len();
        let grid = solved.grid;
        let region: Vec<usize> = (0..grid * grid).filter(|&c| targets.iter().any(|t| t[c] > LIT)).collect();
        let (gt_lo, gt_hi, crosses_zero, _) = gt_stats(poses, 0.0, OBJ_Y_DISC);

        // Background cell sample just outside the object at (18, -41) mm (never lit).
        let ro = preset.outer_radius_mm;
        let bg_cx = (((18.0 / (2.0 * ro) + 0.5) * grid as f64) as usize).min(grid - 1);
        let bg_cy = (((OBJ_Y_DISC / (2.0 * ro) + 0.5) * grid as f64) as usize).min(grid - 1);
        let bg_idx = bg_cy * grid + bg_cx;

        let renders: Vec<Vec<[f32; 3]>> = poses
            .iter()
            .map(|&(eye, lamp)| lightfield::render_float(solved, resp, preset, eye, lamp, grid, true))
            .collect();

        let mut own_sum = 0.0;
        let mut ghost_sum = 0.0;
        let mut contrast_sum = 0.0;
        let mut contrast_cnt = 0usize;
        let mut distinct = 0usize;
        let mut max_bg_luma = 0.0f64;

        for k in 0..views {
            let lum: Vec<f64> = renders[k].iter().map(|&p| lightfield::luma(p)).collect();
            max_bg_luma = max_bg_luma.max(lum[bg_idx]);
            let own = pearson(&lum, &targets[k], &region);
            let mut ghost = f64::NEG_INFINITY;
            for j in 0..views {
                if j.abs_diff(k) >= 3 {
                    ghost = ghost.max(pearson(&lum, &targets[j], &region));
                }
            }
            if !ghost.is_finite() {
                ghost = 0.0;
            }
            own_sum += own;
            ghost_sum += ghost;
            if own >= ghost + 0.1 {
                distinct += 1;
            }

            let (mut lit_s, mut lit_n, mut dark_s, mut dark_n) = (0.0, 0usize, 0.0, 0usize);
            for &c in &region {
                if targets[k][c] > 0.1 {
                    lit_s += lum[c];
                    lit_n += 1;
                } else {
                    dark_s += lum[c];
                    dark_n += 1;
                }
            }
            if lit_n > 0 && dark_n > 0 {
                let c_ratio = (lit_s / lit_n as f64) / (dark_s / dark_n as f64).max(1e-6);
                contrast_sum += c_ratio;
                contrast_cnt += 1;
            }
        }

        if let Some(filename) = save_png {
            let n_samp = views.min(10);
            let crop = 96usize;
            let cx0 = (grid / 2).saturating_sub(crop / 2);
            let cy_center = ((OBJ_Y_DISC / (2.0 * ro) + 0.5) * grid as f64).round() as usize;
            let cy0 = cy_center.saturating_sub(crop / 2).min(grid - crop);
            let gap = 4usize;
            let mut img = image::RgbImage::from_pixel((n_samp * crop) as u32, (crop * 2 + gap) as u32, image::Rgb([40, 40, 40]));
            let enc = |v: f64| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
            for s in 0..n_samp {
                let k = if n_samp <= 1 { 0 } else { (s * (views - 1) + (n_samp - 1) / 2) / (n_samp - 1) };
                for y in 0..crop {
                    for x in 0..crop {
                        let idx = (cy0 + y) * grid + (cx0 + x);
                        let tv = enc(targets[k][idx] as f64);
                        img.put_pixel((s * crop + x) as u32, y as u32, image::Rgb([tv, tv, tv]));
                        let rv = renders[k][idx];
                        // Fixed gain 1.5 so brightness & contrast stay comparable across configs.
                        let rgb = [enc(rv[0] as f64 * 1.5), enc(rv[1] as f64 * 1.5), enc(rv[2] as f64 * 1.5)];
                        img.put_pixel((s * crop + x) as u32, (crop + gap + y) as u32, image::Rgb(rgb));
                    }
                }
            }
            let path = format!("{}/{filename}", out_dir());
            img.save(&path).unwrap();
            eprintln!("  saved contact sheet: {path}");
        }

        let m = Metrics {
            mean_own: own_sum / views as f64,
            mean_ghost: ghost_sum / views as f64,
            mean_contrast: if contrast_cnt > 0 { contrast_sum / contrast_cnt as f64 } else { 0.0 },
            distinct,
            total: views,
            gt_lo,
            gt_hi,
            crosses_zero,
            max_bg_luma,
        };
        println!(
            "{name:<48} | gt [{:+.2},{:+.2}]{} | own {:+.3} | ghost {:+.3} | ctr {:5.2}x | distinct {:2}/{:2} | bg_max {:.3}",
            m.gt_lo,
            m.gt_hi,
            if m.crosses_zero { "X" } else { " " },
            m.mean_own,
            m.mean_ghost,
            m.mean_contrast,
            m.distinct,
            m.total,
            m.max_bg_luma,
        );
        m
    }

    fn ideal_metrics(name: &str, targets: &[Vec<f32>]) {
        let views = targets.len();
        let grid = (targets[0].len() as f64).sqrt() as usize;
        let region: Vec<usize> = (0..grid * grid).filter(|&c| targets.iter().any(|t| t[c] > LIT)).collect();
        let (mut ghost_sum, mut distinct) = (0.0, 0usize);
        for k in 0..views {
            let lum: Vec<f64> = targets[k].iter().map(|&v| v as f64).collect();
            let own = pearson(&lum, &targets[k], &region);
            let mut ghost = f64::NEG_INFINITY;
            for j in 0..views {
                if j.abs_diff(k) >= 3 {
                    ghost = ghost.max(pearson(&lum, &targets[j], &region));
                }
            }
            ghost_sum += ghost;
            if own >= ghost + 0.1 {
                distinct += 1;
            }
        }
        println!("IDEAL TARGET {name:<35} | region {:5} cells | own +1.000 | tgt_ghost {:+.3} | ideal_distinct {:2}/{:2}", region.len(), ghost_sum / views as f64, distinct, views);
    }

    /// Diagnostic: inspect codebook spectral coverage, g_t sweeps, SVD independent views, and ideal target bounds.
    #[test]
    #[ignore]
    fn exp0_physics_probe() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        println!("=== Codebook entries ({} + 1 plain = {}) ===", cb.entries.len(), resp.options);
        for (j, e) in cb.entries.iter().enumerate() {
            let (mut pk_y, mut pk_gt) = (0.0f64, 0.0f64);
            let mut ys = Vec::new();
            for it in 0..200 {
                let gt = it as f64 / 199.0 * 1.5;
                let y = lightfield::luma(resp.at(j, gt, 0.0));
                ys.push((gt, y));
                if y > pk_y {
                    pk_y = y;
                    pk_gt = gt;
                }
            }
            let half = 0.5 * pk_y;
            let lo = ys.iter().find(|&&(_, y)| y >= half).map(|&(g, _)| g).unwrap_or(0.0);
            let hi = ys.iter().rev().find(|&&(_, y)| y >= half).map(|&(g, _)| g).unwrap_or(0.0);
            println!("  opt {:2} | f0={:.3} pur={:.2} | pk_gt={:.3} pk_Y={:.2} | FWHM [{:.3}..{:.3}] (w={:.3})", j, e.f0, e.purity, pk_gt, pk_y, lo, hi, hi - lo);
        }
        let plain = resp.options - 1;
        let pl_025 = lightfield::luma(resp.at(plain, 0.25, 0.0));
        let pl_050 = lightfield::luma(resp.at(plain, 0.50, 0.0));
        let pl_075 = lightfield::luma(resp.at(plain, 0.75, 0.0));
        let pl_100 = lightfield::luma(resp.at(plain, 1.00, 0.0));
        println!("  plain  | Y(0.25)={pl_025:.3} Y(0.50)={pl_050:.3} Y(0.75)={pl_075:.3} Y(1.00)={pl_100:.3}");

        println!("\n=== Sweep g_t ranges & SVD independent views at (0,-41) [12 o'clock] and (0,+41) [6 o'clock] ===");
        let opts = Options { grid: GRID, ..Default::default() };
        let configs: Vec<(&str, Vec<(V3, V3)>)> = vec![
            ("sway +-40mm lamp [150,0,400]", sway_poses(&opts, LAMP_MM, 40, 40.0)),
            ("tilt +-5  lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -5.0, 5.0)),
            ("tilt +-10 lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -10.0, 10.0)),
            ("tilt +-20 lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -20.0, 20.0)),
            ("tilt +-30 lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -30.0, 30.0)),
            ("tilt +-10 lamp [220,0,400]", tilt_poses(&opts, [220.0, 0.0, 400.0], 40, -10.0, 10.0)),
            ("tilt +-10 lamp [250,0,400]", tilt_poses(&opts, [250.0, 0.0, 400.0], 40, -10.0, 10.0)),
            ("tilt +-15 lamp [320,0,400]", tilt_poses(&opts, [320.0, 0.0, 400.0], 40, -15.0, 15.0)),
            ("tilt +-20 lamp [380,0,380]", tilt_poses(&opts, [380.0, 0.0, 380.0], 40, -20.0, 20.0)),
            ("tilt +-20 lamp [420,0,350]", tilt_poses(&opts, [420.0, 0.0, 350.0], 40, -20.0, 20.0)),
            ("tilt +-30 lamp [550,0,350]", tilt_poses(&opts, [550.0, 0.0, 350.0], 40, -30.0, 30.0)),
            ("tilt 0->30  lamp [0,0,400]", tilt_poses(&opts, [0.0, 0.0, 400.0], 40, 0.0, 30.0)),
            ("tilt 5->30  lamp [0,0,400]", tilt_poses(&opts, [0.0, 0.0, 400.0], 40, 5.0, 30.0)),
            ("tilt 6->24  lamp [0,0,400]", tilt_poses(&opts, [0.0, 0.0, 400.0], 40, 6.0, 24.0)),
            ("tilt 6->35  lamp [0,0,400]", tilt_poses(&opts, [0.0, 0.0, 400.0], 40, 6.0, 35.0)),
            ("tilt -25->+5 lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -25.0, 5.0)),
            ("tilt -30->0  lamp [150,0,400]", tilt_poses(&opts, LAMP_MM, 40, -30.0, 0.0)),
        ];
        for (label, poses) in &configs {
            let (lo12, hi12, x12, minz) = gt_stats(poses, 0.0, -41.0);
            let (lo6, hi6, x6, _) = gt_stats(poses, 0.0, 41.0);
            let (n5, n3, _) = svd_independent_views(poses, resp, 0.0, -41.0);
            println!(
                "  {label:<32} | 12h [{lo12:+.2},{hi12:+.2}]{} | 6h [{lo6:+.2},{hi6:+.2}]{} | minZ={minz:5.0} | SVD n5={n5:2} n3={n3:2}",
                if x12 { "X" } else { " " },
                if x6 { "X" } else { " " },
            );
        }

        println!("\n=== Ideal target self-similarity ===");
        ideal_metrics("star-ink 24v", &make_star_targets(24, GRID, &preset, false));
        ideal_metrics("star-flat 24v", &make_star_targets(24, GRID, &preset, true));
        ideal_metrics("star-ink 40v", &make_star_targets(40, GRID, &preset, false));
        ideal_metrics("star-ink 60v", &make_star_targets(60, GRID, &preset, false));
        ideal_metrics("glyphs 24v", &make_uncorrelated_glyphs(24, GRID, &preset));
        ideal_metrics("glyphs 40v", &make_uncorrelated_glyphs(40, GRID, &preset));
        ideal_metrics("glyphs 60v", &make_uncorrelated_glyphs(60, GRID, &preset));
        ideal_metrics("shapes/digits 24v", &make_shapes_digits(24, GRID, &preset));
    }

    /// Experiments 1, 2, 3 (and wide=0 on sway): baseline vs BLEND off vs chroma 0 vs combined on sway.
    #[test]
    #[ignore]
    fn exp1_to_3_ablation() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        let base_opts = Options { grid: GRID, chroma_weight: 1.0, exposure: 0.6, wide: 0.3, ..Default::default() };
        let poses = sway_poses(&base_opts, LAMP_MM, 24, HEAD_HALF_SPAN_MM);
        let wide_p = sway_wide_poses(&base_opts, LAMP_MM, 24);

        let datasets: Vec<(&str, Vec<Vec<f32>>)> = vec![
            ("star", make_star_targets(24, GRID, &preset, false)),
            ("glyphs", make_uncorrelated_glyphs(24, GRID, &preset)),
            ("shapes", make_shapes_digits(24, GRID, &preset)),
        ];

        println!("=== Experiments 1-3: Single-factor ablation on baseline sway (+-40mm, 24v) ===");
        for (dname, targets) in &datasets {
            println!("\n--- Dataset: {dname} ---");
            let runs: Vec<(&str, bool, f64, f64, Option<String>)> = vec![
                ("1. baseline (BLEND=on, chr=1, wide=0.3)", true, 1.0, 0.3, Some(format!("exp1_baseline_{dname}.png"))),
                ("2. BLEND=off (chr=1, wide=0.3)", false, 1.0, 0.3, Some(format!("exp2_noblend_{dname}.png"))),
                ("3a. chr=0 (BLEND=on, wide=0.3)", true, 0.0, 0.3, None),
                ("3b. BLEND=off + chr=0 (wide=0.3)", false, 0.0, 0.3, Some(format!("exp3_noblend_chr0_{dname}.png"))),
                ("3c. BLEND=off + chr=0 + wide=0", false, 0.0, 0.0, None),
            ];
            for (label, blend, chroma, wide, png) in runs {
                let opts = Options { chroma_weight: chroma, wide, ..base_opts.clone() };
                let wp = if wide > 0.0 { &wide_p[..] } else { &[] };
                let patch = solve_patch(&poses, wp, targets, blend, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                eval_and_save(label, &solved, resp, &preset, &poses, targets, png.as_deref());
            }
        }
    }

    /// Experiment 4: Viewing motion = disc tilt (symmetric & one-sided) across lamp positions.
    #[test]
    #[ignore]
    fn exp4_tilt_and_lamp() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        let opts_clean = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };
        let opts_base = Options { grid: GRID, chroma_weight: 1.0, exposure: 0.6, wide: 0.3, ..Default::default() };

        let datasets: Vec<(&str, Vec<Vec<f32>>)> = vec![
            ("star", make_star_targets(24, GRID, &preset, false)),
            ("glyphs", make_uncorrelated_glyphs(24, GRID, &preset)),
            ("shapes", make_shapes_digits(24, GRID, &preset)),
        ];

        // (label, start_deg, end_deg, lamp, blend, opts, png_tag)
        let configs: Vec<(&str, f64, f64, V3, bool, &Options, Option<&str>)> = vec![
            // Isolated tilt with baseline settings (BLEND=on, chr=1, wide=0.3)
            ("4a. tilt +-10 base-opts lamp[150,0,400]", -10.0, 10.0, LAMP_MM, true, &opts_base, None),
            ("4b. tilt +-20 base-opts lamp[420,0,350]", -20.0, 20.0, [420.0, 0.0, 350.0], true, &opts_base, None),
            // Symmetric tilt with default lamp [150,0,400] (clean: BLEND=off, chr=0, wide=0)
            ("4c. tilt +-5  lamp[150,0,400]", -5.0, 5.0, LAMP_MM, false, &opts_clean, None),
            ("4d. tilt +-10 lamp[150,0,400]", -10.0, 10.0, LAMP_MM, false, &opts_clean, Some("exp4_tilt10_lamp150")),
            ("4e. tilt +-20 lamp[150,0,400] (crosses 0)", -20.0, 20.0, LAMP_MM, false, &opts_clean, Some("exp4_tilt20_lamp150_cross0")),
            ("4f. tilt +-30 lamp[150,0,400] (crosses 0)", -30.0, 30.0, LAMP_MM, false, &opts_clean, None),
            // Symmetric tilt with offset lamps keeping g_t > 0
            ("4g. tilt +-10 lamp[220,0,400]", -10.0, 10.0, [220.0, 0.0, 400.0], false, &opts_clean, Some("exp4_tilt10_lamp220")),
            ("4h. tilt +-10 lamp[250,0,400]", -10.0, 10.0, [250.0, 0.0, 400.0], false, &opts_clean, None),
            ("4i. tilt +-15 lamp[320,0,400]", -15.0, 15.0, [320.0, 0.0, 400.0], false, &opts_clean, Some("exp4_tilt15_lamp320")),
            ("4j. tilt +-20 lamp[380,0,380]", -20.0, 20.0, [380.0, 0.0, 380.0], false, &opts_clean, None),
            ("4k. tilt +-20 lamp[420,0,350]", -20.0, 20.0, [420.0, 0.0, 350.0], false, &opts_clean, Some("exp4_tilt20_lamp420")),
            ("4l. tilt +-30 lamp[550,0,350]", -30.0, 30.0, [550.0, 0.0, 350.0], false, &opts_clean, Some("exp4_tilt30_lamp550")),
            // One-sided sweeps
            ("4m. tilt 0->30  lamp[0,0,400]", 0.0, 30.0, [0.0, 0.0, 400.0], false, &opts_clean, Some("exp4_tilt0_30_lamp0")),
            ("4n. tilt 5->30  lamp[0,0,400]", 5.0, 30.0, [0.0, 0.0, 400.0], false, &opts_clean, Some("exp4_tilt5_30_lamp0")),
            ("4o. tilt 6->24  lamp[0,0,400]", 6.0, 24.0, [0.0, 0.0, 400.0], false, &opts_clean, Some("exp4_tilt6_24_lamp0")),
            ("4p. tilt 6->35  lamp[0,0,400]", 6.0, 35.0, [0.0, 0.0, 400.0], false, &opts_clean, None),
            ("4q. tilt -25->+5 lamp[150,0,400]", -25.0, 5.0, LAMP_MM, false, &opts_clean, None),
            ("4r. tilt -30->0  lamp[150,0,400]", -30.0, 0.0, LAMP_MM, false, &opts_clean, None),
        ];

        println!("=== Experiment 4: Disc tilt + lamp positions (24 views, grid 256) ===");
        for (dname, targets) in &datasets {
            println!("\n--- Dataset: {dname} ---");
            for &(label, s_deg, e_deg, lamp, blend, opts, png_tag) in &configs {
                let poses = tilt_poses(opts, lamp, 24, s_deg, e_deg);
                let wp = if opts.wide > 0.0 { sway_wide_poses(opts, lamp, 24) } else { vec![] };
                let patch = solve_patch(&poses, &wp, targets, blend, opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                let png = png_tag.map(|t| format!("{t}_{dname}.png"));
                eval_and_save(label, &solved, resp, &preset, &poses, targets, png.as_deref());
            }
        }
    }

    /// Experiment 5: Number of views 24 vs 40 vs 60 (continuous star, N-distinct glyphs, and M-keyframe flipbook).
    #[test]
    #[ignore]
    fn exp5_views() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };

        // Test on two top one-sided & symmetric tilt motions covering the full usable g_t band:
        // (A) 6°->24° overhead lamp [0,0,400] (g_t ~ [0.21, 0.81])
        // (B) ±15° lamp [320,0,400] (g_t ~ [0.14, 1.04])
        // (C) ±20° lamp [420,0,350] (g_t ~ [0.18, 1.24])
        let motions: Vec<(&str, f64, f64, V3)> = vec![
            ("tilt6_24_lamp0", 6.0, 24.0, [0.0, 0.0, 400.0]),
            ("tilt15_lamp320", -15.0, 15.0, [320.0, 0.0, 400.0]),
            ("tilt20_lamp420", -20.0, 20.0, [420.0, 0.0, 350.0]),
        ];

        println!("=== Experiment 5: View count 24 vs 40 vs 60 ===");
        for (mname, s_deg, e_deg, lamp) in &motions {
            println!("\n--- Motion: {mname} ({s_deg}..{e_deg} deg, lamp {lamp:?}) ---");
            for &views in &[24usize, 40, 60] {
                let poses = tilt_poses(&opts, *lamp, views, *s_deg, *e_deg);
                let star_t = make_star_targets(views, GRID, &preset, false);
                let patch = solve_patch(&poses, &[], &star_t, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                let png = if *mname == "tilt15_lamp320" { Some(format!("exp5_{mname}_{views}v_star.png")) } else { None };
                eval_and_save(&format!("star   {views:2}v ({mname})"), &solved, resp, &preset, &poses, &star_t, png.as_deref());

                let glyphs_t = make_uncorrelated_glyphs(views, GRID, &preset);
                let patch = solve_patch(&poses, &[], &glyphs_t, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                let png = if *mname == "tilt15_lamp320" { Some(format!("exp5_{mname}_{views}v_glyphs.png")) } else { None };
                eval_and_save(&format!("glyphs {views:2}v ({mname})"), &solved, resp, &preset, &poses, &glyphs_t, png.as_deref());
            }
        }

        // Flipbook capacity test: M distinct bold shapes/glyphs mapped onto views = 24, 40, 60
        // Evaluate at the M keyframe centers (one pose per keyframe) to see how many discrete frames are cleanly separable!
        println!("\n--- Flipbook capacity: M discrete keyframes (glyphs) on tilt 6->30 lamp [0,0,400] ---");
        let keyframes_all = make_uncorrelated_glyphs(24, GRID, &preset);
        for &m in &[6usize, 8, 10, 12, 16, 20, 24] {
            let kf = &keyframes_all[..m];
            for &views in &[m, 40, 60] {
                if views < m {
                    continue;
                }
                let poses = tilt_poses(&opts, [0.0, 0.0, 400.0], views, 6.0, 30.0);
                let targets = make_flipbook(kf, views);
                let patch = solve_patch(&poses, &[], &targets, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                // Evaluate at the M keyframe centre poses, with |j-k| >= 1 (adjacent frames must be distinct!).
                let kf_poses: Vec<(V3, V3)> = (0..m)
                    .map(|k| {
                        let deg = 6.0 + (30.0 - 6.0) * ((k as f64 + 0.5) / m as f64);
                        tilted_eye_and_lamp(&opts, [0.0, 0.0, 400.0], deg.to_radians(), 0.0)
                    })
                    .collect();
                let region: Vec<usize> = (0..GRID * GRID).filter(|&c| kf.iter().any(|t| t[c] > LIT)).collect();
                let (mut own_s, mut gh_adj_s, mut gh_3_s, mut ctr_s, mut dist_adj, mut dist_3) = (0.0, 0.0, 0.0, 0.0, 0usize, 0usize);
                for k in 0..m {
                    let px = lightfield::render_float(&solved, resp, &preset, kf_poses[k].0, kf_poses[k].1, GRID, true);
                    let lum: Vec<f64> = px.iter().map(|&p| lightfield::luma(p)).collect();
                    let own = pearson(&lum, &kf[k], &region);
                    let gh_adj = (0..m).filter(|&j| j != k).map(|j| pearson(&lum, &kf[j], &region)).fold(f64::NEG_INFINITY, f64::max);
                    let gh_3 = (0..m).filter(|&j| j.abs_diff(k) >= 3).map(|j| pearson(&lum, &kf[j], &region)).fold(f64::NEG_INFINITY, f64::max);
                    own_s += own;
                    gh_adj_s += gh_adj;
                    if gh_3.is_finite() { gh_3_s += gh_3; }
                    if own >= gh_adj + 0.1 { dist_adj += 1; }
                    if !gh_3.is_finite() || own >= gh_3 + 0.1 { dist_3 += 1; }
                    let (mut ls, mut ln, mut ds, mut dn) = (0.0, 0, 0.0, 0);
                    for &c in &region {
                        if kf[k][c] > 0.1 { ls += lum[c]; ln += 1; } else { ds += lum[c]; dn += 1; }
                    }
                    ctr_s += (ls / ln as f64) / (ds / dn as f64).max(1e-6);
                }
                println!(
                    "  flipbook M={m:2} solved@{views:2}v | own {:+.3} | max_other(j!=k) {:+.3} (dist {:2}/{:2}) | ghost(|j-k|>=3) {:+.3} (dist {:2}/{:2}) | ctr {:4.2}x",
                    own_s / m as f64,
                    gh_adj_s / m as f64,
                    dist_adj,
                    m,
                    gh_3_s / m as f64,
                    dist_3,
                    m,
                    ctr_s / m as f64,
                );
            }
        }
    }

    /// Build a custom codebook and compute its Responses normalized to the EXACT same physical
    /// luminance peak as `shared_codebook(bit_um)` (by prepending the swatch codebook as reference
    /// entries, then slicing them off when `keep_swatch` is false).
    fn build_range_codebook(
        n: usize,
        f_low: f64,
        f_high: f64,
        bit_um: f64,
        iters: usize,
        seed: u64,
        keep_swatch: bool,
        with_periodic: bool,
    ) -> (Codebook, Responses) {
        let swatch = design::swatch_codebook(bit_um);
        let n_swatch = swatch.entries.len();
        let centres: Vec<f64> = (0..n)
            .map(|k| f_low * (f_high / f_low).powf(k as f64 / (n - 1).max(1) as f64))
            .collect();
        let sa_entries: Vec<codebook::Entry> = centres
            .into_par_iter()
            .enumerate()
            .map(|(k, f0)| codebook::search(f0, bit_um, iters, seed ^ (k as u64).wrapping_mul(0x9E37_79B9)))
            .collect();
        let mut all_entries = swatch.entries.clone();
        all_entries.extend(sa_entries);
        if with_periodic {
            all_entries.extend(codebook::periodic_entries(bit_um));
        }
        let full_cb = Codebook { bit_um, entries: all_entries };
        let full_resp = design::responses_with_ref_peak(&full_cb, n_swatch, bit_um, design::DEFAULT_SOURCE_BLUR, design::DEFAULT_SIGMA_R);
        if keep_swatch {
            return (full_cb, full_resp);
        }
        // Strip the reference swatch entries while keeping identical luminance normalization + plain last.
        let entries = full_cb.entries[n_swatch..].to_vec();
        let rgb = full_resp.rgb[n_swatch..].to_vec();
        let options = rgb.len();
        (
            Codebook { bit_um, entries },
            Responses { options, gt_bins: full_resp.gt_bins, gr_bins: full_resp.gr_bins, rgb },
        )
    }

    /// Experiment 6: Codebook size & frequency range (all normalized to the identical swatch luminance scale).
    #[test]
    #[ignore]
    fn exp6_codebook() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let opts = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };
        let poses = tilt_poses(&opts, [0.0, 0.0, 400.0], 24, 6.5, 22.5);
        let poses_sym = tilt_poses(&opts, [225.0, 0.0, 400.0], 24, -8.5, 8.5);

        let t0 = std::time::Instant::now();
        let per_only = build_range_codebook(0, 0.42, 1.25, 0.1333, 0, 0, false, true);
        let sa24 = build_range_codebook(24, 0.42, 1.25, 0.1333, 15_000, 0x5EED_0024, false, false);
        let sa24_ext = build_range_codebook(24, 0.42, 1.25, 0.1333, 15_000, 0x5EED_0024, false, true);
        let sa36 = build_range_codebook(36, 0.42, 1.25, 0.1333, 15_000, 0x5EED_0036, false, false);
        let sa36_ext = build_range_codebook(36, 0.42, 1.25, 0.1333, 15_000, 0x5EED_0036, false, true);
        let wide36_ext = build_range_codebook(36, 0.25, 1.60, 0.1333, 15_000, 0x5EED_0099, false, true);
        println!("Built custom codebooks (15k SA iters, matched scale) in {:?}", t0.elapsed());

        let books: Vec<(&str, &Codebook, &Responses)> = vec![
            ("shared (12 SA 0.42..1.12 + 15 per = 28)", &shared.0, &shared.1),
            ("periodic-only (15 per = 16)", &per_only.0, &per_only.1),
            ("SA-24 (0.42..1.25 = 25)", &sa24.0, &sa24.1),
            ("SA-24 + 15 per (40)", &sa24_ext.0, &sa24_ext.1),
            ("SA-36 (0.42..1.25 = 37)", &sa36.0, &sa36.1),
            ("SA-36 + 15 per (52)", &sa36_ext.0, &sa36_ext.1),
            ("SA-36 wide (0.25..1.60) + 15 per (52)", &wide36_ext.0, &wide36_ext.1),
        ];

        for (bname, cb, resp) in &books {
            let avg_pur = cb.entries.iter().map(|e| e.purity).sum::<f64>() / cb.entries.len() as f64;
            let (n5, n3, _) = svd_independent_views(&poses, resp, 0.0, OBJ_Y_DISC);
            println!("  codebook {bname:<42} | avg_purity={avg_pur:.3} | SVD n5={n5:2} n3={n3:2}");
        }

        let datasets: Vec<(&str, Vec<Vec<f32>>)> = vec![
            ("star", make_star_targets(24, GRID, &preset, false)),
            ("glyphs", make_uncorrelated_glyphs(24, GRID, &preset)),
        ];

        println!("\n=== Experiment 6: Codebook comparison on tilt 6.5->22.5 lamp [0,0,400] (24v, matched scale) ===");
        for (dname, targets) in &datasets {
            println!("\n--- Dataset: {dname} ---");
            for (bname, cb, resp) in &books {
                let patch = solve_patch(&poses, &[], targets, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                let png = if bname.starts_with("SA-36 +") || bname.starts_with("SA-36 wide") {
                    Some(format!("exp6_{}_{dname}.png", if bname.contains("wide") { "wide36" } else { "sa36ext" }))
                } else {
                    None
                };
                eval_and_save(bname, &solved, resp, &preset, &poses, targets, png.as_deref());
            }
        }

        println!("\n=== Experiment 6b: Codebook comparison on symmetric tilt +-8.5 lamp [225,0,400] (24v, glyphs) ===");
        let glyphs = &datasets[1].1;
        for (bname, cb, resp) in &books {
            let patch = solve_patch(&poses_sym, &[], glyphs, false, &opts, resp, &preset);
            let solved = patch_to_solved(&patch, GRID, cb, resp, None);
            eval_and_save(bname, &solved, resp, &preset, &poses_sym, glyphs, None);
        }
    }

    /// Experiment 7: wide 0 vs 0.3, exposure 0.4/0.6/0.8/1.0, background entry, and combined winners.
    #[test]
    #[ignore]
    fn exp7_wide_exposure_and_combined() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        let base_tilt_opts = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };

        let poses_sym = tilt_poses(&base_tilt_opts, [320.0, 0.0, 400.0], 24, -15.0, 15.0);
        let wide_sway = sway_wide_poses(&base_tilt_opts, [320.0, 0.0, 400.0], 24);
        let wide_tilt = tilt_wide_poses(&base_tilt_opts, [320.0, 0.0, 400.0], 24, -15.0, 15.0);

        let datasets: Vec<(&str, Vec<Vec<f32>>)> = vec![
            ("star", make_star_targets(24, GRID, &preset, false)),
            ("glyphs", make_uncorrelated_glyphs(24, GRID, &preset)),
            ("shapes", make_shapes_digits(24, GRID, &preset)),
        ];

        println!("=== Experiment 7: wide & exposure on tilt +-15 lamp [320,0,400] (24v) ===");
        for (dname, targets) in &datasets {
            println!("\n--- Dataset: {dname} ---");
            for (label, wide, use_tilt_wide, exp, png) in [
                ("7a. wide=0.0, exp=0.6", 0.0, false, 0.6, None),
                ("7b. wide=0.3 (legacy sway-wide), exp=0.6", 0.3, false, 0.6, None),
                ("7c. wide=0.3 (tilt-wide), exp=0.6", 0.3, true, 0.6, None),
                ("7d. wide=0.0, exp=0.4", 0.0, false, 0.4, None),
                ("7e. wide=0.0, exp=0.8", 0.0, false, 0.8, Some(format!("exp7_exp08_{dname}.png"))),
                ("7f. wide=0.0, exp=1.0", 0.0, false, 1.0, None),
            ] {
                let opts = Options { wide, exposure: exp, ..base_tilt_opts.clone() };
                let wp: &[(V3, V3, usize)] = if wide == 0.0 {
                    &[]
                } else if use_tilt_wide {
                    &wide_tilt
                } else {
                    &wide_sway
                };
                let patch = solve_patch(&poses_sym, wp, targets, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                eval_and_save(label, &solved, resp, &preset, &poses_sym, targets, png.as_deref());
            }
        }

        // Background byte check: 0xA7 vs 0x83 on high-g_t sweep (tilt 10->30, lamp [0,0,400], g_t in [0.35, 1.0])
        println!("\n=== Background entry check: 0xA7 vs 0x83 on tilt 10->30 lamp [0,0,400] (g_t >= 0.35) ===");
        let idx_83 = cb.entries.iter().position(|e| e.bytes.iter().all(|&b| b == 0x83));
        let poses_hi = tilt_poses(&base_tilt_opts, [0.0, 0.0, 400.0], 24, 10.0, 30.0);
        let star_t = &datasets[0].1;
        let patch = solve_patch(&poses_hi, &[], star_t, false, &base_tilt_opts, resp, &preset);
        let sol_a7 = patch_to_solved(&patch, GRID, cb, resp, None);
        let sol_83 = patch_to_solved(&patch, GRID, cb, resp, idx_83);
        eval_and_save("bg=0xA7 (current BACKGROUND_BYTE)", &sol_a7, resp, &preset, &poses_hi, star_t, Some("exp7_bg_0xA7_star.png"));
        eval_and_save("bg=0x83 (dark for |g_t|>=0.35)", &sol_83, resp, &preset, &poses_hi, star_t, Some("exp7_bg_0x83_star.png"));
    }

    /// Bonus physics diagnostic: how much does illuminant bandwidth (White vs PhoneLed vs narrow-band LED) limit separable frames?
    #[test]
    #[ignore]
    fn exp8_illuminant_bound() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let cb = &shared.0;
        let opts = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };
        let poses = tilt_poses(&opts, [0.0, 0.0, 400.0], 24, 6.0, 30.0);
        let glyphs = make_uncorrelated_glyphs(24, GRID, &preset);
        let shapes = make_shapes_digits(24, GRID, &preset);

        println!("=== Experiment 8 (Bonus): Illuminant bandwidth vs separable frames (tilt 6->30, lamp [0,0,400], 24v) ===");
        for (iname, illum) in [
            ("White (400-700nm)", lightfield::Illuminant::White),
            ("PhoneLed", lightfield::Illuminant::PhoneLed),
            ("Green LED (532nm, 25nm FWHM)", lightfield::Illuminant::Band { center_nm: 532.0, fwhm_nm: 25.0 }),
            ("Narrow LED/Laser (532nm, 5nm FWHM)", lightfield::Illuminant::Band { center_nm: 532.0, fwhm_nm: 5.0 }),
        ] {
            let resp = lightfield::responses_for(cb, 12, illum);
            let (n5, n3, _) = svd_independent_views(&poses, &resp, 0.0, OBJ_Y_DISC);
            println!("  [{iname}] SVD n5={n5} n3={n3}");
            let patch = solve_patch(&poses, &[], &glyphs, false, &opts, &resp, &preset);
            let solved = patch_to_solved(&patch, GRID, cb, &resp, None);
            eval_and_save(&format!("  glyphs ({iname})"), &solved, &resp, &preset, &poses, &glyphs, Some(&format!("exp8_{}_glyphs.png", iname.split_whitespace().next().unwrap().to_lowercase())));

            let patch_s = solve_patch(&poses, &[], &shapes, false, &opts, &resp, &preset);
            let solved_s = patch_to_solved(&patch_s, GRID, cb, &resp, None);
            eval_and_save(&format!("  shapes ({iname})"), &solved_s, &resp, &preset, &poses, &shapes, Some(&format!("exp8_{}_shapes.png", iname.split_whitespace().next().unwrap().to_lowercase())));
        }
    }

    /// Refined sweeps tightly matched to the active codebook g_t band [0.22..0.75],
    /// chroma_weight curve, wide/exposure on winning sweep, log-g_t spacing, and flipbook contact sheets.
    #[test]
    #[ignore]
    fn exp9_refined_winners() {
        let shared = design::shared_codebook(0.1333);
        let preset = reference_preset();
        let (cb, resp) = (&shared.0, &shared.1);
        let opts = Options { grid: GRID, chroma_weight: 0.0, exposure: 0.6, wide: 0.0, ..Default::default() };

        let star = make_star_targets(24, GRID, &preset, false);
        let glyphs = make_uncorrelated_glyphs(24, GRID, &preset);
        let shapes = make_shapes_digits(24, GRID, &preset);

        // Log-g_t spaced tilt poses for overhead lamp [0,0,400] covering |g_t| in [0.23..0.74]
        let log_poses_overhead = |views: usize, gt_lo: f64, gt_hi: f64| -> Vec<(V3, V3)> {
            let denom = (views - 1).max(1) as f64;
            (0..views)
                .map(|i| {
                    let gt_want = gt_lo * (gt_hi / gt_lo).powf(i as f64 / denom);
                    let deg = (gt_want / 2.0).clamp(-0.99, 0.99).asin().to_degrees();
                    tilted_eye_and_lamp(&opts, [0.0, 0.0, 400.0], deg.to_radians(), 0.0)
                })
                .collect()
        };

        println!("=== Experiment 9a: Active-band matched tilt sweeps (24v, BLEND=off, chr=0, wide=0, exp=0.6) ===");
        let sweeps: Vec<(&str, Vec<(V3, V3)>, Option<&str>)> = vec![
            ("tilt 7->21   lamp[0,0,400] (linear)", tilt_poses(&opts, [0.0, 0.0, 400.0], 24, 7.0, 21.0), Some("exp9_tilt7_21_lamp0")),
            ("tilt 6.5->22.5 lamp[0,0,400] (linear)", tilt_poses(&opts, [0.0, 0.0, 400.0], 24, 6.5, 22.5), Some("exp9_tilt65_225_lamp0")),
            ("tilt 6.5->22.5 lamp[0,0,400] (log-gt)", log_poses_overhead(24, 0.23, 0.76), Some("exp9_loggt_lamp0")),
            ("tilt +-8     lamp[220,0,400] (sym)", tilt_poses(&opts, [220.0, 0.0, 400.0], 24, -8.0, 8.0), None),
            ("tilt +-8.5   lamp[225,0,400] (sym)", tilt_poses(&opts, [225.0, 0.0, 400.0], 24, -8.5, 8.5), Some("exp9_tilt85_lamp225")),
            ("tilt +-10    lamp[235,0,400] (sym)", tilt_poses(&opts, [235.0, 0.0, 400.0], 24, -10.0, 10.0), None),
            ("tilt +-10    lamp[220,0,400] (sym)", tilt_poses(&opts, [220.0, 0.0, 400.0], 24, -10.0, 10.0), None),
            ("tilt -18->+3 lamp[150,0,400] (cur lamp)", tilt_poses(&opts, LAMP_MM, 24, -18.0, 3.0), Some("exp9_tilt_m18_p3_lamp150")),
        ];
        for (dname, targets) in [("star", &star), ("glyphs", &glyphs), ("shapes", &shapes)] {
            println!("\n--- Dataset: {dname} ---");
            for (label, poses, png_tag) in &sweeps {
                let patch = solve_patch(poses, &[], targets, false, &opts, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                let png = png_tag.map(|t| format!("{t}_{dname}.png"));
                eval_and_save(label, &solved, resp, &preset, poses, targets, png.as_deref());
            }
        }

        // Chroma weight curve on winning symmetric & one-sided sweeps
        println!("\n=== Experiment 9b: chroma_weight sweep on tilt 6.5->22.5 lamp[0,0,400] (24v) ===");
        let win_poses = tilt_poses(&opts, [0.0, 0.0, 400.0], 24, 6.5, 22.5);
        for (dname, targets) in [("star", &star), ("glyphs", &glyphs), ("shapes", &shapes)] {
            println!("\n--- Dataset: {dname} ---");
            for &cw in &[0.0, 0.05, 0.1, 0.3, 1.0] {
                let o = Options { chroma_weight: cw, ..opts.clone() };
                let patch = solve_patch(&win_poses, &[], targets, false, &o, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                eval_and_save(&format!("chroma_weight = {cw:.2}"), &solved, resp, &preset, &win_poses, targets, None);
            }
        }

        // wide & exposure on winning sweep (tilt 6.5->22.5 lamp [0,0,400])
        println!("\n=== Experiment 9c: wide & exposure on tilt 6.5->22.5 lamp[0,0,400] (24v) ===");
        let win_wide_tilt = tilt_wide_poses(&opts, [0.0, 0.0, 400.0], 24, 6.5, 22.5);
        let win_wide_sway = sway_wide_poses(&opts, [0.0, 0.0, 400.0], 24);
        for (dname, targets) in [("star", &star), ("glyphs", &glyphs), ("shapes", &shapes)] {
            println!("\n--- Dataset: {dname} ---");
            for (label, wide, use_tilt_w, exp) in [
                ("wide=0.0, exp=0.4", 0.0, false, 0.4),
                ("wide=0.0, exp=0.6", 0.0, false, 0.6),
                ("wide=0.0, exp=0.8", 0.0, false, 0.8),
                ("wide=0.0, exp=1.0", 0.0, false, 1.0),
                ("wide=0.3 (tilt-wide), exp=0.6", 0.3, true, 0.6),
                ("wide=0.3 (sway-wide), exp=0.6", 0.3, false, 0.6),
            ] {
                let o = Options { wide, exposure: exp, ..opts.clone() };
                let wp: &[(V3, V3, usize)] = if wide == 0.0 { &[] } else if use_tilt_w { &win_wide_tilt } else { &win_wide_sway };
                let patch = solve_patch(&win_poses, wp, targets, false, &o, resp, &preset);
                let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                eval_and_save(label, &solved, resp, &preset, &win_poses, targets, None);
            }
        }

        // Clean flipbook capacity on active-band tilt 6.5->22.5 (40v oversampled, linear vs log-gt)
        println!("\n=== Experiment 9d: Flipbook capacity on active-band tilt 6.5->22.5 (40v oversampled) ===");
        for (dname, all_kf) in [("glyphs", &glyphs), ("shapes", &shapes)] {
            println!("\n--- Flipbook dataset: {dname} ---");
            for &m in &[6usize, 8, 10, 12, 16, 20, 24] {
                let kf = &all_kf[..m];
                for &(spacing, use_log) in &[("lin", false), ("log", true)] {
                    let poses = if use_log { log_poses_overhead(40, 0.23, 0.76) } else { tilt_poses(&opts, [0.0, 0.0, 400.0], 40, 6.5, 22.5) };
                    let targets = make_flipbook(kf, 40);
                    let patch = solve_patch(&poses, &[], &targets, false, &opts, resp, &preset);
                    let solved = patch_to_solved(&patch, GRID, cb, resp, None);
                    let kf_poses: Vec<(V3, V3)> = (0..m)
                        .map(|k| {
                            let frac = (k as f64 + 0.5) / m as f64;
                            let deg = if use_log {
                                let gt = 0.23 * (0.76 / 0.23f64).powf(frac);
                                (gt / 2.0).asin().to_degrees()
                            } else {
                                6.5 + (22.5 - 6.5) * frac
                            };
                            tilted_eye_and_lamp(&opts, [0.0, 0.0, 400.0], deg.to_radians(), 0.0)
                        })
                        .collect();
                    let region: Vec<usize> = (0..GRID * GRID).filter(|&c| kf.iter().any(|t| t[c] > LIT)).collect();
                    let (mut own_s, mut gh_adj_s, mut gh_3_s, mut ctr_s, mut dist_adj, mut dist_3) = (0.0, 0.0, 0.0, 0.0, 0usize, 0usize);
                    let mut renders = Vec::with_capacity(m);
                    for k in 0..m {
                        let px = lightfield::render_float(&solved, resp, &preset, kf_poses[k].0, kf_poses[k].1, GRID, true);
                        let lum: Vec<f64> = px.iter().map(|&p| lightfield::luma(p)).collect();
                        let own = pearson(&lum, &kf[k], &region);
                        let gh_adj = (0..m).filter(|&j| j != k).map(|j| pearson(&lum, &kf[j], &region)).fold(f64::NEG_INFINITY, f64::max);
                        let gh_3 = (0..m).filter(|&j| j.abs_diff(k) >= 3).map(|j| pearson(&lum, &kf[j], &region)).fold(f64::NEG_INFINITY, f64::max);
                        own_s += own;
                        gh_adj_s += gh_adj;
                        if gh_3.is_finite() { gh_3_s += gh_3; }
                        if own >= gh_adj + 0.1 { dist_adj += 1; }
                        if !gh_3.is_finite() || own >= gh_3 + 0.1 { dist_3 += 1; }
                        let (mut ls, mut ln, mut ds, mut dn) = (0.0, 0, 0.0, 0);
                        for &c in &region {
                            if kf[k][c] > 0.1 { ls += lum[c]; ln += 1; } else { ds += lum[c]; dn += 1; }
                        }
                        ctr_s += (ls / ln as f64) / (ds / dn as f64).max(1e-6);
                        renders.push(px);
                    }
                    println!(
                        "  flipbook {dname:<6} M={m:2} ({spacing}) @40v | own {:+.3} | max_other(j!=k) {:+.3} (dist {:2}/{:2}) | ghost(|j-k|>=3) {:+.3} (dist {:2}/{:2}) | ctr {:4.2}x",
                        own_s / m as f64,
                        gh_adj_s / m as f64,
                        dist_adj,
                        m,
                        gh_3_s / m as f64,
                        dist_3,
                        m,
                        ctr_s / m as f64,
                    );
                    // Save visual contact sheets for M=8 and M=12 shapes (log spacing)
                    if dname == "shapes" && use_log && (m == 8 || m == 12) {
                        let crop = 96usize;
                        let ro = preset.outer_radius_mm;
                        let cx0 = (GRID / 2).saturating_sub(crop / 2);
                        let cy_center = ((OBJ_Y_DISC / (2.0 * ro) + 0.5) * GRID as f64).round() as usize;
                        let cy0 = cy_center.saturating_sub(crop / 2).min(GRID - crop);
                        let gap = 4usize;
                        let mut img = image::RgbImage::from_pixel((m * crop) as u32, (crop * 2 + gap) as u32, image::Rgb([40, 40, 40]));
                        let enc = |v: f64| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
                        for k in 0..m {
                            for y in 0..crop {
                                for x in 0..crop {
                                    let idx = (cy0 + y) * GRID + (cx0 + x);
                                    let tv = enc(kf[k][idx] as f64);
                                    img.put_pixel((k * crop + x) as u32, y as u32, image::Rgb([tv, tv, tv]));
                                    let rv = renders[k][idx];
                                    let rgb = [enc(rv[0] as f64 * 1.5), enc(rv[1] as f64 * 1.5), enc(rv[2] as f64 * 1.5)];
                                    img.put_pixel((k * crop + x) as u32, (crop + gap + y) as u32, image::Rgb(rgb));
                                }
                            }
                        }
                        let path = format!("{}/exp9_flipbook_M{m}_log_shapes.png", out_dir());
                        img.save(&path).unwrap();
                        eprintln!("  saved contact sheet: {path}");
                    }
                }
            }
        }
    }
}

