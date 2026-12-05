//! Stamper geometry presets and the IPC shapes shared with the front end.

use crate::media::Media;
use crate::spiral::{Spiral, SpiralParams};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscGeometryPreset {
    pub id: String,
    pub drive_model: String,
    pub media_id: String,
    pub stamper_code: String,
    #[serde(default)]
    pub brand: String,
    /// The recordable side's colour as the contributor sees it, `#rrggbb`; empty when not given.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Local only: when a real burn with this geometry last finished.
    #[serde(default)]
    pub burned_at: String,
    /// Left out of a DVD preset, so those read and write exactly as they always have.
    #[serde(default, skip_serializing_if = "Media::is_dvd")]
    pub media: Media,
    /// CD only. A drive reports a read some constant number of frames after the model's
    /// end point, and that constant cannot be told from a slightly different inner radius
    /// by timing (disc-probe, `docs/research/CD_GEOMETRY_INVESTIGATION.md`). Carving a
    /// picture with the wrong value twists it by about 0.21 degrees per frame between the
    /// inner and outer edge. Kept from presets that carry it; None until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub along_track_frames: Option<f64>,
    pub total_sectors: u32,
    pub channel_bit_length_nm: f64,
    pub inner_radius_mm: f64,
    pub outer_radius_mm: f64,
    pub pitch_linear: f64,
    pub pitch_quadratic: f64,
    pub pitch_cubic: f64,
    pub base_pitch_um: f64,
    pub rms_residual_deg: f64,
    pub measured_span_mm: (f64, f64),
    pub created_at: String,
    /// (radius mm, degrees) added to the cubic's angle: ripples in the disc's pitch the
    /// cubic cannot follow, kept from the calibration's own rungs. Empty for a disc the
    /// cubic fits, and for geometry from elsewhere. See `calib::correction`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub angle_correction: Vec<[f64; 2]>,
}

impl DiscGeometryPreset {
    /// Channel bits to take off a byte's stream position before looking it up on the
    /// spiral: the measured spiral describes where reads ended, that many bits further on.
    pub fn along_track_bits(&self) -> f64 {
        match self.media {
            Media::Cd => self.along_track_frames.unwrap_or(0.0) * crate::ecma130::FRAME_BITS as f64,
            Media::Dvd => 0.0,
        }
    }

    /// The spiral a picture is carved on: the cubic, with the angle correction on top.
    pub fn spiral(&self) -> Result<Spiral, String> {
        let s = Spiral::new(self.spiral_params())?;
        Ok(if self.angle_correction.is_empty() { s } else { s.corrected(|r| crate::calib::correction::at(&self.angle_correction, r)) })
    }

    pub fn spiral_params(&self) -> SpiralParams {
        SpiralParams {
            total_sectors: self.total_sectors,
            sector_bits: self.media.sector_bits(),
            bit_mm: self.channel_bit_length_nm * 1e-6,
            ri: self.inner_radius_mm,
            ro: self.outer_radius_mm,
            c1: self.pitch_linear,
            c2: self.pitch_quadratic,
            c3: self.pitch_cubic,
        }
    }

    /// Sectors an image built with this preset should have: follows `disc_sectors` when the
    /// drive reports a usable capacity, otherwise uses the preset's own `total_sectors`.
    pub fn image_sectors(&self, disc_sectors: Option<u32>) -> u32 {
        self.media.image_sectors(self.total_sectors, disc_sectors)
    }
}

/// A calibration found in a file written elsewhere, ready to be named and saved here.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPreset {
    /// What the file calls it, for choosing among several.
    pub name: String,
    pub preset: DiscGeometryPreset,
}

/// A DVD preset as DiscImageStudio keeps it in `disc-presets.json`: the same spiral and
/// pitch polynomial as ours, field for field. Its CD presets follow another model and are
/// not read.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DisDvdPreset {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    total_sectors: u32,
    inner_radius_mm: f64,
    outer_radius_mm: f64,
    #[serde(default = "nominal_dvd_bit_nm")]
    channel_bit_length_nm: f64,
    #[serde(default)]
    pitch_linear: f64,
    #[serde(default)]
    pitch_quadratic: f64,
    #[serde(default)]
    pitch_cubic: f64,
}

fn nominal_dvd_bit_nm() -> f64 {
    133.3
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DisPresetFile {
    dvd_presets: Vec<DisDvdPreset>,
}

impl DisDvdPreset {
    fn into_imported(self) -> ImportedPreset {
        let name = [self.display_name, self.id].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
        let preset = DiscGeometryPreset {
            id: String::new(),
            drive_model: String::new(),
            media_id: String::new(),
            stamper_code: String::new(),
            brand: String::new(),
            color: String::new(),
            burned_at: String::new(),
            media: Media::Dvd,
            along_track_frames: None,
            total_sectors: self.total_sectors,
            channel_bit_length_nm: self.channel_bit_length_nm,
            inner_radius_mm: self.inner_radius_mm,
            outer_radius_mm: self.outer_radius_mm,
            pitch_linear: self.pitch_linear,
            pitch_quadratic: self.pitch_quadratic,
            pitch_cubic: self.pitch_cubic,
            base_pitch_um: 0.0,
            // Nothing was measured here: no residual to report.
            rms_residual_deg: 0.0,
            measured_span_mm: (self.inner_radius_mm, self.outer_radius_mm),
            created_at: String::new(),
            angle_correction: Vec::new(),
        };
        ImportedPreset { name, preset }
    }
}

/// A DVD calibration as one DiscImageStudio DVD preset, to add to the `dvdPresets` list of
/// its `disc-presets.json`.
pub struct DisExport {
    pub json: String,
    /// How far the picture can sit from where this calibration puts it, in degrees:
    /// DiscImageStudio has the same cubic but no angle correction. A constant turn is free,
    /// so this is half the correction's range.
    pub dropped_deg: f64,
}

pub fn to_dis(p: &DiscGeometryPreset, name: &str) -> Result<DisExport, String> {
    if p.media != Media::Dvd {
        return Err("DiscImageStudio 的 CD 预设使用另一种模型，仅可导出 DVD 标定".into());
    }
    let id: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let preset = DisDvdPreset {
        id: format!("discratcher-{}", if id.is_empty() { "dvd" } else { &id }),
        display_name: name.to_string(),
        total_sectors: p.total_sectors,
        inner_radius_mm: p.inner_radius_mm,
        outer_radius_mm: p.outer_radius_mm,
        channel_bit_length_nm: p.channel_bit_length_nm,
        pitch_linear: p.pitch_linear,
        pitch_quadratic: p.pitch_quadratic,
        pitch_cubic: p.pitch_cubic,
    };
    let (lo, hi) = p.angle_correction.iter().fold((0.0f64, 0.0f64), |(lo, hi), k| (lo.min(k[1]), hi.max(k[1])));
    Ok(DisExport { json: serde_json::to_string_pretty(&preset).map_err(|e| e.to_string())?, dropped_deg: (hi - lo) / 2.0 })
}

/// Reads calibrations from JSON written elsewhere: one exported from Discratcher, one
/// DiscImageStudio DVD preset, or a whole DiscImageStudio `disc-presets.json`. Each comes
/// back checked, through [`complete`].
pub fn parse_imported(text: &str) -> Result<Vec<ImportedPreset>, String> {
    let found = if let Ok(p) = serde_json::from_str::<DiscGeometryPreset>(text) {
        let name = [&p.stamper_code, &p.media_id].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
        vec![ImportedPreset { name, preset: p }]
    } else if let Ok(f) = serde_json::from_str::<DisPresetFile>(text) {
        f.dvd_presets.into_iter().map(DisDvdPreset::into_imported).collect()
    } else if let Ok(p) = serde_json::from_str::<DisDvdPreset>(text) {
        vec![p.into_imported()]
    } else {
        return Err("文件中没有可识别的标定参数。支持 Discratcher 导出的标定和 DiscImageStudio 的 DVD 预设".into());
    };
    if found.is_empty() {
        return Err("文件中没有 DVD 预设".into());
    }
    found
        .into_iter()
        .map(|mut i| {
            i.preset = complete(i.preset)?;
            Ok(i)
        })
        .collect()
}

/// Checks geometry typed or read from elsewhere. A base pitch of 0 means not known yet:
/// it is worked out from the spiral. A known one is kept, since the library recognises a
/// shared calibration by it.
pub fn complete(mut p: DiscGeometryPreset) -> Result<DiscGeometryPreset, String> {
    let numbers = [p.channel_bit_length_nm, p.inner_radius_mm, p.outer_radius_mm, p.pitch_linear, p.pitch_quadratic, p.pitch_cubic];
    if numbers.iter().any(|v| !v.is_finite()) || p.total_sectors == 0 {
        return Err("参数不完整，请填写全部数值".into());
    }
    let spiral = Spiral::new(p.spiral_params()).map_err(|_| "参数无法构成有效的螺旋轨道，请检查半径和轨距系数".to_string())?;
    crate::calib::correction::check(&p.angle_correction)?;
    if p.base_pitch_um <= 0.0 {
        p.base_pitch_um = spiral.p0 * 1000.0;
    }
    if let Some(why) = crate::calib::disc_check::out_of_spec(&p) {
        return Err(format!("{why}，请检查参数"));
    }
    Ok(p)
}

/// A CD-R shaped like the one disc-probe measured (24.84 mm, 1.5003 µm), for the tests.
#[cfg(test)]
pub(crate) fn cd_test_preset() -> DiscGeometryPreset {
    let total_sectors = 359_779;
    let bit = crate::ecma130::NOMINAL_BIT_LENGTH_NM * 1e-6;
    let (ri, pitch) = (24.84f64, 1.5003e-3);
    let length = total_sectors as f64 * crate::ecma130::SECTOR_CHANNEL_BITS as f64 * bit;
    DiscGeometryPreset {
        id: "test-cd".into(),
        media: Media::Cd,
        total_sectors,
        channel_bit_length_nm: bit * 1e6,
        inner_radius_mm: ri,
        outer_radius_mm: (ri * ri + length * pitch / std::f64::consts::PI).sqrt(),
        pitch_linear: 0.0,
        pitch_quadratic: 0.0,
        pitch_cubic: 0.0,
        base_pitch_um: pitch * 1e3,
        ..reference_preset()
    }
}

/// A measured disc for the virtual drive and the tests. Users never see it listed.
pub fn reference_preset() -> DiscGeometryPreset {
    DiscGeometryPreset {
        id: "reference-gud1n-cmc-mag-am3-0237-l110".into(),
        drive_model: "HL-DT-ST DVDRAM GUD1N 1.01".into(),
        media_id: "CMC MAG. AM3".into(),
        stamper_code: "CMDR47G-CFMWMO3-0237 L110".into(),
        brand: String::new(),
        color: String::new(),
        burned_at: String::new(),
        media: Media::Dvd,
        along_track_frames: None,
        total_sectors: 2_295_104,
        channel_bit_length_nm: 133.3,
        inner_radius_mm: 24.173325346,
        outer_radius_mm: 57.878686008,
        pitch_linear: -1.857160e-5,
        pitch_quadratic: 1.191945e-4,
        pitch_cubic: -1.373621e-4,
        base_pitch_um: 0.7340606,
        rms_residual_deg: 0.402,
        measured_span_mm: (25.292, 56.914),
        created_at: "2026-11-06T21:53:00+08:00".into(),
        angle_correction: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_to_discimagestudio_and_reads_back() {
        let mut p = reference_preset();
        p.angle_correction = vec![[25.0, -0.4], [40.0, 0.6], [55.0, 0.0]];
        let out = to_dis(&p, "CMC MAG. AM3").unwrap();
        assert!((out.dropped_deg - 0.5).abs() < 1e-12);
        assert!(out.json.contains("\"id\": \"discratcher-cmc-mag-am3\""));
        let back = parse_imported(&out.json).unwrap();
        let q = &back[0].preset;
        assert_eq!(back[0].name, "CMC MAG. AM3");
        assert_eq!((q.inner_radius_mm, q.outer_radius_mm, q.pitch_cubic), (p.inner_radius_mm, p.outer_radius_mm, p.pitch_cubic));
        p.media = Media::Cd;
        assert!(to_dis(&p, "x").is_err());
    }

    /// The reference disc as DiscImageStudio lists it in `disc-presets.json`.
    const DIS_FILE: &str = r#"{
      "schemaVersion": 4,
      "cdPresets": [],
      "dvdPresets": [
        {
          "id": "discprobe-lg-cmc-mag-am3-56rung-cubic",
          "displayName": "CMC MAG. AM3 (56-rung Full-Span Cubic)",
          "totalSectors": 2295104,
          "innerRadiusMm": 24.173325346,
          "outerRadiusMm": 57.878686008,
          "channelBitLengthNm": 133.3,
          "pitchLinear": -1.85716e-05,
          "pitchQuadratic": 0.0001191945,
          "pitchCubic": -0.0001373621
        },
        { "id": "flat", "totalSectors": 2295104, "innerRadiusMm": 24.0631, "outerRadiusMm": 58.1981 }
      ]
    }"#;

    #[test]
    fn disc_image_studio_preset_reads_as_the_same_geometry() {
        let found = parse_imported(DIS_FILE).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "CMC MAG. AM3 (56-rung Full-Span Cubic)");
        let (got, want) = (&found[0].preset, reference_preset());
        assert_eq!(got.spiral_params(), want.spiral_params());
        assert!((got.base_pitch_um - want.base_pitch_um).abs() < 1e-6, "{}", got.base_pitch_um);
        assert_eq!(found[1].name, "flat");
        assert_eq!(found[1].preset.channel_bit_length_nm, 133.3);
    }

    #[test]
    fn one_preset_on_its_own_and_our_own_export_both_read() {
        let one = r#"{"totalSectors":2295104,"innerRadiusMm":24.0631,"outerRadiusMm":58.1981,"channelBitLengthNm":133.3}"#;
        assert_eq!(parse_imported(one).unwrap().len(), 1);
        let ours = serde_json::to_string(&reference_preset()).unwrap();
        let back = parse_imported(&ours).unwrap();
        assert_eq!(back[0].preset, reference_preset());
        assert_eq!(back[0].name, reference_preset().stamper_code);
    }

    #[test]
    fn geometry_outside_a_dvd_is_refused() {
        let wide = DIS_FILE.replace("24.0631,", "21.0,");
        let err = parse_imported(&wide).unwrap_err();
        assert!(err.contains("超出 DVD 的范围"), "{err}");
        assert!(parse_imported("{}").is_err());
        assert!(parse_imported(r#"{"dvdPresets":[]}"#).is_err());
        let mut p = reference_preset();
        p.outer_radius_mm = p.inner_radius_mm;
        assert!(complete(p).is_err());
    }

    #[test]
    fn image_sectors_follows_disc_and_falls_back_to_preset() {
        let mut dvd = reference_preset();
        dvd.total_sectors = 2_297_888;
        // Smaller blank disc: follows disc capacity, aligned to 16, and passes image_fits.
        let smaller = dvd.image_sectors(Some(2_295_104));
        assert_eq!(smaller, 2_295_104);
        assert!(crate::drive::image_fits(smaller as u64, 2_295_104).is_ok());
        // Non-multiple-of-16 reported capacity is rounded down to 16.
        assert_eq!(dvd.image_sectors(Some(2_295_111)), 2_295_104);
        assert!(crate::drive::image_fits(2_295_104, 2_295_111).is_ok());
        // Larger blank disc: follows disc capacity.
        let ref_dvd = reference_preset();
        assert_eq!(ref_dvd.image_sectors(Some(2_297_888)), 2_297_888);
        assert!(crate::drive::image_fits(2_297_888, 2_297_888).is_ok());
        // No disc known: preset N rounded down to 16.
        let mut unaligned = reference_preset();
        unaligned.total_sectors = 2_297_895;
        assert_eq!(unaligned.image_sectors(None), 2_297_888);
        // Stale CD capacity or zero on a DVD falls back to the preset.
        assert_eq!(dvd.image_sectors(Some(359_849)), 2_297_888);
        assert_eq!(dvd.image_sectors(Some(0)), 2_297_888);

        // CD: subtracts CD_MARGIN_SECTORS from a reported disc capacity; keeps preset N when none.
        let cd = cd_test_preset();
        assert_eq!(cd.image_sectors(Some(359_843)), 359_843 - crate::media::CD_MARGIN_SECTORS);
        assert!(crate::drive::image_fits(cd.image_sectors(Some(359_843)) as u64, 359_843).is_ok());
        let short_cd = cd.image_sectors(Some(350_000));
        assert_eq!(short_cd, 350_000 - crate::media::CD_MARGIN_SECTORS);
        assert!(crate::drive::image_fits(short_cd as u64, 350_000).is_ok());
        assert_eq!(cd.image_sectors(None), cd.total_sectors);
        assert_eq!(cd.image_sectors(Some(0)), cd.total_sectors);
    }
}
