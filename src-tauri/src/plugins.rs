//! Standardized external plugin system (`discratcher-plugin.json`, Schema v1).
//!
//! External host bridges (DCC add-ons, game studio bridges, headless file importers) live in
//! independent repositories and integrate through a declarative manifest without hardcoding host
//! paths, scripts, or toolchains inside Discratcher core.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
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
pub struct PluginManifest {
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

fn validate_command_safety(plugin_dir: &Path, cmd: &[String]) -> Result<(), String> {
    if cmd.is_empty() || cmd[0].trim().is_empty() {
        return Err("Plugin command cannot be empty".into());
    }
    let prog = cmd[0].trim();
    let canon_root = std::fs::canonicalize(plugin_dir).unwrap_or_else(|_| plugin_dir.to_path_buf());
    if prog.contains('/') || prog.contains('\\') || prog.starts_with('.') {
        let joined = plugin_dir.join(prog);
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
    Custom(&'a str),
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
    validate_command_safety(plugin_dir, cmd_spec)?;
    let prog_raw = cmd_spec[0].trim();
    let prog_path = if prog_raw.contains('/') || prog_raw.contains('\\') || prog_raw.starts_with('.') {
        plugin_dir.join(prog_raw)
    } else {
        PathBuf::from(prog_raw)
    };
    let mut cmd = Command::new(&prog_path);
    cmd.current_dir(plugin_dir);
    for arg in &cmd_spec[1..] {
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
        ActionKind::Custom(action_id) => {
            cmd.env("DISCRATCHER_ACTION_ID", action_id);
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

fn build_plugin_info(
    app: &AppHandle,
    plugin_dir: &Path,
    manifest: PluginManifest,
    entry: Option<&PluginPersistEntry>,
    run_status: bool,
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
    let status = if run_status && platform_supported {
        query_runtime_status(app, plugin_dir, &manifest, detected.as_deref())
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
    Ok(manifests
        .into_iter()
        .map(|(p, m)| {
            let entry = state.plugins.get(&m.id);
            build_plugin_info(app, &p, m, entry, refresh_status)
        })
        .collect())
}

pub fn refresh_status(app: &AppHandle, id: &str) -> Result<PluginInfo, String> {
    let (dir, manifest) = load_single_plugin(app, id)?;
    let state = read_state(app);
    let entry = state.plugins.get(id);
    Ok(build_plugin_info(app, &dir, manifest, entry, true))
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

    Ok(build_plugin_info(app, &target_dir, manifest, Some(&entry), true))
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
                        if let Some((_, url)) = zips
                            .iter()
                            .find(|(n, _)| n.contains(&repo) || n.contains("plugin") || n.contains("bridge"))
                            .or_else(|| zips.first())
                        {
                            return Ok((*url).to_string());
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
    Ok(())
}

pub fn set_enabled(app: &AppHandle, id: &str, enabled: bool) -> Result<PluginInfo, String> {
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
    Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), enabled))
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
        return Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), true));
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
    Ok(build_plugin_info(app, &dir, manifest, Some(&saved_entry), true))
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
    Ok(build_plugin_info(app, &dir, manifest, entry, true))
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
    Ok(build_plugin_info(app, &dir, manifest, entry, true))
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

    run_action_json(
        app,
        &dir,
        &manifest,
        &action.command,
        host_str.as_deref(),
        ActionKind::Custom(action_id),
    )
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
}
