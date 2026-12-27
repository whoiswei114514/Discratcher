//! The inner ring a design gives to files: they are written as a real file system there,
//! and the picture is solved and carved only outside it.

use crate::datafs::{self, DataLayout, DataSource};
use crate::ecma267::SECTOR_BYTES;
use super::model3d::Scene;
use crate::iso9660::{HOLO_VOLUME, SYSTEM_HEAD_SECTORS, SYSTEM_TAIL_SECTORS};
use crate::preset::DiscGeometryPreset;
use crate::spiral::Spiral;
use serde::{Deserialize, Serialize};

/// A DVD ECC block: the data area ends on one, as the image is written block by block.
const BLOCK: u32 = 16;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataArea {
    #[serde(default)]
    pub sources: Vec<DataSource>,
    /// Where the area ends, set by hand, mm. None sizes it to the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_mm: Option<f64>,
}

impl DataArea {
    /// Nothing to write and no ring asked for: the disc is all picture.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.outer_mm.is_none()
    }
}

/// What the designer shows about the area.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSummary {
    pub files: usize,
    pub bytes: u64,
    /// The smallest ring that holds the files, mm.
    pub needed_mm: f64,
    /// Where the area ends, mm: `needed_mm`, or the radius set by hand.
    pub outer_mm: f64,
    /// Share of the picture's area the ring takes, 0..1.
    pub picture_lost: f64,
    /// File bytes the ring holds in all: `bytes` plus the room left past them.
    pub capacity_bytes: u64,
}

pub struct Planned {
    pub layout: DataLayout,
    /// First sector after the area: the picture starts here.
    pub end_sector: u32,
    pub summary: DataSummary,
}

/// What `scene` writes for a computer to read: its files, under the name it gives the disc. A name
/// of its own needs a file system even with no files, as the plain one holds no Chinese.
pub fn plan_scene(scene: &Scene, preset: &DiscGeometryPreset, image_sectors: u32) -> Result<Option<Planned>, String> {
    let label = scene.volume_label.as_deref().map(str::trim).filter(|l| !l.is_empty());
    match &scene.data {
        Some(d) if !d.is_empty() => plan(d, preset, image_sectors, label.unwrap_or(HOLO_VOLUME)),
        _ => label.map(|l| lay_out(&DataArea::default(), preset, image_sectors, l)).transpose(),
    }
}

/// Lays the area out on this disc. None when the design has no area.
pub fn plan(area: &DataArea, preset: &DiscGeometryPreset, image_sectors: u32, label: &str) -> Result<Option<Planned>, String> {
    if area.is_empty() {
        return Ok(None);
    }
    lay_out(area, preset, image_sectors, label).map(Some)
}

fn lay_out(area: &DataArea, preset: &DiscGeometryPreset, image_sectors: u32, label: &str) -> Result<Planned, String> {
    let spiral = Spiral::new(preset.spiral_params())?;
    let total = image_sectors;
    let model = spiral.params.total_sectors;
    let entries = datafs::collect(&area.sources)?;
    let files = entries.len();
    let layout = datafs::plan(entries, label, total)?;
    let needed_end = layout.end_sector();
    let needed_mm = spiral.radius_of_lba(needed_end.min(model));
    let last = total.saturating_sub(SYSTEM_TAIL_SECTORS as u32) / BLOCK * BLOCK;
    let end_sector = match area.outer_mm {
        None => needed_end,
        Some(r) if r + 1e-3 < needed_mm => {
            return Err(format!("数据区外沿 {r:.1} mm 装不下所选文件，至少需要 {needed_mm:.1} mm"));
        }
        Some(r) => sector_at(&spiral, r, total.min(model)).div_ceil(BLOCK).saturating_mul(BLOCK).clamp(needed_end, last),
    };
    let outer_mm = spiral.radius_of_lba(end_sector.min(model));
    let (ri, ro) = (preset.inner_radius_mm, preset.outer_radius_mm);
    let picture_lost = ((outer_mm * outer_mm - ri * ri) / (ro * ro - ri * ri)).clamp(0.0, 1.0);
    let spare = (end_sector - needed_end) as u64 * SECTOR_BYTES as u64;
    let summary = DataSummary { files, bytes: layout.content_bytes(), needed_mm, outer_mm, picture_lost, capacity_bytes: layout.content_bytes() + spare };
    Ok(Planned { layout, end_sector, summary })
}

/// The same disc as the picture sees it: nothing to draw inside `outer_mm`. An area that ends
/// within the sectors every image keeps plain takes nothing from it.
pub fn picture_preset(preset: &DiscGeometryPreset, planned: Option<&Planned>) -> DiscGeometryPreset {
    let mut p = preset.clone();
    if let Some(d) = planned.filter(|d| d.end_sector as usize > SYSTEM_HEAD_SECTORS) {
        p.inner_radius_mm = p.inner_radius_mm.max(d.summary.outer_mm);
    }
    p
}

/// The first sector at or beyond radius `r`.
fn sector_at(spiral: &Spiral, r: f64, total: u32) -> u32 {
    let (mut lo, mut hi) = (0u32, total);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if spiral.radius_of_lba(mid) < r {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::reference_preset;

    fn temp_file(name: &str, bytes: usize) -> String {
        let dir = std::env::temp_dir().join(format!("discratcher-area-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, vec![7u8; bytes]).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn no_area_leaves_the_disc_to_the_picture() {
        let p = reference_preset();
        assert!(plan(&DataArea::default(), &p, p.total_sectors, "T").unwrap().is_none());
        assert_eq!(picture_preset(&p, None), p);
    }

    #[test]
    fn the_ring_grows_with_the_files_and_can_be_set_wider_by_hand() {
        let p = reference_preset();
        let path = temp_file("a.bin", 50 << 20);
        let auto = DataArea { sources: vec![DataSource { path: path.clone() }], outer_mm: None };
        let a = plan(&auto, &p, p.total_sectors, "T").unwrap().unwrap();
        // About 0.6 mm for 50 MB on this disc.
        assert!((a.summary.needed_mm - 24.8).abs() < 0.2, "{}", a.summary.needed_mm);
        assert_eq!(a.summary.outer_mm, Spiral::new(p.spiral_params()).unwrap().radius_of_lba(a.end_sector));
        assert_eq!(a.end_sector % BLOCK, 0);
        assert!(picture_preset(&p, Some(&a)).inner_radius_mm > p.inner_radius_mm);

        let wide = plan(&DataArea { outer_mm: Some(30.0), ..auto.clone() }, &p, p.total_sectors, "T").unwrap().unwrap();
        assert!((wide.summary.outer_mm - 30.0).abs() < 0.01, "{}", wide.summary.outer_mm);
        assert!(wide.summary.picture_lost > a.summary.picture_lost);
        assert_eq!(a.summary.capacity_bytes, a.summary.bytes);
        // 24.8 to 30 mm holds about 480 MB more: (30² - 24.8²) π / pitch, over 5.16 mm a sector.
        let more = wide.summary.capacity_bytes - wide.summary.bytes;
        assert!((440 << 20..480 << 20).contains(&more), "{more}");

        let Err(err) = plan(&DataArea { outer_mm: Some(24.5), ..auto }, &p, p.total_sectors, "T") else { panic!("a ring too narrow was accepted") };
        assert!(err.contains("装不下"), "{err}");

        // A ring asked for before any file is added.
        let empty = plan(&DataArea { sources: vec![], outer_mm: Some(28.0) }, &p, p.total_sectors, "T").unwrap().unwrap();
        assert_eq!(empty.summary.files, 0);
        assert!((empty.summary.outer_mm - 28.0).abs() < 0.01);
        std::fs::remove_file(path).ok();
    }
}
