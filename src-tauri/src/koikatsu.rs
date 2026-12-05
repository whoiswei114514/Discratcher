//! Koikatsu Sunshine / Koikatsu Party BepInEx 5 bridge detection, C# compilation/install, and launch helpers.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Manager};

const KOIKATSU_PLUGIN_CS: &str =
    include_str!("../../tools/koikatsu/DiscratcherKoikatsuBridge.cs");

const STUDIO_EXES: &[&str] = &["CharaStudio.exe", "StudioNEOV2.exe"];
const GAME_EXES: &[&str] = &[
    "KoikatsuSunshine.exe",
    "Koikatu.exe",
    "Koikatsu Party.exe",
];
const MANAGED_CANDIDATES: &[&str] = &[
    "CharaStudio_Data",
    "KoikatsuSunshine_Data",
    "Koikatu_Data",
    "Koikatsu Party_Data",
];
const UNITY_REF_DLLS: &[&str] = &[
    "UnityEngine.dll",
    "UnityEngine.CoreModule.dll",
    "UnityEngine.IMGUIModule.dll",
    "UnityEngine.InputLegacyModule.dll",
    "UnityEngine.ImageConversionModule.dll",
    "UnityEngine.AnimationModule.dll",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct KoikatsuConfig {
    #[serde(default)]
    game_dir: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KoikatsuStatus {
    pub game_dir: Option<String>,
    pub game_detected: bool,
    pub studio_exe: Option<String>,
    pub game_exe: Option<String>,
    pub bepinex_installed: bool,
    pub plugin_installed: bool,
    pub plugin_path: Option<String>,
    pub csc_available: bool,
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("koikatsu.json"))
}

fn read_config(app: &AppHandle) -> KoikatsuConfig {
    let Ok(path) = config_path(app) else {
        return KoikatsuConfig::default();
    };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => KoikatsuConfig::default(),
    }
}

fn write_config(app: &AppHandle, cfg: &KoikatsuConfig) -> Result<(), String> {
    let path = config_path(app)?;
    let bytes = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &bytes)
}

fn find_first_file(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    for name in names {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn resolve_game_dir_candidate(raw: &Path) -> Option<PathBuf> {
    let candidate = if raw.is_file() {
        raw.parent()?.to_path_buf()
    } else if raw.is_dir() {
        raw.to_path_buf()
    } else {
        return None;
    };

    let has_exe = find_first_file(&candidate, STUDIO_EXES).is_some()
        || find_first_file(&candidate, GAME_EXES).is_some();
    let has_bepinex = candidate.join("BepInEx").is_dir();
    if has_exe || has_bepinex {
        Some(candidate)
    } else {
        None
    }
}

fn detect_game_dir(app: &AppHandle) -> Option<PathBuf> {
    let cfg = read_config(app);
    if let Some(saved) = cfg.game_dir {
        if let Some(resolved) = resolve_game_dir_candidate(Path::new(&saved)) {
            return Some(resolved);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let candidates = [
            r"E:\恋活\KoikatsuSunshine",
            r"D:\恋活\KoikatsuSunshine",
            r"C:\恋活\KoikatsuSunshine",
            r"E:\KoikatsuSunshine",
            r"D:\KoikatsuSunshine",
            r"C:\KoikatsuSunshine",
            r"D:\SteamLibrary\steamapps\common\Koikatsu Party",
            r"C:\Program Files (x86)\Steam\steamapps\common\Koikatsu Party",
        ];
        for cand in candidates {
            if let Some(resolved) = resolve_game_dir_candidate(Path::new(cand)) {
                return Some(resolved);
            }
        }
    }

    None
}

fn find_csc_executable() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let fixed = PathBuf::from(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe");
        if fixed.is_file() {
            return Some(fixed);
        }
        if let Ok(windir) = std::env::var("WINDIR") {
            let p = PathBuf::from(windir)
                .join("Microsoft.NET")
                .join("Framework64")
                .join("v4.0.30319")
                .join("csc.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn find_managed_dir(game_dir: &Path) -> Option<PathBuf> {
    for data_name in MANAGED_CANDIDATES {
        let managed = game_dir.join(data_name).join("Managed");
        if managed.is_dir() && managed.join("UnityEngine.dll").is_file() {
            return Some(managed);
        }
    }
    if let Ok(entries) = std::fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with("_Data"))
            {
                let managed = p.join("Managed");
                if managed.is_dir() && managed.join("UnityEngine.dll").is_file() {
                    return Some(managed);
                }
            }
        }
    }
    None
}

pub fn collect_unity_references(managed_dir: &Path) -> Vec<PathBuf> {
    UNITY_REF_DLLS
        .iter()
        .map(|name| managed_dir.join(name))
        .filter(|p| p.is_file())
        .collect()
}

pub fn get_status(app: &AppHandle) -> KoikatsuStatus {
    let dir = detect_game_dir(app);
    let studio_exe = dir
        .as_ref()
        .and_then(|d| find_first_file(d, STUDIO_EXES))
        .map(|p| p.to_string_lossy().into_owned());
    let game_exe = dir
        .as_ref()
        .and_then(|d| find_first_file(d, GAME_EXES))
        .map(|p| p.to_string_lossy().into_owned());
    let bepinex_installed = dir
        .as_ref()
        .is_some_and(|d| d.join("BepInEx").join("core").join("BepInEx.dll").is_file());
    let plugin_file = dir.as_ref().map(|d| {
        d.join("BepInEx")
            .join("plugins")
            .join("DiscratcherBridge")
            .join("DiscratcherKoikatsuBridge.dll")
    });
    let plugin_installed = plugin_file.as_ref().is_some_and(|p| p.is_file());

    KoikatsuStatus {
        game_dir: dir.as_ref().map(|d| d.to_string_lossy().into_owned()),
        game_detected: dir.is_some(),
        studio_exe,
        game_exe,
        bepinex_installed,
        plugin_installed,
        plugin_path: plugin_file
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned()),
        csc_available: find_csc_executable().is_some(),
    }
}

pub fn set_game_dir(app: &AppHandle, raw_path: String) -> Result<KoikatsuStatus, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Koikatsu directory cannot be empty".into());
    }
    let resolved = resolve_game_dir_candidate(Path::new(trimmed)).ok_or_else(|| {
        format!(
            "No Koikatsu executable (CharaStudio.exe / KoikatsuSunshine.exe) or BepInEx folder found in: {trimmed}"
        )
    })?;
    let mut cfg = read_config(app);
    cfg.game_dir = Some(resolved.to_string_lossy().into_owned());
    write_config(app, &cfg)?;
    Ok(get_status(app))
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn install_plugin(app: &AppHandle) -> Result<KoikatsuStatus, String> {
    let game_dir = detect_game_dir(app)
        .ok_or_else(|| "Koikatsu installation not detected. Choose the game directory first.".to_string())?;
    let bepinex_dll = game_dir.join("BepInEx").join("core").join("BepInEx.dll");
    if !bepinex_dll.is_file() {
        return Err(format!(
            "BepInEx 5 core not found at {}. Please install BepInEx in the Koikatsu folder first.",
            bepinex_dll.display()
        ));
    }
    let managed_dir = find_managed_dir(&game_dir).ok_or_else(|| {
        format!(
            "Could not locate *_Data\\Managed\\UnityEngine.dll under {}",
            game_dir.display()
        )
    })?;
    let csc = find_csc_executable().ok_or_else(|| {
        r".NET Framework C# compiler (C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe) not found.".to_string()
    })?;

    let plugin_dir = game_dir
        .join("BepInEx")
        .join("plugins")
        .join("DiscratcherBridge");
    std::fs::create_dir_all(&plugin_dir)
        .map_err(|e| format!("Failed to create BepInEx plugin directory: {e}"))?;
    let out_dll = plugin_dir.join("DiscratcherKoikatsuBridge.dll");

    let temp_dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("koikatsu");
    std::fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    let src_cs = temp_dir.join("DiscratcherKoikatsuBridge.cs");
    std::fs::write(&src_cs, KOIKATSU_PLUGIN_CS.as_bytes())
        .map_err(|e| format!("Failed to write temporary C# plugin source: {e}"))?;
    let _guard = TempFileGuard(src_cs.clone());

    let mut cmd = Command::new(&csc);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.arg("/nologo")
        .arg("/codepage:65001")
        .arg("/target:library")
        .arg("/optimize+")
        .arg(format!("/r:{}", bepinex_dll.display()));

    for dll in collect_unity_references(&managed_dir) {
        cmd.arg(format!("/r:{}", dll.display()));
    }

    cmd.arg(format!("/out:{}", out_dll.display()))
        .arg(&src_cs);

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to invoke csc.exe: {e}"))?;
    if !output.status.success() || !out_dll.is_file() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Failed to compile Koikatsu bridge plugin (exit {:?}): {} {}",
            output.status.code(),
            stdout.trim(),
            stderr.trim()
        ));
    }

    let mut cfg = read_config(app);
    cfg.game_dir = Some(game_dir.to_string_lossy().into_owned());
    let _ = write_config(app, &cfg);

    Ok(get_status(app))
}

pub fn launch_game(app: &AppHandle, target: String) -> Result<(), String> {
    let status = get_status(app);
    let game_dir = status
        .game_dir
        .ok_or_else(|| "Koikatsu game directory is not configured.".to_string())?;
    let exe = match target.trim().to_ascii_lowercase().as_str() {
        "studio" => status
            .studio_exe
            .ok_or_else(|| "CharaStudio executable not found in Koikatsu folder.".to_string())?,
        "game" => status
            .game_exe
            .ok_or_else(|| "Koikatsu game executable not found in Koikatsu folder.".to_string())?,
        other => return Err(format!("Unsupported launch target: {other}")),
    };

    Command::new(&exe)
        .current_dir(&game_dir)
        .spawn()
        .map_err(|e| format!("Failed to launch {exe}: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_json() {
        let cfg = KoikatsuConfig {
            game_dir: Some(r"E:\恋活\KoikatsuSunshine".into()),
        };
        let txt = serde_json::to_string(&cfg).unwrap();
        let back: KoikatsuConfig = serde_json::from_str(&txt).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn resolve_game_dir_accepts_exe_or_folder_with_bepinex() {
        let base = std::env::temp_dir().join(format!("discratcher-kks-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert!(resolve_game_dir_candidate(&base).is_none());

        let studio = base.join("CharaStudio.exe");
        std::fs::write(&studio, b"MZ").unwrap();
        assert_eq!(resolve_game_dir_candidate(&base).as_deref(), Some(base.as_path()));
        assert_eq!(resolve_game_dir_candidate(&studio).as_deref(), Some(base.as_path()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn collect_unity_references_handles_monolithic_and_modular_unity() {
        let base = std::env::temp_dir().join(format!("discratcher-kks-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        let mono = base.join("mono");
        std::fs::create_dir_all(&mono).unwrap();
        std::fs::write(mono.join("UnityEngine.dll"), b"").unwrap();
        let mono_refs = collect_unity_references(&mono);
        assert_eq!(mono_refs.len(), 1);

        let modular = base.join("modular");
        std::fs::create_dir_all(&modular).unwrap();
        for name in UNITY_REF_DLLS {
            std::fs::write(modular.join(name), b"").unwrap();
        }
        let mod_refs = collect_unity_references(&modular);
        assert_eq!(mod_refs.len(), UNITY_REF_DLLS.len());

        let _ = std::fs::remove_dir_all(&base);
    }
}
