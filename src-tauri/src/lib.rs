//! Tauri shell: thin commands over disc-core. Long jobs run on blocking threads and report
//! through events, so the window stays live.

#![recursion_limit = "256"]

mod bridge;
mod community;
mod depth_model;
mod mcp;
mod plugins;

use disc_core::artwork::{self, ArtworkAnalysis, Composition, Picture};
use disc_core::composition;
use disc_core::calib::disc_check::{self, DiscCheck, DiscKind};
use disc_core::calib::ladder::{self, CalibrationResult, LadderConfig};
use disc_core::carver::{self, CarveJobConfig, CarveJobSummary, Encoding, IsoAudit, Tone};
use disc_core::drive::{self, burner, OpticalDriveInfo};
use disc_core::iso9660;
use disc_core::media::Media;
use disc_core::preset::DiscGeometryPreset;
use disc_core::preview::{self, PreviewInput};
use disc_core::spiral::Spiral;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub(crate) struct Studio {
    cancel: Arc<AtomicBool>,
    /// Jobs holding a drive exclusively. Quitting waits for them to let go.
    holding: Arc<AtomicUsize>,
    /// Pictures decoded for the fallback preview, by path.
    pictures: Mutex<std::collections::HashMap<String, Arc<Picture>>>,
    pub(crate) live_scene: Mutex<Option<serde_json::Value>>,
    pub(crate) live_options: Mutex<Option<serde_json::Value>>,
    pub(crate) live_design_dir: Mutex<Option<String>>,
    pub(crate) live_preset_id: Mutex<Option<String>>,
    pub(crate) bridge: std::sync::OnceLock<Arc<bridge::BridgeState>>,
}

impl Studio {
    pub(crate) fn bridge(&self) -> &Arc<bridge::BridgeState> {
        self.bridge
            .get_or_init(|| Arc::new(bridge::BridgeState::default()))
    }

    pub(crate) fn is_holding(&self) -> bool {
        self.holding.load(Ordering::SeqCst) > 0
    }

    pub(crate) fn fresh_cancel(&self) -> Arc<AtomicBool> {
        self.cancel.store(false, Ordering::Relaxed);
        self.cancel.clone()
    }

    pub(crate) fn hold(&self) -> Holding {
        Holding::acquire(&self.holding)
    }
}

/// Long edge of the pictures the previews work from.
const PREVIEW_EDGE: u32 = 1024;

fn data_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(name))
}

fn presets_path(app: &AppHandle) -> Result<PathBuf, String> {
    data_file(app, "presets.json")
}

/// Temp file then rename: a crash mid-write must not cost hours of measuring.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub(crate) fn user_presets(app: &AppHandle) -> Result<Vec<DiscGeometryPreset>, String> {
    match std::fs::read(presets_path(app)?) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("预设文件已损坏：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn write_presets(app: &AppHandle, v: &[DiscGeometryPreset]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    write_atomic(&presets_path(app)?, &text)
}

fn calibration_log(app: &AppHandle) -> Result<Vec<serde_json::Value>, String> {
    match std::fs::read(data_file(app, "calibrations.json")?) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("标定记录已损坏：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn write_calibration_log(app: &AppHandle, log: &[serde_json::Value]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(log).map_err(|e| e.to_string())?;
    write_atomic(&data_file(app, "calibrations.json")?, &text)
}

pub(crate) fn list_calibrations_inner(app: &AppHandle) -> Result<Vec<serde_json::Value>, String> {
    calibration_log(app)
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresetMeta {
    #[serde(default)]
    no_auto_angle_correction: Vec<String>,
}

fn read_preset_meta(app: &AppHandle) -> PresetMeta {
    let Ok(path) = data_file(app, "preset-meta.json") else {
        return PresetMeta::default();
    };
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_preset_meta(app: &AppHandle, meta: &PresetMeta) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?;
    write_atomic(&data_file(app, "preset-meta.json")?, &text)
}

/// One calibration attempt, kept whatever its outcome; the rung timings can refit the ETA model.
#[tauri::command]
fn add_calibration_record(app: AppHandle, record: serde_json::Value) -> Result<(), String> {
    let mut log = calibration_log(&app)?;
    log.push(record);
    write_calibration_log(&app, &log)
}

/// Probing a drive costs tens of milliseconds, and the page asks every three
/// seconds, so it runs on a blocking thread rather than the UI one.
#[tauri::command]
async fn list_optical_drives(state: State<'_, Studio>, fresh: Option<bool>) -> Result<Vec<OpticalDriveInfo>, String> {
    if state.is_holding() {
        return Err("busy".into());
    }
    blocking(move || {
        // A disc the drive struggles to read answers drutil in seconds, so a poll reads the
        // one already known; only a user's refresh or the end of a job asks the drive again.
        let drives = if fresh.unwrap_or(false) { drive::list_drives_fresh() } else { drive::list_drives() };
        // An empty list from a service that stopped answering is not "no drive".
        if drives.is_empty() && drive::stuck() {
            return Err("stuck".into());
        }
        // Nor is one from a drive busy with its disc: the page keeps what it last saw.
        if drives.is_empty() && drive::busy() {
            return Err("busy".into());
        }
        Ok(drives)
    })
    .await
}

#[tauri::command]
fn get_presets(app: AppHandle) -> Result<Vec<DiscGeometryPreset>, String> {
    let mut v = user_presets(&app)?;
    let meta = read_preset_meta(&app);
    let no_auto: std::collections::HashSet<String> = meta.no_auto_angle_correction.into_iter().collect();
    if correct_from_records(&mut v, &calibration_log(&app).unwrap_or_default(), &no_auto) {
        write_presets(&app, &v)?;
    }
    Ok(v)
}

/// Calibrations made before angle corrections were kept get one from the rungs their
/// record saved, so nobody has to measure again. A record belongs to a preset when its
/// geometry is the same to the bit; a disc the cubic already fits keeps no correction and
/// is simply looked at again next time, which costs milliseconds.
/// Presets listed in `no_auto` (or whose matching record sets `skipAutoAngleCorrection: true`)
/// are skipped so users or plugins can explicitly keep angle correction disabled.
fn correct_from_records(
    presets: &mut [DiscGeometryPreset],
    log: &[serde_json::Value],
    no_auto: &std::collections::HashSet<String>,
) -> bool {
    use disc_core::calib::correction::{from_saved, SavedRung};
    let mut changed = false;
    for p in presets.iter_mut().filter(|p| p.angle_correction.is_empty() && !no_auto.contains(&p.id)) {
        let same = |r: &serde_json::Value| {
            let g = &r["preset"];
            let f = |k: &str| g[k].as_f64();
            f("innerRadiusMm") == Some(p.inner_radius_mm)
                && f("pitchLinear") == Some(p.pitch_linear)
                && f("pitchQuadratic") == Some(p.pitch_quadratic)
                && f("pitchCubic") == Some(p.pitch_cubic)
                && g["totalSectors"].as_u64() == Some(p.total_sectors as u64)
        };
        let Some(record) = log.iter().find(|r| same(r)) else { continue };
        if record.get("skipAutoAngleCorrection").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let Some(points) = record["points"].as_array() else { continue };
        let rungs: Vec<SavedRung> = points
            .iter()
            .filter_map(|q| Some(SavedRung { lba: q["lba"].as_u64()? as u32, phase_deg: q["phaseDeg"].as_f64()?, sigma_deg: q["sigmaDeg"].as_f64()? }))
            .collect();
        if let Some(fit) = from_saved(p, &rungs) {
            p.angle_correction = fit.knots;
            p.rms_residual_deg = fit.rms_deg;
            changed = true;
        }
    }
    changed
}

pub(crate) fn save_preset_inner(
    app: &AppHandle,
    preset: DiscGeometryPreset,
    skip_auto_angle_correction: Option<bool>,
) -> Result<(), String> {
    // Downloaded presets arrive from outside: unusable geometry stops here.
    Spiral::new(preset.spiral_params())?;
    disc_core::calib::correction::check(&preset.angle_correction)?;
    let preset_id = preset.id.clone();
    let is_empty_corr = preset.angle_correction.is_empty();
    let mut v = user_presets(app)?;
    match v.iter_mut().find(|p| p.id == preset.id) {
        Some(p) => *p = preset,
        None => v.push(preset),
    }
    write_presets(app, &v)?;

    let mut meta = read_preset_meta(app);
    let was_present = meta.no_auto_angle_correction.iter().any(|id| id == &preset_id);
    let mut meta_changed = false;
    if skip_auto_angle_correction == Some(true) && is_empty_corr {
        if !was_present {
            meta.no_auto_angle_correction.push(preset_id);
            meta_changed = true;
        }
    } else if skip_auto_angle_correction == Some(false) || !is_empty_corr {
        if was_present {
            meta.no_auto_angle_correction.retain(|id| id != &preset_id);
            meta_changed = true;
        }
    }
    if meta_changed {
        write_preset_meta(app, &meta)?;
    }
    Ok(())
}

#[tauri::command]
fn save_preset(
    app: AppHandle,
    preset: DiscGeometryPreset,
    skip_auto_angle_correction: Option<bool>,
) -> Result<(), String> {
    save_preset_inner(&app, preset, skip_auto_angle_correction)
}

/// One calibration, written where the user points, so it can be carried to another machine.
#[tauri::command]
fn export_preset(path: String, preset: DiscGeometryPreset) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(&preset).map_err(|e| e.to_string())?;
    write_atomic(Path::new(&path), &text)
}

/// A DVD calibration as a DiscImageStudio preset. Returns the degrees left out because
/// DiscImageStudio keeps no angle correction.
#[tauri::command]
fn export_dis_preset(path: String, preset: DiscGeometryPreset, name: String) -> Result<f64, String> {
    let out = disc_core::preset::to_dis(&preset, &name)?;
    write_atomic(Path::new(&path), out.json.as_bytes())?;
    Ok(out.dropped_deg)
}

/// Calibrations in a JSON file from Discratcher or DiscImageStudio, not saved yet.
#[tauri::command]
fn read_preset_file(path: String) -> Result<Vec<disc_core::preset::ImportedPreset>, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("无法读取文件：{e}"))?;
    disc_core::preset::parse_imported(&text)
}

/// Typed geometry, checked and with its base pitch worked out.
#[tauri::command]
fn complete_preset(preset: DiscGeometryPreset) -> Result<DiscGeometryPreset, String> {
    disc_core::preset::complete(preset)
}

#[tauri::command]
fn delete_preset(app: AppHandle, id: String) -> Result<(), String> {
    let mut v = user_presets(&app)?;
    v.retain(|p| p.id != id);
    write_presets(&app, &v)
}

#[tauri::command]
fn cancel_job(state: State<Studio>) {
    state.cancel.store(true, Ordering::Relaxed);
}

fn fresh_cancel(state: &State<Studio>) -> Arc<AtomicBool> {
    state.cancel.store(false, Ordering::Relaxed);
    state.cancel.clone()
}

/// Counts a job as holding the drive for as long as it lives. Declared before the drive, so
/// it is dropped after it: the count falls only once the drive is released and remounted.
pub(crate) struct Holding(Arc<AtomicUsize>);

impl Holding {
    fn acquire(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter.clone())
    }

    fn new(state: &State<Studio>) -> Self {
        Self::acquire(&state.holding)
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How long quitting waits for a job to release the drive. A timed read gives up after 30 s,
/// but the ladder checks for cancel between reads, which take milliseconds.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Quitting while a job holds the drive would leave the drive held and the disc unmounted:
/// the tray then will not open until the drive is replugged. So the job is cancelled, the
/// window goes away at once, and the app exits once the drive is let go.
/// The designer holds changes not yet saved: closing the window or quitting asks the page first.
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// Ask the page whether to let unsaved changes go; true when the close or quit was held for it.
fn hold_for_unsaved(app: &AppHandle) -> bool {
    if !UNSAVED.load(Ordering::SeqCst) {
        return false;
    }
    let _ = app.emit("app://confirm-quit", ());
    true
}

/// The page tells whether the designer has unsaved changes.
#[tauri::command]
fn set_unsaved(unsaved: bool) {
    UNSAVED.store(unsaved, Ordering::SeqCst);
}

/// Quit after the page has dealt with unsaved changes.
#[tauri::command]
fn quit_app(app: AppHandle) {
    UNSAVED.store(false, Ordering::SeqCst);
    plugins::shutdown_workers();
    bridge::cleanup_bridge_file_if_owner(&app);
    app.exit(0);
}

pub(crate) fn force_quit_for_takeover(app: &AppHandle) {
    UNSAVED.store(false, Ordering::SeqCst);
    plugins::shutdown_workers();
    bridge::cleanup_bridge_file_if_owner(&app);
    app.exit(0);
}

fn release_then_exit(app: &AppHandle) -> bool {
    let state = app.state::<Studio>();
    if state.holding.load(Ordering::SeqCst) == 0 {
        return false;
    }
    state.cancel.store(true, Ordering::Relaxed);
    for w in app.webview_windows().values() {
        let _ = w.hide();
    }
    let (app, holding) = (app.clone(), state.holding.clone());
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        while holding.load(Ordering::SeqCst) > 0 && began.elapsed() < RELEASE_WAIT {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Counted as released from here on, so the exit this asks for goes through.
        holding.store(0, Ordering::SeqCst);
        app.exit(0);
    });
    true
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

pub(crate) fn iso_cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = cache_root(app)?.join("burn");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

const TEMP_DIR_FILE: &str = "temp-dir.json";
/// Made inside the folder chosen in settings, so that only our own files are ever put in it.
const TEMP_SUBDIR: &str = "Discratcher";

/// The system's folder for the app's working files.
fn default_cache(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_cache_dir().map_err(|e| e.to_string())
}

/// The folder chosen in settings, if any.
fn chosen_temp(app: &AppHandle) -> Option<PathBuf> {
    let bytes = std::fs::read(data_file(app, TEMP_DIR_FILE).ok()?).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("path")?.as_str().filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// Where the app keeps the images and files it makes between steps: the chosen folder when it
/// is there, else the system's. A chosen folder that has gone away (a drive taken off) is not
/// made again.
pub(crate) fn cache_root(app: &AppHandle) -> Result<PathBuf, String> {
    match chosen_temp(app) {
        Some(p) if p.is_dir() => Ok(p.join(TEMP_SUBDIR)),
        _ => default_cache(app),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TempDirInfo {
    /// Where files are put now.
    path: String,
    /// A folder was chosen in settings.
    custom: bool,
    /// It was, but it is gone, so the system's is used.
    missing: bool,
}

fn temp_dir_info_of(app: &AppHandle) -> Result<TempDirInfo, String> {
    let chosen = chosen_temp(app);
    Ok(TempDirInfo {
        path: cache_root(app)?.to_string_lossy().into_owned(),
        custom: chosen.is_some(),
        missing: chosen.is_some_and(|p| !p.is_dir()),
    })
}

#[tauri::command]
fn temp_dir_info(app: AppHandle) -> Result<TempDirInfo, String> {
    temp_dir_info_of(&app)
}

/// Choose the folder for working files, or with None go back to the system's. Files already
/// made stay where they are.
#[tauri::command]
fn set_temp_dir(app: AppHandle, path: Option<String>) -> Result<TempDirInfo, String> {
    let file = data_file(&app, TEMP_DIR_FILE)?;
    match path.filter(|p| !p.is_empty()) {
        Some(p) => {
            let chosen = PathBuf::from(&p);
            if !chosen.is_dir() {
                return Err("所选文件夹不存在".into());
            }
            let ours = chosen.join(TEMP_SUBDIR);
            std::fs::create_dir_all(&ours).map_err(|e| format!("所选文件夹无法写入：{e}"))?;
            let probe = ours.join(".write-test");
            std::fs::write(&probe, b"").map_err(|e| format!("所选文件夹无法写入：{e}"))?;
            let _ = std::fs::remove_file(probe);
            write_atomic(&file, &serde_json::to_vec_pretty(&serde_json::json!({ "path": p })).map_err(|e| e.to_string())?)?;
        }
        None => match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        },
    }
    temp_dir_info_of(&app)
}

/// Where a full-disc image lives between composing and burning.
#[tauri::command]
fn cache_iso_path(app: AppHandle, name: String) -> Result<String, String> {
    let file = Path::new(&name).file_name().ok_or("镜像文件名无效")?;
    Ok(iso_cache_dir(&app)?.join(file).to_string_lossy().into_owned())
}

/// A 4.7 GB leftover is worth removing, but only ever from our own cache folder.
#[tauri::command]
fn remove_cached_iso(app: AppHandle, path: String) -> Result<(), String> {
    let path = PathBuf::from(path);
    // An image made before the folder was changed is still ours to remove.
    let ours = [iso_cache_dir(&app)?, default_cache(&app)?.join("burn")];
    if !path.parent().is_some_and(|d| ours.iter().any(|o| o == d)) {
        return Err("只能删除缓存目录里的镜像".into());
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[tauri::command]
async fn generate_calibration_iso(app: AppHandle, output_path: String, total_sectors: u32) -> Result<(), String> {
    // The size comes from the blank disc in the drive (`OpticalDriveInfo::image_sectors`).
    if total_sectors == 0 {
        return Err("光驱里没有可以刻录的空白光盘".into());
    }
    blocking(move || {
        iso9660::generate_calibration_iso(Path::new(&output_path), total_sectors, &|p| {
            let _ = app.emit("carve://progress", p);
        })
    })
    .await
}

/// The disc family, from the type the page already holds. Asking the drive again here
/// fails: for a few seconds after a pass-through session ends, macOS lists the drive
/// without its disc (seen on the GUD1N between the inspection and the check).
fn media_of(media_type: &str) -> Result<Media, String> {
    Media::of_type(media_type).ok_or_else(|| format!("目前只支持 DVD 和 CD 光盘，这张是 {media_type}"))
}

#[tauri::command]
async fn start_calibration(
    app: AppHandle,
    state: State<'_, Studio>,
    drive_id: String,
    media_type: String,
    max_targets: usize,
    reps: usize,
    range_pct: (f64, f64),
) -> Result<CalibrationResult, String> {
    let cancel = fresh_cancel(&state);
    let held = Holding::new(&state);
    blocking(move || {
        let _held = held;
        let media = media_of(&media_type)?;
        let mut d = drive::open_timed(&drive_id)?;
        let image_sectors = if media == Media::Cd { disc_check::calibration_sectors(d.as_mut()) } else { None };
        let cfg = LadderConfig { max_targets, reps, range_pct, media, image_sectors, ..Default::default() };
        let a = app.clone();
        ladder::run_ladder_with_diag(
            d.as_mut(),
            &cfg,
            &cancel,
            &mut |e| {
                let _ = a.emit("calib://rung-progress", e);
            },
            &mut |m| {
                let _ = app.emit("calib://status", m);
            },
            &mut |e| {
                let _ = a.emit("calib://diag", e);
            },
        )
    })
    .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SystemInfo {
    os: String,
    arch: String,
}

/// The platform this build runs on, for issue reports.
#[tauri::command]
fn system_info() -> SystemInfo {
    SystemInfo { os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into() }
}

/// The in-memory trace of recent low-level steps, for issue reports.
#[tauri::command]
fn recent_trace() -> Vec<String> {
    disc_core::trace::recent_trace()
}

/// Language files people made or were given, from the `locales` folder next to the app's
/// data. The page reads them: this only lists the folder and hands back what each file says.
#[derive(serde::Serialize)]
struct UserLocales {
    dir: String,
    files: Vec<UserLocaleFile>,
    /// Files that could not be read, each with why.
    problems: Vec<String>,
}

#[derive(serde::Serialize)]
struct UserLocaleFile {
    name: String,
    content: String,
}

/// Interface text is small: a file larger than this is not a language file.
const MAX_LOCALE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LOCALE_FILES: usize = 64;

/// The starting point for a translation, kept in the folder and written again on every read
/// so it always holds every string. Its name starts with `_`, so it is never offered as a
/// language itself: people copy it and translate the copy.
const LOCALE_TEMPLATE: &str = "_template.json";

#[tauri::command]
fn user_locales(app: AppHandle, template: String) -> Result<UserLocales, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?.join("locales");
    // Made at once, so there is a folder to open and drop files into.
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut problems = Vec::new();
    if let Err(e) = write_atomic(&dir.join(LOCALE_TEMPLATE), template.as_bytes()) {
        problems.push(format!("{LOCALE_TEMPLATE}: {e}"));
    }
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && n.len() > 5 && !n.starts_with('_'))
        .collect();
    names.sort();
    if names.len() > MAX_LOCALE_FILES {
        problems.push(format!("only the first {MAX_LOCALE_FILES} files are read"));
        names.truncate(MAX_LOCALE_FILES);
    }
    let mut files = Vec::new();
    for name in names {
        let path = dir.join(&name);
        match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_LOCALE_BYTES => problems.push(format!("{name}: too large")),
            _ => match std::fs::read_to_string(&path) {
                Ok(content) => files.push(UserLocaleFile { name, content }),
                Err(e) => problems.push(format!("{name}: {e}")),
            },
        }
    }
    Ok(UserLocales { dir: dir.to_string_lossy().into_owned(), files, problems })
}

/// Opens the tray. Writes nothing.
#[tauri::command]
async fn eject_disc(drive_id: String) -> Result<(), String> {
    blocking(move || drive::eject(&drive_id)).await
}

/// What the drive holds, for deciding whether calibrating starts with a burn.
#[tauri::command]
async fn inspect_disc(state: State<'_, Studio>, drive_id: String) -> Result<DiscKind, String> {
    // Reading a CD takes it off the desktop until the read lets go: quitting waits for that.
    let held = Holding::new(&state);
    blocking(move || {
        let _held = held;
        disc_check::inspect(&drive_id)
    })
    .await
}

/// Reads a burned calibration disc back before it is timed. Only reads.
#[tauri::command]
async fn check_calibration_disc(app: AppHandle, state: State<'_, Studio>, drive_id: String, media_type: String) -> Result<DiscCheck, String> {
    let cancel = fresh_cancel(&state);
    let held = Holding::new(&state);
    blocking(move || {
        let _held = held;
        let media = media_of(&media_type)?;
        let mut d = drive::open_timed(&drive_id)?;
        disc_check::check_calibration_disc(d.as_mut(), media, &cancel, &mut |p| {
            let _ = app.emit("calib://check", p);
        })
    })
    .await
}

#[tauri::command]
async fn analyze_artwork(image_path: String) -> Result<ArtworkAnalysis, String> {
    blocking(move || artwork::analyze(Path::new(&image_path))).await
}

fn preview_art(state: &Studio, cfg: &CarveJobConfig) -> Result<Composition, String> {
    let mut cache = state.pictures.lock().unwrap();
    cache.retain(|path, _| cfg.layers.iter().any(|l| &l.path == path));
    let mut layers = Vec::with_capacity(cfg.layers.len());
    for l in &cfg.layers {
        let picture = match cache.get(&l.path) {
            Some(p) => p.clone(),
            None => {
                let p = Arc::new(Picture::load(Path::new(&l.path), Some(PREVIEW_EDGE))?);
                cache.insert(l.path.clone(), p.clone());
                p
            }
        };
        layers.push((l.clone(), picture));
    }
    Ok(Composition::new(layers))
}

/// The native preview, for where the window has no WebGL.
#[tauri::command]
async fn simulate_disc_preview(
    app: AppHandle,
    config: CarveJobConfig,
    preview_size: u32,
) -> Result<String, String> {
    blocking(move || {
        let state = app.state::<Studio>();
        let art = preview_art(&state, &config)?;
        let spiral = config.preset.spiral()?;
        let tone = Tone::from_duty(config.servo_safe_dither, config.max_dark_duty_cycle);
        preview::render_data_url(&PreviewInput {
            design: &spiral,
            actual: &spiral,
            art: &art,
            min_luma: if tone.servo_safe { tone.min_luma } else { 0.0 },
            size: preview_size.clamp(128, 2048),
        })
    })
    .await
}

/// A picture for the live preview as raw bytes (see `artwork::preview_texture`); the disc
/// renderer places and tones it every frame.
#[tauri::command]
async fn preview_texture(image_path: String) -> Result<tauri::ipc::Response, String> {
    blocking(move || artwork::preview_texture(Path::new(&image_path), PREVIEW_EDGE))
        .await
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
async fn save_composition(path: String, layers: Vec<serde_json::Map<String, serde_json::Value>>) -> Result<(), String> {
    blocking(move || {
        let bytes = composition::pack(&layers)?;
        std::fs::write(&path, bytes).map_err(|e| e.to_string())
    })
    .await
}

/// The pictures are copied into the app's own folder, so the layers stay valid after
/// the composition file moves.
#[tauri::command]
async fn open_composition(app: AppHandle, path: String) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let images = app.path().app_data_dir().map_err(|e| e.to_string())?.join("images");
    blocking(move || {
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        composition::unpack(&bytes, &images)
    })
    .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BuiltIso {
    summary: CarveJobSummary,
    audit: IsoAudit,
}

#[tauri::command]
async fn build_carved_iso(
    app: AppHandle,
    state: State<'_, Studio>,
    config: CarveJobConfig,
    disc_image: Option<u32>,
) -> Result<BuiltIso, String> {
    let cancel = fresh_cancel(&state);
    blocking(move || {
        let image_sectors = config.preset.image_sectors(disc_image);
        let summary = carver::build_iso(&config, image_sectors, &cancel, &|p| {
            let _ = app.emit("carve://progress", p);
        })?;
        let audit = carver::audit_iso(Path::new(&summary.output_iso_path), &Encoding::of(&config))?;
        Ok(BuiltIso { summary, audit })
    })
    .await
}

pub(crate) fn load_mesh_bytes(app: Option<&AppHandle>, path: &str) -> Result<Vec<u8>, String> {
    if let Some(a) = app {
        if plugins::has_holo_solver(a) && plugins::active_holo_solver_supports(a, "loadMesh") {
            let res = plugins::run_holo_solver_rpc(a, "loadMesh", serde_json::json!({ "path": path }))?;
            return plugins::decode_base64_field(&res, "bytesBase64");
        }
    }
    let mesh = disc_core::holo::model3d::load_mesh_or_builtin(path)?;
    disc_core::holo::model3d::mesh_to_display_bytes(&mesh)
}

/// Load a 3D mesh (OBJ / glTF / GLB or `builtin:star`) into a normalized, size-limited binary
/// buffer for the 3D scene editor viewport, with UVs, groups and base-colour materials/textures.
#[tauri::command]
async fn holo_load_mesh(app: AppHandle, path: String) -> Result<tauri::ipc::Response, String> {
    blocking(move || load_mesh_bytes(Some(&app), &path))
        .await
        .map(tauri::ipc::Response::new)
}

pub(crate) fn solved_scene(
    scene: &disc_core::holo::model3d::Scene,
    options: &disc_core::holo::turntable::Options,
    preset: &DiscGeometryPreset,
) -> Result<disc_core::holo::turntable::Solution, String> {
    use disc_core::holo::{design, turntable};
    static LAST: Mutex<Option<(String, turntable::Solution)>> = Mutex::new(None);
    // A cache hit here bypasses the per-asset modification checks in the solver.
    let modified: Vec<_> = scene.paths().map(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok()).collect();
    let key = serde_json::to_string(&(scene, options, preset, modified)).map_err(|e| e.to_string())?;
    if let Some((k, v)) = LAST.lock().unwrap().as_ref() {
        if *k == key {
            return Ok(v.clone());
        }
    }
    let shared = design::codebook_for(scene, preset.channel_bit_length_nm * 1e-3);
    // The picture is solved outside the data ring. A file gone missing shows when burning,
    // not as a preview that stops working.
    let planned = disc_core::holo::data_area::plan_scene(scene, preset, preset.image_sectors(None)).ok().flatten();
    let drawn = disc_core::holo::data_area::picture_preset(preset, planned.as_ref());
    let s = turntable::solve(scene, options, &shared.0, &shared.1, &drawn)?;
    *LAST.lock().unwrap() = Some((key, s.clone()));
    Ok(s)
}

#[test]
fn solved_scene_reloads_an_edited_model() {
    use disc_core::holo::{model3d::Scene, turntable::Options};
    use std::fs;
    use std::io::Write;
    use std::time::Duration;

    let path = std::env::temp_dir().join(format!("discratcher-model-{}.obj", std::process::id()));
    let scene: Scene = serde_json::from_value(serde_json::json!({
        "version": 3, "positions": [{"id": "p", "phiDeg": 0, "items": [{
            "kind": "model", "id": "m", "name": "m", "path": path,
            "positionMm": [0, 40, 0], "rotationDeg": [0, 0, 0], "scaleMm": 20
        }]}]
    })).unwrap();
    let opts = Options { grid: 64, ..Default::default() };
    let preset = disc_core::preset::reference_preset();
    let solve = || solved_scene(&scene, &opts, &preset).unwrap().solved;
    let mut file = fs::File::create_new(&path).unwrap();
    file.write_all(b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    drop(file);
    let first = solve();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "v 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\n").unwrap();
    // Make the edit visible even on filesystems with coarse timestamps.
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(modified + Duration::from_secs(4)).unwrap();
    drop(file);
    let edited = solve();
    fs::remove_file(&path).unwrap();
    assert!(first.weights != edited.weights);
}

/// How much the design's files take and where its data ring ends.
#[tauri::command]
async fn holo_data_area(data: disc_core::holo::data_area::DataArea, preset: DiscGeometryPreset) -> Result<Option<disc_core::holo::data_area::DataSummary>, String> {
    blocking(move || {
        let image_sectors = preset.image_sectors(None);
        Ok(disc_core::holo::data_area::plan(&data, &preset, image_sectors, disc_core::iso9660::HOLO_VOLUME)?.map(|p| p.summary))
    })
    .await
}

/// Whether a scene reads as one: a change an assistant makes is tried here before it is shown.
#[tauri::command]
fn scene_check(scene: disc_core::holo::model3d::Scene) {
    drop(scene);
}

/// The solved scene's weights, for the page to draw on the graphics card.
#[tauri::command]
async fn holo_scene_weights(
    app: AppHandle,
    scene: serde_json::Value,
    options: serde_json::Value,
    preset: DiscGeometryPreset,
    tone: FlatTone,
) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        if plugins::has_holo_solver(&app) && plugins::active_holo_solver_supports(&app, "solveWeights") {
            let res = plugins::run_holo_solver_rpc(
                &app,
                "solveWeights",
                serde_json::json!({
                    "scene": scene,
                    "options": options,
                    "preset": preset,
                    "tone": tone,
                }),
            )?;
            let bytes = plugins::decode_base64_field(&res, "bytesBase64")?;
            return Ok(tauri::ipc::Response::new(bytes));
        }

        let scene_core: disc_core::holo::model3d::Scene = serde_json::from_value(scene)
            .map_err(|e| format!("Failed to deserialize scene: {e}"))?;
        let opts_core: disc_core::holo::turntable::Options = serde_json::from_value(options)
            .map_err(|e| format!("Failed to deserialize options: {e}"))?;
        let s = solved_scene(&scene_core, &opts_core, &preset)?;
        // Pictures are drawn at the solve grid's size, so a long edge of 1024 is plenty.
        let flat = if s.flat.pictures.is_empty() {
            vec![]
        } else {
            let t = disc_core::carver::Tone::from_duty(tone.servo_safe_dither, tone.max_dark_duty_cycle);
            disc_core::holo::flat::Flat::load(s.flat.clone(), &scene_core, Some(1024))?.preview_layer(t)
        };
        Ok(tauri::ipc::Response::new(disc_core::holo::turntable::weight_layers(&s.solved, &flat)))
    })
    .await
}

/// Works out what the hologram designer needs for discs of this bit length ahead of time: the
/// codebook takes seconds, which would otherwise come out of the first preview.
#[tauri::command]
async fn holo_prepare(app: AppHandle, channel_bit_length_nm: f64) -> Result<(), String> {
    blocking(move || {
        if plugins::has_holo_solver(&app) && plugins::active_holo_solver_supports(&app, "prepare") {
            plugins::run_holo_solver_rpc(
                &app,
                "prepare",
                serde_json::json!({ "channelBitLengthNm": channel_bit_length_nm }),
            )?;
            return Ok(());
        }
        disc_core::holo::design::shared_codebook(channel_bit_length_nm * 1e-3);
        disc_core::holo::design::carve_looks(channel_bit_length_nm * 1e-3);
        Ok(())
    })
    .await
}

/// What each sequence looks like by angle, for the page to draw on the graphics card; with
/// `dead_zone_carriers`, the codebook a design that asks for them is solved with.
#[tauri::command]
async fn holo_response_tables(
    app: AppHandle,
    preset: DiscGeometryPreset,
    dead_zone_carriers: Option<bool>,
) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        if plugins::has_holo_solver(&app) && plugins::active_holo_solver_supports(&app, "responseTables") {
            let res = plugins::run_holo_solver_rpc(
                &app,
                "responseTables",
                serde_json::json!({
                    "preset": preset,
                    "deadZoneCarriers": dead_zone_carriers.unwrap_or(false),
                }),
            )?;
            let bytes = plugins::decode_base64_field(&res, "bytesBase64")?;
            return Ok(tauri::ipc::Response::new(bytes));
        }

        let bit_um = preset.channel_bit_length_nm * 1e-3;
        let shared = if dead_zone_carriers.unwrap_or(false) {
            disc_core::holo::design::dead_zone_codebook(bit_um)
        } else {
            disc_core::holo::design::shared_codebook(bit_um)
        };
        let carve = disc_core::holo::design::carve_looks(preset.channel_bit_length_nm * 1e-3);
        Ok(tauri::ipc::Response::new(disc_core::holo::turntable::response_tables(&shared.1, &carve, preset.base_pitch_um)))
    })
    .await
}

/// How flat pictures are dithered: the carve page's own settings.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlatTone {
    servo_safe_dither: bool,
    max_dark_duty_cycle: f64,
}

pub(crate) fn build_holo_scene_iso_from_value(
    app: &AppHandle,
    scene: &serde_json::Value,
    options: &serde_json::Value,
    preset: &DiscGeometryPreset,
    servo_safe_dither: bool,
    max_dark_duty_cycle: f64,
    output_iso_path: &str,
    disc_image: Option<u32>,
    cancel: &AtomicBool,
    on_percent: &(dyn Fn(f64) + Sync),
) -> Result<serde_json::Value, String> {
    if plugins::has_holo_solver(app) && plugins::active_holo_solver_supports(app, "buildIso") {
        let req_json = serde_json::json!({
            "scene": scene,
            "options": options,
            "preset": preset,
            "tone": {
                "servoSafeDither": servo_safe_dither,
                "maxDarkDutyCycle": max_dark_duty_cycle,
            },
            "outputIsoPath": output_iso_path,
            "discImage": disc_image,
        });
        return plugins::run_holo_solver_build_iso(app, &req_json, cancel, &|pct, mb, dark| {
            on_percent(pct);
            let _ = app.emit(
                "carve://progress",
                serde_json::json!({
                    "percent": pct,
                    "mbPerS": mb,
                    "maxSectorDarkRatio": dark,
                }),
            );
        });
    }

    let scene_core: disc_core::holo::model3d::Scene = serde_json::from_value(scene.clone())
        .map_err(|e| format!("Failed to deserialize scene: {e}"))?;
    let opts_core: disc_core::holo::turntable::Options = serde_json::from_value(options.clone())
        .map_err(|e| format!("Failed to deserialize options: {e}"))?;
    let image_sectors = preset.image_sectors(disc_image);
    let s = solved_scene(&scene_core, &opts_core, preset)?;
    let shared = disc_core::holo::design::codebook_for(&scene_core, preset.channel_bit_length_nm * 1e-3);
    // Flat pictures at full size, as the carve page burns them.
    let flat = if s.flat.pictures.is_empty() {
        None
    } else {
        Some(disc_core::holo::flat::Flat::load(s.flat.clone(), &scene_core, None)?)
    };
    let tone = disc_core::carver::Tone::from_duty(servo_safe_dither, max_dark_duty_cycle);
    let data = disc_core::holo::data_area::plan_scene(&scene_core, preset, image_sectors)?;
    let summary = disc_core::holo::design::build_iso(
        preset,
        image_sectors,
        &shared.0,
        &s.solved,
        flat.as_ref().map(|f| (f, tone)),
        data.as_ref(),
        output_iso_path,
        cancel,
        &|p| {
            on_percent(p.percent);
            let _ = app.emit("carve://progress", p);
        },
    )?;
    serde_json::to_value(summary).map_err(|e| e.to_string())
}

#[tauri::command]
async fn holo_build_scene_iso(
    app: AppHandle,
    state: State<'_, Studio>,
    scene: serde_json::Value,
    options: serde_json::Value,
    preset: DiscGeometryPreset,
    tone: FlatTone,
    output_iso_path: String,
    disc_image: Option<u32>,
) -> Result<serde_json::Value, String> {
    let cancel = fresh_cancel(&state);
    blocking(move || {
        build_holo_scene_iso_from_value(
            &app,
            &scene,
            &options,
            &preset,
            tone.servo_safe_dither,
            tone.max_dark_duty_cycle,
            &output_iso_path,
            disc_image,
            &cancel,
            &|_| {},
        )
    })
    .await
}

/// Merge any extra plugin fields from `source` (top-level, per-position, per-item) into `saved`,
/// preserving path rewrites produced by `disc_core::holo::project::save`.
pub(crate) fn merge_scene_extra_fields(saved: &mut serde_json::Value, source: &serde_json::Value) {
    let (Some(dst_obj), Some(src_obj)) = (saved.as_object_mut(), source.as_object()) else {
        return;
    };
    for (k, v) in src_obj {
        if !dst_obj.contains_key(k) && !v.is_null() {
            dst_obj.insert(k.clone(), v.clone());
        }
    }

    let (Some(dst_pos), Some(src_pos)) = (
        dst_obj.get_mut("positions").and_then(serde_json::Value::as_array_mut),
        src_obj.get("positions").and_then(serde_json::Value::as_array),
    ) else {
        return;
    };
    for (idx, dp) in dst_pos.iter_mut().enumerate() {
        let dp_id = dp.get("id").and_then(serde_json::Value::as_str).map(str::to_string);
        let sp_opt = dp_id
            .as_deref()
            .and_then(|id| {
                src_pos
                    .iter()
                    .find(|p| p.get("id").and_then(serde_json::Value::as_str) == Some(id))
            })
            .or_else(|| src_pos.get(idx));
        let Some(sp) = sp_opt else { continue };
        if let (Some(dp_obj), Some(sp_obj)) = (dp.as_object_mut(), sp.as_object()) {
            for (k, v) in sp_obj {
                if !dp_obj.contains_key(k) && !v.is_null() {
                    dp_obj.insert(k.clone(), v.clone());
                }
            }
            if let (Some(dst_items), Some(src_items)) = (
                dp_obj.get_mut("items").and_then(serde_json::Value::as_array_mut),
                sp_obj.get("items").and_then(serde_json::Value::as_array),
            ) {
                for (item_idx, di) in dst_items.iter_mut().enumerate() {
                    let di_id = di.get("id").and_then(serde_json::Value::as_str).map(str::to_string);
                    let si_opt = di_id
                        .as_deref()
                        .and_then(|id| {
                            src_items
                                .iter()
                                .find(|it| it.get("id").and_then(serde_json::Value::as_str) == Some(id))
                        })
                        .or_else(|| src_items.get(item_idx));
                    if let (Some(di_obj), Some(si_obj)) =
                        (di.as_object_mut(), si_opt.and_then(serde_json::Value::as_object))
                    {
                        for (k, v) in si_obj {
                            if !di_obj.contains_key(k) && !v.is_null() {
                                di_obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Inspect a target folder before saving a design into it.
#[tauri::command]
async fn design_folder_state(dir: String) -> Result<disc_core::holo::project::FolderState, String> {
    blocking(move || disc_core::holo::project::folder_state(Path::new(&dir))).await
}

/// Save a design into its folder, bringing every file it uses inside. Returns the scene with its
/// paths pointing at those copies, preserving extra plugin metadata.
#[tauri::command]
async fn design_save(app: AppHandle, dir: String, scene: serde_json::Value) -> Result<serde_json::Value, String> {
    let recents = recents_path(&app)?;
    blocking(move || {
        let core_scene: disc_core::holo::model3d::Scene = serde_json::from_value(scene.clone())
            .map_err(|e| format!("Failed to deserialize scene: {e}"))?;
        let saved = disc_core::holo::project::save(Path::new(&dir), &core_scene)?;
        let mut merged = serde_json::to_value(&saved).map_err(|e| e.to_string())?;
        merge_scene_extra_fields(&mut merged, &scene);
        let design_file = Path::new(&dir).join(disc_core::holo::project::DESIGN_FILE);
        let bytes = serde_json::to_vec_pretty(&merged).map_err(|e| e.to_string())?;
        write_atomic(&design_file, &bytes)?;
        // The list is a convenience: a failure to update it never fails the save.
        let _ = disc_core::holo::project::remember_recent(&recents, Path::new(&dir));
        Ok(merged)
    })
    .await
}

fn recents_path(app: &AppHandle) -> Result<PathBuf, String> {
    data_file(app, "recent-designs.json")
}

/// The designs opened or saved before, newest first, each marked found or not.
#[tauri::command]
async fn design_recents(app: AppHandle) -> Result<Vec<disc_core::holo::project::Recent>, String> {
    let file = recents_path(&app)?;
    blocking(move || Ok(disc_core::holo::project::recents(&file))).await
}

/// Take a design off the list, leaving its folder alone.
#[tauri::command]
async fn design_forget_recent(app: AppHandle, dir: String) -> Result<Vec<disc_core::holo::project::Recent>, String> {
    let file = recents_path(&app)?;
    blocking(move || disc_core::holo::project::forget_recent(&file, &dir)).await
}

/// Point a design on the list that has moved at the folder it is in now.
#[tauri::command]
async fn design_relocate_recent(app: AppHandle, old: String, dir: String) -> Result<Vec<disc_core::holo::project::Recent>, String> {
    let file = recents_path(&app)?;
    blocking(move || disc_core::holo::project::relocate_recent(&file, &old, Path::new(&dir))).await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenedDesign {
    /// As written, of whatever version; the page brings it up to date.
    pub(crate) scene: serde_json::Value,
    /// The design's folder; none for a scene file from before designs were folders.
    dir: Option<String>,
}

/// Open a design folder, its `design.json`, or an older scene file.
#[tauri::command]
async fn design_open(app: AppHandle, path: String) -> Result<OpenedDesign, String> {
    let recents = recents_path(&app)?;
    blocking(move || {
        let (scene, dir) = disc_core::holo::project::open(Path::new(&path))?;
        if let Some(d) = &dir {
            let _ = disc_core::holo::project::remember_recent(&recents, d);
        }
        Ok(OpenedDesign { scene, dir: dir.map(|d| d.to_string_lossy().into()) })
    })
    .await
}

/// Rename a design's folder within its parent, refusing if the new name is taken. Returns the
/// new path, and the recent list follows the design there.
#[tauri::command]
async fn design_rename(app: AppHandle, dir: String, name: String) -> Result<String, String> {
    let recents = recents_path(&app)?;
    blocking(move || {
        let old = Path::new(&dir);
        // The list holds canonical paths.
        let key = old.canonicalize().unwrap_or_else(|_| old.to_path_buf()).to_string_lossy().into_owned();
        let new = disc_core::holo::project::rename_design(old, &name)?;
        let _ = disc_core::holo::project::relocate_recent(&recents, &key, &new);
        Ok(new.to_string_lossy().into_owned())
    })
    .await
}

pub(crate) fn templates_root(app: &AppHandle) -> Result<PathBuf, String> {
    data_file(app, "templates")
}

/// The templates on this machine, saved here or downloaded from the library, by name.
#[tauri::command]
async fn design_templates(app: AppHandle) -> Result<Vec<disc_core::holo::project::TemplateInfo>, String> {
    let root = templates_root(&app)?;
    blocking(move || Ok(disc_core::holo::project::list_templates(&root))).await
}

/// Save a design, files and all, as a template named `name`, replacing one of that name.
#[tauri::command]
async fn design_template_save(app: AppHandle, name: String, scene: serde_json::Value) -> Result<(), String> {
    let root = templates_root(&app)?;
    blocking(move || {
        let core_scene: disc_core::holo::model3d::Scene = serde_json::from_value(scene.clone())
            .map_err(|e| format!("Failed to deserialize scene: {e}"))?;
        disc_core::holo::project::save_template(&root, &name, &core_scene)?;
        let tpl_json = root.join(&name).join(disc_core::holo::project::DESIGN_FILE);
        if tpl_json.is_file() {
            if let Ok(bytes) = std::fs::read(&tpl_json) {
                if let Ok(mut saved_val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    merge_scene_extra_fields(&mut saved_val, &scene);
                    if let Ok(out) = serde_json::to_vec_pretty(&saved_val) {
                        let _ = write_atomic(&tpl_json, &out);
                    }
                }
            }
        }
        Ok(())
    })
    .await
}

/// Delete a template and its files.
#[tauri::command]
async fn design_template_delete(app: AppHandle, name: String) -> Result<(), String> {
    let root = templates_root(&app)?;
    blocking(move || disc_core::holo::project::delete_template(&root, &name)).await
}

/// A picture data URL's bytes and file extension.
fn picture_of(data_url: &str) -> Result<(Vec<u8>, &'static str), String> {
    use base64::Engine;
    let (b64, ext) = [("data:image/png;base64,", "png"), ("data:image/jpeg;base64,", "jpg")]
        .iter()
        .find_map(|(head, ext)| Some((data_url.strip_prefix(head)?, *ext)))
        .ok_or("图片数据无效")?;
    Ok((base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?, ext))
}

/// A PNG data URL's bytes.
fn png_of(data_url: &str) -> Result<Vec<u8>, String> {
    match picture_of(data_url)? {
        (bytes, "png") => Ok(bytes),
        _ => Err("图片数据无效".into()),
    }
}

/// Keep a saved design's thumbnails, PNG data URLs, in its folder: as designed, and as seen when solved.
#[tauri::command]
async fn design_thumb_save(dir: String, png: String, seen: Option<String>) -> Result<(), String> {
    blocking(move || {
        let seen = seen.map(|s| png_of(&s)).transpose()?;
        disc_core::holo::project::save_thumb(Path::new(&dir), &png_of(&png)?, seen.as_deref())
    })
    .await
}

/// The contributor disc's lotus flower and leaf, made with tools/blender, and its picture of names.
const THANKS_LOTUS: &[u8] = include_bytes!("../assets/thanks/lotus.obj");
const THANKS_LEAF: &[u8] = include_bytes!("../assets/thanks/lotus-leaf.obj");

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ThanksKit {
    picture: String,
    lotus: String,
    leaf: String,
}

/// Lay out the contributor disc's files where a new design takes them from: the two models and
/// `png`, its picture (a PNG data URL). Saving the design copies them into its folder.
#[tauri::command]
async fn thanks_kit(app: AppHandle, png: String) -> Result<ThanksKit, String> {
    let dir = cache_root(&app)?.join("thanks");
    blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let put = |name: &str, bytes: &[u8]| -> Result<String, String> {
            let at = dir.join(name);
            std::fs::write(&at, bytes).map_err(|e| e.to_string())?;
            Ok(at.to_string_lossy().into_owned())
        };
        Ok(ThanksKit { picture: put("contributors.png", &png_of(&png)?)?, lotus: put("lotus.obj", THANKS_LOTUS)?, leaf: put("lotus-leaf.obj", THANKS_LEAF)? })
    })
    .await
}

/// A folder for pictures made here that a design takes until it is saved, which copies them into
/// its own. Ones not made or asked for again in a month are cleared away.
pub(crate) fn kept_dir(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    const KEEP: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);
    let dir = cache_root(app)?.join(name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if old.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEEP)) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    Ok(dir)
}

/// Keep a picture made on the page, a PNG or JPEG data URL, in the kept folder `folder`: named by
/// what it shows, so each has its own.
fn keep_picture(app: &AppHandle, folder: &str, stem: &str, data_url: &str) -> Result<String, String> {
    use std::hash::{Hash, Hasher};
    let (bytes, ext) = picture_of(data_url)?;
    let mut name = std::hash::DefaultHasher::new();
    bytes.hash(&mut name);
    let at = kept_dir(app, folder)?.join(format!("{stem}-{:016x}.{ext}", name.finish()));
    std::fs::write(&at, bytes).map_err(|e| e.to_string())?;
    Ok(at.to_string_lossy().into_owned())
}

/// Keep the picture drawn from a text where the design takes it from.
#[tauri::command]
async fn text_picture_save(app: AppHandle, png: String) -> Result<String, String> {
    blocking(move || keep_picture(&app, "text", "text", &png)).await
}

/// Keep a frame taken from a video where the design takes it from.
#[tauri::command]
async fn frame_save(app: AppHandle, picture: String) -> Result<String, String> {
    blocking(move || keep_picture(&app, "frames", "video", &picture)).await
}

/// A video is read whole into the page, which plays it to take frames from.
const MAX_VIDEO: u64 = 1 << 30;

#[tauri::command]
async fn read_video(path: String) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        let bytes = std::fs::metadata(&path).map_err(|e| format!("无法读取文件：{e}"))?.len();
        if bytes > MAX_VIDEO {
            return Err("视频超过 1 GB，请先截取需要的片段".into());
        }
        std::fs::read(&path).map(tauri::ipc::Response::new).map_err(|e| format!("无法读取文件：{e}"))
    })
    .await
}

/// A picture of the design, no longer than `edge`, as a data URL: sharper than its thumbnail, for
/// a large render.
#[tauri::command]
async fn picture_url(image_path: String, edge: u32) -> Result<String, String> {
    blocking(move || {
        use base64::Engine;
        let (bytes, ext) = disc_core::depth::encode(disc_core::depth::open(Path::new(&image_path), edge.clamp(16, 8192))?)?;
        let kind = if ext == "jpg" { "jpeg" } else { ext };
        Ok(format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
    })
    .await
}

/// Write a rendered picture, a PNG data URL, to the file the user picked.
#[tauri::command]
async fn render_save(path: String, png: String) -> Result<(), String> {
    blocking(move || std::fs::write(&path, png_of(&png)?).map_err(|e| e.to_string())).await
}

/// A new folder for a render's frames, inside `parent` or, without one, among the app's working
/// files. An earlier one of the same name is left as it is.
#[tauri::command]
async fn render_folder(app: AppHandle, parent: Option<String>, name: String) -> Result<String, String> {
    blocking(move || {
        let root = match parent {
            Some(p) => PathBuf::from(p),
            None => cache_root(&app)?.join("renders"),
        };
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        fresh_folder(&root, &name).map(|p| p.to_string_lossy().into_owned())
    })
    .await
}

fn fresh_folder(root: &Path, name: &str) -> Result<PathBuf, String> {
    let plain: String = name.trim().chars().map(|c| if r#"/\:*?"<>|"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let plain = if plain.trim_matches('.').is_empty() { "render".to_string() } else { plain };
    for n in 1..10_000 {
        let dir = root.join(if n == 1 { plain.clone() } else { format!("{plain} {n}") });
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("无法新建文件夹".into())
}

#[cfg(test)]
#[test]
fn a_render_never_lands_in_an_earlier_ones_folder() {
    let root = std::env::temp_dir().join(format!("discratcher-renders-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let made: Vec<_> = ["a/b", "a/b", "..", "a/b"].iter().map(|n| fresh_folder(&root, n).unwrap().strip_prefix(&root).unwrap().to_string_lossy().into_owned()).collect();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(made, ["a_b", "a_b 2", "render", "a_b 3"]);
}

/// A development aid: write a PNG data URL into the app's cache and say where.
#[tauri::command]
async fn dev_image_save(app: AppHandle, png: String) -> Result<String, String> {
    let dir = cache_root(&app)?.join("dev");
    blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let out = dir.join(format!("design-{stamp}.png"));
        std::fs::write(&out, png_of(&png)?).map_err(|e| e.to_string())?;
        Ok(out.to_string_lossy().into_owned())
    })
    .await
}

/// A template's scene, as a design with no folder of its own yet: its files stay in the template's.
#[tauri::command]
async fn design_template_open(app: AppHandle, name: String) -> Result<OpenedDesign, String> {
    let root = templates_root(&app)?;
    blocking(move || Ok(OpenedDesign { scene: disc_core::holo::project::open_template(&root, &name)?, dir: None })).await
}

pub(crate) fn burn_iso_with_plugin(
    app: &AppHandle,
    drive_id: &str,
    iso_path: &str,
    speed: u8,
    verify: bool,
    overwrite_id: Option<&str>,
    cancel: &Arc<AtomicBool>,
    mut on_status: impl FnMut(&str, Option<f64>, &str),
) -> Result<(), String> {
    // Base both the size check and the erase decision on the same fresh report.
    let disc = drive::check_burnable(drive_id, iso_path, overwrite_id)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("已取消".into());
    }
    if plugins::has_burn_backend(app) {
        return plugins::run_burn_backend(
            app,
            drive_id,
            iso_path,
            speed,
            verify,
            cancel,
            &mut |pct, msg| {
                let p = burner::BurnProgress {
                    percent: Some(pct),
                    message: msg.to_string(),
                    ..Default::default()
                };
                let _ = app.emit("burn://progress", &p);
                on_status("write", Some(pct), msg);
            },
        );
    }

    if disc == drive::DiscUse::Erasable && drive::erases_before_burn() {
        drive::erase(drive_id, cancel, &mut |p| {
            let _ = app.emit("burn://progress", &p);
            on_status("erase", p.percent, &p.message);
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
    }

    #[cfg(target_os = "windows")]
    {
        let reporter = app.clone();
        return disc_core::drive::windows::burn(drive_id, iso_path, speed, verify, Arc::clone(cancel), move |percent, phase| {
            let p = burner::BurnProgress {
                percent: Some(percent),
                message: phase.to_string(),
                ..Default::default()
            };
            let _ = reporter.emit("burn://progress", p);
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let argv = burner::burn_command(drive_id, iso_path, speed, verify, disc)?;
        let mut emit = |p: burner::BurnProgress| {
            let _ = app.emit("burn://progress", &p);
            on_status("write", p.percent, &p.message);
        };
        burner::burn(&argv, cancel, &mut emit)
    }
}

#[tauri::command]
async fn burn_iso_to_drive(
    app: AppHandle,
    state: State<'_, Studio>,
    drive_id: String,
    iso_path: String,
    speed: u8,
    verify: bool,
    overwrite_id: Option<String>,
) -> Result<(), String> {
    let cancel = fresh_cancel(&state);
    // Quitting mid-burn stops the burner and waits for it, rather than leave it writing alone.
    let held = Holding::new(&state);
    blocking(move || {
        let _held = held;
        // Base both the size check and the erase decision on the same fresh report.
        let disc = drive::check_burnable(&drive_id, &iso_path, overwrite_id.as_deref())?;
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        if plugins::has_burn_backend(&app) {
            return plugins::run_burn_backend(
                &app,
                &drive_id,
                &iso_path,
                speed,
                verify,
                &cancel,
                &mut |pct, msg| {
                    let p = burner::BurnProgress {
                        percent: Some(pct),
                        message: msg.to_string(),
                        ..Default::default()
                    };
                    let _ = app.emit("burn://progress", p);
                },
            );
        }

        if disc == drive::DiscUse::Erasable && drive::erases_before_burn() {
            drive::erase(&drive_id, &cancel, &mut |p| {
                let _ = app.emit("burn://progress", p);
            })?;
            if cancel.load(Ordering::Relaxed) {
                return Err("已取消".into());
            }
        }
        #[cfg(target_os = "windows")]
        {
            let reporter = app.clone();
            return disc_core::drive::windows::burn(&drive_id, &iso_path, speed, verify, cancel, move |percent, phase| {
                let p = burner::BurnProgress { percent: Some(percent), message: phase.to_string(), ..Default::default() };
                let _ = reporter.emit("burn://progress", p);
            });
        }
        #[cfg(not(target_os = "windows"))]
        {
            let argv = burner::burn_command(&drive_id, &iso_path, speed, verify, disc)?;
            let mut emit = |p: burner::BurnProgress| {
                let _ = app.emit("burn://progress", p);
            };
            burner::burn(&argv, &cancel, &mut emit)
        }
    })
    .await
}

#[tauri::command]
fn holo_sync_live_scene(
    state: State<'_, Studio>,
    scene: Option<serde_json::Value>,
    design_dir: Option<String>,
    preset_id: Option<String>,
    options: Option<serde_json::Value>,
) {
    *state.live_scene.lock().unwrap() = scene.filter(|v| !v.is_null());
    *state.live_design_dir.lock().unwrap() = design_dir;
    *state.live_preset_id.lock().unwrap() = preset_id;
    *state.live_options.lock().unwrap() = options.filter(|v| !v.is_null());
}

#[tauri::command]
async fn bridge_status(
    app: AppHandle,
    state: State<'_, Studio>,
) -> Result<bridge::BridgeStatus, String> {
    let _ = state.bridge();
    blocking(move || Ok(bridge::get_status(&app))).await
}

#[tauri::command]
async fn bridge_list_sequence_dir(dir: String) -> Result<Vec<String>, String> {
    blocking(move || bridge::list_sequence_dir(&dir)).await
}

#[tauri::command]
async fn plugins_list(app: AppHandle, refresh_status: Option<bool>) -> Result<Vec<plugins::PluginInfo>, String> {
    let refresh = refresh_status.unwrap_or(false);
    blocking(move || plugins::list_plugins(&app, refresh)).await
}

#[tauri::command]
async fn plugin_ui_panels(app: AppHandle) -> Result<Vec<plugins::UiPanelInfo>, String> {
    blocking(move || Ok(plugins::list_ui_panels(&app))).await
}

#[tauri::command]
async fn plugin_refresh_status(app: AppHandle, id: String) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::refresh_status(&app, &id)).await
}

#[tauri::command]
async fn plugin_install_from_url(app: AppHandle, source: String) -> Result<plugins::PluginInfo, String> {
    plugins::install_from_url(app, source).await
}

#[tauri::command]
async fn plugin_install_from_path(app: AppHandle, path: String) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::install_from_path(&app, &path)).await
}

#[tauri::command]
async fn plugin_update(app: AppHandle, id: String) -> Result<plugins::PluginInfo, String> {
    plugins::update_plugin(app, id).await
}

#[tauri::command]
async fn plugin_remove(app: AppHandle, id: String, uninstall_host: Option<bool>) -> Result<(), String> {
    blocking(move || plugins::remove_plugin(&app, &id, uninstall_host.unwrap_or(false))).await
}

#[tauri::command]
async fn plugin_set_enabled(app: AppHandle, id: String, enabled: bool) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::set_enabled(&app, &id, enabled)).await
}

#[tauri::command]
async fn plugin_set_host_path(app: AppHandle, id: String, path: String) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::set_host_path(&app, &id, path)).await
}

#[tauri::command]
async fn plugin_install_host_addon(app: AppHandle, id: String) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::install_host_addon(&app, &id)).await
}

#[tauri::command]
async fn plugin_uninstall_host_addon(app: AppHandle, id: String) -> Result<plugins::PluginInfo, String> {
    blocking(move || plugins::uninstall_host_addon(&app, &id)).await
}

#[tauri::command]
async fn plugin_launch(app: AppHandle, id: String, target: String) -> Result<(), String> {
    blocking(move || plugins::launch_plugin(&app, &id, &target)).await
}

#[tauri::command]
async fn plugin_run_action(app: AppHandle, id: String, action_id: String) -> Result<serde_json::Value, String> {
    blocking(move || plugins::run_custom_action(&app, &id, &action_id)).await
}

#[tauri::command]
async fn plugin_calibration_prepare(
    app: AppHandle,
    payload: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    blocking(move || plugins::run_calibration_hook(&app, "prepareBurn", payload)).await
}

#[tauri::command]
async fn plugin_calibration_post_measure(
    app: AppHandle,
    payload: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    blocking(move || {
        let Some(mut out) = plugins::run_calibration_hook(&app, "postMeasure", payload)? else {
            return Ok(None);
        };
        if let Some(preset_val) = out.get("preset").cloned() {
            let preset: DiscGeometryPreset = serde_json::from_value(preset_val)
                .map_err(|e| format!("calibrationHook returned invalid preset JSON: {e}"))?;
            Spiral::new(preset.spiral_params())?;
            disc_core::calib::correction::check(&preset.angle_correction)?;
            let spec = disc_core::calib::disc_check::spec_problem(&preset);
            out["specProblem"] = serde_json::to_value(spec).map_err(|e| e.to_string())?;
        }
        Ok(Some(out))
    })
    .await
}

#[tauri::command]
async fn plugin_file_importers(app: AppHandle) -> Result<Vec<plugins::PluginFileImporterView>, String> {
    blocking(move || plugins::file_importers(&app)).await
}

#[tauri::command]
async fn plugin_import_file(
    app: AppHandle,
    file_path: String,
    options: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    blocking(move || plugins::import_file(&app, &file_path, options)).await
}

fn default_bridge_json_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|d| d.join("dev.popcornboom.discratcher").join("bridge.json"));
    }
    #[cfg(target_os = "macos")]
    {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Application Support").join("dev.popcornboom.discratcher").join("bridge.json"));
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        return std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
            .map(|d| d.join("dev.popcornboom.discratcher").join("bridge.json"));
    }
}

fn cleanup_stale_webview_dirs(local_data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(local_data_dir) else {
        return;
    };
    let my_pid = std::process::id();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(pid_str) = name.strip_prefix("EBWebView-session-") else {
            continue;
        };
        if let Ok(pid) = pid_str.parse::<u32>() {
            if pid != my_pid && !bridge::is_pid_alive(pid) {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

fn build_main_window_with(app: &AppHandle, data_dir: Option<PathBuf>) -> tauri::Result<tauri::WebviewWindow> {
    let mut builder = if let Some(cfg) = app.config().app.windows.first() {
        tauri::WebviewWindowBuilder::from_config(app, cfg)?
    } else {
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
            .title("Discratcher")
            .inner_size(1360.0, 860.0)
    };
    if let Some(dir) = data_dir {
        builder = builder.data_directory(dir);
    }
    builder.build()
}

fn create_main_window(app: &tauri::App, action: bridge::StartupAction) -> tauri::Result<()> {
    let handle = app.handle();
    let local_dir = handle.path().app_local_data_dir().ok();
    if let Some(ref dir) = local_dir {
        cleanup_stale_webview_dirs(dir);
    }
    let isolated_dir = local_dir
        .as_ref()
        .map(|d| d.join(format!("EBWebView-session-{}", std::process::id())));
    let res = match action {
        bridge::StartupAction::LaunchIsolatedFallback => build_main_window_with(handle, isolated_dir),
        bridge::StartupAction::LaunchNormal => match build_main_window_with(handle, None) {
            Ok(win) => Ok(win),
            Err(first_err) if handle.get_webview_window("main").is_none() => {
                if let Some(ref dir) = local_dir {
                    let _ = std::fs::create_dir_all(dir);
                    let _ = std::fs::write(
                        dir.join("startup-fallback.log"),
                        format!("Default WebView2 init failed ({first_err}); retrying isolated profile.\n"),
                    );
                }
                build_main_window_with(handle, isolated_dir)
            }
            Err(first_err) => Err(first_err),
        },
        bridge::StartupAction::ExitFocusedExisting => return Ok(()),
    };
    if let Err(ref err) = res {
        if let Some(ref dir) = local_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join("startup-error.log"), format!("{err}\n"));
        }
    }
    res.map(|_| ())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let action = bridge::coordinate_existing_instance(default_bridge_json_path().as_deref());
    if action == bridge::StartupAction::ExitFocusedExisting {
        return;
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Studio::default())
        .manage(depth_model::Seen::default())
        .manage(mcp::Mcp::default())
        .setup(move |app| {
            create_main_window(app, action)?;
            bridge::start(app.handle());
            mcp::start_if_enabled(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_optical_drives,
            get_presets,
            save_preset,
            delete_preset,
            export_preset,
            export_dis_preset,
            read_preset_file,
            holo_data_area,
            complete_preset,
            add_calibration_record,
            cancel_job,
            generate_calibration_iso,
            start_calibration,
            inspect_disc,
            eject_disc,
            user_locales,
            check_calibration_disc,
            analyze_artwork,
            simulate_disc_preview,
            preview_texture,
            save_composition,
            open_composition,
            build_carved_iso,
            burn_iso_to_drive,
            holo_load_mesh,
            scene_check,
            holo_scene_weights,
            holo_prepare,
            holo_response_tables,
            holo_build_scene_iso,
            design_folder_state,
            design_save,
            design_open,
            design_recents,
            design_forget_recent,
            design_relocate_recent,
            design_rename,
            design_templates,
            design_template_save,
            design_template_delete,
            design_template_open,
            design_thumb_save,
            dev_image_save,
            thanks_kit,
            text_picture_save,
            frame_save,
            read_video,
            picture_url,
            render_save,
            render_folder,
            depth_model::depth_model,
            depth_model::depth_model_install,
            depth_model::depth_model_remove,
            depth_model::relief_frames,
            mcp::mcp_state,
            mcp::mcp_enable,
            mcp::mcp_reply,
            community::community_index,
            community::community_thumb,
            community::community_template_download,
            community::community_export,
            set_unsaved,
            quit_app,
            cache_iso_path,
            temp_dir_info,
            set_temp_dir,
            remove_cached_iso,
            system_info,
            recent_trace,
            holo_sync_live_scene,
            bridge_status,
            bridge_list_sequence_dir,
            plugins_list,
            plugin_ui_panels,
            plugin_refresh_status,
            plugin_install_from_url,
            plugin_install_from_path,
            plugin_update,
            plugin_remove,
            plugin_set_enabled,
            plugin_set_host_path,
            plugin_install_host_addon,
            plugin_uninstall_host_addon,
            plugin_launch,
            plugin_run_action,
            plugin_calibration_prepare,
            plugin_calibration_post_measure,
            plugin_file_importers,
            plugin_import_file,
        ])
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                if hold_for_unsaved(w.app_handle()) || release_then_exit(w.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, e| match e {
            tauri::RunEvent::ExitRequested { api, .. } => {
                if hold_for_unsaved(app) || release_then_exit(app) {
                    api.prevent_exit();
                }
            }
            tauri::RunEvent::Exit => {
                plugins::shutdown_workers();
                bridge::cleanup_bridge_file_if_owner(app);
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::merge_scene_extra_fields;
    use serde_json::json;

    #[test]
    fn merge_scene_extra_fields_preserves_plugin_extensions() {
        let source = json!({
            "version": 1,
            "eyeOffsetMm": [0, 70],
            "fiducial": true,
            "positions": [
                {
                    "id": "p1",
                    "items": [
                        {
                            "id": "i1",
                            "kind": "model",
                            "path": "/tmp/outside.obj",
                            "colour": true,
                            "sourceKey": "blender:cube"
                        },
                        {
                            "id": "i2",
                            "kind": "picture",
                            "pluginMode": "gridA",
                            "pluginScale": 0.65,
                            "spin": true
                        }
                    ]
                }
            ]
        });
        let mut saved = json!({
            "version": 1,
            "positions": [
                {
                    "id": "p1",
                    "items": [
                        { "id": "i1", "kind": "model", "path": "assets/outside.obj" },
                        { "id": "i2", "kind": "picture", "path": "assets/f0.png" }
                    ]
                }
            ]
        });
        merge_scene_extra_fields(&mut saved, &source);
        assert_eq!(saved["eyeOffsetMm"], json!([0, 70]));
        assert_eq!(saved["fiducial"], json!(true));
        assert_eq!(saved["positions"][0]["items"][0]["path"], "assets/outside.obj");
        assert_eq!(saved["positions"][0]["items"][0]["colour"], true);
        assert_eq!(saved["positions"][0]["items"][0]["sourceKey"], "blender:cube");
        assert_eq!(saved["positions"][0]["items"][1]["pluginMode"], "gridA");
        assert_eq!(saved["positions"][0]["items"][1]["pluginScale"], 0.65);
        assert_eq!(saved["positions"][0]["items"][1]["spin"], true);
    }

    #[test]
    fn correct_from_records_respects_opt_out_meta_and_record_flag() {
        use super::correct_from_records;
        use disc_core::preset::reference_preset;
        use std::collections::HashSet;

        let mut base = reference_preset();
        base.id = "p-optout".into();
        base.angle_correction.clear();
        let spiral = base.spiral().unwrap();
        let ref_lba = base.media.align((base.total_sectors as f64 * 0.49) as u32);
        let at_ref = spiral.theta_at_bit(base.media.completion_bit(ref_lba)).to_degrees();
        let points: Vec<serde_json::Value> = (0..32)
            .map(|i| {
                let f = 0.04 + 0.90 * (i as f64 / 31.0);
                let lba = base.media.align((base.total_sectors as f64 * f) as u32);
                let n = base.media.completion_bit(lba);
                let r = spiral.locate(n).0;
                let ripple = 0.8 * (std::f64::consts::TAU * r / 7.0).sin();
                let phase = (spiral.theta_at_bit(n).to_degrees() - at_ref + ripple + 180.0).rem_euclid(360.0) - 180.0;
                json!({ "lba": lba, "phaseDeg": phase, "sigmaDeg": 0.15 })
            })
            .collect();
        let log_normal = vec![json!({ "preset": base, "points": points })];

        // Opt-out via preset-meta.json set prevents auto-restoring angle correction.
        let mut p1 = vec![base.clone()];
        let mut no_auto = HashSet::new();
        no_auto.insert("p-optout".to_string());
        assert!(!correct_from_records(&mut p1, &log_normal, &no_auto));
        assert!(p1[0].angle_correction.is_empty());

        // Opt-out via record flag prevents auto-restoring angle correction.
        let mut p2 = vec![base.clone()];
        let log_flagged = vec![json!({ "preset": base, "skipAutoAngleCorrection": true, "points": points })];
        assert!(!correct_from_records(&mut p2, &log_flagged, &HashSet::new()));
        assert!(p2[0].angle_correction.is_empty());

        // Without either opt-out, legacy rippled presets still receive their recovered curve.
        let mut p3 = vec![base.clone()];
        assert!(correct_from_records(&mut p3, &log_normal, &HashSet::new()));
        assert!(!p3[0].angle_correction.is_empty());
    }
}