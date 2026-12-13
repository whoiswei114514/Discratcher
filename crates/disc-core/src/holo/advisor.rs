//! Physics-based optical parameter advisor and diffraction preview PNG renderer.
//!
//! Uses `design`, `lightfield`, `turntable`, and `scene` directly so external bridge clients and
//! desktop tools share the exact optical solver physics without reimplementing them.

use super::design::{self, Responses, Solved, ViewSpec};
use super::ink;
use super::lightfield::{self, Pose, Sweep};
use super::model3d::{self, Item, Mode, Scene};
use super::scene;
use super::turntable::{self, Options};
use crate::preset::{reference_preset, DiscGeometryPreset};
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

/// Build a nominal DVD geometry preset (12 cm standard or 8 cm mini) for advisor/preview fallback
/// when no user calibration preset is saved yet.
pub fn reference_dvd_preset(disc_size_cm: u8) -> DiscGeometryPreset {
    let base = reference_preset();
    if disc_size_cm == 8 {
        DiscGeometryPreset {
            id: "reference-dvd-8cm".into(),
            drive_model: "Reference 8 cm Mini DVD".into(),
            media_id: "DVD-R 8cm".into(),
            stamper_code: "REFERENCE-8CM".into(),
            total_sectors: 716_192,
            outer_radius_mm: 38.05,
            pitch_linear: 0.0,
            pitch_quadratic: 0.0,
            pitch_cubic: 0.0,
            base_pitch_um: 0.74,
            rms_residual_deg: 0.0,
            measured_span_mm: (24.5, 37.5),
            ..base
        }
    } else {
        base
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardinalProbe {
    pub clock: &'static str,
    pub disc_x_mm: f64,
    pub disc_y_mm: f64,
    pub scene_x_mm: f64,
    pub scene_y_mm: f64,
    pub gt: f64,
    pub gr: f64,
    pub sway_views_3pct: usize,
    pub sway_views_5pct: usize,
    pub sway_views_10pct: usize,
    pub sway_gt_span: [f64; 2],
    pub roll_views_3pct: usize,
    pub roll_views_5pct: usize,
    pub roll_gt_span: [f64; 2],
    pub pitch_um: f64,
    pub suitability: &'static str,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscGeometrySummary {
    pub preset_id: String,
    pub disc_size_cm: u8,
    pub inner_radius_mm: f64,
    pub outer_radius_mm: f64,
    pub mid_radius_mm: f64,
    pub band_width_mm: f64,
    pub base_pitch_um: f64,
    pub channel_bit_length_nm: f64,
    pub spin_look_deg: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedPositionPlan {
    pub name: String,
    pub phi_deg: f64,
    pub crop_deg: f64,
    pub crop_side: &'static str,
    pub neutral: Option<f64>,
    pub spin: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnSafetyRecommendation {
    pub servo_safe_dither: bool,
    pub max_dark_duty_cycle: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedParams {
    pub goal: String,
    pub lamp_preset: &'static str,
    pub lamp_mm: [f64; 3],
    pub distance_mm: f64,
    pub chroma_weight: f64,
    pub exposure: f64,
    pub neutral: Option<f64>,
    pub mode: &'static str,
    pub colour: bool,
    pub parallax: f64,
    pub tilt_deg: f64,
    pub style: ink::Style,
    pub recommended_position_mm: [f64; 3],
    pub secondary_position_mm: [f64; 3],
    pub recommended_scale_mm: f64,
    pub recommended_positions: Vec<RecommendedPositionPlan>,
    pub recommended_burn_safety: BurnSafetyRecommendation,
    pub rationale: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpticalDiagnostic {
    pub severity: &'static str,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_id: Option<String>,
    pub message: String,
    pub suggested_fix: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpticalReport {
    pub disc: DiscGeometrySummary,
    pub cardinal_probes: Vec<CardinalProbe>,
    pub recommended: RecommendedParams,
    pub diagnostics: Vec<OpticalDiagnostic>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn classify_goal(goal: Option<&str>, scene: Option<&Scene>) -> String {
    if let Some(g) = goal.map(str::trim).filter(|s| !s.is_empty()) {
        let low = g.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "3d_parallax"
                | "colour_3d"
                | "tilt_animation"
                | "colour_picture"
                | "mono_picture"
                | "multi_view_turntable"
                | "mini_disc"
                | "maximum_brightness"
                | "maximum_sharpness"
                | "balanced"
        ) {
            return low;
        }
        if low.contains("mini") || low.contains("8cm") {
            return "mini_disc".into();
        }
        if low.contains("spin") || low.contains("multi") || low.contains("turntable") {
            return "multi_view_turntable".into();
        }
        if low.contains("tilt") || low.contains("seq") || low.contains("anim") || low.contains("transform") {
            return "tilt_animation".into();
        }
        if low.contains("col") && (low.contains("pic") || low.contains("flat") || low.contains("image")) {
            return "colour_picture".into();
        }
        if low.contains("pic") || low.contains("flat") || low.contains("mono") || low.contains("carve") {
            return "mono_picture".into();
        }
        if low.contains("col") && low.contains("3d") {
            return "colour_3d".into();
        }
        if low.contains("bright") {
            return "maximum_brightness".into();
        }
        if low.contains("sharp") || low.contains("crisp") || low.contains("depth") {
            return "maximum_sharpness".into();
        }
        if low.contains("3d") || low.contains("parallax") {
            return "3d_parallax".into();
        }
        return "balanced".into();
    }

    if let Some(sc) = scene {
        if sc.pictures().any(|p| p.animated())
            || sc.models().any(|m| m.mode == Mode::Transform)
        {
            return "tilt_animation".into();
        }
        if sc.models().any(|m| m.colour) {
            return "colour_3d".into();
        }
        if sc.positions.len() > 1 {
            return "multi_view_turntable".into();
        }
        if sc.models().next().is_some() {
            return "3d_parallax".into();
        }
        if sc.pictures().any(|p| p.colour) {
            return "colour_picture".into();
        }
        if sc.pictures().next().is_some() {
            return "mono_picture".into();
        }
    }
    "3d_parallax".into()
}

fn infer_lamp_preset(lamp_mm: [f64; 3]) -> &'static str {
    let dist_sq = |a: [f64; 3], b: [f64; 3]| {
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
    };
    let held = [150.0, 0.0, 400.0];
    let far = [0.0, 150.0, 400.0];
    let far_right = [106.1, 106.1, 400.0];
    let d_held = dist_sq(lamp_mm, held);
    let d_far = dist_sq(lamp_mm, far);
    let d_fr = dist_sq(lamp_mm, far_right);
    if d_held <= d_far && d_held <= d_fr {
        "held"
    } else if d_far <= d_fr {
        "far"
    } else {
        "farRight"
    }
}

fn diagnose_scene(scene: &Scene, preset: &DiscGeometryPreset, r_mid: f64, outer_limit: f64) -> Vec<OpticalDiagnostic> {
    let mut diags = Vec::new();
    let visible_positions: Vec<_> = scene
        .positions
        .iter()
        .filter(|p| !p.items.is_empty())
        .collect();
    if visible_positions.len() > 1 {
        let uncropped: Vec<_> = visible_positions
            .iter()
            .filter(|p| p.crops.iter().all(|c| !c.visible()))
            .collect();
        if !uncropped.is_empty() {
            diags.push(OpticalDiagnostic {
                severity: "warning",
                code: "uncropped_multi_position_overlap",
                item_id: None,
                position_id: Some(uncropped[0].id.clone()),
                message: format!(
                    "{} positions hold items while {} of them have no active crop shape; later positions will overwrite earlier ones across the whole disc.",
                    visible_positions.len(),
                    uncropped.len()
                ),
                suggested_fix: "Add sector crops (e.g. deg=30..45, side='up' or 'both') per position via discratcher_manage_crop.".into(),
            });
        }
    }

    let eff_ro = outer_limit.min(preset.outer_radius_mm);
    let r_in = preset.inner_radius_mm;

    for pos in &scene.positions {
        for item in &pos.items {
            match item {
                Item::Model(o) => {
                    if !o.visible {
                        continue;
                    }
                    if pos.spin {
                        diags.push(OpticalDiagnostic {
                            severity: "warning",
                            code: "model_in_spin_position",
                            item_id: Some(o.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: format!("Model '{}' is inside spin position '{}', where 3D models are ignored (spin only solves flat pictures).", o.name, pos.name),
                            suggested_fix: "Move the model to a non-spin position or disable spin on this position.".into(),
                        });
                    }
                    let [sx, sy, _sz] = o.position_mm;
                    let r = sx.hypot(sy);
                    if !pos.spin && o.mode == Mode::Real && sx.abs() > sy.abs() * 1.15 && r > r_in * 0.5 {
                        diags.push(OpticalDiagnostic {
                            severity: "warning",
                            code: "dead_zone_placement",
                            item_id: Some(o.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: format!(
                                "Model '{}' at ({:.1}, {:.1}) mm lies near 3/9 o'clock where concentric tracks run vertically and horizontal head sway produces little parallax.",
                                o.name, sx, sy
                            ),
                            suggested_fix: format!("Move positionMm toward 12 o'clock [0, {:.1}, {}] or 6 o'clock [0, -{:.1}, {}].", r_mid, o.position_mm[2], r_mid, o.position_mm[2]),
                        });
                    }
                    let half_xy = 0.5 * o.scale_mm[0].max(o.scale_mm[1]);
                    if r - half_xy < r_in - 1.0 || r + half_xy > eff_ro + 1.0 {
                        diags.push(OpticalDiagnostic {
                            severity: "warning",
                            code: "ring_clipping",
                            item_id: Some(o.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: format!(
                                "Model '{}' (radius {:.1} ± {:.1} mm) extends beyond writable band [{:.1}, {:.1}] mm.",
                                o.name, r, half_xy, r_in, eff_ro
                            ),
                            suggested_fix: format!(
                                "Center near radius {:.1} mm and reduce scaleMm below {:.1} mm.",
                                r_mid,
                                (eff_ro - r_in) * 0.85
                            ),
                        });
                    }
                    if o.mode == Mode::Transform {
                        let tilt = if o.tilt_deg > 0.0 { o.tilt_deg } else { turntable::DEFAULT_TRANSFORM_TILT_DEG };
                        if tilt < 2.0 || tilt > 20.0 {
                            diags.push(OpticalDiagnostic {
                                severity: "info",
                                code: "extreme_transform_tilt",
                                item_id: Some(o.id.clone()),
                                position_id: Some(pos.id.clone()),
                                message: format!("Transform tiltDeg ({tilt:.1}°) is outside the sweet spot (3.5°–12°)."),
                                suggested_fix: "Set tiltDeg around 3.5°–8° for legible frame separation without grazing drop-off.".into(),
                            });
                        }
                    }
                    if o.mode == Mode::Real && !o.colour && pos.neutral.unwrap_or(scene.distance_mm.map(|_| 1.0).unwrap_or(1.0)) > 4.0 {
                        diags.push(OpticalDiagnostic {
                            severity: "info",
                            code: "high_neutral_reduces_brightness",
                            item_id: Some(o.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: "High chroma/neutral holding on a monochrome model reduces peak brightness.".into(),
                            suggested_fix: "Use neutral=0.3..1.0 for brighter parallax, or 1.5..2.5 for whiter/more neutral highlights.".into(),
                        });
                    }
                }
                Item::Picture(img) => {
                    if !img.animated() {
                        continue;
                    }
                    let frame_count = 1 + img.frames.len();
                    if frame_count > 24 {
                        diags.push(OpticalDiagnostic {
                            severity: "info",
                            code: "sequence_frame_count_high",
                            item_id: Some(img.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: format!(
                                "Animation '{}' has {} frames; physical spectral bandwidth supports roughly 8–20 distinct roll states cleanly.",
                                img.name,
                                frame_count
                            ),
                            suggested_fix: "8–16 distinct key frames with tiltDeg around 6°–10° gives cleaner frame separation.".into(),
                        });
                    }
                    if img.tilt_deg > 0.0 && (img.tilt_deg < 3.0 || img.tilt_deg > 20.0) {
                        diags.push(OpticalDiagnostic {
                            severity: "warning",
                            code: "sequence_tilt_range",
                            item_id: Some(img.id.clone()),
                            position_id: Some(pos.id.clone()),
                            message: format!("Animation '{}' tiltDeg ({:.1}°) should typically be 4°–14° for clean roll separation.", img.name, img.tilt_deg),
                            suggested_fix: "Adjust tiltDeg to 6.0°–10.0°.".into(),
                        });
                    }
                }
            }
        }
    }

    diags
}

/// Analyze physical diffraction capacity of `preset` under `lamp_mm` / `distance_mm`, audit `scene`,
/// and compute optimal recommended hologram parameters for `goal`.
pub fn analyze_scene_optics(
    scene: Option<&Scene>,
    preset: &DiscGeometryPreset,
    lamp_mm: [f64; 3],
    distance_mm: f64,
    goal: Option<&str>,
    view_count: Option<usize>,
    frame_count: Option<usize>,
) -> OpticalReport {
    let disc_size_cm = if preset.outer_radius_mm < 45.0 { 8 } else { 12 };
    let r_in = preset.inner_radius_mm;
    let r_out = preset.outer_radius_mm;
    let r_mid = 0.5 * (r_in + r_out);
    let band_width = (r_out - r_in).max(1.0);
    let spin_look_deg = turntable::spin_look(lamp_mm).to_degrees().rem_euclid(360.0);

    let shared = scene.map_or_else(
        || design::shared_codebook(preset.channel_bit_length_nm * 1e-3),
        |sc| design::codebook_for(sc, preset.channel_bit_length_nm * 1e-3),
    );
    let resp = &shared.1;
    let opts = turntable::Options {
        distance_mm: distance_mm.max(120.0),
        eye_offset_mm: scene.and_then(|s| s.eye_offset_mm).unwrap_or([0.0, 0.0]),
        ..Default::default()
    };
    let lamp_disc = model3d::scene_to_disc(lamp_mm);
    let (eye_center, _) = turntable::eye_and_lamp(&opts, lamp_mm, 0.0, 0.0);
    let pose = Pose {
        lamp_mm: lamp_disc,
        distance_mm: distance_mm.max(120.0),
        tilt_deg: 0.0,
    };

    let sway = Sweep::Sway { half_span_mm: turntable::HEAD_HALF_SPAN_MM };
    let roll_default = Sweep::Roll { half_deg: turntable::DEFAULT_TRANSFORM_TILT_DEG };
    let roll_seq = Sweep::Roll { half_deg: 9.0 };

    let spots = [
        ("12_oclock", 0.0, -r_mid, 0.0, r_mid),
        ("6_oclock", 0.0, r_mid, 0.0, -r_mid),
        ("3_oclock", r_mid, 0.0, r_mid, 0.0),
        ("9_oclock", -r_mid, 0.0, -r_mid, 0.0),
    ];

    let probe_scene = scene::Scene {
        light_mm: lamp_disc,
        camera_mm: eye_center,
        ..Default::default()
    };

    let mut cardinal_probes = Vec::with_capacity(4);
    for (clock, dx, dy, sx, sy) in spots {
        let (gt, gr) = scene::g_at(&probe_scene, dx, dy);
        let vc_sway = lightfield::independent_views(resp, &pose, sway, 24, dx, dy);
        let vc_roll = lightfield::independent_views(resp, &pose, roll_default, 24, dx, dy);
        let suitability = if clock == "12_oclock" || clock == "6_oclock" {
            "optimal_3d_parallax"
        } else {
            "dead_zone_for_sway_ok_for_flat"
        };
        cardinal_probes.push(CardinalProbe {
            clock,
            disc_x_mm: round2(dx),
            disc_y_mm: round2(dy),
            scene_x_mm: round2(sx),
            scene_y_mm: round2(sy),
            gt: round3(gt),
            gr: round3(gr),
            sway_views_3pct: vc_sway.n_rel[0],
            sway_views_5pct: vc_sway.n_rel[1],
            sway_views_10pct: vc_sway.n_rel[2],
            sway_gt_span: [round3(vc_sway.gt_range.0), round3(vc_sway.gt_range.1)],
            roll_views_3pct: vc_roll.n_rel[0],
            roll_views_5pct: vc_roll.n_rel[1],
            roll_gt_span: [round3(vc_roll.gt_range.0), round3(vc_roll.gt_range.1)],
            pitch_um: round3(preset.base_pitch_um),
            suitability,
        });
    }

    // Also measure extended roll capacity at 12 o'clock for sequence tilt sizing.
    let vc_roll_seq_12 = lightfield::independent_views(resp, &pose, roll_seq, 24, 0.0, -r_mid);

    let resolved_goal = classify_goal(goal, scene);
    let max_scale = (band_width * 0.72).clamp(10.0, 26.0);
    let rec_scale = round1(if disc_size_cm == 8 { 12.0_f64.min(max_scale) } else { 24.0_f64.min(max_scale) });

    let rec_lamp;
    let mut rec_distance = distance_mm.max(150.0);
    let chroma_weight;
    let exposure;
    let mut neutral = None;
    let mut mode = "real";
    let mut colour = false;
    let mut parallax = 2.0;
    let mut tilt_deg = turntable::DEFAULT_TRANSFORM_TILT_DEG;
    let mut style = ink::Style::default();
    let mut positions = Vec::new();
    let mut rationale = Vec::new();

    let requested_frames = frame_count.unwrap_or(10).clamp(2, 40);

    match resolved_goal.as_str() {
        "colour_3d" => {
            rec_lamp = [0.0, 150.0, 400.0];
            chroma_weight = turntable::DEFAULT_COLOUR_CHROMA;
            exposure = 0.75;
            colour = true;
            parallax = 1.5;
            style = ink::Style { lines: 0.45, shading: 0.35, texture: 1.0 };
            rationale.push("Enabled colour 3D mode with texture=1.0 so albedo/vertex colors drive spectral diffraction.".into());
            rationale.push("Placed lamp at 12 o'clock [0, 150, 400] mm ('far') for balanced colour gamut at 12/6 o'clock.".into());
        }
        "tilt_animation" => {
            rec_lamp = [150.0, 0.0, 400.0];
            mode = "transform";
            chroma_weight = 0.0;
            neutral = Some(0.0);
            exposure = turntable::TRANSFORM_EXPOSURE;
            // Scale tilt proportionally so each frame covers an independent g_t slice without excessive grazing.
            let ideal_tilt = (3.5 + (requested_frames as f64 - 4.0) * 0.55).clamp(3.5, 14.0);
            tilt_deg = round1(ideal_tilt);
            rationale.push(format!(
                "At 12 o'clock under ±9° roll, the disc supports ~{} independent angular states (3% threshold); selected tiltDeg={tilt_deg:.1}° for {requested_frames} frames.",
                vc_roll_seq_12.n_rel[0]
            ));
            rationale.push("Held neutral=0.0 in transform mode to maximize angular frame separation and contrast.".into());
        }
        "colour_picture" => {
            rec_lamp = [0.0, 150.0, 400.0];
            chroma_weight = 1.0;
            exposure = turntable::DEFAULT_PICTURE_EXPOSURE;
            colour = true;
            rationale.push("Full-gamut colour pictures work best with exposure=1.0 (or 0.65 for ultra-pure primaries) and lampPreset='far' or 'held'.".into());
            rationale.push(format!(
                "For a spinning disc ('spin=true'), optimal colour angle spinLook={spin_look_deg:.1}° from lamp.",
            ));
        }
        "mono_picture" => {
            rec_lamp = [150.0, 0.0, 400.0];
            chroma_weight = 0.3;
            exposure = 0.85;
            colour = false;
            rationale.push("Monochrome flat carving encodes brightness via dithered land/pit duty cycle without spectral colour distortion.".into());
        }
        "multi_view_turntable" => {
            rec_lamp = [150.0, 0.0, 400.0];
            let n_pos = view_count.unwrap_or(3).clamp(2, 6);
            let step = 360.0 / n_pos as f64;
            let crop_deg = round1((180.0 / n_pos as f64 * 0.85).clamp(15.0, 45.0));
            let side = if n_pos <= 2 { "both" } else { "up" };
            chroma_weight = 0.7;
            exposure = 0.65;
            for i in 0..n_pos {
                positions.push(RecommendedPositionPlan {
                    name: format!("View {}", i + 1),
                    phi_deg: round1(i as f64 * step),
                    crop_deg,
                    crop_side: side,
                    neutral: None,
                    spin: false,
                });
            }
            rationale.push(format!(
                "Partitioned {n_pos} non-overlapping viewing angles (phiDeg every {step:.1}°) with sector crop deg={crop_deg:.1}° (side='{side}') so each view claims distinct disc cells."
            ));
        }
        "mini_disc" => {
            rec_lamp = [150.0, 0.0, 400.0];
            rec_distance = 320.0;
            chroma_weight = 0.7;
            exposure = 0.7;
            rationale.push(format!(
                "8 cm mini DVD writable band is narrower ({r_in:.1}..{r_out:.1} mm, width {band_width:.1} mm): reduced recommendedScaleMm={rec_scale:.1} mm and centered at r={r_mid:.1} mm."
            ));
        }
        "maximum_brightness" => {
            rec_lamp = [150.0, 0.0, 400.0];
            chroma_weight = 0.25;
            exposure = 0.9;
            neutral = Some(0.25);
            parallax = 1.5;
            style = ink::Style { lines: 0.75, shading: 0.45, texture: 0.8 };
            rationale.push("Lowered chromaWeight/neutral to 0.25 and raised exposure=0.90 + shading=0.45 for maximum reflected luminance.".into());
        }
        "maximum_sharpness" => {
            rec_lamp = [150.0, 0.0, 400.0];
            chroma_weight = 1.4;
            exposure = 0.55;
            neutral = Some(1.4);
            parallax = 1.6;
            style = ink::Style { lines: 1.0, shading: 0.15, texture: 0.7 };
            rationale.push("Balanced parallax=1.6 within the cell's physical independent-view budget and emphasized crisp contour lines (lines=1.0, exposure=0.55).".into());
        }
        _ => {
            // "3d_parallax" or "balanced"
            rec_lamp = [150.0, 0.0, 400.0];
            chroma_weight = if resolved_goal == "3d_parallax" { 0.8 } else { 1.0 };
            exposure = 0.65;
            parallax = 2.0;
            rationale.push(format!(
                "At 12 o'clock (r={r_mid:.1} mm), ±40 mm head sway yields {} independent view components (>=5% threshold); avoid 3/9 o'clock where sway span drops near zero.",
                cardinal_probes[0].sway_views_5pct
            ));
        }
    }

    if positions.is_empty() {
        positions.push(RecommendedPositionPlan {
            name: "Main View".into(),
            phi_deg: 0.0,
            crop_deg: if resolved_goal == "colour_picture" || resolved_goal == "mono_picture" { 90.0 } else { 35.0 },
            crop_side: "both",
            neutral,
            spin: resolved_goal == "colour_picture",
        });
    }

    let diagnostics = scene
        .map(|s| diagnose_scene(s, preset, r_mid, r_out))
        .unwrap_or_default();

    OpticalReport {
        disc: DiscGeometrySummary {
            preset_id: preset.id.clone(),
            disc_size_cm,
            inner_radius_mm: round2(r_in),
            outer_radius_mm: round2(r_out),
            mid_radius_mm: round2(r_mid),
            band_width_mm: round2(band_width),
            base_pitch_um: round3(preset.base_pitch_um),
            channel_bit_length_nm: round2(preset.channel_bit_length_nm),
            spin_look_deg: round1(spin_look_deg),
        },
        cardinal_probes,
        recommended: RecommendedParams {
            goal: resolved_goal,
            lamp_preset: infer_lamp_preset(rec_lamp),
            lamp_mm: rec_lamp.map(round1),
            distance_mm: round1(rec_distance),
            chroma_weight: round2(chroma_weight),
            exposure: round2(exposure),
            neutral: neutral.map(round2),
            mode,
            colour,
            parallax: round2(parallax),
            tilt_deg: round1(tilt_deg),
            style,
            recommended_position_mm: [0.0, round1(r_mid), 0.0],
            secondary_position_mm: [0.0, -round1(r_mid), 0.0],
            recommended_scale_mm: rec_scale,
            recommended_positions: positions,
            recommended_burn_safety: BurnSafetyRecommendation {
                servo_safe_dither: true,
                max_dark_duty_cycle: 0.65,
            },
            rationale,
        },
        diagnostics,
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRenderResult {
    #[serde(skip)]
    pub png_bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub mean_luma: f64,
    pub p95_luma: f64,
    pub max_luma: f64,
    pub lit_coverage_ratio: f64,
    pub clipped_ratio: f64,
}

/// Render an already-solved hologram `Solved` buffer from `(turn_deg, tilt_deg, head_x_mm)`
/// using the generalized lamp-orthogonal tilt axis and optional `eye_offset_mm`,
/// returning RGBA PNG bytes plus optical luminance statistics.
pub fn render_solution_preview_png_with_eye(
    solved: &Solved,
    resp: &Responses,
    preset: &DiscGeometryPreset,
    lamp_mm: [f64; 3],
    distance_mm: f64,
    eye_offset_mm: [f64; 2],
    turn_deg: f64,
    tilt_deg: f64,
    head_x_mm: f64,
    size: usize,
    groove: f32,
) -> Result<PreviewRenderResult, String> {
    let size = size.clamp(64, 1024);
    let groove = groove.clamp(0.0, 1.0);
    let angle_rad = turn_deg.to_radians();
    let tilt_rad = tilt_deg.to_radians();
    let opts = turntable::Options {
        distance_mm: distance_mm.max(100.0),
        eye_offset_mm,
        ..Default::default()
    };
    let (eye, lamp) = if tilt_rad.abs() <= 1e-9 {
        turntable::eye_and_lamp(&opts, lamp_mm, head_x_mm, angle_rad)
    } else if head_x_mm.abs() > 1e-6 {
        let (e_t, l_t) = turntable::tilted_eye_and_lamp(&opts, lamp_mm, tilt_rad, angle_rad);
        let e_hx = turntable::eye_and_lamp(&opts, lamp_mm, head_x_mm, angle_rad).0;
        let e_0 = turntable::eye_and_lamp(&opts, lamp_mm, 0.0, angle_rad).0;
        ([e_t[0] + e_hx[0] - e_0[0], e_t[1] + e_hx[1] - e_0[1], e_t[2] + e_hx[2] - e_0[2]], l_t)
    } else {
        turntable::tilted_eye_and_lamp(&opts, lamp_mm, tilt_rad, angle_rad)
    };
    let view = ViewSpec::lamp("", eye, lamp);
    let rgba = design::render(solved, resp, preset, &view, size, groove);

    let mut lumas = Vec::with_capacity(size * size);
    let mut lit = 0usize;
    let mut clipped = 0usize;
    let mut sum_luma = 0.0f64;
    let mut max_luma = 0.0f64;

    for px in rgba.chunks_exact(4) {
        if px[3] == 0 {
            continue;
        }
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        sum_luma += y;
        if y > max_luma {
            max_luma = y;
        }
        if y > 0.05 {
            lit += 1;
        }
        if px[0] >= 250 || px[1] >= 250 || px[2] >= 250 {
            clipped += 1;
        }
        lumas.push(y);
    }

    let total = lumas.len().max(1);
    lumas.sort_by(|a, b| a.total_cmp(b));
    let p95_idx = ((lumas.len() as f64 * 0.95) as usize).min(lumas.len().saturating_sub(1));
    let p95_luma = lumas.get(p95_idx).copied().unwrap_or(0.0);

    let img = RgbaImage::from_raw(size as u32, size as u32, rgba)
        .ok_or_else(|| "Failed to construct preview image buffer".to_string())?;
    let mut png_bytes = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("Failed to encode preview PNG: {e}"))?;

    Ok(PreviewRenderResult {
        png_bytes,
        width: size,
        height: size,
        mean_luma: round3(sum_luma / total as f64),
        p95_luma: round3(p95_luma),
        max_luma: round3(max_luma),
        lit_coverage_ratio: round3(lit as f64 / total as f64),
        clipped_ratio: round3(clipped as f64 / total as f64),
    })
}

/// Convenience helper for standalone/test use: solves `scene` then renders the preview PNG.
pub fn render_scene_preview_png(
    scene: &Scene,
    opts: &Options,
    preset: &DiscGeometryPreset,
    turn_deg: f64,
    tilt_deg: f64,
    head_x_mm: f64,
    size: usize,
    groove: f32,
) -> Result<PreviewRenderResult, String> {
    let shared = design::codebook_for(scene, preset.channel_bit_length_nm * 1e-3);
    let sol = turntable::solve(scene, opts, &shared.0, &shared.1, preset)?;
    let lamp = scene.lamp_mm.unwrap_or(turntable::LAMP_MM);
    let dist = scene.distance_mm.unwrap_or(opts.distance_mm);
    render_solution_preview_png_with_eye(
        &sol.solved,
        &shared.1,
        preset,
        lamp,
        dist,
        scene.eye_offset_mm.unwrap_or([0.0, 0.0]),
        turn_deg,
        tilt_deg,
        head_x_mm,
        size,
        groove,
    )
}

#[allow(dead_code)]
pub fn render_solution_preview_png(
    solved: &Solved,
    resp: &Responses,
    preset: &DiscGeometryPreset,
    lamp_mm: [f64; 3],
    distance_mm: f64,
    turn_deg: f64,
    tilt_deg: f64,
    head_x_mm: f64,
    size: usize,
    groove: f32,
) -> Result<PreviewRenderResult, String> {
    render_solution_preview_png_with_eye(
        solved,
        resp,
        preset,
        lamp_mm,
        distance_mm,
        [0.0, 0.0],
        turn_deg,
        tilt_deg,
        head_x_mm,
        size,
        groove,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::model3d::{Crop, CropSide, Motion, Position, SceneObject, BUILTIN_SAMPLE_PATH, SCENE_VERSION};

    fn make_star(id: &str, pos: [f64; 3]) -> SceneObject {
        SceneObject {
            id: id.into(),
            path: BUILTIN_SAMPLE_PATH.into(),
            name: "Star".into(),
            visible: true,
            position_mm: pos,
            rotation_deg: [0.0; 3],
            scale_mm: [22.0; 3],
            style: Default::default(),
            motion: Motion::default(),
            mode: Mode::Real,
            parallax: 2.0,
            tilt_deg: 0.0,
            colour: false,
            source_key: None,
        }
    }

    #[test]
    fn advisor_reports_dead_zone_and_overlap_warnings() {
        let preset = reference_dvd_preset(12);
        let sc = Scene {
            version: SCENE_VERSION,
            positions: vec![
                Position {
                    id: "p0".into(),
                    name: "Bad".into(),
                    phi_deg: 0.0,
                    crops: vec![],
                    neutral: None,
                    spin: false,
                    items: vec![Item::Model(make_star("s1", [41.0, 0.0, 6.0]))],
                },
                Position {
                    id: "p1".into(),
                    name: "Other".into(),
                    phi_deg: 180.0,
                    crops: vec![],
                    neutral: None,
                    spin: false,
                    items: vec![Item::Model(make_star("s2", [0.0, 41.0, 6.0]))],
                },
            ],
            lamp_mm: Some(turntable::LAMP_MM),
            distance_mm: Some(350.0),
            eye_offset_mm: None,
            fiducial: false,
            description: None,
            volume_label: None,
            data: None,
            dead_zone_carriers: false,
        };
        let report = analyze_scene_optics(Some(&sc), &preset, turntable::LAMP_MM, 350.0, None, None, None);
        assert!(report.diagnostics.iter().any(|d| d.code == "dead_zone_placement"));
        assert!(report.diagnostics.iter().any(|d| d.code == "uncropped_multi_position_overlap"));
        assert_eq!(report.cardinal_probes.len(), 4);
        assert!(report.cardinal_probes[0].sway_views_5pct > report.cardinal_probes[2].sway_views_5pct);
    }

    #[test]
    fn advisor_computes_goal_specific_recommendations() {
        let p12 = reference_dvd_preset(12);
        let r_parallax = analyze_scene_optics(None, &p12, turntable::LAMP_MM, 350.0, Some("3d_parallax"), None, None);
        let r_tilt = analyze_scene_optics(None, &p12, turntable::LAMP_MM, 350.0, Some("tilt_animation"), None, Some(12));
        let r_multi = analyze_scene_optics(None, &p12, turntable::LAMP_MM, 350.0, Some("multi_view_turntable"), Some(4), None);
        let r_colpic = analyze_scene_optics(None, &p12, turntable::LAMP_MM, 350.0, Some("colour_picture"), None, None);
        let p8 = reference_dvd_preset(8);
        let r_mini = analyze_scene_optics(None, &p8, turntable::LAMP_MM, 350.0, Some("mini_disc"), None, None);

        assert_eq!(r_parallax.recommended.mode, "real");
        assert_eq!(r_tilt.recommended.mode, "transform");
        assert!(r_tilt.recommended.tilt_deg >= 3.5 && r_tilt.recommended.tilt_deg <= 20.0);
        assert_eq!(r_multi.recommended.recommended_positions.len(), 4);
        assert!((r_multi.recommended.recommended_positions[1].phi_deg - 90.0).abs() < 1e-6);
        assert!(r_colpic.recommended.colour);
        assert_eq!(r_mini.disc.disc_size_cm, 8);
        assert!(r_mini.recommended.recommended_scale_mm < r_parallax.recommended.recommended_scale_mm);
    }

    #[test]
    fn render_scene_preview_png_produces_valid_png_with_lit_pixels() {
        let preset = reference_dvd_preset(12);
        let sc = Scene {
            version: SCENE_VERSION,
            positions: vec![Position {
                id: "p0".into(),
                name: "Main".into(),
                phi_deg: 0.0,
                crops: vec![Crop::sector(35.0, CropSide::Both, 0.0)],
                neutral: None,
                spin: false,
                items: vec![Item::Model(make_star("star", [0.0, 41.0, 6.0]))],
            }],
            lamp_mm: Some(turntable::LAMP_MM),
            distance_mm: Some(350.0),
            eye_offset_mm: None,
            fiducial: false,
            description: None,
            volume_label: None,
            data: None,
            dead_zone_carriers: false,
        };
        let opts = Options { grid: 64, ..Default::default() };
        let res = render_scene_preview_png(&sc, &opts, &preset, 0.0, 0.0, 0.0, 128, 0.35).unwrap();
        assert_eq!(&res.png_bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(res.width, 128);
        assert_eq!(res.height, 128);
        assert!(res.lit_coverage_ratio > 0.0);
        assert!(res.max_luma > 0.1);
    }
}
