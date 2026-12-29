//! Standardized external plugin system (`discratcher-plugin.json`, Schema v1).
//!
//! External host bridges (DCC add-ons, game studio bridges, headless file importers) live in
//! independent repositories and integrate through a declarative manifest without hardcoding host
//! paths, scripts, or toolchains inside Discratcher core.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use zip::ZipArchive;

pub const PLUGIN_API_VERSION: u32 = 1;
pub const MANIFEST_FILENAME: &str = "discratcher-plugin.json";
const MAX_ARCHIVE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 500;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCmd {
    #[serde(default)]
    pub windows: Option<Vec<String>>,
    #[serde(default)]
    pub macos: Option<Vec<String>>,
    #[serde(default)]
    pub linux: Option<Vec<String>>,
    #[serde(default)]
    pub unix: Option<Vec<String>>,
    #[serde(default)]
    pub default: Option<Vec<String>>,
}

impl PlatformCmd {
    pub fn resolve_for_os(&self, os: &str) -> Option<&[String]> {
        let picked = match os {
            "windows" => self.windows.as_deref(),
            "macos" => self.macos.as_deref().or(self.unix.as_deref()),
            "linux" => self.linux.as_deref().or(self.unix.as_deref()),
            _ => None,
        };
        picked
            .or(self.default.as_deref())
            .filter(|cmd| !cmd.is_empty() && !cmd[0].trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileFilterSpec {
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginHostApp {
    pub label: String,
    #[serde(default)]
    pub label_zh: Option<String>,
    #[serde(default = "default_path_kind")]
    pub path_kind: String,
    #[serde(default)]
    pub file_filter: Option<FileFilterSpec>,
    #[serde(default)]
    pub detect: HashMap<String, Vec<String>>,
}

fn default_path_kind() -> String {
    "file".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginLabeledAction {
    pub label: String,
    #[serde(default)]
    pub label_zh: Option<String>,
    pub command: PlatformCmd,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginLaunchAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub label_zh: Option<String>,
    pub command: PlatformCmd,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginCustomAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub label_zh: Option<String>,
    #[serde(default)]
    pub refresh_after: bool,
    pub command: PlatformCmd,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginActions {
    #[serde(default)]
    pub status: Option<PlatformCmd>,
    #[serde(default)]
    pub install_host_addon: Option<PluginLabeledAction>,
    #[serde(default)]
    pub uninstall_host_addon: Option<PluginLabeledAction>,
    #[serde(default)]
    pub launch: Vec<PluginLaunchAction>,
    #[serde(default)]
    pub custom: Vec<PluginCustomAction>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginFileImporter {
    #[serde(default)]
    pub extensions: Vec<String>,
    pub label: String,
    #[serde(default)]
    pub label_zh: Option<String>,
    pub command: PlatformCmd,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginHoloSolverSpec {
    #[serde(default = "default_priority")]
    pub priority: i32,
    pub worker_command: PlatformCmd,
    #[serde(default)]
    pub build_iso_command: Option<PlatformCmd>,
    #[serde(default)]
    pub supports: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginBurnBackendSpec {
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default)]
    pub platforms: Vec<String>,
    pub command: PlatformCmd,
    #[serde(default)]
    pub verify_flag: Option<String>,
    #[serde(default = "default_true")]
    pub supports_verify: bool,
    #[serde(default = "default_true")]
    pub supports_speed: bool,
    #[serde(default)]
    pub cancel_signal: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginCalibrationHookSpec {
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default)]
    pub platforms: Vec<String>,
    pub command: PlatformCmd,
    #[serde(default)]
    pub supports: Vec<String>,
}

fn default_priority() -> i32 {
    50
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewportEditorSpec {
    pub id: String,
    pub entry: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_zh: Option<String>,
    #[serde(default = "default_viewport_target")]
    pub target: String,
    #[serde(default)]
    pub active_when: Option<Value>,
    #[serde(default)]
    pub options: Option<Value>,
}

fn default_viewport_target() -> String {
    "animation".to_string()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewportEditorInfo {
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_name: String,
    pub plugin_name_zh: Option<String>,
    pub priority: i32,
    pub id: String,
    pub entry: String,
    pub title: Option<String>,
    pub title_zh: Option<String>,
    pub target: String,
    pub active_when: Option<Value>,
    pub options: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiPanelSpec {
    pub slot: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_zh: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsible_in_slots: Vec<String>,
    #[serde(default)]
    pub controls: Vec<Value>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiPanelInfo {
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_name_zh: Option<String>,
    pub priority: i32,
    pub slot: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<String>,
    pub title: Option<String>,
    pub title_zh: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsible_in_slots: Vec<String>,
    pub controls: Vec<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewportEditorSpec {
    pub id: String,
    pub entry: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_zh: Option<String>,
    #[serde(default = "default_viewport_target")]
    pub target: String,
    #[serde(default)]
    pub active_when: Option<Value>,
    #[serde(default)]
    pub options: Option<Value>,
}

fn default_viewport_target() -> String {
    "animation".to_string()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewportEditorInfo {
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_name: String,
    pub plugin_name_zh: Option<String>,
    pub priority: i32,
    pub id: String,
    pub entry: String,
    pub title: Option<String>,
    pub title_zh: Option<String>,
    pub target: String,
    pub active_when: Option<Value>,
    pub options: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    #[serde(alias = "schemaVersion")]
    pub api_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub name_zh: Option<String>,
    pub version: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub description_zh: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub host_app: Option<PluginHostApp>,
    #[serde(default)]
    pub actions: PluginActions,
    #[serde(default)]
    pub file_importers: Vec<PluginFileImporter>,
    #[serde(default)]
    pub holo_solver: Option<PluginHoloSolverSpec>,
    #[serde(default)]
    pub burn_backend: Option<PluginBurnBackendSpec>,
    #[serde(default)]
    pub calibration_hook: Option<PluginCalibrationHookSpec>,
    #[serde(default)]
    pub ui_panels: Vec<PluginUiPanelSpec>,
    #[serde(default)]
    pub viewport_editors: Vec<PluginViewportEditorSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginPersistEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    host_path: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    installed_at: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginsPersistState {
    #[serde(default)]
    plugins: HashMap<String, PluginPersistEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRuntimeStatus {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub host_detected: bool,
    #[serde(default)]
    pub host_path: Option<String>,
    #[serde(default)]
    pub addon_installed: bool,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub detail_zh: Option<String>,
    #[serde(default)]
    pub launch_targets: Option<Vec<String>>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionDescriptor {
    pub id: String,
    pub label: String,
    pub label_zh: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCustomActionDescriptor {
    pub id: String,
    pub label: String,
    pub label_zh: Option<String>,
    pub refresh_after: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFileImporterView {
    pub plugin_id: String,
    pub plugin_name: String,
    pub extensions: Vec<String>,
    pub label: String,
    pub label_zh: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub manifest: PluginManifest,
    pub enabled: bool,
    pub platform_supported: bool,
    pub install_dir: String,
    pub source: Option<String>,
    pub installed_at: String,
    pub detected_host_path: Option<String>,
    pub configured_host_path: Option<String>,
    pub has_status_action: bool,
    pub has_install_host_addon: bool,
    pub install_host_addon_label: Option<String>,
    pub install_host_addon_label_zh: Option<String>,
    pub has_uninstall_host_addon: bool,
    pub uninstall_host_addon_label: Option<String>,
    pub uninstall_host_addon_label_zh: Option<String>,
    pub launch_actions: Vec<PluginActionDescriptor>,
    pub custom_actions: Vec<PluginCustomActionDescriptor>,
    pub status: Option<PluginRuntimeStatus>,
}

pub fn current_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

pub fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.len() < 2 || id.len() > 64 {
        return Err(format!("Plugin id must be 2-64 characters: '{id}'"));
    }
    let bytes = id.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err(format!(
            "Plugin id must start with a lowercase ASCII letter or digit: '{id}'"
        ));
    }
    if id.contains("..") {
        return Err(format!("Plugin id must not contain '..': '{id}'"));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "Plugin id may only contain [a-z0-9._-]: '{id}'"
        ));
    }
    Ok(())
}

pub fn validate_manifest(m: &PluginManifest) -> Result<(), String> {
    if m.api_version != PLUGIN_API_VERSION {
        return Err(format!(
            "Unsupported plugin apiVersion {} (expected {PLUGIN_API_VERSION})",
            m.api_version
        ));
    }
    validate_plugin_id(&m.id)?;
    if m.name.trim().is_empty() {
        return Err("Plugin manifest 'name' cannot be empty".into());
    }
    if m.version.trim().is_empty() {
        return Err("Plugin manifest 'version' cannot be empty".into());
    }
    if let Some(host) = &m.host_app {
        if host.path_kind != "file" && host.path_kind != "directory" {
            return Err(format!(
                "Invalid hostApp.pathKind '{}': expected 'file' or 'directory'",
                host.path_kind
            ));
        }
    }
    for a in &m.actions.custom {
        if a.id.trim().is_empty() {
            return Err("Plugin actions.custom[].id cannot be empty".into());
        }
    }
    if let Some(mcp) = &m.mcp {
        if !mcp.is_object() {
            return Err("Plugin manifest 'mcp' must be a JSON object".into());
        }
    }
    Ok(())
}

pub fn plugins_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugins");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn state_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("plugins-state.json"))
}

fn read_state(app: &AppHandle) -> PluginsPersistState {
    let Ok(path) = state_path(app) else {
        return PluginsPersistState::default();
    };
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_state(app: &AppHandle, state: &PluginsPersistState) -> Result<(), String> {
    let path = state_path(app)?;
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &bytes)
}

fn now_iso_unix() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .to_string()
}

fn is_platform_supported(m: &PluginManifest, os: &str) -> bool {
    m.platforms.is_empty() || m.platforms.iter().any(|p| p.eq_ignore_ascii_case(os))
}

fn expand_env_vars(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.starts_with("~/") || s.starts_with("~\\") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let mut joined = PathBuf::from(home);
            joined.push(&s[2..]);
            s = joined.to_string_lossy().into_owned();
        }
    }
    // Expand Windows-style %VAR% placeholders.
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Ok(val) = std::env::var(var_name) {
                    out.push_str(&val);
                    rest = &after[end + 1..];
                    continue;
                }
            }
        }
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn matches_host_kind(path: &Path, path_kind: &str) -> bool {
    if path_kind == "directory" {
        path.is_dir()
    } else {
        path.is_file()
    }
}

fn glob_match_segment(pattern: &str, name: &str) -> bool {
    let p_low = pattern.to_ascii_lowercase();
    let n_low = name.to_ascii_lowercase();
    let parts: Vec<&str> = p_low.split('*').collect();
    if parts.len() == 1 {
        return p_low == n_low;
    }
    let mut cursor = n_low.as_str();
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            let Some(stripped) = cursor.strip_prefix(part) else {
                return false;
            };
            cursor = stripped;
        } else if idx + 1 == parts.len() {
            return cursor.ends_with(part);
        } else {
            let Some(pos) = cursor.find(part) else {
                return false;
            };
            cursor = &cursor[pos + part.len()..];
        }
    }
    true
}

fn resolve_glob_pattern(pattern: &str, path_kind: &str) -> Option<PathBuf> {
    let norm = pattern.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').collect();
    let wild_idx = parts.iter().position(|seg| seg.contains('*'))?;
    let base_str = if wild_idx == 0 {
        String::from(".")
    } else if wild_idx == 1 && parts[0].ends_with(':') {
        format!("{}\\", parts[0])
    } else {
        let joined = parts[..wild_idx].join("/");
        if joined.is_empty() {
            String::from("/")
        } else {
            joined
        }
    };
    let base_dir = PathBuf::from(base_str);
    if !base_dir.is_dir() {
        return None;
    }
    let wild_pat = parts[wild_idx];
    let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(&base_dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if glob_match_segment(wild_pat, &name) {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| crate::bridge::natural_cmp(&b.0, &a.0));
    for (_, dir_path) in dirs {
        let mut candidate = dir_path;
        for seg in &parts[wild_idx + 1..] {
            if !seg.is_empty() {
                candidate.push(seg);
            }
        }
        if !candidate.to_string_lossy().contains('*') && matches_host_kind(&candidate, path_kind) {
            return Some(candidate);
        }
    }
    None
}

pub fn detect_host_path_for_os(
    host: &PluginHostApp,
    saved: Option<&str>,
    os: &str,
) -> Option<PathBuf> {
    if let Some(raw) = saved {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if matches_host_kind(&p, &host.path_kind) {
                return Some(p);
            }
        }
    }
    let patterns = host
        .detect
        .get(os)
        .or_else(|| host.detect.get("default"))?;
    for raw_pat in patterns {
        let expanded = expand_env_vars(raw_pat);
        if let Some(exe_name) = expanded.strip_prefix("PATH:") {
            let exe = exe_name.trim();
            if !exe.is_empty() {
                if let Some(path_var) = std::env::var_os("PATH") {
                    for dir in std::env::split_paths(&path_var) {
                        let cand = dir.join(exe);
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
            }
            continue;
        }
        if expanded.contains('*') {
            if let Some(found) = resolve_glob_pattern(&expanded, &host.path_kind) {
                return Some(found);
            }
            continue;
        }
        let p = PathBuf::from(&expanded);
        if matches_host_kind(&p, &host.path_kind) {
            return Some(p);
        }
    }
    None
}

fn load_installed_manifests(dir: &Path) -> Vec<(PathBuf, PluginManifest)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let manifest_path = p.join(MANIFEST_FILENAME);
        if !manifest_path.is_file() {
            continue;
        }
        if let Ok(raw) = std::fs::read(&manifest_path) {
            if let Ok(m) = serde_json::from_slice::<PluginManifest>(&raw) {
                if validate_manifest(&m).is_ok() {
                    out.push((p, m));
                }
            }
        }
    }
    out.sort_by(|a, b| a.1.name.to_ascii_lowercase().cmp(&b.1.name.to_ascii_lowercase()));
    out
}

pub fn health_summary(app: &AppHandle) -> Vec<Value> {
    let Ok(dir) = plugins_dir(app) else {
        return Vec::new();
    };
    let state = read_state(app);
    load_installed_manifests(&dir)
        .into_iter()
        .map(|(_, m)| {
            let enabled = state.plugins.get(&m.id).map_or(true, |s| s.enabled);
            json!({
                "id": m.id,
                "name": m.name,
                "version": m.version,
                "enabled": enabled,
            })
        })
        .collect()
}

fn load_single_plugin(app: &AppHandle, id: &str) -> Result<(PathBuf, PluginManifest), String> {
    validate_plugin_id(id)?;
    let dir = plugins_dir(app)?.join(id);
    let manifest_path = dir.join(MANIFEST_FILENAME);
    if !manifest_path.is_file() {
        return Err(format!("Plugin '{id}' is not installed"));
    }
    let bytes = std::fs::read(&manifest_path)
        .map_err(|e| format!("Failed to read {MANIFEST_FILENAME}: {e}"))?;
    let manifest: PluginManifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid {MANIFEST_FILENAME}: {e}"))?;
    validate_manifest(&manifest)?;
    if manifest.id != id {
        return Err(format!(
            "Plugin directory '{id}' does not match manifest id '{}'",
            manifest.id
        ));
    }
    Ok((dir, manifest))
}

fn expand_token(plugin_dir: &Path, raw: &str, vars: &[(&str, &str)]) -> String {
    let exe_ext = if cfg!(target_os = "windows") { ".exe" } else { "" };
    let plugin_dir_str = plugin_dir.to_string_lossy();
    let mut s = raw
        .replace("${pluginDir}", plugin_dir_str.as_ref())
        .replace("${exeExt}", exe_ext);
    for (k, v) in vars {
        s = s.replace(k, v);
    }
    s
}

fn expand_command_spec(plugin_dir: &Path, cmd: &[String], vars: &[(&str, &str)]) -> Vec<String> {
    cmd.iter()
        .map(|arg| expand_token(plugin_dir, arg, vars))
        .collect()
}

fn validate_command_safety(plugin_dir: &Path, cmd: &[String]) -> Result<(), String> {
    if cmd.is_empty() || cmd[0].trim().is_empty() {
        return Err("Plugin command cannot be empty".into());
    }
    let prog = cmd[0].trim();
    let canon_root = std::fs::canonicalize(plugin_dir).unwrap_or_else(|_| plugin_dir.to_path_buf());
    if prog.contains('/') || prog.contains('\\') || prog.starts_with('.') {
        let p = Path::new(prog);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            plugin_dir.join(p)
        };
        let canon_prog = std::fs::canonicalize(&joined)
            .map_err(|_| format!("Plugin command executable not found: {prog}"))?;
        if !canon_prog.starts_with(&canon_root) {
            return Err(format!("Plugin command escapes plugin directory: {prog}"));
        }
    }
    for arg in &cmd[1..] {
        if arg.contains("..") {
            let p = Path::new(arg);
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err(format!(
                    "Plugin argument must not contain parent traversal '..': {arg}"
                ));
            }
        }
    }
    Ok(())
}

pub fn parse_json_stdout(stdout: &str) -> Option<Value> {
    let cleaned = stdout.trim().trim_start_matches('\u{feff}').trim();
    if cleaned.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(cleaned) {
        if val.is_object() {
            return Some(val);
        }
    }
    for line in cleaned.lines().rev() {
        let l = line.trim().trim_start_matches('\u{feff}').trim();
        if l.starts_with('{') && l.ends_with('}') {
            if let Ok(val) = serde_json::from_str::<Value>(l) {
                if val.is_object() {
                    return Some(val);
                }
            }
        }
    }
    None
}

enum ActionKind<'a> {
    Status,
    InstallAddon,
    UninstallAddon,
    Launch(&'a str),
    Custom { action_id: &'a str, args: Option<&'a Value> },
    ImportFile { file_path: &'a str, options: Option<&'a Value> },
}

fn build_plugin_command(
    app: &AppHandle,
    plugin_dir: &Path,
    manifest: &PluginManifest,
    cmd_spec: &[String],
    host_path: Option<&str>,
    action: &ActionKind<'_>,
) -> Result<Command, String> {
    let expanded = expand_command_spec(plugin_dir, cmd_spec, &[]);
    validate_command_safety(plugin_dir, &expanded)?;
    let prog_raw = expanded[0].trim();
    let p = Path::new(prog_raw);
    let prog_path = if p.is_absolute() {
        p.to_path_buf()
    } else if prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
        plugin_dir.join(p)
    } else {
        PathBuf::from(prog_raw)
    };
    let mut cmd = Command::new(&prog_path);
    cmd.current_dir(plugin_dir);
    for arg in &expanded[1..] {
        cmd.arg(arg);
    }

    let cache_dir = crate::cache_root(app)?
        .join("plugins")
        .join(&manifest.id);
    let _ = std::fs::create_dir_all(&cache_dir);

    let bridge_url = app
        .state::<crate::Studio>()
        .bridge()
        .current_url()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", crate::bridge::DEFAULT_PORT));
    let bridge_json = crate::bridge::bridge_file_path(app)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    cmd.env("DISCRATCHER_PLUGIN_DIR", plugin_dir)
        .env("DISCRATCHER_HOST_PATH", host_path.unwrap_or(""))
        .env("DISCRATCHER_BRIDGE_URL", &bridge_url)
        .env("DISCRATCHER_BRIDGE_JSON", &bridge_json)
        .env("DISCRATCHER_CACHE_DIR", &cache_dir);

    match action {
        ActionKind::Launch(target) => {
            cmd.env("DISCRATCHER_LAUNCH_TARGET", target);
        }
        ActionKind::Custom { action_id, args } => {
            cmd.env("DISCRATCHER_ACTION_ID", action_id);
            if let Some(a) = args {
                let args_json = serde_json::to_string(a).unwrap_or_else(|_| "{}".into());
                cmd.env("DISCRATCHER_ACTION_ARGS_JSON", args_json);
            }
        }
        ActionKind::ImportFile { file_path, options } => {
            cmd.env("DISCRATCHER_INPUT_FILE", file_path);
            let opts_json = options
                .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".into()))
                .unwrap_or_else(|| "{}".into());
            cmd.env("DISCRATCHER_IMPORT_OPTIONS_JSON", opts_json);
        }
        ActionKind::Status | ActionKind::InstallAddon | ActionKind::UninstallAddon => {}
    }

    #[cfg(target_os = "windows")]
    if !matches!(action, ActionKind::Launch(_)) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    Ok(cmd)
}

fn run_action_json(
    app: &AppHandle,
    plugin_dir: &Path,
    manifest: &PluginManifest,
    platform_cmd: &PlatformCmd,
    host_path: Option<&str>,
    action: ActionKind<'_>,
) -> Result<Value, String> {
    let os = current_os();
    let spec = platform_cmd.resolve_for_os(os).ok_or_else(|| {
        format!("Plugin '{}' defines no command for OS '{os}'", manifest.name)
    })?;
    let mut cmd = build_plugin_command(app, plugin_dir, manifest, spec, host_path, &action)?;
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to invoke plugin command '{}': {e}", spec[0]))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let parsed = parse_json_stdout(&stdout);

    if !out.status.success() {
        if let Some(ref val) = parsed {
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
        }
        return Err(format!(
            "Plugin command exited with {:?}: {} {}",
            out.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    match parsed {
        Some(val) => {
            if val.get("ok").and_then(Value::as_bool) == Some(false) {
                let err = val
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Plugin command reported failure");
                return Err(err.to_string());
            }
            Ok(val)
        }
        None => Err(format!(
            "Plugin command did not output valid JSON. stdout='{}' stderr='{}'",
            stdout.trim(),
            stderr.trim()
        )),
    }
}

fn query_runtime_status(
    app: &AppHandle,
    plugin_dir: &Path,
    manifest: &PluginManifest,
    detected_host_path: Option<&Path>,
) -> Option<PluginRuntimeStatus> {
    let status_cmd = manifest.actions.status.as_ref()?;
    let host_str = detected_host_path.map(|p| p.to_string_lossy().into_owned());
    match run_action_json(
        app,
        plugin_dir,
        manifest,
        status_cmd,
        host_str.as_deref(),
        ActionKind::Status,
    ) {
        Ok(val) => match serde_json::from_value::<PluginRuntimeStatus>(val) {
            Ok(st) => Some(st),
            Err(e) => Some(PluginRuntimeStatus {
                ok: false,
                host_detected: detected_host_path.is_some(),
                host_path: host_str,
                error: Some(format!("Invalid status JSON: {e}")),
                ..Default::default()
            }),
        },
        Err(e) => Some(PluginRuntimeStatus {
            ok: false,
            host_detected: detected_host_path.is_some(),
            host_path: host_str,
            error: Some(e),
            ..Default::default()
        }),
    }
}

const STATUS_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusMode {
    CachedOnly,
    ForceRefresh,
}

#[derive(Clone)]
struct CachedPluginStatus {
    version: String,
    host_path: Option<String>,
    fetched_at: Instant,
    status: PluginRuntimeStatus,
}

static STATUS_CACHE: OnceLock<Mutex<HashMap<String, CachedPluginStatus>>> = OnceLock::new();

fn status_cache() -> &'static Mutex<HashMap<String, CachedPluginStatus>> {
    STATUS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_runtime_status(id: &str, version: &str, host_path: Option<&str>) -> Option<PluginRuntimeStatus> {
    let guard = status_cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get(id)?;
    if entry.fetched_at.elapsed() <= STATUS_CACHE_TTL
        && entry.version == version
        && entry.host_path.as_deref() == host_path
    {
        Some(entry.status.clone())
    } else {
        None
    }
}

fn store_runtime_status(id: &str, version: &str, host_path: Option<&str>, status: &PluginRuntimeStatus) {
    let mut guard = status_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(
        id.to_string(),
        CachedPluginStatus {
            version: version.to_string(),
            host_path: host_path.map(|s| s.to_string()),
            fetched_at: Instant::now(),
            status: status.clone(),
        },
    );
}

fn invalidate_status_cache(id: &str) {
    let mut guard = status_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.remove(id);
}

fn build_plugin_info(
    app: &AppHandle,
    plugin_dir: &Path,
    manifest: PluginManifest,
    entry: Option<&PluginPersistEntry>,
    status_mode: StatusMode,
) -> PluginInfo {
    let os = current_os();
    let configured_host_path = entry.and_then(|e| e.host_path.clone());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured_host_path.as_deref(), os));
    let detected_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());

    let enabled = entry.map_or(true, |e| e.enabled);
    let platform_supported = is_platform_supported(&manifest, os);
    let status = if platform_supported {
        match status_mode {
            StatusMode::CachedOnly => {
                cached_runtime_status(&manifest.id, &manifest.version, detected_str.as_deref())
            }
            StatusMode::ForceRefresh => {
                let probed = query_runtime_status(app, plugin_dir, &manifest, detected.as_deref());
                if let Some(ref st) = probed {
                    store_runtime_status(&manifest.id, &manifest.version, detected_str.as_deref(), st);
                }
                probed
            }
        }
    } else {
        None
    };

    let has_install_host_addon = manifest
        .actions
        .install_host_addon
        .as_ref()
        .is_some_and(|a| a.command.resolve_for_os(os).is_some());
    let has_uninstall_host_addon = manifest
        .actions
        .uninstall_host_addon
        .as_ref()
        .is_some_and(|a| a.command.resolve_for_os(os).is_some());
    let launch_actions = manifest
        .actions
        .launch
        .iter()
        .filter(|a| a.command.resolve_for_os(os).is_some())
        .map(|a| PluginActionDescriptor {
            id: a.id.clone(),
            label: a.label.clone(),
            label_zh: a.label_zh.clone(),
        })
        .collect();
    let custom_actions = manifest
        .actions
        .custom
        .iter()
        .filter(|a| a.command.resolve_for_os(os).is_some())
        .map(|a| PluginCustomActionDescriptor {
            id: a.id.clone(),
            label: a.label.clone(),
            label_zh: a.label_zh.clone(),
            refresh_after: a.refresh_after,
        })
        .collect();

    PluginInfo {
        install_host_addon_label: manifest
            .actions
            .install_host_addon
            .as_ref()
            .map(|a| a.label.clone()),
        install_host_addon_label_zh: manifest
            .actions
            .install_host_addon
            .as_ref()
            .and_then(|a| a.label_zh.clone()),
        uninstall_host_addon_label: manifest
            .actions
            .uninstall_host_addon
            .as_ref()
            .map(|a| a.label.clone()),
        uninstall_host_addon_label_zh: manifest
            .actions
            .uninstall_host_addon
            .as_ref()
            .and_then(|a| a.label_zh.clone()),
        has_status_action: manifest
            .actions
            .status
            .as_ref()
            .is_some_and(|c| c.resolve_for_os(os).is_some()),
        has_install_host_addon,
        has_uninstall_host_addon,
        launch_actions,
        custom_actions,
        manifest,
        enabled,
        platform_supported,
        install_dir: plugin_dir.to_string_lossy().into_owned(),
        source: entry.and_then(|e| e.source.clone()),
        installed_at: entry.map(|e| e.installed_at.clone()).unwrap_or_default(),
        detected_host_path: detected_str,
        configured_host_path,
        status,
    }
}

pub fn list_plugins(app: &AppHandle, refresh_status: bool) -> Result<Vec<PluginInfo>, String> {
    let dir = plugins_dir(app)?;
    let state = read_state(app);
    let manifests = load_installed_manifests(&dir);
    if !refresh_status || manifests.len() <= 1 {
        let mode = if refresh_status {
            StatusMode::ForceRefresh
        } else {
            StatusMode::CachedOnly
        };
        return Ok(manifests
            .into_iter()
            .map(|(p, m)| {
                let entry = state.plugins.get(&m.id);
                build_plugin_info(app, &p, m, entry, mode)
            })
            .collect());
    }
    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = manifests
            .into_iter()
            .map(|(p, m)| {
                let entry = state.plugins.get(&m.id).cloned();
                scope.spawn(move || {
                    build_plugin_info(app, &p, m, entry.as_ref(), StatusMode::ForceRefresh)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect::<Vec<_>>()
    });
    Ok(results)
}

pub fn refresh_status(app: &AppHandle, id: &str) -> Result<PluginInfo, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let state = read_state(app);
    let entry = state.plugins.get(id);
    Ok(build_plugin_info(app, &dir, manifest, entry, StatusMode::ForceRefresh))
}

fn copy_plugin_tree(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("Failed to create directory: {e}"))?;
    let entries = std::fs::read_dir(src).map_err(|e| format!("Failed to read source dir: {e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "node_modules" | "target" | ".DS_Store" | "Thumbs.db"
        ) {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_plugin_tree(&src_path, &dst_path)?;
        } else if ft.is_file() {
            std::fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("Failed to copy {}: {e}", src_path.display()))?;
        }
    }
    Ok(())
}

fn extract_zip_to_staging(zip_path: &Path, stage_dir: &Path) -> Result<PathBuf, String> {
    let file =
        std::fs::File::open(zip_path).map_err(|e| format!("Failed to open plugin zip: {e}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| format!("Invalid plugin zip archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "Plugin archive has too many entries ({} > {MAX_ARCHIVE_ENTRIES})",
            archive.len()
        ));
    }

    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel_path) = entry.enclosed_name() else {
            let bad_name = entry
                .name()
                .map(|n| n.into_owned())
                .unwrap_or_else(|_| format!("entry#{i}"));
            return Err(format!("Plugin archive contains unsafe path: {bad_name}"));
        };
        total_uncompressed = total_uncompressed.saturating_add(entry.size());
        if total_uncompressed > MAX_ARCHIVE_BYTES {
            return Err("Plugin archive uncompressed size exceeds 50 MiB limit".into());
        }
        let out_path = stage_dir.join(&rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let file_mode = entry.unix_mode().unwrap_or(0);
                let has_exec_bit = (file_mode & 0o111) != 0;
                let no_ext = out_path.extension().is_none()
                    && out_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.contains('.'));
                if has_exec_bit || no_ext {
                    let _ = std::fs::set_permissions(
                        &out_path,
                        std::fs::Permissions::from_mode(if has_exec_bit { file_mode & 0o777 } else { 0o755 }),
                    );
                }
            }
        }
    }

    if stage_dir.join(MANIFEST_FILENAME).is_file() {
        return Ok(stage_dir.to_path_buf());
    }
    // GitHub release / zipball archives frequently wrap everything in one top-level folder.
    let top_dirs: Vec<PathBuf> = std::fs::read_dir(stage_dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    if top_dirs.len() == 1 && top_dirs[0].join(MANIFEST_FILENAME).is_file() {
        return Ok(top_dirs[0].clone());
    }

    Err(format!(
        "Archive does not contain a top-level {MANIFEST_FILENAME}"
    ))
}

fn finalize_install(
    app: &AppHandle,
    source_root: &Path,
    source_record: Option<String>,
) -> Result<PluginInfo, String> {
    let manifest_path = source_root.join(MANIFEST_FILENAME);
    if !manifest_path.is_file() {
        return Err(format!("Missing {MANIFEST_FILENAME} in plugin package"));
    }
    let bytes = std::fs::read(&manifest_path)
        .map_err(|e| format!("Failed to read {MANIFEST_FILENAME}: {e}"))?;
    let manifest: PluginManifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid {MANIFEST_FILENAME}: {e}"))?;
    validate_manifest(&manifest)?;

    let root = plugins_dir(app)?;
    let target_dir = root.join(&manifest.id);
    let backup_dir = root.join(format!(".backup-{}-{}", manifest.id, now_iso_unix()));
    let temp_target = root.join(format!(".staging-{}-{}", manifest.id, now_iso_unix()));
    let _ = std::fs::remove_dir_all(&temp_target);
    let _ = std::fs::remove_dir_all(&backup_dir);

    if let Err(e) = copy_plugin_tree(source_root, &temp_target) {
        let _ = std::fs::remove_dir_all(&temp_target);
        return Err(e);
    }

    // Stop active solver workers before replacing any plugin binary on disk.
    shutdown_workers();

    let had_existing = target_dir.exists();
    if had_existing {
        std::fs::rename(&target_dir, &backup_dir)
            .map_err(|e| format!("Failed to replace existing plugin directory: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&temp_target, &target_dir) {
        if had_existing && backup_dir.exists() {
            let _ = std::fs::rename(&backup_dir, &target_dir);
        }
        let _ = std::fs::remove_dir_all(&temp_target);
        return Err(format!("Failed to finalize plugin directory: {e}"));
    }
    if backup_dir.exists() {
        let _ = std::fs::remove_dir_all(&backup_dir);
    }

    let mut state = read_state(app);
    let existing = state.plugins.get(&manifest.id).cloned().unwrap_or_default();
    let entry = PluginPersistEntry {
        enabled: true,
        host_path: existing.host_path,
        source: source_record.or(existing.source).or_else(|| manifest.repository.clone()),
        installed_at: now_iso_unix(),
    };
    state.plugins.insert(manifest.id.clone(), entry.clone());
    write_state(app, &state)?;
    invalidate_status_cache(&manifest.id);

    Ok(build_plugin_info(app, &target_dir, manifest, Some(&entry), StatusMode::ForceRefresh))
}

pub fn install_from_path(app: &AppHandle, raw_path: &str) -> Result<PluginInfo, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Plugin path cannot be empty".into());
    }
    let path = PathBuf::from(trimmed);
    if path.is_dir() {
        return finalize_install(app, &path, Some(trimmed.to_string()));
    }
    if path.is_file() {
        let temp_root = crate::cache_root(app)?
            .join("plugins-extract")
            .join(format!(
                "zip_{}_{}",
                now_iso_unix(),
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&temp_root);
        std::fs::create_dir_all(&temp_root).map_err(|e| e.to_string())?;
        let res = (|| {
            let plugin_root = extract_zip_to_staging(&path, &temp_root)?;
            finalize_install(app, &plugin_root, Some(trimmed.to_string()))
        })();
        let _ = std::fs::remove_dir_all(&temp_root);
        return res;
    }
    Err(format!("Plugin path does not exist: {trimmed}"))
}

fn parse_github_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.to_ascii_lowercase().ends_with(".zip") {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
    {
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        let valid_shape = parts.len() == 2
            || (parts.len() == 3 && parts[2] == "releases")
            || (parts.len() >= 3 && parts[2] == "tree");
        if valid_shape {
            let owner = parts[0];
            let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
            if !owner.is_empty() && !repo.is_empty() {
                return Some((owner.into(), repo.into()));
            }
        }
        return None;
    }
    if !trimmed.contains("://") && !trimmed.contains('\\') && trimmed.split('/').count() == 2 {
        let mut it = trimmed.split('/');
        let owner = it.next()?.trim();
        let raw_repo = it.next()?.trim();
        let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
        if !owner.is_empty() && !repo.is_empty() && !owner.contains('.') {
            return Some((owner.into(), repo.into()));
        }
    }
    None
}

fn http_client() -> Result<reqwest::Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent("Discratcher-PluginManager/1")
        .connect_timeout(Duration::from_secs(10))
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))
}

fn current_target_triple() -> (&'static str, &'static str) {
    let os = current_os();
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        std::env::consts::ARCH
    };
    (os, arch)
}

pub fn pick_release_zip_for_platform<'a>(
    zips: &'a [(&'a str, &'a str)],
    repo: &str,
    os: &str,
    arch: &str,
) -> Option<&'a str> {
    if zips.is_empty() {
        return None;
    }
    let has_platform_assets = zips.iter().any(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.contains("windows") || lower.contains("macos") || lower.contains("darwin") || lower.contains("linux")
    });
    if has_platform_assets {
        let exact = format!("{os}-{arch}");
        if let Some((_, url)) = zips.iter().find(|(name, _)| name.to_ascii_lowercase().contains(&exact)) {
            return Some(*url);
        }
        if os == "macos" {
            let darwin = format!("darwin-{arch}");
            if let Some((_, url)) = zips.iter().find(|(name, _)| name.to_ascii_lowercase().contains(&darwin)) {
                return Some(*url);
            }
        }
        if let Some((_, url)) = zips.iter().find(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.contains(os)
                && (lower.contains(arch)
                    || (!lower.contains("x86_64") && !lower.contains("aarch64") && !lower.contains("arm64")))
        }) {
            return Some(*url);
        }
    }
    zips.iter()
        .find(|(n, _)| n.contains(repo) || n.contains("plugin") || n.contains("bridge"))
        .or_else(|| zips.first())
        .map(|(_, url)| *url)
}

async fn resolve_download_url(client: &reqwest::Client, raw_source: &str) -> Result<String, String> {
    let trimmed = raw_source.trim();
    if let Some((owner, repo)) = parse_github_repo(trimmed) {
        let api_url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
        if let Ok(resp) = client
            .get(&api_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Some(json) = resp
                    .bytes()
                    .await
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                {
                    if let Some(assets) = json.get("assets").and_then(Value::as_array) {
                        let zips: Vec<(&str, &str)> = assets
                            .iter()
                            .filter_map(|a| {
                                let name = a.get("name").and_then(Value::as_str)?;
                                let url = a.get("browser_download_url").and_then(Value::as_str)?;
                                name.to_ascii_lowercase().ends_with(".zip").then_some((name, url))
                            })
                            .collect();
                        let (os, arch) = current_target_triple();
                        if let Some(url) = pick_release_zip_for_platform(&zips, &repo, os, arch) {
                            return Ok(url.to_string());
                        }
                    }
                    if let Some(zipball) = json.get("zipball_url").and_then(Value::as_str) {
                        return Ok(zipball.to_string());
                    }
                }
            }
        }
        return Ok(format!("https://api.github.com/repos/{owner}/{repo}/zipball"));
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Ok(trimmed.to_string());
    }
    Err("Enter a GitHub 'owner/repo', GitHub URL, or direct .zip URL".into())
}

pub async fn install_from_url(app: AppHandle, source: String) -> Result<PluginInfo, String> {
    let trimmed = source.trim().to_string();
    if trimmed.is_empty() {
        return Err("Plugin URL or repository cannot be empty".into());
    }
    let client = http_client()?;
    let dl_url = resolve_download_url(&client, &trimmed).await?;
    let resp = client
        .get(&dl_url)
        .send()
        .await
        .map_err(|e| format!("Failed to download plugin from {dl_url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Failed to download plugin (HTTP {}) from {dl_url}",
            resp.status().as_u16()
        ));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_ARCHIVE_BYTES {
            return Err("Plugin download exceeds 50 MiB size limit".into());
        }
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read plugin download body: {e}"))?;
    if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err("Plugin download exceeds 50 MiB size limit".into());
    }

    let tmp_dir = crate::cache_root(&app)?
        .join("plugins-download");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let tmp_zip = tmp_dir.join(format!("dl_{}_{}.zip", now_iso_unix(), std::process::id()));
    let mut f = std::fs::File::create(&tmp_zip).map_err(|e| e.to_string())?;
    f.write_all(&bytes).map_err(|e| e.to_string())?;
    drop(f);

    let extract_dir = tmp_dir.join(format!("ext_{}_{}", now_iso_unix(), std::process::id()));
    let _ = std::fs::remove_dir_all(&extract_dir);
    std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    let app_for_block = app.clone();
    let zip_clone = tmp_zip.clone();
    let extract_clone = extract_dir.clone();
    let res = crate::blocking(move || {
        let plugin_root = extract_zip_to_staging(&zip_clone, &extract_clone)?;
        finalize_install(&app_for_block, &plugin_root, Some(trimmed))
    })
    .await;

    let _ = std::fs::remove_file(&tmp_zip);
    let _ = std::fs::remove_dir_all(&extract_dir);
    res
}

pub async fn update_plugin(app: AppHandle, id: String) -> Result<PluginInfo, String> {
    let (_, manifest) = load_single_plugin(&app, &id)?;
    let state = read_state(&app);
    let source = state
        .plugins
        .get(&id)
        .and_then(|e| e.source.clone())
        .or(manifest.repository)
        .ok_or_else(|| format!("Plugin '{id}' has no recorded repository or install source"))?;

    let p = Path::new(&source);
    if p.exists() {
        let app_clone = app.clone();
        return crate::blocking(move || install_from_path(&app_clone, &source)).await;
    }
    install_from_url(app, source).await
}

pub fn remove_plugin(app: &AppHandle, id: &str, uninstall_host: bool) -> Result<(), String> {
    shutdown_workers();
    let (dir, manifest) = load_single_plugin(app, id)?;
    let os = current_os();
    let mut state = read_state(app);
    let configured = state.plugins.get(id).and_then(|e| e.host_path.as_deref());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured, os));

    if uninstall_host {
        if let Some(action) = manifest.actions.uninstall_host_addon.as_ref() {
            if action.command.resolve_for_os(os).is_some() {
                let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());
                let _ = run_action_json(
                    app,
                    &dir,
                    &manifest,
                    &action.command,
                    host_str.as_deref(),
                    ActionKind::UninstallAddon,
                );
            }
        }
    }

    std::fs::remove_dir_all(&dir)
        .map_err(|e| format!("Failed to remove plugin directory: {e}"))?;
    state.plugins.remove(id);
    write_state(app, &state)?;
    invalidate_status_cache(id);
    Ok(())
}

pub fn set_enabled(app: &AppHandle, id: &str, enabled: bool) -> Result<PluginInfo, String> {
    shutdown_workers();
    let (dir, manifest) = load_single_plugin(app, id)?;
    let mut state = read_state(app);
    let entry = state.plugins.entry(id.to_string()).or_insert_with(|| PluginPersistEntry {
        enabled,
        host_path: None,
        source: manifest.repository.clone(),
        installed_at: now_iso_unix(),
    });
    entry.enabled = enabled;
    let saved_entry = entry.clone();
    write_state(app, &state)?;
    invalidate_status_cache(id);
    let mode = if enabled {
        StatusMode::ForceRefresh
    } else {
        StatusMode::CachedOnly
    };
    Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), mode))
}

pub fn set_host_path(app: &AppHandle, id: &str, raw_path: String) -> Result<PluginInfo, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let host_app = manifest
        .host_app
        .as_ref()
        .ok_or_else(|| format!("Plugin '{}' does not declare a hostApp", manifest.name))?;
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        let mut state = read_state(app);
        let entry = state.plugins.entry(id.to_string()).or_default();
        entry.host_path = None;
        let saved_entry = entry.clone();
        write_state(app, &state)?;
        invalidate_status_cache(id);
        return Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), StatusMode::ForceRefresh));
    }

    let p = PathBuf::from(trimmed);
    if !matches_host_kind(&p, &host_app.path_kind) {
        return Err(format!(
            "Selected host path is not a valid {}: {trimmed}",
            host_app.path_kind
        ));
    }

    let mut state = read_state(app);
    let entry = state.plugins.entry(id.to_string()).or_insert_with(|| PluginPersistEntry {
        enabled: true,
        host_path: None,
        source: manifest.repository.clone(),
        installed_at: now_iso_unix(),
    });
    entry.host_path = Some(trimmed.to_string());
    let saved_entry = entry.clone();
    write_state(app, &state)?;
    invalidate_status_cache(id);
    Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), StatusMode::ForceRefresh))
}

pub fn install_host_addon(app: &AppHandle, id: &str) -> Result<PluginInfo, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let action = manifest
        .actions
        .install_host_addon
        .as_ref()
        .ok_or_else(|| format!("Plugin '{}' has no host add-on installer", manifest.name))?;
    let state = read_state(app);
    let entry = state.plugins.get(id);
    let configured = entry.and_then(|e| e.host_path.as_deref());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured, current_os()));
    let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());

    let _ = run_action_json(
        app,
        &dir,
        &manifest,
        &action.command,
        host_str.as_deref(),
        ActionKind::InstallAddon,
    )?;
    invalidate_status_cache(id);
    Ok(build_plugin_info(app, &dir, manifest, entry, StatusMode::ForceRefresh))
}

pub fn uninstall_host_addon(app: &AppHandle, id: &str) -> Result<PluginInfo, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let action = manifest
        .actions
        .uninstall_host_addon
        .as_ref()
        .ok_or_else(|| format!("Plugin '{}' has no host add-on uninstaller", manifest.name))?;
    let state = read_state(app);
    let entry = state.plugins.get(id);
    let configured = entry.and_then(|e| e.host_path.as_deref());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured, current_os()));
    let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());

    let _ = run_action_json(
        app,
        &dir,
        &manifest,
        &action.command,
        host_str.as_deref(),
        ActionKind::UninstallAddon,
    )?;
    invalidate_status_cache(id);
    Ok(build_plugin_info(app, &dir, manifest, entry, StatusMode::ForceRefresh))
}

pub fn launch_plugin(app: &AppHandle, id: &str, target: &str) -> Result<(), String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let os = current_os();
    let action = manifest
        .actions
        .launch
        .iter()
        .find(|a| a.id == target)
        .ok_or_else(|| format!("Launch target '{target}' not defined on plugin '{}'", manifest.name))?;
    let state = read_state(app);
    let configured = state.plugins.get(id).and_then(|e| e.host_path.as_deref());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured, os));
    let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());

    let _ = run_action_json(
        app,
        &dir,
        &manifest,
        &action.command,
        host_str.as_deref(),
        ActionKind::Launch(target),
    )?;
    Ok(())
}

pub fn run_custom_action(app: &AppHandle, id: &str, action_id: &str) -> Result<Value, String> {
    run_custom_action_with_args(app, id, action_id, None)
}

pub fn run_custom_action_with_args(
    app: &AppHandle,
    id: &str,
    action_id: &str,
    args: Option<&Value>,
) -> Result<Value, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let os = current_os();
    let action = manifest
        .actions
        .custom
        .iter()
        .find(|a| a.id == action_id)
        .ok_or_else(|| format!("Custom action '{action_id}' not defined on plugin '{}'", manifest.name))?;
    let state = read_state(app);
    let configured = state.plugins.get(id).and_then(|e| e.host_path.as_deref());
    let detected = manifest
        .host_app
        .as_ref()
        .and_then(|h| detect_host_path_for_os(h, configured, os));
    let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());

    let result = run_action_json(
        app,
        &dir,
        &manifest,
        &action.command,
        host_str.as_deref(),
        ActionKind::Custom { action_id, args },
    )?;
    invalidate_status_cache(id);
    Ok(result)
}

pub fn file_importers(app: &AppHandle) -> Result<Vec<PluginFileImporterView>, String> {
    let dir = plugins_dir(app)?;
    let state = read_state(app);
    let os = current_os();
    let mut out = Vec::new();
    for (_, m) in load_installed_manifests(&dir) {
        let enabled = state.plugins.get(&m.id).map_or(true, |e| e.enabled);
        if !enabled || !is_platform_supported(&m, os) {
            continue;
        }
        for imp in m.file_importers {
            if imp.command.resolve_for_os(os).is_none() || imp.extensions.is_empty() {
                continue;
            }
            let exts: Vec<String> = imp
                .extensions
                .into_iter()
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect();
            if exts.is_empty() {
                continue;
            }
            out.push(PluginFileImporterView {
                plugin_id: m.id.clone(),
                plugin_name: m.name.clone(),
                extensions: exts,
                label: imp.label,
                label_zh: imp.label_zh,
            });
        }
    }
    Ok(out)
}

pub fn import_file(
    app: &AppHandle,
    file_path: &str,
    options: Option<Value>,
) -> Result<Value, String> {
    let input = Path::new(file_path);
    if !input.is_file() {
        return Err(format!("Input file not found: {file_path}"));
    }
    let ext = input
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| format!("File has no extension: {file_path}"))?;

    let dir = plugins_dir(app)?;
    let state = read_state(app);
    let os = current_os();
    for (pdir, manifest) in load_installed_manifests(&dir) {
        let enabled = state.plugins.get(&manifest.id).map_or(true, |e| e.enabled);
        if !enabled || !is_platform_supported(&manifest, os) {
            continue;
        }
        for imp in &manifest.file_importers {
            if imp.command.resolve_for_os(os).is_none() {
                continue;
            }
            let matched = imp
                .extensions
                .iter()
                .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext));
            if !matched {
                continue;
            }
            let configured = state.plugins.get(&manifest.id).and_then(|e| e.host_path.as_deref());
            let detected = manifest
                .host_app
                .as_ref()
                .and_then(|h| detect_host_path_for_os(h, configured, os));
            let host_str = detected.as_ref().map(|p| p.to_string_lossy().into_owned());
            let mut result = run_action_json(
                app,
                &pdir,
                &manifest,
                &imp.command,
                host_str.as_deref(),
                ActionKind::ImportFile {
                    file_path,
                    options: options.as_ref(),
                },
            )?;
            if let Some(import_val) = result.get("import").cloned() {
                let staged = crate::bridge::execute_import_payload(app, import_val)?;
                result["staged"] = staged;
            }
            return Ok(result);
        }
    }

    Err(format!("No enabled plugin supports '.{ext}' files"))
}

// ---- Holo Solver Worker, Burn Backend & Declarative UI Panels ----

#[derive(Deserialize)]
struct WorkerRpcResponse {
    id: Value,
    ok: bool,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<String>,
}

struct ActiveSolverWorker {
    plugin_id: String,
    cmd_key: Vec<String>,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

static SOLVER_WORKER: OnceLock<Mutex<Option<ActiveSolverWorker>>> = OnceLock::new();
static RPC_SEQ: AtomicU64 = AtomicU64::new(1);

fn solver_worker_slot() -> &'static Mutex<Option<ActiveSolverWorker>> {
    SOLVER_WORKER.get_or_init(|| Mutex::new(None))
}

pub fn shutdown_workers() {
    if let Ok(mut guard) = solver_worker_slot().lock() {
        if let Some(mut w) = guard.take() {
            let _ = writeln!(w.stdin, "{{\"id\":0,\"op\":\"shutdown\",\"params\":{{}}}}");
            let _ = w.stdin.flush();
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }
}

fn read_installed_manifests(app: &AppHandle) -> Vec<(PathBuf, PluginManifest)> {
    plugins_dir(app)
        .map(|d| load_installed_manifests(&d))
        .unwrap_or_default()
}

fn active_holo_solver(
    app: &AppHandle,
) -> Option<(PathBuf, PluginManifest, PluginHoloSolverSpec)> {
    let os = current_os();
    let state = read_state(app);
    let mut candidates: Vec<(i32, String, PathBuf, PluginManifest, PluginHoloSolverSpec)> =
        Vec::new();
    for (pdir, manifest) in read_installed_manifests(app) {
        let enabled = state
            .plugins
            .get(&manifest.id)
            .map(|e| e.enabled)
            .unwrap_or(true);
        if !enabled || !is_platform_supported(&manifest, os) {
            continue;
        }
        if let Some(spec) = manifest.holo_solver.clone() {
            if spec.worker_command.resolve_for_os(os).is_some() {
                candidates.push((spec.priority, manifest.id.clone(), pdir, manifest, spec));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates
        .into_iter()
        .next()
        .map(|(_, _, pdir, m, s)| (pdir, m, s))
}

pub fn has_holo_solver(app: &AppHandle) -> bool {
    active_holo_solver(app).is_some()
}

pub fn active_holo_solver_supports(app: &AppHandle, feature: &str) -> bool {
    active_holo_solver(app).is_some_and(|(_, _, spec)| {
        spec.supports.is_empty() || spec.supports.iter().any(|s| s == feature)
    })
}

fn active_burn_backend(
    app: &AppHandle,
) -> Option<(PathBuf, PluginManifest, PluginBurnBackendSpec)> {
    let os = current_os();
    let state = read_state(app);
    let mut candidates: Vec<(i32, String, PathBuf, PluginManifest, PluginBurnBackendSpec)> =
        Vec::new();
    for (pdir, manifest) in read_installed_manifests(app) {
        let enabled = state
            .plugins
            .get(&manifest.id)
            .map(|e| e.enabled)
            .unwrap_or(true);
        if !enabled || !is_platform_supported(&manifest, os) {
            continue;
        }
        if let Some(spec) = manifest.burn_backend.clone() {
            if !spec.platforms.is_empty() && !spec.platforms.iter().any(|p| p == os) {
                continue;
            }
            if spec.command.resolve_for_os(os).is_some() {
                candidates.push((spec.priority, manifest.id.clone(), pdir, manifest, spec));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates
        .into_iter()
        .next()
        .map(|(_, _, pdir, m, s)| (pdir, m, s))
}

pub fn has_burn_backend(app: &AppHandle) -> bool {
    active_burn_backend(app).is_some()
}

fn select_best_calibration_hook<'a>(
    candidates: impl IntoIterator<Item = &'a (PathBuf, PluginManifest)>,
    enabled_of: impl Fn(&str) -> bool,
    os: &str,
    stage: &str,
) -> Option<(&'a PathBuf, &'a PluginManifest, &'a PluginCalibrationHookSpec)> {
    let mut best: Option<(i32, &str, &PathBuf, &PluginManifest, &PluginCalibrationHookSpec)> = None;
    for (pdir, m) in candidates {
        if !enabled_of(&m.id) || !is_platform_supported(m, os) {
            continue;
        }
        let Some(hook) = m.calibration_hook.as_ref() else {
            continue;
        };
        if !hook.platforms.is_empty() && !hook.platforms.iter().any(|p| p.eq_ignore_ascii_case(os)) {
            continue;
        }
        if !hook.supports.is_empty() && !hook.supports.iter().any(|s| s == stage) {
            continue;
        }
        if hook.command.resolve_for_os(os).is_none() {
            continue;
        }
        let replace = match best {
            None => true,
            Some((bp, bid, _, _, _)) => hook.priority > bp || (hook.priority == bp && m.id.as_str() < bid),
        };
        if replace {
            best = Some((hook.priority, m.id.as_str(), pdir, m, hook));
        }
    }
    best.map(|(_, _, pdir, m, h)| (pdir, m, h))
}

pub fn run_calibration_hook(
    app: &AppHandle,
    stage: &str,
    payload: Value,
) -> Result<Option<Value>, String> {
    let os = current_os();
    let state = read_state(app);
    let installed = read_installed_manifests(app);
    let Some((plugin_dir, manifest, hook)) = select_best_calibration_hook(
        installed.iter(),
        |id| state.plugins.get(id).map_or(true, |e| e.enabled),
        os,
        stage,
    ) else {
        return Ok(None);
    };
    let spec = hook
        .command
        .resolve_for_os(os)
        .ok_or_else(|| format!("Plugin '{}' defines no calibrationHook command for OS '{os}'", manifest.name))?;
    let expanded = expand_command_spec(plugin_dir, spec, &[]);
    validate_command_safety(plugin_dir, &expanded)?;
    let prog_raw = expanded[0].trim();
    let p = Path::new(prog_raw);
    let prog_path = if p.is_absolute() {
        p.to_path_buf()
    } else if prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
        plugin_dir.join(p)
    } else {
        PathBuf::from(prog_raw)
    };
    let cache_dir = crate::cache_root(app)?.join("plugins").join(&manifest.id);
    let _ = std::fs::create_dir_all(&cache_dir);
    let bridge_url = app
        .state::<crate::Studio>()
        .bridge()
        .current_url()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", crate::bridge::DEFAULT_PORT));
    let bridge_json = crate::bridge::bridge_file_path(app)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut cmd = Command::new(&prog_path);
    cmd.current_dir(plugin_dir)
        .args(&expanded[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("DISCRATCHER_PLUGIN_DIR", plugin_dir)
        .env("DISCRATCHER_BRIDGE_URL", &bridge_url)
        .env("DISCRATCHER_BRIDGE_JSON", &bridge_json)
        .env("DISCRATCHER_CACHE_DIR", &cache_dir)
        .env("DISCRATCHER_CALIBRATION_STAGE", stage);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn calibrationHook '{}': {e}", spec[0]))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut line = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        line.push(b'\n');
        stdin
            .write_all(&line)
            .map_err(|e| format!("Failed to write calibrationHook stdin: {e}"))?;
        let _ = stdin.flush();
    }

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut out) = stdout_pipe.take() {
            let _ = std::io::Read::read_to_string(&mut out, &mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr_pipe.take() {
            let _ = std::io::Read::read_to_string(&mut err, &mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("calibrationHook '{}' timed out after 30s", manifest.id));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                let _ = child.kill();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("Failed waiting for calibrationHook: {e}"));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    let parsed = parse_json_stdout(&stdout);

    if !status.success() {
        if let Some(ref val) = parsed {
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
        }
        return Err(format!(
            "calibrationHook exited with {:?}: {} {}",
            status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    match parsed {
        Some(val) if val.get("ok").and_then(Value::as_bool) == Some(true) => Ok(Some(val)),
        Some(val) => {
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("calibrationHook reported failure");
            Err(err.to_string())
        }
        None => Err(format!(
            "calibrationHook did not output valid JSON. stdout='{}' stderr='{}'",
            stdout.trim(),
            stderr.trim()
        )),
    }
}

pub fn list_ui_panels(app: &AppHandle) -> Vec<UiPanelInfo> {
    let os = current_os();
    let state = read_state(app);
    let mut out = Vec::new();
    for (_, manifest) in read_installed_manifests(app) {
        let enabled = state
            .plugins
            .get(&manifest.id)
            .map(|e| e.enabled)
            .unwrap_or(true);
        if !enabled || !is_platform_supported(&manifest, os) {
            continue;
        }
        let prio = [
            manifest.holo_solver.as_ref().map(|s| s.priority),
            manifest.burn_backend.as_ref().map(|s| s.priority),
            manifest.calibration_hook.as_ref().map(|s| s.priority),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(50);
        for panel in manifest.ui_panels {
            out.push(UiPanelInfo {
                plugin_id: manifest.id.clone(),
                plugin_name: manifest.name.clone(),
                plugin_name_zh: manifest.name_zh.clone(),
                priority: prio,
                slot: panel.slot,
                slots: panel.slots,
                title: panel.title,
                title_zh: panel.title_zh,
                collapsible: panel.collapsible,
                collapsible_in_slots: panel.collapsible_in_slots,
                controls: panel.controls,
            });
        }
    }
    out.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
            .then_with(|| a.slot.cmp(&b.slot))
    });
    out
}

pub fn list_viewport_editors(app: &AppHandle) -> Vec<ViewportEditorInfo> {
    let os = current_os();
    let state = read_state(app);
    let mut out = Vec::new();
    for (_, manifest) in read_installed_manifests(app) {
        let enabled = state
            .plugins
            .get(&manifest.id)
            .map(|e| e.enabled)
            .unwrap_or(true);
        if !enabled || !is_platform_supported(&manifest, os) {
            continue;
        }
        let prio = [
            manifest.holo_solver.as_ref().map(|s| s.priority),
            manifest.burn_backend.as_ref().map(|s| s.priority),
            manifest.calibration_hook.as_ref().map(|s| s.priority),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(50);
        for ed in manifest.viewport_editors {
            out.push(ViewportEditorInfo {
                plugin_id: manifest.id.clone(),
                plugin_version: manifest.version.clone(),
                plugin_name: manifest.name.clone(),
                plugin_name_zh: manifest.name_zh.clone(),
                priority: prio,
                id: ed.id,
                entry: ed.entry,
                title: ed.title,
                title_zh: ed.title_zh,
                target: ed.target,
                active_when: ed.active_when,
                options: ed.options,
            });
        }
    }
    out.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Safely read a plugin-provided HTML UI asset (e.g. `ui/sector-editor.html`) confined to
/// `<pluginsDir>/<id>/`, limited to 2 MiB.
pub fn read_ui_asset(app: &AppHandle, id: &str, rel_path: &str) -> Result<String, String> {
    validate_plugin_id(id)?;
    let trimmed = rel_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        return Err("Invalid plugin UI asset path".into());
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute() {
        return Err("Plugin UI asset path must be relative".into());
    }
    for comp in rel.components() {
        if matches!(comp, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)) {
            return Err("Plugin UI asset path escapes plugin directory".into());
        }
    }
    let ext = rel
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "html" && ext != "htm" {
        return Err("Plugin UI asset must be an .html or .htm file".into());
    }
    let plugin_root = plugins_dir(app)?.join(id);
    let canon_root = std::fs::canonicalize(&plugin_root)
        .map_err(|e| format!("Plugin directory not found for '{id}': {e}"))?;
    let canon_file = std::fs::canonicalize(plugin_root.join(rel))
        .map_err(|e| format!("Plugin UI asset '{trimmed}' not found: {e}"))?;
    if !canon_file.starts_with(&canon_root) {
        return Err("Plugin UI asset resolves outside plugin directory".into());
    }
    let meta = std::fs::metadata(&canon_file)
        .map_err(|e| format!("Cannot inspect plugin UI asset '{trimmed}': {e}"))?;
    if !meta.is_file() {
        return Err("Plugin UI asset is not a regular file".into());
    }
    const MAX_UI_ASSET_BYTES: u64 = 2 * 1024 * 1024;
    if meta.len() > MAX_UI_ASSET_BYTES {
        return Err(format!("Plugin UI asset exceeds 2 MiB limit ({} bytes)", meta.len()));
    }
    std::fs::read_to_string(&canon_file)
        .map_err(|e| format!("Failed to read plugin UI asset '{trimmed}': {e}"))
}

fn spawn_solver_worker(
    plugin_id: &str,
    plugin_dir: &Path,
    spec: &[String],
) -> Result<ActiveSolverWorker, String> {
    let expanded = expand_command_spec(plugin_dir, spec, &[]);
    validate_command_safety(plugin_dir, &expanded)?;
    let prog_raw = expanded[0].trim();
    let p = Path::new(prog_raw);
    let prog_path = if p.is_absolute() || prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            plugin_dir.join(p)
        }
    } else {
        PathBuf::from(prog_raw)
    };
    let mut cmd = Command::new(&prog_path);
    cmd.current_dir(plugin_dir)
        .args(&expanded[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start solver worker '{}': {e}", expanded[0]))?;
    let stdin = child.stdin.take().ok_or("Solver worker missing stdin")?;
    let stdout = BufReader::new(child.stdout.take().ok_or("Solver worker missing stdout")?);
    Ok(ActiveSolverWorker {
        plugin_id: plugin_id.to_string(),
        cmd_key: expanded,
        child,
        stdin,
        stdout,
    })
}

fn call_worker_once(worker: &mut ActiveSolverWorker, op: &str, params: &Value) -> Result<Value, String> {
    let id = RPC_SEQ.fetch_add(1, Ordering::Relaxed);
    let line = serde_json::to_string(&json!({ "id": id, "op": op, "params": params }))
        .map_err(|e| e.to_string())?;
    writeln!(worker.stdin, "{line}").map_err(|e| format!("Worker stdin write error: {e}"))?;
    worker
        .stdin
        .flush()
        .map_err(|e| format!("Worker stdin flush error: {e}"))?;

    let mut resp_line = String::new();
    loop {
        resp_line.clear();
        let n = worker
            .stdout
            .read_line(&mut resp_line)
            .map_err(|e| format!("Worker stdout read error: {e}"))?;
        if n == 0 {
            return Err("Solver worker terminated unexpectedly".into());
        }
        let trimmed = resp_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: WorkerRpcResponse = serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid solver worker JSON: {e}"))?;
        if parsed.id.as_u64() != Some(id) {
            continue;
        }
        return if parsed.ok {
            Ok(parsed.result.unwrap_or(Value::Null))
        } else {
            Err(parsed
                .error
                .unwrap_or_else(|| "Solver plugin RPC error".into()))
        };
    }
}

pub fn run_holo_solver_rpc(app: &AppHandle, op: &str, params: Value) -> Result<Value, String> {
    let os = current_os();
    let (pdir, manifest, spec) = active_holo_solver(app)
        .ok_or_else(|| "No enabled holoSolver plugin installed".to_string())?;
    let raw_cmd = spec
        .worker_command
        .resolve_for_os(os)
        .ok_or_else(|| format!("Plugin '{}' defines no workerCommand for OS '{os}'", manifest.id))?;
    let expected_key = expand_command_spec(&pdir, raw_cmd, &[]);

    let mut guard = solver_worker_slot().lock().map_err(|_| "Solver mutex poisoned".to_string())?;
    for attempt in 0..2 {
        let needs_spawn = match guard.as_mut() {
            None => true,
            Some(w) => {
                w.plugin_id != manifest.id
                    || w.cmd_key != expected_key
                    || matches!(w.child.try_wait(), Ok(Some(_)))
            }
        };
        if needs_spawn {
            if let Some(mut old) = guard.take() {
                let _ = old.child.kill();
                let _ = old.child.wait();
            }
            *guard = Some(spawn_solver_worker(&manifest.id, &pdir, raw_cmd)?);
        }
        let worker = guard.as_mut().expect("worker spawned");
        match call_worker_once(worker, op, &params) {
            Ok(v) => return Ok(v),
            Err(e) if attempt == 0 && e.contains("Worker") => {
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill();
                    let _ = dead.child.wait();
                }
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Err("Solver worker failed after restart".into())
}

pub fn decode_base64_field(val: &Value, field: &str) -> Result<Vec<u8>, String> {
    let s = val
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Plugin response missing '{field}'"))?;
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|e| format!("Invalid base64 in '{field}': {e}"))
}

pub fn run_holo_solver_build_iso(
    app: &AppHandle,
    request_json: &Value,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(f64, f64, f64),
) -> Result<Value, String> {
    let os = current_os();
    let (pdir, manifest, spec) = active_holo_solver(app)
        .ok_or_else(|| "No enabled holoSolver plugin installed".to_string())?;
    let cmd_tpl = spec
        .build_iso_command
        .as_ref()
        .and_then(|c| c.resolve_for_os(os))
        .ok_or_else(|| format!("Plugin '{}' defines no buildIsoCommand for OS '{os}'", manifest.id))?;

    let req_dir = crate::cache_root(app)?.join("plugins").join("tmp-requests");
    std::fs::create_dir_all(&req_dir).map_err(|e| e.to_string())?;
    let req_path = req_dir.join(format!("build-{}-{}.json", now_iso_unix(), std::process::id()));
    let req_bytes = serde_json::to_vec(request_json).map_err(|e| e.to_string())?;
    std::fs::write(&req_path, &req_bytes).map_err(|e| e.to_string())?;
    let req_str = req_path.to_string_lossy().into_owned();

    let res = (|| {
        let expanded = expand_command_spec(&pdir, cmd_tpl, &[("${requestPath}", &req_str)]);
        validate_command_safety(&pdir, &expanded)?;
        let prog_raw = expanded[0].trim();
        let p = Path::new(prog_raw);
        let prog_path = if p.is_absolute() {
            p.to_path_buf()
        } else if prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
            pdir.join(p)
        } else {
            PathBuf::from(prog_raw)
        };
        let mut cmd = Command::new(&prog_path);
        cmd.current_dir(&pdir)
            .args(&expanded[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start solver build-iso: {e}"))?;
        let mut stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().ok_or("Missing build-iso stdout")?);
        let stderr = child.stderr.take();

        let cancelled_flag = Arc::new(AtomicBool::new(false));
        let cancel_poll = cancelled_flag.clone();

        let mut summary: Option<Value> = None;
        for line in stdout.lines().map_while(Result::ok) {
            if cancel.load(Ordering::Relaxed) && !cancel_poll.swap(true, Ordering::Relaxed) {
                if let Some(ref mut st) = stdin {
                    let _ = writeln!(st, "cancel");
                    let _ = st.flush();
                }
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                match v.get("type").and_then(Value::as_str) {
                    Some("progress") => {
                        let pct = v.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
                        let mb = v.get("mbPerS").and_then(Value::as_f64).unwrap_or(0.0);
                        let dark = v.get("maxSectorDarkRatio").and_then(Value::as_f64).unwrap_or(0.0);
                        on_progress(pct, mb, dark);
                    }
                    Some("done") => {
                        summary = v.get("summary").cloned();
                    }
                    _ => {}
                }
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            let mut err_text = String::new();
            if let Some(mut se) = stderr {
                let _ = std::io::Read::read_to_string(&mut se, &mut err_text);
            }
            let msg = err_text.trim();
            return Err(if msg.is_empty() {
                format!("Solver plugin build-iso exited with {:?}", status.code())
            } else {
                msg.to_string()
            });
        }
        summary.ok_or_else(|| "Solver plugin build-iso finished without summary".into())
    })();

    let _ = std::fs::remove_file(&req_path);
    res
}

pub fn run_burn_backend(
    app: &AppHandle,
    drive_id: &str,
    iso_path: &str,
    speed: u8,
    verify: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64, &str),
) -> Result<(), String> {
    let os = current_os();
    let (pdir, _manifest, spec) = active_burn_backend(app)
        .ok_or_else(|| "No enabled burnBackend plugin installed".to_string())?;
    let cmd_tpl = spec
        .command
        .resolve_for_os(os)
        .ok_or_else(|| format!("Burn backend plugin defines no command for OS '{os}'"))?;

    let speed_str = speed.to_string();
    let mut expanded = expand_command_spec(
        &pdir,
        cmd_tpl,
        &[
            ("${driveId}", drive_id),
            ("${isoPath}", iso_path),
            ("${speed}", &speed_str),
        ],
    );
    if verify && spec.supports_verify {
        if let Some(flag) = spec.verify_flag.as_ref().filter(|s| !s.is_empty()) {
            expanded.push(flag.clone());
        }
    }
    validate_command_safety(&pdir, &expanded)?;
    let prog_raw = expanded[0].trim();
    let p = Path::new(prog_raw);
    let prog_path = if p.is_absolute() {
        p.to_path_buf()
    } else if prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
        pdir.join(p)
    } else {
        PathBuf::from(prog_raw)
    };
    let mut cmd = Command::new(&prog_path);
    cmd.current_dir(&pdir)
        .args(&expanded[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start burn backend '{}': {e}", expanded[0]))?;
    let mut stdin = child.stdin.take();
    let stdout = BufReader::new(child.stdout.take().ok_or("Missing burn backend stdout")?);
    let stderr = child.stderr.take();

    let mut sent_cancel = false;
    for line in stdout.lines().map_while(Result::ok) {
        if cancel.load(Ordering::Relaxed) && !sent_cancel {
            sent_cancel = true;
            if let Some(ref mut st) = stdin {
                let _ = writeln!(st, "cancel");
                let _ = st.flush();
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if v.get("type").and_then(Value::as_str) == Some("progress") {
                let frac = v.get("fraction").and_then(Value::as_f64).unwrap_or(0.0);
                let msg = v.get("message").and_then(Value::as_str).unwrap_or("");
                on_progress((frac * 100.0).clamp(0.0, 100.0), msg);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let mut err_text = String::new();
        if let Some(mut se) = stderr {
            let _ = std::io::Read::read_to_string(&mut se, &mut err_text);
        }
        let msg = err_text.trim();
        return Err(if msg.is_empty() {
            format!("Burn backend exited with {:?}", status.code())
        } else {
            msg.to_string()
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn sample_manifest(id: &str) -> PluginManifest {
        PluginManifest {
            api_version: 1,
            id: id.into(),
            name: "Sample Host Bridge".into(),
            name_zh: Some("範例宿主外掛".into()),
            version: "1.0.0".into(),
            license: Some("GPL-3.0-or-later".into()),
            author: Some("tester".into()),
            repository: Some("https://github.com/example/sample-bridge".into()),
            description: Some("Sample external bridge".into()),
            description_zh: None,
            platforms: vec![],
            capabilities: vec!["3dModel".into()],
            host_app: None,
            actions: PluginActions::default(),
            file_importers: vec![],
            holo_solver: None,
            burn_backend: None,
            calibration_hook: None,
            ui_panels: vec![],
            mcp: None,
        }
    }

    #[test]
    fn manifest_validation_enforces_api_version_and_safe_ids() {
        assert!(validate_manifest(&sample_manifest("sample-host-plugin")).is_ok());

        let mut bad_ver = sample_manifest("sample-host-plugin");
        bad_ver.api_version = 2;
        assert!(validate_manifest(&bad_ver).is_err());

        for bad_id in ["../evil", "a/b", "a\\b", "-leading", "UPPER", "x", "a..b"] {
            assert!(
                validate_manifest(&sample_manifest(bad_id)).is_err(),
                "expected id '{bad_id}' to be rejected"
            );
        }

        let with_custom: PluginManifest = serde_json::from_str(
            r#"{
                "apiVersion": 1,
                "id": "custom-action-test",
                "name": "Custom Action Test",
                "version": "1.0.0",
                "actions": {
                    "custom": [
                        {
                            "id": "copy-config",
                            "label": "Copy Sample Config",
                            "labelZh": "复制示例配置",
                            "refreshAfter": true,
                            "command": { "windows": ["powershell", "-File", "plugin.ps1", "copy-config"] }
                        }
                    ]
                }
            }"#,
        )
        .unwrap();
        assert_eq!(with_custom.actions.custom.len(), 1);
        assert!(with_custom.actions.custom[0].refresh_after);
        assert!(validate_manifest(&with_custom).is_ok());
    }

    #[test]
    fn manifest_mcp_passthrough_and_validation() {
        let base = sample_manifest("mcp-empty-test");
        let encoded_empty = serde_json::to_string(&base).unwrap();
        assert!(!encoded_empty.contains("\"mcp\""), "default None must be skipped: {encoded_empty}");

        let with_mcp: PluginManifest = serde_json::from_str(
            r#"{
                "apiVersion": 1,
                "id": "mcp-decl-test",
                "name": "MCP Decl Test",
                "version": "1.0.0",
                "mcp": {
                    "autoDeriveFromUiPanels": true,
                    "tools": [
                        {
                            "name": "demo_run",
                            "description": "Run demo action",
                            "inputSchema": { "type": "object", "properties": {} },
                            "dispatch": { "kind": "pluginAction", "actionId": "run-demo" }
                        }
                    ]
                }
            }"#,
        )
        .unwrap();
        assert!(validate_manifest(&with_mcp).is_ok());
        let roundtrip: Value = serde_json::to_value(&with_mcp).unwrap();
        assert_eq!(roundtrip["mcp"]["tools"][0]["name"], "demo_run");

        let bad_mcp: PluginManifest = serde_json::from_str(
            r#"{
                "apiVersion": 1,
                "id": "mcp-bad-test",
                "name": "MCP Bad Test",
                "version": "1.0.0",
                "mcp": ["not-an-object"]
            }"#,
        )
        .unwrap();
        assert!(validate_manifest(&bad_mcp).is_err());
    }

    #[test]
    fn status_cache_respects_version_host_path_and_invalidation() {
        let id = "cache-unit-test-plugin";
        let st = PluginRuntimeStatus {
            ok: true,
            host_detected: true,
            host_path: Some("/opt/host".into()),
            addon_installed: true,
            detail: Some("Ready".into()),
            ..Default::default()
        };
        invalidate_status_cache(id);
        assert!(cached_runtime_status(id, "1.0.0", Some("/opt/host")).is_none());
        store_runtime_status(id, "1.0.0", Some("/opt/host"), &st);
        let hit = cached_runtime_status(id, "1.0.0", Some("/opt/host"));
        assert!(hit.is_some() && hit.unwrap().ok);
        assert!(cached_runtime_status(id, "1.0.1", Some("/opt/host")).is_none());
        assert!(cached_runtime_status(id, "1.0.0", Some("/other")).is_none());
        invalidate_status_cache(id);
        assert!(cached_runtime_status(id, "1.0.0", Some("/opt/host")).is_none());
    }

    #[test]
    fn zip_extraction_blocks_zip_slip_and_unwraps_single_wrapper_dir() {
        let base = std::env::temp_dir().join(format!("discratcher-plugin-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 1. Zip Slip archive must be rejected
        let evil_zip = base.join("evil.zip");
        {
            let f = std::fs::File::create(&evil_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let stage_evil = base.join("stage_evil");
        std::fs::create_dir_all(&stage_evil).unwrap();
        assert!(extract_zip_to_staging(&evil_zip, &stage_evil).is_err());

        // 2. GitHub-style single top-level wrapper folder succeeds
        let wrapped_zip = base.join("wrapped.zip");
        {
            let f = std::fs::File::create(&wrapped_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            let manifest_json = serde_json::to_vec(&sample_manifest("wrapped-bridge")).unwrap();
            zw.start_file("org-wrapped-abc1234/discratcher-plugin.json", opts).unwrap();
            zw.write_all(&manifest_json).unwrap();
            zw.start_file("org-wrapped-abc1234/README.md", opts).unwrap();
            zw.write_all(b"# Wrapped").unwrap();
            zw.finish().unwrap();
        }
        let stage_ok = base.join("stage_ok");
        std::fs::create_dir_all(&stage_ok).unwrap();
        let root = extract_zip_to_staging(&wrapped_zip, &stage_ok).unwrap();
        assert!(root.join(MANIFEST_FILENAME).is_file());
        assert!(root.ends_with("org-wrapped-abc1234"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn host_glob_detection_picks_highest_version() {
        let base = std::env::temp_dir().join(format!("discratcher-plugin-glob-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for ver in ["DemoApp 4.2", "DemoApp 4.10", "DemoApp 4.5"] {
            let dir = base.join(ver);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("demo.exe"), b"MZ").unwrap();
        }
        let mut detect = HashMap::new();
        detect.insert(
            "windows".into(),
            vec![format!("{}/DemoApp */demo.exe", base.display())],
        );
        let host = PluginHostApp {
            label: "DemoApp".into(),
            label_zh: None,
            path_kind: "file".into(),
            file_filter: None,
            detect,
        };
        let found = detect_host_path_for_os(&host, None, "windows").unwrap();
        assert!(
            found.to_string_lossy().contains("DemoApp 4.10"),
            "expected natural highest version 4.10, got {}",
            found.display()
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn json_stdout_parser_handles_utf8_bom_and_leading_logs() {
        let bom_only = "\u{feff}{\"ok\":true,\"hostDetected\":true}\r\n";
        let v1 = parse_json_stdout(bom_only).unwrap();
        assert_eq!(v1["ok"], true);

        let noisy = "Loading runtime...\nNotice: initialized\n\u{feff}{\"ok\":true,\"addonInstalled\":false}\n";
        let v2 = parse_json_stdout(noisy).unwrap();
        assert_eq!(v2["addonInstalled"], false);

        assert!(parse_json_stdout("plain text without json").is_none());
    }

    #[test]
    fn parse_github_repo_accepts_slug_and_urls() {
        assert_eq!(
            parse_github_repo("example/sample-bridge"),
            Some(("example".into(), "sample-bridge".into()))
        );
        assert_eq!(
            parse_github_repo("https://github.com/example/sample-bridge.git/"),
            Some(("example".into(), "sample-bridge".into()))
        );
        assert_eq!(
            parse_github_repo("https://github.com/example/other/releases/download/v1/a.zip"),
            None
        );
    }

    #[test]
    fn parses_new_burner_and_solver_manifests_and_expands_tokens() {
        let burner_json = r#"{
            "apiVersion": 1,
            "id": "discratcher-win-burner",
            "name": "Windows Native SCSI Burner",
            "version": "1.0.0",
            "platforms": ["windows"],
            "capabilities": ["burnBackend"],
            "actions": {
                "status": { "windows": ["${pluginDir}/discratcher-win-burner.exe", "status"] }
            },
            "burnBackend": {
                "priority": 100,
                "platforms": ["windows"],
                "command": { "windows": ["${pluginDir}/discratcher-win-burner.exe", "burn", "--drive", "${driveId}", "--iso", "${isoPath}", "--speed", "${speed}"] },
                "verifyFlag": "--verify",
                "supportsVerify": true,
                "supportsSpeed": true,
                "cancelSignal": "stdin"
            }
        }"#;
        let burner: PluginManifest = serde_json::from_str(burner_json).unwrap();
        assert!(validate_manifest(&burner).is_ok());
        assert_eq!(burner.burn_backend.as_ref().unwrap().priority, 100);

        let solver_json = r#"{
            "apiVersion": 1,
            "id": "discratcher-holo-solver",
            "name": "Holo Solver",
            "version": "1.0.0",
            "capabilities": ["holoSolver", "uiPanels"],
            "holoSolver": {
                "priority": 100,
                "workerCommand": { "default": ["${pluginDir}/discratcher-holo-solver${exeExt}", "worker"] },
                "supports": ["solveWeights", "advisor"]
            },
            "uiPanels": [
                { "slot": "model", "controls": [{ "type": "segmented", "field": "colour" }] }
            ]
        }"#;
        let solver: PluginManifest = serde_json::from_str(solver_json).unwrap();
        assert!(validate_manifest(&solver).is_ok());
        assert_eq!(solver.ui_panels.len(), 1);
        assert_eq!(solver.ui_panels[0].slot, "model");

        let expanded = expand_command_spec(
            Path::new("/tmp/plugins/test"),
            &["${pluginDir}/bin${exeExt}".into(), "${speed}".into()],
            &[("${speed}", "4")],
        );
        let expected_bin = if cfg!(target_os = "windows") {
            "/tmp/plugins/test/bin.exe"
        } else {
            "/tmp/plugins/test/bin"
        };
        assert_eq!(expanded, vec![expected_bin, "4"]);
    }

    #[test]
    fn release_zip_picker_selects_platform_specific_and_falls_back_to_universal() {
        let multi = vec![
            ("holo-v1.0.0-linux-x86_64.zip", "https://example.com/linux.zip"),
            ("holo-v1.0.0-macos-aarch64.zip", "https://example.com/mac-arm.zip"),
            ("holo-v1.0.0-macos-x86_64.zip", "https://example.com/mac-intel.zip"),
            ("holo-v1.0.0-windows-x86_64.zip", "https://example.com/win.zip"),
        ];
        assert_eq!(
            pick_release_zip_for_platform(&multi, "holo", "windows", "x86_64"),
            Some("https://example.com/win.zip")
        );
        assert_eq!(
            pick_release_zip_for_platform(&multi, "holo", "macos", "aarch64"),
            Some("https://example.com/mac-arm.zip")
        );
        assert_eq!(
            pick_release_zip_for_platform(&multi, "holo", "linux", "x86_64"),
            Some("https://example.com/linux.zip")
        );

        let universal = vec![("discratcher-blender-bridge-v1.1.0.zip", "https://example.com/blender.zip")];
        assert_eq!(
            pick_release_zip_for_platform(&universal, "discratcher-blender-bridge", "windows", "x86_64"),
            Some("https://example.com/blender.zip")
        );
    }

    #[test]
    fn calibration_hook_manifest_parses_and_selects_highest_priority() {
        let mk = |id: &str, prio: i32, supports: &str| {
            let json = format!(
                r#"{{
                    "apiVersion": 1,
                    "id": "{id}",
                    "name": "Calib {id}",
                    "version": "1.0.0",
                    "capabilities": ["calibrationHook", "uiPanels"],
                    "calibrationHook": {{
                        "priority": {prio},
                        "command": {{ "default": ["${{pluginDir}}/calib${{exeExt}}", "hook"] }},
                        "supports": [{supports}]
                    }},
                    "uiPanels": [
                        {{ "slot": "calibration", "controls": [{{ "type": "heading", "field": "_h", "label": "Angle" }}] }}
                    ]
                }}"#
            );
            let m: PluginManifest = serde_json::from_str(&json).unwrap();
            assert!(validate_manifest(&m).is_ok());
            (PathBuf::from(format!("/tmp/{id}")), m)
        };
        let list = vec![
            mk("beta-calib", 80, "\"prepareBurn\", \"postMeasure\""),
            mk("alpha-calib", 100, "\"postMeasure\""),
            mk("gamma-calib", 100, "\"postMeasure\""),
        ];
        let picked_post = select_best_calibration_hook(list.iter(), |_| true, "windows", "postMeasure").unwrap();
        assert_eq!(picked_post.1.id, "alpha-calib");
        let picked_prep = select_best_calibration_hook(list.iter(), |_| true, "windows", "prepareBurn").unwrap();
        assert_eq!(picked_prep.1.id, "beta-calib");
        let picked_disabled = select_best_calibration_hook(list.iter(), |id| id != "alpha-calib", "windows", "postMeasure").unwrap();
        assert_eq!(picked_disabled.1.id, "gamma-calib");
    }
}
