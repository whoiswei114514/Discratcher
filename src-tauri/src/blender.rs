//! Loopback HTTP bridge for Blender add-on imports, Streamable-HTTP MCP server,
//! Blender executable detection, headless `.blend` export, and add-on installation.

use base64::Engine as _;
use disc_core::artwork;
use disc_core::carver::Tone;
use disc_core::drive;
use disc_core::holo::{advisor, data_area, design, flat::Flat, model3d, project, turntable};
use disc_core::iso9660::HOLO_VOLUME;
use disc_core::media::Media;
use disc_core::preset::DiscGeometryPreset;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

pub const DEFAULT_PORT: u16 = 47821;
pub const MAX_PORT: u16 = 47830;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

const ADDON_INIT_PY: &str = include_str!("../../tools/blender/discratcher_bridge/__init__.py");
const HEADLESS_EXPORT_PY: &str =
    include_str!("../../tools/blender/discratcher_bridge/headless_export.py");

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpBurnStatus {
    pub running: bool,
    pub phase: String,
    pub percent: f64,
    pub message: String,
    pub error: Option<String>,
    pub drive_id: String,
    pub preset_id: String,
    pub iso_path: String,
    pub speed: u8,
    pub verify: bool,
    pub perform_opc: bool,
    pub write_mode: String,
    pub burn_engine: String,
    pub auto_clean_iso: bool,
    pub test_write: bool,
    pub max_sectors: Option<u32>,
}

#[derive(Default)]
pub struct BridgeState {
    pub port: Mutex<Option<u16>>,
    pub last_error: Mutex<Option<String>>,
    pub addon_dir_override: Mutex<Option<String>>,
    pub live_stage_history: Mutex<HashMap<String, VecDeque<PathBuf>>>,
    pub burn_job: Mutex<Option<McpBurnStatus>>,
}

impl BridgeState {
    pub fn record_live_stage(&self, source_key: &str, dir: PathBuf) {
        const KEEP_REVISIONS: usize = 2;
        let mut map = self.live_stage_history.lock().unwrap();
        let q = map.entry(source_key.to_string()).or_default();
        if q.back().is_some_and(|last| last == &dir) {
            return;
        }
        q.push_back(dir);
        while q.len() > KEEP_REVISIONS {
            if let Some(old) = q.pop_front() {
                let _ = std::fs::remove_dir_all(old);
            }
        }
    }

    pub fn linked_keys(&self) -> Vec<String> {
        let map = self.live_stage_history.lock().unwrap();
        let mut keys: Vec<String> = map.keys().cloned().collect();
        keys.sort();
        keys
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlenderStatus {
    pub bridge_running: bool,
    pub port: Option<u16>,
    pub bridge_url: Option<String>,
    pub mcp_url: Option<String>,
    pub last_error: Option<String>,
    pub blender_path: Option<String>,
    pub blender_detected: bool,
    pub addon_installed: bool,
    pub addon_dir: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendImportReq {
    pub blend_path: String,
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub frames: Option<u32>,
    #[serde(default)]
    pub size: Option<u32>,
    #[serde(default)]
    pub colour: Option<bool>,
    #[serde(default)]
    pub tilt_deg: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlenderConfig {
    #[serde(default)]
    blender_path: Option<String>,
    #[serde(default)]
    addon_dir: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportModelReq {
    path: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    colour: Option<bool>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    tilt_deg: Option<f64>,
    #[serde(default)]
    motion: Option<Value>,
    #[serde(default)]
    position_mm: Option<[f64; 3]>,
    #[serde(default)]
    rotation_deg: Option<[f64; 3]>,
    #[serde(default)]
    scale_mm: Option<[f64; 3]>,
    #[serde(default)]
    source_key: Option<String>,
    #[serde(default)]
    live_update: Option<bool>,
    #[serde(default)]
    focus_window: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportPictureReq {
    path: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    colour: Option<bool>,
    #[serde(default)]
    exposure: Option<f64>,
    #[serde(default)]
    multiplex: Option<String>,
    #[serde(default)]
    strip_width_mm: Option<f64>,
    #[serde(default)]
    suppression: Option<f64>,
    #[serde(default)]
    colour_solver: Option<String>,
    #[serde(default)]
    dead_zone_fill: Option<String>,
    #[serde(default)]
    source_key: Option<String>,
    #[serde(default)]
    live_update: Option<bool>,
    #[serde(default)]
    focus_window: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportSequenceReq {
    #[serde(default)]
    frames: Vec<String>,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    colour: Option<bool>,
    #[serde(default)]
    tilt_deg: Option<f64>,
    #[serde(default)]
    exposure: Option<f64>,
    #[serde(default)]
    multiplex: Option<String>,
    #[serde(default)]
    strip_width_mm: Option<f64>,
    #[serde(default)]
    suppression: Option<f64>,
    #[serde(default)]
    spin: Option<bool>,
    #[serde(default)]
    dead_zone_fill: Option<String>,
    #[serde(default)]
    source_key: Option<String>,
    #[serde(default)]
    live_update: Option<bool>,
    #[serde(default)]
    focus_window: Option<bool>,
}

/// Natural filename comparator (`frame_2.png < frame_10.png`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut ia, mut ib) = (0usize, 0usize);

    while ia < ab.len() && ib < bb.len() {
        if ab[ia].is_ascii_digit() && bb[ib].is_ascii_digit() {
            let mut ea = ia;
            while ea < ab.len() && ab[ea].is_ascii_digit() {
                ea += 1;
            }
            let mut eb = ib;
            while eb < bb.len() && bb[eb].is_ascii_digit() {
                eb += 1;
            }
            let ta = trim_leading_zeros(&ab[ia..ea]);
            let tb = trim_leading_zeros(&bb[ib..eb]);
            let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if ord != Ordering::Equal {
                return ord;
            }
            ia = ea;
            ib = eb;
        } else {
            let ca = a[ia..].chars().next().unwrap();
            let cb = b[ib..].chars().next().unwrap();
            let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            ia += ca.len_utf8();
            ib += cb.len_utf8();
        }
    }

    if ia < ab.len() {
        Ordering::Greater
    } else if ib < bb.len() {
        Ordering::Less
    } else {
        a.cmp(b)
    }
}

fn trim_leading_zeros(digits: &[u8]) -> &[u8] {
    let first = digits.iter().position(|&b| b != b'0').unwrap_or(digits.len());
    &digits[first..]
}

fn new_cmd(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Starts the loopback bridge + MCP HTTP server on a background thread.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    let state = app.state::<crate::Studio>();
    let bridge = state.bridge().clone();

    std::thread::spawn(move || {
        let mut bound: Option<(TcpListener, u16)> = None;
        let mut last_err = None;
        for port in DEFAULT_PORT..=MAX_PORT {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            match TcpListener::bind(addr) {
                Ok(listener) => {
                    bound = Some((listener, port));
                    break;
                }
                Err(e) => {
                    last_err = Some(format!("127.0.0.1:{port}: {e}"));
                }
            }
        }

        let Some((listener, port)) = bound else {
            *bridge.last_error.lock().unwrap() = Some(
                last_err.unwrap_or_else(|| "Unable to bind loopback bridge port".into()),
            );
            return;
        };

        *bridge.port.lock().unwrap() = Some(port);
        *bridge.last_error.lock().unwrap() = None;

        let skip_overwrite = !is_interactive_desktop()
            && port != DEFAULT_PORT
            && bridge_json_has_live_default_instance(&app);
        if !skip_overwrite {
            if let Err(e) = write_bridge_file(&app, port) {
                *bridge.last_error.lock().unwrap() = Some(e);
            }
        }

        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let app_clone = app.clone();
                    std::thread::spawn(move || {
                        handle_connection(stream, &app_clone, port);
                    });
                }
                Err(e) => {
                    *bridge.last_error.lock().unwrap() = Some(e.to_string());
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupAction {
    LaunchNormal,
    LaunchIsolatedFallback,
    ExitFocusedExisting,
}

#[cfg(target_os = "windows")]
pub(crate) fn current_desktop_name() -> String {
    type Hdesk = *mut core::ffi::c_void;
    const UOI_NAME: i32 = 2;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetThreadDesktop(dwThreadId: u32) -> Hdesk;
        fn GetUserObjectInformationW(
            hObj: Hdesk,
            nIndex: i32,
            pvInfo: *mut u16,
            nLength: u32,
            lpnLengthNeeded: *mut u32,
        ) -> i32;
    }
    unsafe {
        let hdesk = GetThreadDesktop(GetCurrentThreadId());
        if hdesk.is_null() {
            return "Default".to_string();
        }
        let mut buf = [0u16; 256];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            hdesk,
            UOI_NAME,
            buf.as_mut_ptr(),
            (buf.len() * 2) as u32,
            &mut needed,
        );
        if ok == 0 {
            return "Default".to_string();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if name.is_empty() {
            "Default".to_string()
        } else {
            name
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn current_desktop_name() -> String {
    "Default".to_string()
}

pub(crate) fn is_interactive_desktop() -> bool {
    current_desktop_name().eq_ignore_ascii_case("Default")
}

#[cfg(target_os = "windows")]
pub(crate) fn is_pid_alive(pid: u32) -> bool {
    type Handle = *mut core::ffi::c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> Handle;
        fn GetExitCodeProcess(hProcess: Handle, lpExitCode: *mut u32) -> i32;
        fn CloseHandle(hObject: Handle) -> i32;
        fn GetLastError() -> u32;
    }
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let proc_dir = Path::new("/proc");
    if proc_dir.is_dir() {
        proc_dir.join(pid.to_string()).exists()
    } else {
        true
    }
}

fn loopback_http_json(port: u16, method: &str, path: &str, timeout: Duration) -> Option<(u16, Value)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = if method == "GET" {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    };
    stream.write_all(req.as_bytes()).ok()?;
    let _ = stream.flush();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let head_end = find_header_end(&raw)?;
    let head_str = std::str::from_utf8(&raw[..head_end]).ok()?;
    let status = head_str
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    let body = serde_json::from_slice::<Value>(&raw[head_end + 4..]).unwrap_or(Value::Null);
    Some((status, body))
}

fn read_port_from_bridge_json(path: &Path) -> Option<u16> {
    let raw = std::fs::read(path).ok()?;
    let val: Value = serde_json::from_slice(&raw).ok()?;
    val.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0)
}

fn bridge_json_has_live_default_instance(app: &AppHandle) -> bool {
    let Ok(dir) = app.path().app_data_dir() else {
        return false;
    };
    let path = dir.join("bridge.json");
    let Some(port) = read_port_from_bridge_json(&path) else {
        return false;
    };
    matches!(
        loopback_http_json(port, "GET", "/health", Duration::from_millis(400)),
        Some((200, v)) if v.get("app").and_then(Value::as_str) == Some("Discratcher")
            && v.get("desktop").and_then(Value::as_str).is_some_and(|d| d.eq_ignore_ascii_case("Default"))
    )
}

pub(crate) fn coordinate_existing_instance(bridge_json_path: Option<&Path>) -> StartupAction {
    let my_desktop = current_desktop_name();
    let mut ports = Vec::with_capacity(2);
    if let Some(p) = bridge_json_path.and_then(read_port_from_bridge_json) {
        ports.push(p);
    }
    if !ports.contains(&DEFAULT_PORT) {
        ports.push(DEFAULT_PORT);
    }
    coordinate_existing_instance_with(&my_desktop, &ports)
}

pub(crate) fn coordinate_existing_instance_with(my_desktop: &str, candidate_ports: &[u16]) -> StartupAction {
    let interactive = my_desktop.eq_ignore_ascii_case("Default");
    let my_pid = std::process::id() as u64;
    let mut found: Option<(u16, Value)> = None;
    for &port in candidate_ports {
        if let Some((200, v)) = loopback_http_json(port, "GET", "/health", Duration::from_millis(400)) {
            if v.get("app").and_then(Value::as_str) == Some("Discratcher")
                && v.get("pid").and_then(Value::as_u64) != Some(my_pid)
            {
                found = Some((port, v));
                break;
            }
        }
    }

    let Some((port, health)) = found else {
        return if interactive {
            StartupAction::LaunchNormal
        } else {
            StartupAction::LaunchIsolatedFallback
        };
    };

    if !interactive {
        return StartupAction::LaunchIsolatedFallback;
    }

    let remote_desktop = health.get("desktop").and_then(Value::as_str).unwrap_or("");
    let remote_has_window = health.get("hasWindow").and_then(Value::as_bool).unwrap_or(false);
    if remote_desktop.eq_ignore_ascii_case(my_desktop) && remote_has_window {
        if let Some((200, v)) = loopback_http_json(port, "POST", "/window/focus", Duration::from_millis(800)) {
            if v.get("focused").and_then(Value::as_bool) == Some(true) {
                return StartupAction::ExitFocusedExisting;
            }
        }
        return StartupAction::LaunchIsolatedFallback;
    }

    if let Some((200, v)) = loopback_http_json(port, "POST", "/window/takeover", Duration::from_millis(800)) {
        if v.get("exiting").and_then(Value::as_bool) == Some(true) {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if TcpStream::connect_timeout(&addr, Duration::from_millis(80)).is_err() {
                    std::thread::sleep(Duration::from_millis(250));
                    return StartupAction::LaunchNormal;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    StartupAction::LaunchIsolatedFallback
}

pub(crate) fn cleanup_bridge_file_if_owner(app: &AppHandle) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let path = dir.join("bridge.json");
    let Ok(raw) = std::fs::read(&path) else {
        return;
    };
    let Ok(val) = serde_json::from_slice::<Value>(&raw) else {
        return;
    };
    if val.get("pid").and_then(Value::as_u64) == Some(std::process::id() as u64) {
        let _ = std::fs::remove_file(&path);
    }
}

fn write_bridge_file(app: &AppHandle, port: u16) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let payload = json!({
        "port": port,
        "pid": std::process::id(),
        "desktop": current_desktop_name(),
        "version": env!("CARGO_PKG_VERSION"),
        "mcpUrl": format!("http://127.0.0.1:{port}/mcp"),
    });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    crate::write_atomic(&dir.join("bridge.json"), &bytes)
}

fn focus_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

// ---------------------------------------------------------------------------
// Minimal Loopback HTTP/1.1 Server
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
enum HttpParseError {
    Empty,
    BadRequest(String),
    Forbidden(String),
    PayloadTooLarge(String),
    ReadFailed(String),
}

fn is_valid_host(host: Option<&str>, bound_port: u16) -> bool {
    let Some(raw) = host else {
        return true;
    };
    let h = raw.trim().to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    h == format!("127.0.0.1:{bound_port}")
        || h == format!("localhost:{bound_port}")
        || h == format!("[::1]:{bound_port}")
        || h == "127.0.0.1"
        || h == "localhost"
        || h == "[::1]"
}

fn read_http_request<R: Read>(reader: &mut R, bound_port: u16) -> Result<HttpRequest, HttpParseError> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end;

    loop {
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpParseError::BadRequest("HTTP headers too large".into()));
        }
        match reader.read(&mut chunk) {
            Ok(0) => {
                if buf.is_empty() {
                    return Err(HttpParseError::Empty);
                }
                return Err(HttpParseError::BadRequest("Incomplete HTTP headers".into()));
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(HttpParseError::ReadFailed(e.to_string())),
        }
    }

    let head_bytes = &buf[..header_end];
    let head_str = std::str::from_utf8(head_bytes)
        .map_err(|_| HttpParseError::BadRequest("Invalid UTF-8 in HTTP headers".into()))?;
    let mut lines = head_str.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| HttpParseError::BadRequest("Missing request line".into()))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| HttpParseError::BadRequest("Missing HTTP method".into()))?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| HttpParseError::BadRequest("Missing HTTP target".into()))?;
    let _version = parts
        .next()
        .ok_or_else(|| HttpParseError::BadRequest("Missing HTTP version".into()))?;

    let path = target.split('?').next().unwrap_or(target).to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, val)) = line.split_once(':') else {
            return Err(HttpParseError::BadRequest("Malformed HTTP header".into()));
        };
        headers.insert(name.trim().to_ascii_lowercase(), val.trim().to_string());
    }

    if !is_valid_host(headers.get("host").map(String::as_str), bound_port) {
        return Err(HttpParseError::Forbidden("Forbidden Host header".into()));
    }

    let trailing = buf[header_end + 4..].to_vec();
    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    let body = if is_chunked {
        read_chunked_body(reader, trailing)?
    } else if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .parse()
            .map_err(|_| HttpParseError::BadRequest("Invalid Content-Length".into()))?;
        if len > MAX_BODY_BYTES {
            return Err(HttpParseError::PayloadTooLarge(format!(
                "Content-Length {len} exceeds {MAX_BODY_BYTES} byte limit"
            )));
        }
        read_exact_body(reader, trailing, len)?
    } else {
        Vec::new()
    };

    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn read_exact_body<R: Read>(
    reader: &mut R,
    mut body: Vec<u8>,
    len: usize,
) -> Result<Vec<u8>, HttpParseError> {
    if body.len() >= len {
        body.truncate(len);
        return Ok(body);
    }
    let need = len - body.len();
    let start = body.len();
    body.resize(len, 0);
    reader
        .read_exact(&mut body[start..start + need])
        .map_err(|e| HttpParseError::ReadFailed(e.to_string()))?;
    Ok(body)
}

fn read_chunked_body<R: Read>(
    reader: &mut R,
    mut buf: Vec<u8>,
) -> Result<Vec<u8>, HttpParseError> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut tmp = [0u8; 4096];

    loop {
        let line_end = loop {
            if let Some(pos) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + pos;
            }
            let n = reader
                .read(&mut tmp)
                .map_err(|e| HttpParseError::ReadFailed(e.to_string()))?;
            if n == 0 {
                return Err(HttpParseError::BadRequest("Truncated chunked body".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > MAX_BODY_BYTES + MAX_HEADER_BYTES {
                return Err(HttpParseError::PayloadTooLarge("Chunked body too large".into()));
            }
        };

        let size_line = std::str::from_utf8(&buf[cursor..line_end])
            .map_err(|_| HttpParseError::BadRequest("Invalid chunk size".into()))?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| HttpParseError::BadRequest("Invalid hex chunk size".into()))?;
        cursor = line_end + 2;

        if chunk_len == 0 {
            break;
        }
        if out.len().saturating_add(chunk_len) > MAX_BODY_BYTES {
            return Err(HttpParseError::PayloadTooLarge(
                "Chunked body exceeds limit".into(),
            ));
        }
        while buf.len() < cursor + chunk_len + 2 {
            let n = reader
                .read(&mut tmp)
                .map_err(|e| HttpParseError::ReadFailed(e.to_string()))?;
            if n == 0 {
                return Err(HttpParseError::BadRequest("Truncated chunk payload".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        out.extend_from_slice(&buf[cursor..cursor + chunk_len]);
        cursor += chunk_len + 2;
    }

    Ok(out)
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Accept, Mcp-Session-Id\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

fn write_json(stream: &mut TcpStream, status: u16, reason: &str, value: &Value) {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    write_response(stream, status, reason, Some("application/json; charset=utf-8"), &body);
}

fn handle_connection(mut stream: TcpStream, app: &AppHandle, bound_port: u16) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let req = match read_http_request(&mut stream, bound_port) {
        Ok(r) => r,
        Err(HttpParseError::Empty) => return,
        Err(HttpParseError::Forbidden(msg)) => {
            write_json(&mut stream, 403, "Forbidden", &json!({ "ok": false, "error": msg }));
            return;
        }
        Err(HttpParseError::PayloadTooLarge(msg)) => {
            write_json(
                &mut stream,
                413,
                "Payload Too Large",
                &json!({ "ok": false, "error": msg }),
            );
            return;
        }
        Err(HttpParseError::BadRequest(msg)) => {
            write_json(&mut stream, 400, "Bad Request", &json!({ "ok": false, "error": msg }));
            return;
        }
        Err(HttpParseError::ReadFailed(_)) => return,
    };

    if req.method == "OPTIONS" {
        write_response(&mut stream, 204, "No Content", None, &[]);
        return;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => {
            let studio = app.state::<crate::Studio>();
            let has_scene = studio.live_scene.lock().unwrap().is_some();
            let options = studio.live_options.lock().unwrap().clone();
            let linked_keys = studio.bridge().linked_keys();
            let has_window = app.get_webview_window("main").is_some();
            let busy = studio.is_holding()
                || studio
                    .bridge()
                    .burn_job
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|j| j.running);
            write_json(
                &mut stream,
                200,
                "OK",
                &json!({
                    "ok": true,
                    "app": "Discratcher",
                    "version": env!("CARGO_PKG_VERSION"),
                    "pid": std::process::id(),
                    "desktop": current_desktop_name(),
                    "hasWindow": has_window,
                    "busy": busy,
                    "port": bound_port,
                    "mcpUrl": format!("http://127.0.0.1:{bound_port}/mcp"),
                    "hasScene": has_scene,
                    "options": options,
                    "linkedKeys": linked_keys,
                }),
            );
        }
        ("POST", "/window/focus") => {
            focus_main_window(app);
            write_json(
                &mut stream,
                200,
                "OK",
                &json!({
                    "ok": true,
                    "focused": app.get_webview_window("main").is_some(),
                    "desktop": current_desktop_name(),
                }),
            );
        }
        ("POST", "/window/takeover") => {
            let studio = app.state::<crate::Studio>();
            let busy = studio.is_holding()
                || studio
                    .bridge()
                    .burn_job
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|j| j.running);
            let interactive = is_interactive_desktop();
            let has_window = app.get_webview_window("main").is_some();
            if busy || (interactive && has_window) {
                write_json(
                    &mut stream,
                    409,
                    "Conflict",
                    &json!({
                        "ok": false,
                        "busy": busy,
                        "interactive": interactive,
                        "hasWindow": has_window,
                        "error": "Cannot take over an active interactive or burning instance",
                    }),
                );
                return;
            }
            write_json(&mut stream, 200, "OK", &json!({ "ok": true, "exiting": true }));
            let app_clone = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                crate::force_quit_for_takeover(&app_clone);
            });
        }
        ("POST", "/import/model") => {
            let parsed: Result<ImportModelReq, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match execute_import_model(app, payload) {
                    Ok(res) => write_json(&mut stream, 200, "OK", &res),
                    Err(e) => write_json(&mut stream, 400, "Bad Request", &json!({ "ok": false, "error": e })),
                },
                Err(e) => write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({ "ok": false, "error": format!("Invalid JSON: {e}") }),
                ),
            }
        }
        ("POST", "/import/picture") => {
            let parsed: Result<ImportPictureReq, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match execute_import_picture(app, payload) {
                    Ok(res) => write_json(&mut stream, 200, "OK", &res),
                    Err(e) => write_json(&mut stream, 400, "Bad Request", &json!({ "ok": false, "error": e })),
                },
                Err(e) => write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({ "ok": false, "error": format!("Invalid JSON: {e}") }),
                ),
            }
        }
        ("POST", "/import/sequence") => {
            let parsed: Result<ImportSequenceReq, _> = serde_json::from_slice(&req.body);
            match parsed {
                Ok(payload) => match execute_import_sequence(app, payload) {
                    Ok(res) => write_json(&mut stream, 200, "OK", &res),
                    Err(e) => write_json(&mut stream, 400, "Bad Request", &json!({ "ok": false, "error": e })),
                },
                Err(e) => write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({ "ok": false, "error": format!("Invalid JSON: {e}") }),
                ),
            }
        }
        ("GET", "/mcp") => {
            write_json(
                &mut stream,
                200,
                "OK",
                &json!({
                    "name": "discratcher",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "transport": "streamable-http",
                }),
            );
        }
        ("POST", "/mcp") => {
            let resp = dispatch_mcp_bytes(&req.body, app);
            match resp {
                McpHttpOutcome::Accepted => {
                    write_response(&mut stream, 202, "Accepted", None, &[]);
                }
                McpHttpOutcome::Json(val) => {
                    write_json(&mut stream, 200, "OK", &val);
                }
            }
        }
        _ => {
            write_json(
                &mut stream,
                404,
                "Not Found",
                &json!({ "ok": false, "error": format!("Unknown endpoint {} {}", req.method, req.path) }),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// File Staging & Import Execution
// ---------------------------------------------------------------------------

fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "item".into()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn new_stage_dir(app: &AppHandle, label: &str) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = STAGE_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let safe = sanitize_name(label);
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("blender")
        .join(format!("{ts}_{seq}_{safe}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn collect_gltf_relative_parts(gltf_path: &Path) -> Result<Vec<PathBuf>, String> {
    let bytes = std::fs::read(gltf_path).map_err(|e| e.to_string())?;
    let json: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid glTF JSON: {e}"))?;
    let mut out = Vec::new();
    for key in ["buffers", "images"] {
        for entry in json.get(key).and_then(Value::as_array).into_iter().flatten() {
            let Some(uri) = entry.get("uri").and_then(Value::as_str) else {
                continue;
            };
            if uri.starts_with("data:") || uri.contains("://") {
                continue;
            }
            let rel = PathBuf::from(percent_decode(uri));
            if rel.components().all(|c| matches!(c, Component::Normal(_))) {
                out.push(rel);
            }
        }
    }
    Ok(out)
}

fn copy_relative_asset(src_root: &Path, dst_root: &Path, rel: &Path) -> Result<(), String> {
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Ok(());
    }
    let src = src_root.join(rel);
    if !src.is_file() {
        return Err(format!("Missing referenced glTF resource: {}", src.display()));
    }
    let dst = dst_root.join(rel);
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::copy(&src, &dst).map_err(|e| format!("Failed to copy {}: {e}", src.display()))?;
    Ok(())
}

fn copy_obj_sidecars(src_obj: &Path, dst_dir: &Path) {
    let Ok(text) = std::fs::read_to_string(src_obj) else {
        return;
    };
    let Some(src_dir) = src_obj.parent() else {
        return;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("mtllib ") {
            let rel = PathBuf::from(rest.trim());
            if rel.components().all(|c| matches!(c, Component::Normal(_))) {
                let mtl_src = src_dir.join(&rel);
                if mtl_src.is_file() {
                    let _ = copy_relative_asset(src_dir, dst_dir, &rel);
                    if let Ok(mtl_text) = std::fs::read_to_string(&mtl_src) {
                        let mtl_dir = mtl_src.parent().unwrap_or(src_dir);
                        let mtl_dst_dir = dst_dir.join(&rel).parent().map(Path::to_path_buf).unwrap_or_else(|| dst_dir.to_path_buf());
                        for mline in mtl_text.lines() {
                            let mt = mline.trim();
                            if let Some(tex) = mt.strip_prefix("map_Kd ") {
                                let tex_rel = PathBuf::from(tex.trim());
                                let _ = copy_relative_asset(mtl_dir, &mtl_dst_dir, &tex_rel);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn stage_model(app: &AppHandle, src_path: &str, name_hint: Option<&str>) -> Result<(String, Option<PathBuf>), String> {
    if src_path == model3d::BUILTIN_SAMPLE_PATH {
        model3d::load_mesh_or_builtin(src_path)?;
        return Ok((src_path.to_string(), None));
    }
    let src = Path::new(src_path);
    if !src.is_file() {
        return Err(format!("Model file not found: {src_path}"));
    }
    let file_name = src
        .file_name()
        .ok_or_else(|| "Invalid model file name".to_string())?;
    let stem = name_hint
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| src.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let stage_dir = new_stage_dir(app, &stem)?;
    let dst = stage_dir.join(file_name);
    std::fs::copy(src, &dst).map_err(|e| format!("Failed to stage model: {e}"))?;

    if src.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
        let src_dir = src.parent().unwrap_or_else(|| Path::new("."));
        for rel in collect_gltf_relative_parts(src)? {
            copy_relative_asset(src_dir, &stage_dir, &rel)?;
        }
    } else if src.extension().is_some_and(|e| e.eq_ignore_ascii_case("obj")) {
        copy_obj_sidecars(src, &stage_dir);
    }

    let staged_str = dst.to_string_lossy().into_owned();
    model3d::load_mesh_or_builtin(&staged_str)?;
    Ok((staged_str, Some(stage_dir)))
}

fn stage_picture(
    app: &AppHandle,
    src_path: &str,
    name_hint: Option<&str>,
) -> Result<(String, artwork::ArtworkAnalysis, PathBuf), String> {
    let src = Path::new(src_path);
    if !src.is_file() {
        return Err(format!("Picture file not found: {src_path}"));
    }
    let file_name = src
        .file_name()
        .ok_or_else(|| "Invalid picture file name".to_string())?;
    let stem = name_hint
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| src.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let stage_dir = new_stage_dir(app, &stem)?;
    let dst = stage_dir.join(file_name);
    std::fs::copy(src, &dst).map_err(|e| format!("Failed to stage picture: {e}"))?;
    let analysis = artwork::analyze(&dst)?;
    Ok((dst.to_string_lossy().into_owned(), analysis, stage_dir))
}

fn stage_sequence(
    app: &AppHandle,
    frames: &[String],
    name_hint: Option<&str>,
) -> Result<(Vec<String>, artwork::ArtworkAnalysis, PathBuf), String> {
    if frames.is_empty() {
        return Err("Sequence requires at least one frame".into());
    }
    let label = name_hint
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("sequence");
    let stage_dir = new_stage_dir(app, label)?;
    let mut staged = Vec::with_capacity(frames.len());

    for (idx, frame_path) in frames.iter().enumerate() {
        let src = Path::new(frame_path);
        if !src.is_file() {
            return Err(format!("Sequence frame not found: {frame_path}"));
        }
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .unwrap_or("png");
        let dst = stage_dir.join(format!("frame_{:04}.{ext}", idx + 1));
        std::fs::copy(src, &dst).map_err(|e| format!("Failed to stage frame: {e}"))?;
        staged.push(dst.to_string_lossy().into_owned());
    }

    let analysis = artwork::analyze(Path::new(&staged[0]))?;
    Ok((staged, analysis, stage_dir))
}

fn execute_import_model(app: &AppHandle, req: ImportModelReq) -> Result<Value, String> {
    let (staged_path, stage_dir) = stage_model(app, &req.path, req.name.as_deref())?;
    let live_update = req.live_update.unwrap_or(false);
    let focus = req.focus_window.unwrap_or(!live_update);
    if live_update {
        if let (Some(key), Some(dir)) = (req.source_key.as_deref().filter(|s| !s.is_empty()), stage_dir) {
            app.state::<crate::Studio>().bridge().record_live_stage(key, dir);
        }
    }
    let name = req.name.filter(|s| !s.trim().is_empty()).or_else(|| {
        Path::new(&staged_path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
    });

    let mut payload = json!({
        "kind": "model",
        "path": staged_path,
        "name": name,
        "colour": req.colour.unwrap_or(false),
        "mode": req.mode,
        "tiltDeg": req.tilt_deg,
        "motion": req.motion,
        "liveUpdate": live_update,
        "focusWindow": focus,
    });
    if let Some(ref key) = req.source_key {
        payload["sourceKey"] = json!(key);
    }
    if let Some(pos) = req.position_mm {
        payload["positionMm"] = json!(pos);
    }
    if let Some(rot) = req.rotation_deg {
        payload["rotationDeg"] = json!(rot);
    }
    if let Some(scale) = req.scale_mm {
        payload["scaleMm"] = json!(scale);
    }

    let _ = app.emit("blender://import", &payload);
    if focus {
        focus_main_window(app);
    }
    Ok(json!({ "ok": true, "path": staged_path, "sourceKey": req.source_key, "liveUpdate": live_update }))
}

fn execute_import_picture(app: &AppHandle, req: ImportPictureReq) -> Result<Value, String> {
    let (staged_path, analysis, stage_dir) = stage_picture(app, &req.path, req.name.as_deref())?;
    let live_update = req.live_update.unwrap_or(false);
    let focus = req.focus_window.unwrap_or(!live_update);
    if live_update {
        if let Some(key) = req.source_key.as_deref().filter(|s| !s.is_empty()) {
            app.state::<crate::Studio>().bridge().record_live_stage(key, stage_dir);
        }
    }
    let name = req.name.filter(|s| !s.trim().is_empty()).or_else(|| {
        Path::new(&staged_path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
    });

    let mut payload = json!({
        "kind": "picture",
        "path": staged_path,
        "name": name,
        "colour": req.colour.unwrap_or(false),
        "analysis": analysis,
        "liveUpdate": live_update,
        "focusWindow": focus,
    });
    if let Some(ref key) = req.source_key {
        payload["sourceKey"] = json!(key);
    }
    if let Some(exp) = req.exposure {
        payload["exposure"] = json!(exp);
    }
    if let Some(ref mpx) = req.multiplex {
        payload["multiplex"] = json!(mpx);
    }
    if let Some(sw) = req.strip_width_mm {
        payload["stripWidthMm"] = json!(sw);
    }
    if let Some(sup) = req.suppression {
        payload["suppression"] = json!(sup);
    }
    if let Some(ref solver) = req.colour_solver {
        payload["colourSolver"] = json!(solver);
    }
    if let Some(ref fill) = req.dead_zone_fill {
        payload["deadZoneFill"] = json!(fill);
    }

    let _ = app.emit("blender://import", &payload);
    if focus {
        focus_main_window(app);
    }
    Ok(json!({ "ok": true, "path": staged_path, "analysis": analysis, "sourceKey": req.source_key, "liveUpdate": live_update }))
}

fn execute_import_sequence(app: &AppHandle, req: ImportSequenceReq) -> Result<Value, String> {
    let frames = if !req.frames.is_empty() {
        req.frames
    } else if let Some(dir) = &req.dir {
        let found = list_sequence_dir(dir)?;
        if found.is_empty() {
            return Err(format!("No image frames found in directory: {dir}"));
        }
        found
    } else {
        return Err("Provide either 'frames' or 'dir'".into());
    };

    let (staged_frames, analysis, stage_dir) = stage_sequence(app, &frames, req.name.as_deref())?;
    let live_update = req.live_update.unwrap_or(false);
    let focus = req.focus_window.unwrap_or(!live_update);
    if live_update {
        if let Some(key) = req.source_key.as_deref().filter(|s| !s.is_empty()) {
            app.state::<crate::Studio>().bridge().record_live_stage(key, stage_dir);
        }
    }
    let first = staged_frames[0].clone();
    let name = req.name.filter(|s| !s.trim().is_empty()).or_else(|| {
        req.dir
            .as_deref()
            .and_then(|d| Path::new(d).file_name())
            .map(|s| s.to_string_lossy().into_owned())
    });

    let mut payload = json!({
        "kind": "sequence",
        "frames": staged_frames,
        "path": first,
        "name": name,
        "colour": req.colour.unwrap_or(false),
        "tiltDeg": req.tilt_deg.unwrap_or(8.0),
        "analysis": analysis,
        "liveUpdate": live_update,
        "focusWindow": focus,
    });
    if let Some(ref key) = req.source_key {
        payload["sourceKey"] = json!(key);
    }
    if let Some(exp) = req.exposure {
        payload["exposure"] = json!(exp);
    }
    if let Some(ref mpx) = req.multiplex {
        payload["multiplex"] = json!(mpx);
    }
    if let Some(sw) = req.strip_width_mm {
        payload["stripWidthMm"] = json!(sw);
    }
    if let Some(sup) = req.suppression {
        payload["suppression"] = json!(sup);
    }
    if let Some(spin) = req.spin {
        payload["spin"] = json!(spin);
    }
    if let Some(ref fill) = req.dead_zone_fill {
        payload["deadZoneFill"] = json!(fill);
    }

    let _ = app.emit("blender://import", &payload);
    if focus {
        focus_main_window(app);
    }
    Ok(json!({
        "ok": true,
        "frames": staged_frames,
        "path": first,
        "analysis": analysis,
        "sourceKey": req.source_key,
        "liveUpdate": live_update,
    }))
}

pub fn list_sequence_dir(dir: &str) -> Result<Vec<String>, String> {
    let p = Path::new(dir);
    if !p.is_dir() {
        return Err(format!("Not a directory: {dir}"));
    }
    let mut entries: Vec<(String, String)> = std::fs::read_dir(p)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let path = e.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "tif"
            ) {
                Some((name, path.to_string_lossy().into_owned()))
            } else {
                None
            }
        })
        .collect();

    entries.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    Ok(entries.into_iter().map(|(_, full)| full).collect())
}

// ---------------------------------------------------------------------------
// Blender Detection, Config, Add-on Install, Headless .blend Import
// ---------------------------------------------------------------------------

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("blender.json"))
}

fn read_blender_config(app: &AppHandle) -> BlenderConfig {
    let Ok(path) = config_path(app) else {
        return BlenderConfig::default();
    };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => BlenderConfig::default(),
    }
}

fn write_blender_config(app: &AppHandle, cfg: &BlenderConfig) -> Result<(), String> {
    let path = config_path(app)?;
    let bytes = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &bytes)
}

fn detect_blender_executable(app: &AppHandle) -> Option<PathBuf> {
    let cfg = read_blender_config(app);
    if let Some(saved) = cfg.blender_path {
        let p = PathBuf::from(saved);
        if p.is_file() {
            return Some(p);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let fixed = [
            r"D:\SteamLibrary\steamapps\common\Blender\blender.exe",
            r"C:\Program Files\Steam\steamapps\common\Blender\blender.exe",
        ];
        for cand in fixed {
            let p = PathBuf::from(cand);
            if p.is_file() {
                return Some(p);
            }
        }
        let mut bases = vec![
            PathBuf::from(r"C:\Program Files\Blender Foundation"),
            PathBuf::from(r"D:\Program Files\Blender Foundation"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let l = PathBuf::from(local).join("Programs");
            bases.push(l.join("Blender Foundation"));
            bases.push(l);
        }
        for base in bases {
            if let Ok(entries) = std::fs::read_dir(&base) {
                let mut dirs: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.to_ascii_lowercase().starts_with("blender"))
                    })
                    .collect();
                dirs.sort_by(|a, b| b.cmp(a));
                for d in dirs {
                    let exe = d.join("blender.exe");
                    if exe.is_file() {
                        return Some(exe);
                    }
                }
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let scoop = PathBuf::from(profile)
                .join("scoop")
                .join("apps")
                .join("blender")
                .join("current")
                .join("blender.exe");
            if scoop.is_file() {
                return Some(scoop);
            }
        }
        if let Some(p) = find_in_path("blender.exe") {
            return Some(p);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mac = PathBuf::from("/Applications/Blender.app/Contents/MacOS/Blender");
        if mac.is_file() {
            return Some(mac);
        }
        if let Ok(home) = std::env::var("HOME") {
            let user_mac = PathBuf::from(home)
                .join("Applications/Blender.app/Contents/MacOS/Blender");
            if user_mac.is_file() {
                return Some(user_mac);
            }
        }
        if let Some(p) = find_in_path("blender") {
            return Some(p);
        }
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(p) = find_in_path("blender") {
            return Some(p);
        }
        for fixed in ["/usr/bin/blender", "/usr/local/bin/blender", "/snap/bin/blender"] {
            let p = PathBuf::from(fixed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    None
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn fallback_addons_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let root = PathBuf::from(appdata).join("Blender Foundation").join("Blender");
            collect_versioned_addons_dirs(&root, &mut dirs);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let root = PathBuf::from(home).join("Library/Application Support/Blender");
            collect_versioned_addons_dirs(&root, &mut dirs);
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let root = PathBuf::from(home).join(".config/blender");
            collect_versioned_addons_dirs(&root, &mut dirs);
        }
    }
    dirs
}

fn collect_versioned_addons_dirs(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut versions: Vec<(String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            Some((name, e.path().join("scripts").join("addons")))
        })
        .collect();
    versions.sort_by(|a, b| natural_cmp(&b.0, &a.0));
    for (_, d) in versions {
        out.push(d);
    }
}

fn find_installed_addon_dir(app: &AppHandle, bridge: &BridgeState) -> Option<PathBuf> {
    if let Some(ov) = bridge.addon_dir_override.lock().unwrap().as_ref() {
        let d = PathBuf::from(ov);
        if d.join("discratcher_bridge").join("__init__.py").is_file() {
            return Some(d);
        }
    }
    let cfg = read_blender_config(app);
    if let Some(saved_dir) = cfg.addon_dir {
        let d = PathBuf::from(saved_dir);
        if d.join("discratcher_bridge").join("__init__.py").is_file() {
            return Some(d);
        }
    }
    for d in fallback_addons_dirs() {
        if d.join("discratcher_bridge").join("__init__.py").is_file() {
            return Some(d);
        }
    }
    None
}

pub fn get_status(app: &AppHandle) -> BlenderStatus {
    let state = app.state::<crate::Studio>();
    let bridge = state.bridge();
    let port = *bridge.port.lock().unwrap();
    let last_error = bridge.last_error.lock().unwrap().clone();
    let blender = detect_blender_executable(app);
    let addon_dir = find_installed_addon_dir(app, bridge);

    BlenderStatus {
        bridge_running: port.is_some(),
        port,
        bridge_url: port.map(|p| format!("http://127.0.0.1:{p}")),
        mcp_url: port.map(|p| format!("http://127.0.0.1:{p}/mcp")),
        last_error,
        blender_path: blender.as_ref().map(|p| p.to_string_lossy().into_owned()),
        blender_detected: blender.is_some(),
        addon_installed: addon_dir.is_some(),
        addon_dir: addon_dir.map(|p| p.to_string_lossy().into_owned()),
    }
}

pub fn set_blender_path(app: &AppHandle, path: String) -> Result<BlenderStatus, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Blender path cannot be empty".into());
    }
    let mut resolved = PathBuf::from(trimmed);
    #[cfg(target_os = "macos")]
    if resolved.is_dir() && resolved.extension().is_some_and(|e| e == "app") {
        let inner = resolved.join("Contents/MacOS/Blender");
        if inner.is_file() {
            resolved = inner;
        }
    }
    if !resolved.is_file() {
        return Err(format!("Blender executable not found: {}", resolved.display()));
    }
    let mut cfg = read_blender_config(app);
    cfg.blender_path = Some(resolved.to_string_lossy().into_owned());
    write_blender_config(app, &cfg)?;
    Ok(get_status(app))
}

pub fn launch_blender(app: &AppHandle) -> Result<(), String> {
    let exe = detect_blender_executable(app)
        .ok_or_else(|| "Blender executable not found. Please set the Blender path in Settings first.".to_string())?;
    let mut cmd = Command::new(&exe);
    if let Some(parent) = exe.parent() {
        cmd.current_dir(parent);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to launch {}: {e}", exe.display()))?;
    Ok(())
}

pub fn install_addon(app: &AppHandle) -> Result<BlenderStatus, String> {
    let state = app.state::<crate::Studio>();
    let bridge = state.bridge();
    let blender = detect_blender_executable(app)
        .ok_or_else(|| "Blender executable not found. Please set the Blender path first.".to_string())?;

    let addons_dir = if let Some(ov) = bridge.addon_dir_override.lock().unwrap().as_ref() {
        PathBuf::from(ov)
    } else {
        query_blender_addons_dir(&blender)
            .or_else(|| fallback_addons_dirs().into_iter().next())
            .ok_or_else(|| "Unable to determine Blender scripts/addons directory".to_string())?
    };

    let target_dir = addons_dir.join("discratcher_bridge");
    std::fs::create_dir_all(&target_dir).map_err(|e| format!("Failed to create add-on directory: {e}"))?;
    std::fs::write(target_dir.join("__init__.py"), ADDON_INIT_PY.as_bytes())
        .map_err(|e| format!("Failed to write add-on __init__.py: {e}"))?;

    let output = new_cmd(&blender)
        .arg("-b")
        .arg("--python-expr")
        .arg("import bpy; bpy.ops.preferences.addon_enable(module='discratcher_bridge'); bpy.ops.wm.save_userpref()")
        .output()
        .map_err(|e| format!("Failed to launch Blender to enable add-on: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "Blender failed to enable discratcher_bridge (exit {:?}): {} {}",
            output.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    let mut cfg = read_blender_config(app);
    cfg.addon_dir = Some(addons_dir.to_string_lossy().into_owned());
    write_blender_config(app, &cfg)?;

    Ok(get_status(app))
}

fn query_blender_addons_dir(blender: &Path) -> Option<PathBuf> {
    let out = new_cmd(blender)
        .arg("-b")
        .arg("--python-expr")
        .arg("import bpy; print('DISCRATCHER_ADDONS_DIR:' + bpy.utils.user_resource('SCRIPTS', path='addons'))")
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.trim().strip_prefix("DISCRATCHER_ADDONS_DIR:") {
            let p = rest.trim();
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    None
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn import_blend_file(app: &AppHandle, req: BlendImportReq) -> Result<Value, String> {
    let blend = Path::new(&req.blend_path);
    if !blend.is_file() {
        return Err(format!(".blend file not found: {}", req.blend_path));
    }
    let kind = req.kind.trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "model" | "picture" | "sequence") {
        return Err(format!("Invalid blend import kind: {}", req.kind));
    }
    let blender = detect_blender_executable(app)
        .ok_or_else(|| "Blender executable not found. Configure Blender in Settings first.".to_string())?;

    let stem = req
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            blend
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let out_dir = new_stage_dir(app, &stem)?;

    let cache_root = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("blender");
    std::fs::create_dir_all(&cache_root).map_err(|e| e.to_string())?;
    let seq = STAGE_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let script_path = cache_root.join(format!("discratcher_headless_{seq}.py"));
    std::fs::write(&script_path, HEADLESS_EXPORT_PY.as_bytes())
        .map_err(|e| format!("Failed to write temporary export script: {e}"))?;
    let _guard = TempFileGuard(script_path.clone());

    let mut cmd = new_cmd(&blender);
    cmd.arg("-b")
        .arg(blend)
        .arg("--python")
        .arg(&script_path)
        .arg("--")
        .arg("--kind")
        .arg(&kind)
        .arg("--out")
        .arg(&out_dir)
        .arg("--scope")
        .arg("VISIBLE");

    if let Some(frames) = req.frames {
        cmd.arg("--frames").arg(frames.to_string());
    }
    if let Some(size) = req.size {
        cmd.arg("--size").arg(size.to_string());
    }
    if let Some(colour) = req.colour {
        cmd.arg("--colour").arg(if colour { "1" } else { "0" });
    }
    if let Some(tilt) = req.tilt_deg {
        cmd.arg("--tilt").arg(tilt.to_string());
    }

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run Blender: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "Blender export failed (exit {:?}): {} {}",
            output.status.code(),
            stderr.trim(),
            stdout.lines().rev().take(6).collect::<Vec<_>>().join(" | ")
        ));
    }

    let result_line = stdout
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("DISCRATCHER_RESULT_JSON:"))
        .ok_or_else(|| {
            format!(
                "Blender finished without DISCRATCHER_RESULT_JSON output. stderr: {}",
                stderr.trim()
            )
        })?;

    let mut result: Value = serde_json::from_str(result_line)
        .map_err(|e| format!("Invalid DISCRATCHER_RESULT_JSON: {e}"))?;

    if let Some(name) = req.name.as_deref().filter(|s| !s.trim().is_empty()) {
        result["name"] = json!(name);
    } else if result.get("name").and_then(Value::as_str).map_or(true, |s| s.is_empty()) {
        result["name"] = json!(stem);
    }
    result["kind"] = json!(kind);
    if let Some(c) = req.colour {
        result["colour"] = json!(c);
    }
    if let Some(t) = req.tilt_deg {
        result["tiltDeg"] = json!(t);
    }

    match kind.as_str() {
        "model" => {
            let p = result
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing exported model path")?;
            model3d::load_mesh_or_builtin(p)?;
        }
        "picture" => {
            let p = result
                .get("path")
                .and_then(Value::as_str)
                .ok_or("Missing exported picture path")?;
            let analysis = artwork::analyze(Path::new(p))?;
            result["analysis"] = serde_json::to_value(&analysis).map_err(|e| e.to_string())?;
        }
        "sequence" => {
            let first = result
                .get("frames")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| result.get("path").and_then(Value::as_str).map(str::to_string))
                .ok_or("Missing exported sequence frames")?;
            let analysis = artwork::analyze(Path::new(&first))?;
            result["path"] = json!(first);
            result["analysis"] = serde_json::to_value(&analysis).map_err(|e| e.to_string())?;
        }
        _ => {}
    }

    let _ = app.emit("blender://import", &result);
    focus_main_window(app);

    if let Some(obj) = result.as_object_mut() {
        obj.insert("ok".into(), json!(true));
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// MCP Streamable HTTP (JSON-RPC 2.0)
// ---------------------------------------------------------------------------

enum McpHttpOutcome {
    Accepted,
    Json(Value),
}

enum McpToolOutput {
    Json(Value),
    Content(Vec<Value>),
}

trait McpExecutor {
    fn status_json(&self) -> Value;
    fn scene_json(&self) -> Value;
    fn presets_json(&self) -> Result<Value, String>;
    fn call_tool(&self, name: &str, args: Value) -> Result<McpToolOutput, String>;
}

struct AppMcpExecutor<'a> {
    app: &'a AppHandle,
}

impl<'a> McpExecutor for AppMcpExecutor<'a> {
    fn status_json(&self) -> Value {
        let status = get_status(self.app);
        let koikatsu = crate::koikatsu::get_status(self.app);
        let state = self.app.state::<crate::Studio>();
        let live_scene = state.live_scene.lock().unwrap().clone();
        let options = state.live_options.lock().unwrap().clone();
        let design_dir = state.live_design_dir.lock().unwrap().clone();
        let preset_id = state.live_preset_id.lock().unwrap().clone();
        let linked_keys = state.bridge().linked_keys();
        let counts = count_scene_items(live_scene.as_ref());

        json!({
            "bridge": status,
            "koikatsu": koikatsu,
            "hasScene": live_scene.is_some(),
            "designDir": design_dir,
            "activePresetId": preset_id,
            "options": options,
            "linkedKeys": linked_keys,
            "itemCounts": counts,
        })
    }

    fn scene_json(&self) -> Value {
        let state = self.app.state::<crate::Studio>();
        let live_scene = state.live_scene.lock().unwrap().clone();
        let options = state.live_options.lock().unwrap().clone();
        let design_dir = state.live_design_dir.lock().unwrap().clone();
        let preset_id = state.live_preset_id.lock().unwrap().clone();
        json!({
            "hasScene": live_scene.is_some(),
            "scene": live_scene,
            "options": options,
            "designDir": design_dir,
            "activePresetId": preset_id,
        })
    }

    fn presets_json(&self) -> Result<Value, String> {
        let presets = crate::user_presets(self.app)?;
        serde_json::to_value(presets).map_err(|e| e.to_string())
    }

    fn call_tool(&self, name: &str, args: Value) -> Result<McpToolOutput, String> {
        execute_mcp_tool(self.app, name, args)
    }
}

fn count_scene_items(scene: Option<&Value>) -> Value {
    let mut positions = 0usize;
    let mut models = 0usize;
    let mut pictures = 0usize;
    let mut sequences = 0usize;

    if let Some(pos_arr) = scene
        .and_then(|s| s.get("positions"))
        .and_then(Value::as_array)
    {
        positions = pos_arr.len();
        for pos in pos_arr {
            for item in pos.get("items").and_then(Value::as_array).into_iter().flatten() {
                match item.get("kind").and_then(Value::as_str) {
                    Some("picture") => pictures += 1,
                    Some("sequence") => sequences += 1,
                    _ => models += 1,
                }
            }
        }
    }

    json!({
        "positions": positions,
        "models": models,
        "pictures": pictures,
        "sequences": sequences,
    })
}

fn dispatch_mcp_bytes(body: &[u8], app: &AppHandle) -> McpHttpOutcome {
    let exec = AppMcpExecutor { app };
    dispatch_mcp_bytes_with(body, &exec)
}

fn dispatch_mcp_bytes_with<E: McpExecutor>(body: &[u8], exec: &E) -> McpHttpOutcome {
    let req: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => {
            return McpHttpOutcome::Json(jsonrpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {e}"),
            ));
        }
    };

    let Some(obj) = req.as_object() else {
        return McpHttpOutcome::Json(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    let method = match obj.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            let id = obj.get("id").cloned().unwrap_or(Value::Null);
            return McpHttpOutcome::Json(jsonrpc_error(id, -32600, "Invalid Request: missing method"));
        }
    };

    if method.starts_with("notifications/") || !obj.contains_key("id") {
        return McpHttpOutcome::Accepted;
    }

    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    let resp = match method {
        "initialize" => jsonrpc_ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {},
                    "resources": {},
                },
                "serverInfo": {
                    "name": "discratcher",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        ),
        "ping" => jsonrpc_ok(id, json!({})),
        "resources/list" => jsonrpc_ok(id, json!({ "resources": mcp_resources_list() })),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match uri {
                "discratcher://status" => {
                    let text = serde_json::to_string_pretty(&exec.status_json())
                        .unwrap_or_else(|_| "{}".into());
                    jsonrpc_ok(
                        id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": text,
                            }]
                        }),
                    )
                }
                "discratcher://scene" => {
                    let text = serde_json::to_string_pretty(&exec.scene_json())
                        .unwrap_or_else(|_| "{}".into());
                    jsonrpc_ok(
                        id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": text,
                            }]
                        }),
                    )
                }
                "discratcher://presets" => match exec.presets_json() {
                    Ok(v) => {
                        let text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "[]".into());
                        jsonrpc_ok(
                            id,
                            json!({
                                "contents": [{
                                    "uri": uri,
                                    "mimeType": "application/json",
                                    "text": text,
                                }]
                            }),
                        )
                    }
                    Err(e) => jsonrpc_error(id, -32603, &e),
                },
                "discratcher://parameters" => {
                    let text = serde_json::to_string_pretty(&parameters_guide_json())
                        .unwrap_or_else(|_| "{}".into());
                    jsonrpc_ok(
                        id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": text,
                            }]
                        }),
                    )
                }
                _ => jsonrpc_error(id, -32602, &format!("Unknown resource URI: {uri}")),
            }
        }
        "tools/list" => jsonrpc_ok(id, json!({ "tools": mcp_tools_list() })),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return McpHttpOutcome::Json(jsonrpc_error(
                    id,
                    -32602,
                    "Missing tool 'name' in tools/call",
                ));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !mcp_tools_list()
                .iter()
                .any(|t| t.get("name").and_then(Value::as_str) == Some(tool_name))
            {
                return McpHttpOutcome::Json(jsonrpc_error(
                    id,
                    -32602,
                    &format!("Unknown tool: {tool_name}"),
                ));
            }
            match exec.call_tool(tool_name, args) {
                Ok(McpToolOutput::Json(val)) => {
                    let text =
                        serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                    jsonrpc_ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "isError": false,
                        }),
                    )
                }
                Ok(McpToolOutput::Content(items)) => jsonrpc_ok(
                    id,
                    json!({
                        "content": items,
                        "isError": false,
                    }),
                ),
                Err(err) => jsonrpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": err }],
                        "isError": true,
                    }),
                ),
            }
        }
        other => jsonrpc_error(id, -32601, &format!("Method not found: {other}")),
    };

    McpHttpOutcome::Json(resp)
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

fn mcp_resources_list() -> Vec<Value> {
    vec![
        json!({
            "uri": "discratcher://status",
            "name": "Discratcher Bridge Status",
            "description": "Bridge server status, active design path, item counts, and Blender configuration.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "discratcher://scene",
            "name": "Live Holo Scene",
            "description": "Current HoloScene JSON from the open Discratcher Hologram Designer.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "discratcher://presets",
            "name": "Disc Geometry Presets",
            "description": "Calibrated DVD/CD geometry presets saved in Discratcher.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "discratcher://parameters",
            "name": "Discratcher Optical & Scene Parameters Guide",
            "description": "Structured reference of coordinate conventions, lamp presets, optical trade-offs, motion presets, crop modes, and burn safety parameters.",
            "mimeType": "application/json",
        }),
    ]
}

fn parameters_guide_json() -> Value {
    json!({
        "coordinateFrames": {
            "sceneSpace": "+x right, +y up (12 o'clock), +z toward viewer (origin at disc centre, mm); used by model positionMm and lampMm.",
            "discPictureSpace": "+x right, +y down, unit/diameter normalized (-0.5..0.5) for picture/sequence layer x/y and crop coordinates.",
            "sweetSpots3D": "12 o'clock [0, +r_mid, z] and 6 o'clock [0, -r_mid, z] have horizontal concentric tracks matching horizontal head sway. 3 and 9 o'clock [±r_mid, 0, z] are parallax dead zones.",
        },
        "lampPresets": {
            "held": [150.0, 0.0, 400.0],
            "far": [0.0, 150.0, 400.0],
            "farRight": [106.1, 106.1, 400.0],
            "flash": [0.0, 70.0, 300.0],
            "flashDistanceMm": 300.0,
            "flashEyeOffsetMm": [0.0, 70.0],
            "limits": { "maxRadiusMm": 400.0, "minUpMm": 100.0, "maxUpMm": 800.0 },
        },
        "discSizes": {
            "12": { "physicalOuterMm": 60.0, "defaultInnerMm": 24.173, "defaultOuterMm": 57.879, "recommendedScaleMm": 24.0 },
            "8": { "physicalOuterMm": 40.0, "defaultInnerMm": 24.173, "defaultOuterMm": 38.05, "recommendedScaleMm": 12.0 },
        },
        "globalOptions": {
            "distanceMm": { "default": 350.0, "range": [150.0, 1000.0] },
            "eyeOffsetMm": { "default": [0.0, 0.0], "note": "Viewer eye XY offset (mm); e.g. [0, 70] for phone flash co-located above camera lens." },
            "fiducial": { "default": false, "note": "Optional outer-rim triangular arrow pointing toward the lamp azimuth (recommended true for overhead/flash viewing)." },
            "chromaWeight": { "default": 1.0, "range": [0.0, 6.0], "note": "0 = brightness only; higher holds grey/white neutral at the cost of peak luminance." },
            "exposure": { "default": 0.6, "range": [0.1, 2.0], "note": "Target brightness scale; 0.55..0.85 for 3D models, 0.6..1.0 for colour pictures." },
        },
        "itemModes": {
            "real": { "description": "Horizontal head-sway parallax 3D view.", "parallaxRange": [0.2, 5.0] },
            "transform": { "description": "Disc roll animation driven by item.motion.", "tiltDegRange": [1.0, 30.0], "defaultTiltDeg": 3.5 },
            "inkStyle": { "lines": [0.0, 1.5], "shading": [0.0, 1.5], "texture": [0.0, 1.5] },
            "motionPresets": ["none", "spinY", "tiltX", "slideX", "grow", "custom"],
            "motionVars": { "spinY": ["angle"], "tiltX": ["angle"], "slideX": ["distance"], "grow": ["start"] },
            "colourSolver": { "values": ["enhanced", "original"], "default": "enhanced", "note": "Single-frame colour picture solver: enhanced (LFC + pitch robustness + configurable dead-zone handling) vs upstream original." },
            "sequenceSpin": { "type": "boolean", "default": false, "note": "Solve each animation cell at spin_angle(x, y, spin_look(lamp)) for 360-degree dead-zone-free playback across angle, hogelGrid, and radialStrips." },
            "deadZoneFill": { "values": ["background", "spinFill"], "default": "background", "note": "Fixed-angle dead-zone handling: background feathers to dark motif; spinFill re-solves dead-zone cells at spin_angle." },
        },
        "crops": {
            "sector": ["deg (5..180)", "side (up|down|both)", "offsetDeg (-180..180)"],
            "circle": ["x (-0.5..0.5)", "y (-0.5..0.5)", "size (0.05..2.0)", "stretchX", "stretchY", "rotationDeg"],
            "polygon": ["sides (3..12)", "x", "y", "size", "stretchX", "stretchY", "rotationDeg"],
            "mask": ["path", "channel (luma|alpha)", "x", "y", "size", "stretchX", "stretchY", "rotationDeg"],
        },
        "burnSafety": {
            "servoSafeDither": { "default": true, "note": "Recommended for real optical drives so dark backgrounds keep servo tracking stable." },
            "maxDarkDutyCycle": { "default": 0.65, "range": [0.5, 0.85] },
        },
    })
}

fn mcp_tools_list() -> Vec<Value> {
    vec![
        json!({
            "name": "discratcher_status",
            "description": "Get Discratcher bridge status, active design directory, active preset ID, live UI options, linked live-sync keys, item counts, Blender path, and add-on status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_get_scene",
            "description": "Get the live HoloScene JSON and UI options from the open designer, or open and inspect a saved designDir.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "designDir": { "type": "string", "description": "Optional path to a saved Discratcher design folder or design.json." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_optical_advisor",
            "description": "Compute physics-based optimal hologram parameters (lamp, distance, chromaWeight, exposure, parallax/tilt, placement, scale, multi-view sector crops, burn safety) from high-level user goals and diagnose optical pitfalls in the live or saved scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "goal": {
                        "type": "string",
                        "enum": ["3d_parallax", "colour_3d", "tilt_animation", "colour_picture", "mono_picture", "multi_view_turntable", "mini_disc", "maximum_brightness", "maximum_sharpness", "balanced"],
                        "description": "High-level hologram goal derived from what the user asked for."
                    },
                    "lampMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "distanceMm": { "type": "number", "minimum": 120, "maximum": 1200 },
                    "discSizeCm": { "type": "number", "enum": [12, 8] },
                    "presetId": { "type": "string", "description": "Optional calibration preset ID (falls back to active preset or reference DVD)." },
                    "designDir": { "type": "string", "description": "Optional saved design directory to audit instead of live scene." },
                    "viewCount": { "type": "integer", "minimum": 1, "maximum": 8, "description": "Number of independent viewing positions for multi-view planning." },
                    "frameCount": { "type": "integer", "minimum": 2, "maximum": 40, "description": "Number of animation frames when planning tilt_animation." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_render_preview",
            "description": "Solve the active (or saved) scene with disc-core's physical diffraction solver and render a simulated disc preview PNG from the requested viewing angle, returning luminance diagnostics and (by default) an MCP image content block.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "turnDeg": { "type": "number", "description": "Disc rotation clockwise in degrees (default 0)." },
                    "tiltDeg": { "type": "number", "description": "Disc roll tilt in degrees (default 0)." },
                    "headXMm": { "type": "number", "description": "Horizontal head offset in mm along [-80, 80] (default 0)." },
                    "size": { "type": "integer", "minimum": 64, "maximum": 1024, "description": "Square output image edge in pixels (default 384)." },
                    "grid": { "type": "integer", "minimum": 64, "maximum": 512, "description": "Solver cell grid resolution (default 256)." },
                    "groove": { "type": "number", "minimum": 0, "maximum": 1, "description": "Background groove rainbow intensity 0..1 (default 0.35)." },
                    "chromaWeight": { "type": "number" },
                    "exposure": { "type": "number" },
                    "presetId": { "type": "string" },
                    "designDir": { "type": "string" },
                    "outputPngPath": { "type": "string", "description": "Optional path to also write the rendered PNG to disk." },
                    "returnImage": { "type": "boolean", "description": "Include base64 image block in MCP response (default true)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_new_design",
            "description": "Create a new empty hologram design in the Discratcher UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "discSizeCm": { "type": "number", "enum": [12, 8], "description": "Disc diameter in cm (12 or 8)." },
                    "name": { "type": "string", "description": "Optional design description/name." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_set_params",
            "description": "Atomically configure global Discratcher scene & UI parameters: lighting preset/coordinates, viewing distance, chromaWeight, exposure, discSizeCm, description, calibration presetId, burnSafety, dataArea, and preview tab/tilt/turn.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lampPreset": { "type": "string", "enum": ["held", "far", "farRight", "flash"] },
                    "lampMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "distanceMm": { "type": "number", "minimum": 120, "maximum": 1200 },
                    "eyeOffsetMm": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "fiducial": { "type": "boolean" },
                    "chromaWeight": { "type": "number", "minimum": 0, "maximum": 10 },
                    "exposure": { "type": "number", "minimum": 0.05, "maximum": 3 },
                    "discSizeCm": { "type": "number", "enum": [12, 8] },
                    "description": { "type": "string" },
                    "presetId": { "type": "string" },
                    "burnSafety": {
                        "type": "object",
                        "properties": {
                            "servoSafeDither": { "type": "boolean" },
                            "maxDarkDutyCycle": { "type": "number", "minimum": 0.5, "maximum": 0.85 }
                        },
                        "additionalProperties": false
                    },
                    "dataArea": {
                        "type": "object",
                        "properties": {
                            "sources": { "type": "array", "items": { "type": "string" } },
                            "outerMm": { "type": ["number", "null"] }
                        },
                        "additionalProperties": false
                    },
                    "previewTab": { "type": "string", "enum": ["scene", "preview"] },
                    "previewT": { "type": "number", "minimum": 0, "maximum": 1 },
                    "lookTurn": { "type": "number", "minimum": -180, "maximum": 180 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_manage_position",
            "description": "Create, update, remove, select, reorder, or duplicate viewing positions (turntable angles) in the live hologram scene.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update", "remove", "select", "reorder", "duplicate"] },
                    "id": { "type": "string", "description": "Target position ID (defaults to active position for update/select/duplicate)." },
                    "name": { "type": "string" },
                    "phiDeg": { "type": "number" },
                    "neutral": { "type": ["number", "null"], "description": "Neutral colour holding strength, or null to inherit mode default." },
                    "spin": { "type": "boolean" },
                    "index": { "type": "integer", "minimum": 0 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_manage_crop",
            "description": "Add, update, remove, clear, or reorder sector/circle/polygon/mask crop shapes on a viewing position.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["add", "update", "remove", "clear", "reorder"] },
                    "positionId": { "type": "string", "description": "Target position ID (defaults to currently active position)." },
                    "cropId": { "type": "string" },
                    "kind": { "type": "string", "enum": ["sector", "circle", "polygon", "mask"] },
                    "mode": { "type": "string", "enum": ["add", "subtract"] },
                    "name": { "type": "string" },
                    "visible": { "type": "boolean" },
                    "deg": { "type": "number", "minimum": 5, "maximum": 180 },
                    "side": { "type": "string", "enum": ["up", "down", "both"] },
                    "offsetDeg": { "type": "number", "minimum": -180, "maximum": 180 },
                    "sides": { "type": "integer", "minimum": 3, "maximum": 12 },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "size": { "type": "number" },
                    "stretchX": { "type": "number" },
                    "stretchY": { "type": "number" },
                    "rotationDeg": { "type": "number" },
                    "path": { "type": "string", "description": "Image path when kind='mask'." },
                    "channel": { "type": "string", "enum": ["luma", "alpha"] },
                    "index": { "type": "integer", "minimum": 0 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_import_model",
            "description": "Stage and import a 3D model (.obj, .gltf, .glb, or builtin:star) into the Discratcher hologram designer.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string", "description": "Path to .obj, .gltf, .glb, or 'builtin:star'." },
                    "name": { "type": "string" },
                    "colour": { "type": "boolean", "description": "Enable colour diffraction textures/vertex colors." },
                    "mode": { "type": "string", "enum": ["real", "transform"] },
                    "positionMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotationDeg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scaleMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "tiltDeg": { "type": "number" },
                    "sourceKey": { "type": "string", "description": "Optional live-link key to update an existing linked item in place." },
                    "liveUpdate": { "type": "boolean" },
                    "focusWindow": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_import_picture",
            "description": "Stage and import a flat image (PNG, JPG, WebP, BMP, TIFF) into the Discratcher hologram designer.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "name": { "type": "string" },
                    "colour": { "type": "boolean" },
                    "exposure": { "type": "number" },
                    "colourSolver": { "type": "string", "enum": ["enhanced", "original"], "description": "Colour solver backend: enhanced (LFC + dead-zone handling) or original (upstream Discratcher)." },
                    "deadZoneFill": { "type": "string", "enum": ["background", "spinFill"], "description": "Fixed-angle dead-zone handling for enhanced solver: background or spinFill." },
                    "sourceKey": { "type": "string" },
                    "liveUpdate": { "type": "boolean" },
                    "focusWindow": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_import_sequence",
            "description": "Stage and import an animation frame sequence (from explicit frames array or directory sorted naturally) into the Discratcher hologram designer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "frames": { "type": "array", "items": { "type": "string" }, "description": "Ordered list of image frame paths." },
                    "dir": { "type": "string", "description": "Directory containing image frames (sorted naturally: frame_2.png < frame_10.png)." },
                    "name": { "type": "string" },
                    "colour": { "type": "boolean" },
                    "tiltDeg": { "type": "number" },
                    "exposure": { "type": "number" },
                    "multiplex": { "type": "string", "enum": ["angle", "radialStrips", "hogelGrid", "sectors"], "description": "Sequence multiplexing mode: angle (carrier multiplexing) or H1-H2 spatial modes (radialStrips, hogelGrid, sectors)." },
                    "stripWidthMm": { "type": "number", "minimum": 0.25, "maximum": 4.0, "description": "Radial strip width or hogel pitch in mm for spatial sequence modes." },
                    "suppression": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Off-angle dark suppression weight for radialStrips / hogelGrid modes." },
                    "spin": { "type": "boolean", "description": "Solve every cell at spin_angle(x, y, spin_look(lamp)) for full 360-degree dead-zone-free playback." },
                    "deadZoneFill": { "type": "string", "enum": ["background", "spinFill"], "description": "Fixed-angle dead-zone handling when spin is false: background or spinFill." },
                    "sourceKey": { "type": "string" },
                    "liveUpdate": { "type": "boolean" },
                    "focusWindow": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_update_item",
            "description": "Patch any properties of an existing item (3D model, picture, or sequence) in the live hologram scene, including transform, ink style, motion preset/variables, layer tone/crops, and target position.",
            "inputSchema": {
                "type": "object",
                "required": ["id", "patch"],
                "properties": {
                    "id": { "type": "string" },
                    "patch": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "visible": { "type": "boolean" },
                            "positionId": { "type": "string", "description": "Optional target position ID to move the item into." },
                            "index": { "type": "integer", "minimum": 0 },
                            "positionMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "rotationDeg": {
                                "oneOf": [
                                    { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                    { "type": "number" }
                                ]
                            },
                            "scaleMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "mode": { "type": "string", "enum": ["real", "transform"] },
                            "parallax": { "type": "number", "minimum": 0.1, "maximum": 10 },
                            "tiltDeg": { "type": "number", "minimum": 0, "maximum": 30 },
                            "colour": { "type": "boolean" },
                            "exposure": { "type": "number", "minimum": 0.05, "maximum": 3 },
                            "multiplex": { "type": "string", "enum": ["angle", "radialStrips", "hogelGrid", "sectors"] },
                            "stripWidthMm": { "type": "number", "minimum": 0.25, "maximum": 4.0 },
                            "suppression": { "type": "number", "minimum": 0.0, "maximum": 3.0 },
                            "colourSolver": { "type": "string", "enum": ["enhanced", "original"] },
                            "spin": { "type": "boolean" },
                            "deadZoneFill": { "type": "string", "enum": ["background", "spinFill"] },
                            "style": {
                                "type": "object",
                                "properties": {
                                    "lines": { "type": "number" },
                                    "shading": { "type": "number" },
                                    "texture": { "type": "number" }
                                },
                                "additionalProperties": false
                            },
                            "motion": {
                                "type": "object",
                                "description": "Set motion preset ('none','spinY','tiltX','slideX','grow','custom') with shorthand angle/distance/start or explicit vars/matrix/samples.",
                                "properties": {
                                    "preset": { "type": "string", "enum": ["none", "spinY", "tiltX", "slideX", "grow", "custom"] },
                                    "angle": { "type": "number" },
                                    "distance": { "type": "number" },
                                    "start": { "type": "number" },
                                    "vars": { "type": "array", "items": { "type": "object" } },
                                    "matrix": { "type": "array", "items": { "type": "string" }, "minItems": 16, "maxItems": 16 },
                                    "samples": { "type": "array" }
                                }
                            },
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "size": { "type": "number" },
                            "stretchX": { "type": "number" },
                            "stretchY": { "type": "number" },
                            "brightness": { "type": "number" },
                            "contrast": { "type": "number" },
                            "invert": { "type": "boolean" },
                            "pixelated": { "type": "boolean" },
                            "repeat": { "type": "boolean" },
                            "repeatDensity": { "type": "number" },
                            "repeatAngle": { "type": "number" },
                            "repeatStagger": { "type": "number" },
                            "ring": { "type": "boolean" }
                        }
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_reorder_item",
            "description": "Reorder an item within its viewing position (layer priority: top-first wins shared cells) or move it into another viewing position.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" },
                    "positionId": { "type": "string" },
                    "index": { "type": "integer", "minimum": 0 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_remove_item",
            "description": "Remove an item by ID from the live hologram scene.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_set_lighting",
            "description": "Update lamp position, viewing distance, chromaWeight, or exposure in the live hologram scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lampMm": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "distanceMm": { "type": "number" },
                    "eyeOffsetMm": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "fiducial": { "type": "boolean" },
                    "chromaWeight": { "type": "number" },
                    "exposure": { "type": "number" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_save_design",
            "description": "Save the active Discratcher hologram design (or Save As to a target directory).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Optional destination design folder path for Save As." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_open_design",
            "description": "Open a saved Discratcher hologram design folder or design.json in the UI.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string", "description": "Path to saved design folder or design.json." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_list_presets",
            "description": "List calibrated disc geometry presets saved in Discratcher.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_list_drives",
            "description": "Probe and list connected optical drives and inserted disc media status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_export_iso",
            "description": "Solve the live hologram scene (or saved designDir) against a DVD calibration preset and write a ready-to-burn ISO file (does not burn an optical disc).",
            "inputSchema": {
                "type": "object",
                "required": ["outputIsoPath"],
                "properties": {
                    "outputIsoPath": { "type": "string", "description": "Destination .iso file path." },
                    "designDir": { "type": "string", "description": "Optional saved design folder; defaults to the live scene." },
                    "presetId": { "type": "string", "description": "Optional calibration preset ID; defaults to active preset or first DVD preset." },
                    "chromaWeight": { "type": "number" },
                    "exposure": { "type": "number" },
                    "grid": { "type": "integer", "minimum": 64, "maximum": 1024 },
                    "servoSafeDither": { "type": "boolean" },
                    "maxDarkDutyCycle": { "type": "number", "minimum": 0.5, "maximum": 0.85 },
                    "discSectors": { "type": "integer", "minimum": 1, "description": "Optional disc sector count read from the inserted media." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_burn_status",
            "description": "Poll the current status and live progress of an asynchronous MCP burn job started with discratcher_burn_design.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_burn_design",
            "description": "Solve a hologram scene against a DVD calibration preset, compose an ISO image, and burn it to an inserted blank or erasable DVD asynchronously. Requires confirmWrite: true.",
            "inputSchema": {
                "type": "object",
                "required": ["confirmWrite"],
                "properties": {
                    "confirmWrite": { "type": "boolean", "description": "Must be true to authorize writing to a physical optical disc." },
                    "designDir": { "type": "string", "description": "Optional saved design folder; defaults to the live scene." },
                    "presetId": { "type": "string", "description": "Optional DVD calibration preset ID; defaults to live preset or best matching disc MID preset." },
                    "driveId": { "type": "string", "description": "Optional optical drive ID; defaults to the first drive holding a blank or erasable disc." },
                    "speed": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Write speed multiple (default 4)." },
                    "verify": { "type": "boolean", "description": "Verify written sectors after burning (default false)." },
                    "performOpc": { "type": "boolean", "description": "Run Optimum Power Calibration (OPC) before writing (default true)." },
                    "writeMode": { "type": "string", "enum": ["incremental", "dao"], "description": "DVD-R write mode on Windows: dao (default, Disc-at-Once, recommended) or incremental (experimental, defers Lead-In until finalization; some USB drives stall at 0%)." },
                    "burnEngine": { "type": "string", "enum": ["growisofs", "native", "imapi"], "description": "Windows burn backend: growisofs (default, dvd+rw-tools), native (built-in SCSI SPTD), or imapi (Windows IMAPI2)." },
                    "autoCleanIso": { "type": "boolean", "description": "Delete temporary ISO file when finished or failed (default true)." },
                    "chromaWeight": { "type": "number" },
                    "exposure": { "type": "number" },
                    "grid": { "type": "integer", "minimum": 64, "maximum": 1024 },
                    "servoSafeDither": { "type": "boolean" },
                    "maxDarkDutyCycle": { "type": "number", "minimum": 0.5, "maximum": 0.85 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_debug_simulate_burn",
            "description": "Temporary non-destructive DVD-R Test Write (dummy simulation) diagnostic tool. Hardcodes testWrite=true (laser below dye threshold, skips OPC/verify by default, auto-reloads tray afterward to clear simulated RAM track state) and captures wire-level SCSI CDB traces without consuming the blank disc.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "driveId": { "type": "string", "description": "Optional optical drive ID; defaults to the first drive holding a blank DVD-R." },
                    "isoPath": { "type": "string", "description": "Optional ISO image path; defaults to existing %LOCALAPPDATA%\\dev.popcornboom.discratcher\\burn\\holo.iso." },
                    "burnEngine": { "type": "string", "enum": ["native", "growisofs"], "description": "Simulation backend: native (default, built-in 64KB SCSI SPTD) or growisofs (32KB dvd+rw-tools -dummy)." },
                    "speed": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Simulated write speed multiple (default 8)." },
                    "writeMode": { "type": "string", "enum": ["dao"], "description": "DVD-R Test Write mode (MMC-5 §4.3.4.3 supports DAO only; default dao)." },
                    "maxSectors": { "type": "integer", "minimum": 16, "description": "Optional sector cap (e.g. 100000 for ~1-minute simulation past LBA 66,784 & 83,808; omit to simulate full ISO)." },
                    "fullCdbTrace": { "type": "boolean", "description": "Write full wire-level SCSI CDB trace to last-burn-cdb-trace.jsonl / [SETUP] logs (default true)." },
                    "forceOpcInTestWrite": { "type": "boolean", "description": "Force physical SEND OPC (0x54) before Test Write (default false to preserve finite blank-disc PCA slots)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "discratcher_get_burn_trace",
            "description": "Read captured burn diagnostic logs (last-burn-cdb-trace.jsonl, last-burn-scsi.log, last-burn-growisofs.log) and current burn/simulation status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tailLines": { "type": "integer", "minimum": 1, "maximum": 5000, "description": "Maximum trailing lines per log file (default 200)." },
                    "file": { "type": "string", "enum": ["all", "cdb", "scsi", "growisofs"], "description": "Which diagnostic log to inspect (default all)." }
                },
                "additionalProperties": false
            }
        }),
    ]
}

fn execute_mcp_tool(app: &AppHandle, name: &str, args: Value) -> Result<McpToolOutput, String> {
    match name {
        "discratcher_status" => Ok(McpToolOutput::Json(AppMcpExecutor { app }.status_json())),
        "discratcher_get_scene" => {
            if let Some(dir) = args.get("designDir").and_then(Value::as_str) {
                let (scene, resolved) = project::open(Path::new(dir))?;
                Ok(McpToolOutput::Json(json!({
                    "hasScene": true,
                    "scene": scene,
                    "designDir": resolved.map(|p| p.to_string_lossy().into_owned()),
                })))
            } else {
                Ok(McpToolOutput::Json(AppMcpExecutor { app }.scene_json()))
            }
        }
        "discratcher_optical_advisor" => execute_optical_advisor(app, args).map(McpToolOutput::Json),
        "discratcher_render_preview" => execute_render_preview(app, args),
        "discratcher_new_design" => {
            let mut cmd = json!({ "op": "new_design" });
            if let Some(cm) = args.get("discSizeCm").and_then(Value::as_f64) {
                cmd["discSizeCm"] = json!(cm);
            }
            if let Some(n) = args.get("name").and_then(Value::as_str) {
                cmd["name"] = json!(n);
            }
            emit_scene_command(app, cmd, true)
        }
        "discratcher_set_params" => execute_set_params(app, args).map(McpToolOutput::Json),
        "discratcher_manage_position" => execute_manage_position(app, args).map(McpToolOutput::Json),
        "discratcher_manage_crop" => execute_manage_crop(app, args).map(McpToolOutput::Json),
        "discratcher_import_model" => {
            let req: ImportModelReq =
                serde_json::from_value(args).map_err(|e| format!("Invalid arguments: {e}"))?;
            execute_import_model(app, req).map(McpToolOutput::Json)
        }
        "discratcher_import_picture" => {
            let req: ImportPictureReq =
                serde_json::from_value(args).map_err(|e| format!("Invalid arguments: {e}"))?;
            execute_import_picture(app, req).map(McpToolOutput::Json)
        }
        "discratcher_import_sequence" => {
            let req: ImportSequenceReq =
                serde_json::from_value(args).map_err(|e| format!("Invalid arguments: {e}"))?;
            execute_import_sequence(app, req).map(McpToolOutput::Json)
        }
        "discratcher_update_item" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Missing required 'id'")?;
            let patch = args.get("patch").cloned().ok_or("Missing required 'patch'")?;
            emit_scene_command(app, json!({ "op": "update_item", "id": id, "patch": patch }), false)
        }
        "discratcher_reorder_item" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Missing required 'id'")?;
            let mut cmd = json!({ "op": "reorder_item", "id": id });
            if let Some(pid) = args.get("positionId").and_then(Value::as_str) {
                cmd["positionId"] = json!(pid);
            }
            if let Some(idx) = args.get("index").and_then(Value::as_u64) {
                cmd["index"] = json!(idx);
            }
            emit_scene_command(app, cmd, false)
        }
        "discratcher_remove_item" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Missing required 'id'")?;
            emit_scene_command(app, json!({ "op": "remove_item", "id": id }), false)
        }
        "discratcher_set_lighting" => {
            let mut cmd = json!({ "op": "set_lighting" });
            for key in ["lampMm", "distanceMm", "eyeOffsetMm", "fiducial", "chromaWeight", "exposure"] {
                if let Some(v) = args.get(key) {
                    cmd[key] = v.clone();
                }
            }
            emit_scene_command(app, cmd, false)
        }
        "discratcher_save_design" => {
            let mut cmd = json!({ "op": "save_design" });
            if let Some(dir) = args.get("dir").and_then(Value::as_str) {
                cmd["dir"] = json!(dir);
            }
            emit_scene_command(app, cmd, false)
        }
        "discratcher_open_design" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("Missing required 'path'")?;
            if !Path::new(path).exists() {
                return Err(format!("Design path does not exist: {path}"));
            }
            emit_scene_command(app, json!({ "op": "open_design", "path": path }), true)
        }
        "discratcher_list_presets" => {
            let presets = crate::user_presets(app)?;
            serde_json::to_value(presets)
                .map(McpToolOutput::Json)
                .map_err(|e| e.to_string())
        }
        "discratcher_list_drives" => {
            let drives = drive::list_drives_fresh();
            serde_json::to_value(drives)
                .map(McpToolOutput::Json)
                .map_err(|e| e.to_string())
        }
        "discratcher_export_iso" => execute_export_iso(app, args).map(McpToolOutput::Json),
        "discratcher_burn_status" => execute_burn_status(app).map(McpToolOutput::Json),
        "discratcher_burn_design" => execute_burn_design(app, args).map(McpToolOutput::Json),
        "discratcher_debug_simulate_burn" => execute_debug_simulate_burn(app, args).map(McpToolOutput::Json),
        "discratcher_get_burn_trace" => execute_get_burn_trace(app, args).map(McpToolOutput::Json),
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn emit_scene_command(app: &AppHandle, cmd: Value, focus: bool) -> Result<McpToolOutput, String> {
    app.emit("blender://scene-command", &cmd)
        .map_err(|e| e.to_string())?;
    if focus {
        focus_main_window(app);
    }
    Ok(McpToolOutput::Json(json!({ "ok": true, "command": cmd })))
}

fn execute_set_params(app: &AppHandle, args: Value) -> Result<Value, String> {
    let mut cmd = serde_json::Map::new();
    cmd.insert("op".into(), json!("set_params"));
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            cmd.insert(k.clone(), v.clone());
        }
    }
    let val = Value::Object(cmd);
    app.emit("blender://scene-command", &val)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "command": val }))
}

fn execute_manage_position(app: &AppHandle, args: Value) -> Result<Value, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Missing required 'action'")?;
    if !matches!(action, "add" | "update" | "remove" | "select" | "reorder" | "duplicate") {
        return Err(format!("Invalid position action: {action}"));
    }
    let mut cmd = serde_json::Map::new();
    cmd.insert("op".into(), json!("manage_position"));
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            cmd.insert(k.clone(), v.clone());
        }
    }
    let val = Value::Object(cmd);
    app.emit("blender://scene-command", &val)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "command": val }))
}

fn execute_manage_crop(app: &AppHandle, args: Value) -> Result<Value, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Missing required 'action'")?;
    if !matches!(action, "add" | "update" | "remove" | "clear" | "reorder") {
        return Err(format!("Invalid crop action: {action}"));
    }
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        if !Path::new(path).is_file() {
            return Err(format!("Mask image file not found: {path}"));
        }
    }
    let mut cmd = serde_json::Map::new();
    cmd.insert("op".into(), json!("manage_crop"));
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            cmd.insert(k.clone(), v.clone());
        }
    }
    let val = Value::Object(cmd);
    app.emit("blender://scene-command", &val)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "command": val }))
}

fn resolve_dvd_preset_or_reference(
    app: &AppHandle,
    requested_id: Option<&str>,
    disc_size_cm: u8,
) -> (DiscGeometryPreset, bool) {
    let presets = crate::user_presets(app).unwrap_or_default();
    let live_id = app
        .state::<crate::Studio>()
        .live_preset_id
        .lock()
        .unwrap()
        .clone();
    let target_id = requested_id.map(str::to_string).or(live_id);

    if let Some(pid) = target_id {
        if let Some(found) = presets.iter().find(|p| p.id == pid && p.media == Media::Dvd) {
            return (found.clone(), false);
        }
    }
    if requested_id.is_none() && disc_size_cm != 8 {
        if let Some(first) = presets.into_iter().find(|p| p.media == Media::Dvd) {
            return (first, false);
        }
    } else if disc_size_cm == 8 {
        if let Some(mini) = presets
            .into_iter()
            .find(|p| p.media == Media::Dvd && p.outer_radius_mm < 45.0)
        {
            return (mini, false);
        }
    }
    (advisor::reference_dvd_preset(disc_size_cm), true)
}

fn execute_optical_advisor(app: &AppHandle, args: Value) -> Result<Value, String> {
    let scene_val: Option<Value> = if let Some(dir) = args.get("designDir").and_then(Value::as_str) {
        let (val, _) = project::open(Path::new(dir))?;
        Some(val)
    } else {
        app.state::<crate::Studio>().live_scene.lock().unwrap().clone()
    };

    let scene: Option<model3d::Scene> = match &scene_val {
        Some(val) => Some(
            serde_json::from_value(val.clone())
                .map_err(|e| format!("Failed to deserialize HoloScene: {e}"))?,
        ),
        None => None,
    };

    let inferred_size = args
        .get("discSizeCm")
        .and_then(Value::as_u64)
        .or_else(|| {
            scene_val
                .as_ref()
                .and_then(|v| v.get("discSizeCm"))
                .and_then(Value::as_u64)
        })
        .map(|n| if n == 8 { 8 } else { 12 })
        .unwrap_or(12);

    let (preset, used_fallback) = resolve_dvd_preset_or_reference(
        app,
        args.get("presetId").and_then(Value::as_str),
        inferred_size,
    );

    let lamp_mm = args
        .get("lampMm")
        .and_then(|v| serde_json::from_value::<[f64; 3]>(v.clone()).ok())
        .or_else(|| scene.as_ref().and_then(|s| s.lamp_mm))
        .unwrap_or(turntable::LAMP_MM);

    let distance_mm = args
        .get("distanceMm")
        .and_then(Value::as_f64)
        .or_else(|| scene.as_ref().and_then(|s| s.distance_mm))
        .unwrap_or(design::DEFAULT_DISTANCE_MM);

    let goal = args.get("goal").and_then(Value::as_str);
    let view_count = args
        .get("viewCount")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let frame_count = args
        .get("frameCount")
        .and_then(Value::as_u64)
        .map(|n| n as usize);

    let report = advisor::analyze_scene_optics(
        scene.as_ref(),
        &preset,
        lamp_mm,
        distance_mm,
        goal,
        view_count,
        frame_count,
    );
    let mut out = serde_json::to_value(report).map_err(|e| e.to_string())?;
    out["usedReferencePreset"] = json!(used_fallback);
    out["hasLiveScene"] = json!(scene.is_some());
    Ok(out)
}

fn apply_scene_view_opts(opts: &mut turntable::Options, scene: &model3d::Scene) {
    if let Some(d) = scene.distance_mm {
        opts.distance_mm = d;
    }
    if let Some(eo) = scene.eye_offset_mm {
        opts.eye_offset_mm = eo;
    }
}

fn execute_render_preview(app: &AppHandle, args: Value) -> Result<McpToolOutput, String> {
    let scene_val = if let Some(dir) = args.get("designDir").and_then(Value::as_str) {
        let (val, _) = project::open(Path::new(dir))?;
        val
    } else {
        app.state::<crate::Studio>()
            .live_scene
            .lock()
            .unwrap()
            .clone()
            .ok_or("No active design in Holo Designer and no 'designDir' provided")?
    };

    let scene: model3d::Scene = serde_json::from_value(scene_val.clone())
        .map_err(|e| format!("Failed to deserialize HoloScene: {e}"))?;

    let disc_size_cm = scene_val
        .get("discSizeCm")
        .and_then(Value::as_u64)
        .map(|n| if n == 8 { 8 } else { 12 })
        .unwrap_or(12);

    let (preset, used_fallback) = resolve_dvd_preset_or_reference(
        app,
        args.get("presetId").and_then(Value::as_str),
        disc_size_cm,
    );

    let live_opts = app
        .state::<crate::Studio>()
        .live_options
        .lock()
        .unwrap()
        .clone();
    let mut opts = turntable::Options {
        grid: args
            .get("grid")
            .and_then(Value::as_u64)
            .map(|g| (g as usize).clamp(64, 512))
            .unwrap_or(256),
        chroma_weight: args
            .get("chromaWeight")
            .and_then(Value::as_f64)
            .or_else(|| {
                live_opts
                    .as_ref()
                    .and_then(|o| o.get("chromaWeight"))
                    .and_then(Value::as_f64)
            })
            .unwrap_or(turntable::Options::default().chroma_weight),
        exposure: args
            .get("exposure")
            .and_then(Value::as_f64)
            .or_else(|| {
                live_opts
                    .as_ref()
                    .and_then(|o| o.get("exposure"))
                    .and_then(Value::as_f64)
            })
            .unwrap_or(turntable::Options::default().exposure),
        ..Default::default()
    };
    apply_scene_view_opts(&mut opts, &scene);

    let sol = crate::solved_scene(&scene, &opts, &preset)?;
    let planned = scene
        .data
        .as_ref()
        .and_then(|d| data_area::plan(d, &preset, preset.image_sectors(None), HOLO_VOLUME).ok().flatten());
    let drawn = data_area::picture_preset(&preset, planned.as_ref());
    let shared = design::shared_codebook(preset.channel_bit_length_nm * 1e-3);
    let turn_deg = args.get("turnDeg").and_then(Value::as_f64).unwrap_or(0.0);
    let tilt_deg = args.get("tiltDeg").and_then(Value::as_f64).unwrap_or(0.0);
    let head_x_mm = args.get("headXMm").and_then(Value::as_f64).unwrap_or(0.0);
    let size = args
        .get("size")
        .and_then(Value::as_u64)
        .map(|s| s as usize)
        .unwrap_or(384);
    let groove = args
        .get("groove")
        .and_then(Value::as_f64)
        .map(|g| g as f32)
        .unwrap_or(0.35);

    let lamp_mm = scene.lamp_mm.unwrap_or(turntable::LAMP_MM);
    let render = advisor::render_solution_preview_png_with_eye(
        &sol.solved,
        &shared.1,
        &drawn,
        lamp_mm,
        opts.distance_mm,
        opts.eye_offset_mm,
        turn_deg,
        tilt_deg,
        head_x_mm,
        size,
        groove,
    )?;

    if let Some(out_path) = args
        .get("outputPngPath")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(parent) = Path::new(out_path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        std::fs::write(out_path, &render.png_bytes).map_err(|e| e.to_string())?;
    }

    let return_image = args
        .get("returnImage")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let summary = json!({
        "width": render.width,
        "height": render.height,
        "turnDeg": turn_deg,
        "tiltDeg": tilt_deg,
        "headXMm": head_x_mm,
        "eyeOffsetMm": opts.eye_offset_mm,
        "fiducial": scene.fiducial,
        "grid": opts.grid,
        "chromaWeight": opts.chroma_weight,
        "exposure": opts.exposure,
        "presetId": preset.id,
        "usedReferencePreset": used_fallback,
        "meanLuma": render.mean_luma,
        "p95Luma": render.p95_luma,
        "maxLuma": render.max_luma,
        "litCoverageRatio": render.lit_coverage_ratio,
        "clippedRatio": render.clipped_ratio,
        "outputPngPath": args.get("outputPngPath").and_then(Value::as_str),
    });

    let mut content = vec![json!({
        "type": "text",
        "text": serde_json::to_string_pretty(&summary).unwrap_or_else(|_| summary.to_string()),
    })];
    if return_image {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&render.png_bytes);
        content.push(json!({
            "type": "image",
            "data": b64,
            "mimeType": "image/png",
        }));
    }

    Ok(McpToolOutput::Content(content))
}

fn execute_export_iso(app: &AppHandle, args: Value) -> Result<Value, String> {
    let output_iso_path = args
        .get("outputIsoPath")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required 'outputIsoPath'")?
        .to_string();

    let scene_val = if let Some(dir) = args.get("designDir").and_then(Value::as_str) {
        let (val, _) = project::open(Path::new(dir))?;
        val
    } else {
        app.state::<crate::Studio>()
            .live_scene
            .lock()
            .unwrap()
            .clone()
            .ok_or("No active design in Holo Designer and no 'designDir' provided")?
    };

    let scene: model3d::Scene = serde_json::from_value(scene_val)
        .map_err(|e| format!("Failed to deserialize HoloScene: {e}"))?;

    let presets = crate::user_presets(app)?;
    let requested_id = args
        .get("presetId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| app.state::<crate::Studio>().live_preset_id.lock().unwrap().clone());

    let preset: DiscGeometryPreset = if let Some(ref pid) = requested_id {
        presets
            .iter()
            .find(|p| &p.id == pid)
            .cloned()
            .or_else(|| presets.into_iter().find(|p| p.media == Media::Dvd))
            .ok_or("No matching DVD calibration preset found in presets.json")?
    } else {
        presets
            .into_iter()
            .find(|p| p.media == Media::Dvd)
            .ok_or("No DVD calibration preset found in presets.json")?
    };

    if preset.media != Media::Dvd {
        return Err("Hologram ISO export only supports DVD calibration presets".into());
    }

    let mut opts = turntable::Options::default();
    apply_scene_view_opts(&mut opts, &scene);
    if let Some(cw) = args.get("chromaWeight").and_then(Value::as_f64) {
        opts.chroma_weight = cw;
    }
    if let Some(exp) = args.get("exposure").and_then(Value::as_f64) {
        opts.exposure = exp;
    }
    if let Some(grid) = args.get("grid").and_then(Value::as_u64) {
        opts.grid = (grid as usize).clamp(64, 1024);
    }

    let servo_safe = args
        .get("servoSafeDither")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let max_dark = args
        .get("maxDarkDutyCycle")
        .and_then(Value::as_f64)
        .unwrap_or(0.65);
    let tone = Tone::from_duty(servo_safe, max_dark);

    let disc_sectors = args
        .get("discSectors")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let image_sectors = preset.image_sectors(disc_sectors);
    let shared = design::shared_codebook(preset.channel_bit_length_nm * 1e-3);
    let planned = match &scene.data {
        Some(d) => data_area::plan(d, &preset, image_sectors, HOLO_VOLUME)?,
        None => None,
    };
    let drawn = data_area::picture_preset(&preset, planned.as_ref());
    let sol = turntable::solve(&scene, &opts, &shared.0, &shared.1, &drawn)?;
    let flat = if sol.flat.pictures.is_empty() {
        None
    } else {
        Some(Flat::load(sol.flat.clone(), &scene, None)?)
    };

    if let Some(parent) = Path::new(&output_iso_path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }

    let cancel = AtomicBool::new(false);
    let summary = design::build_iso(
        &preset,
        image_sectors,
        &shared.0,
        &sol.solved,
        flat.as_ref().map(|f| (f, tone)),
        planned.as_ref(),
        &output_iso_path,
        &cancel,
        &|_p| {},
    )?;

    serde_json::to_value(summary).map_err(|e| e.to_string())
}

fn execute_burn_status(app: &AppHandle) -> Result<Value, String> {
    let state = app.state::<crate::Studio>();
    let job = state.bridge().burn_job.lock().unwrap().clone();
    match job {
        Some(status) => serde_json::to_value(status).map_err(|e| e.to_string()),
        None => Ok(json!({ "running": false, "phase": "idle" })),
    }
}

fn update_burn_job(bridge: &BridgeState, f: impl FnOnce(&mut McpBurnStatus)) {
    let mut guard = bridge.burn_job.lock().unwrap();
    if let Some(status) = guard.as_mut() {
        f(status);
    }
}

fn execute_burn_design(app: &AppHandle, args: Value) -> Result<Value, String> {
    if args.get("confirmWrite").and_then(Value::as_bool) != Some(true) {
        return Err("Refusing to write to disc: 'confirmWrite: true' is required.".into());
    }
    let state = app.state::<crate::Studio>();
    let bridge = state.bridge().clone();
    if bridge.burn_job.lock().unwrap().as_ref().is_some_and(|j| j.running) {
        return Err("Another MCP burn job is already running.".into());
    }

    let drives = drive::list_drives_fresh();
    let drive_info = if let Some(did) = args.get("driveId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        drives
            .into_iter()
            .find(|d| d.id == did)
            .ok_or_else(|| format!("Optical drive not found: {did}"))?
    } else {
        drives
            .into_iter()
            .find(|d| matches!(d.disc, drive::DiscUse::Blank | drive::DiscUse::Erasable))
            .ok_or("No optical drive with a blank or erasable disc was found.")?
    };

    if !matches!(drive_info.disc, drive::DiscUse::Blank | drive::DiscUse::Erasable) {
        return Err(format!(
            "Drive {} does not contain a blank or erasable disc (state: {:?}).",
            drive_info.id, drive_info.disc
        ));
    }
    if drive_info.media_type.to_ascii_uppercase().contains("CD") {
        return Err(format!("Hologram burn requires a DVD, inserted disc is {}", drive_info.media_type));
    }

    let scene_val = if let Some(dir) = args.get("designDir").and_then(Value::as_str) {
        let (val, _) = project::open(Path::new(dir))?;
        val
    } else {
        state
            .live_scene
            .lock()
            .unwrap()
            .clone()
            .ok_or("No active design in Holo Designer and no 'designDir' provided")?
    };
    let scene: model3d::Scene = serde_json::from_value(scene_val)
        .map_err(|e| format!("Failed to deserialize HoloScene: {e}"))?;

    let presets = crate::user_presets(app)?;
    let norm_code = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_uppercase();
    let disc_mid_norm = norm_code(&drive_info.media_id);
    let requested_id = args
        .get("presetId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let preset: DiscGeometryPreset = if let Some(ref pid) = requested_id {
        presets
            .into_iter()
            .find(|p| &p.id == pid && p.media == Media::Dvd)
            .ok_or_else(|| format!("DVD calibration preset not found: {pid}"))?
    } else if let Some(ref live_pid) = *state.live_preset_id.lock().unwrap() {
        presets
            .iter()
            .find(|p| &p.id == live_pid && p.media == Media::Dvd)
            .cloned()
            .or_else(|| {
                presets
                    .iter()
                    .filter(|p| p.media == Media::Dvd && !disc_mid_norm.is_empty() && norm_code(&p.media_id) == disc_mid_norm)
                    .min_by(|a, b| a.rms_residual_deg.total_cmp(&b.rms_residual_deg))
                    .cloned()
            })
            .or_else(|| presets.into_iter().find(|p| p.media == Media::Dvd))
            .ok_or("No DVD calibration preset found in presets.json")?
    } else {
        presets
            .iter()
            .filter(|p| p.media == Media::Dvd && !disc_mid_norm.is_empty() && norm_code(&p.media_id) == disc_mid_norm)
            .min_by(|a, b| a.rms_residual_deg.total_cmp(&b.rms_residual_deg))
            .cloned()
            .or_else(|| presets.into_iter().find(|p| p.media == Media::Dvd))
            .ok_or("No DVD calibration preset found in presets.json")?
    };

    let mut opts = turntable::Options::default();
    if let Some(live_opts) = state.live_options.lock().unwrap().clone() {
        if let Ok(parsed) = serde_json::from_value::<turntable::Options>(live_opts) {
            opts = parsed;
        }
    }
    apply_scene_view_opts(&mut opts, &scene);
    opts.stride = 1;
    if let Some(cw) = args.get("chromaWeight").and_then(Value::as_f64) {
        opts.chroma_weight = cw;
    }
    if let Some(exp) = args.get("exposure").and_then(Value::as_f64) {
        opts.exposure = exp;
    }
    if let Some(grid) = args.get("grid").and_then(Value::as_u64) {
        opts.grid = (grid as usize).clamp(64, 1024);
    }

    let servo_safe = args.get("servoSafeDither").and_then(Value::as_bool).unwrap_or(true);
    let max_dark = args.get("maxDarkDutyCycle").and_then(Value::as_f64).unwrap_or(0.65);
    let tone = Tone::from_duty(servo_safe, max_dark);

    let speed = args
        .get("speed")
        .and_then(Value::as_u64)
        .map_or(4, |v| (v as u8).clamp(1, 24));
    let verify = args.get("verify").and_then(Value::as_bool).unwrap_or(false);
    let perform_opc = args.get("performOpc").and_then(Value::as_bool).unwrap_or(true);
    let write_mode = drive::DvdrWriteMode::from_str_opt(args.get("writeMode").and_then(Value::as_str));
    let burn_engine = drive::WindowsBurnEngine::from_str_opt(args.get("burnEngine").and_then(Value::as_str));
    let auto_clean_iso = args.get("autoCleanIso").and_then(Value::as_bool).unwrap_or(true);

    let cache_dir = crate::iso_cache_dir(app)?;
    let iso_path = cache_dir.join("mcp-burn.iso").to_string_lossy().into_owned();
    let drive_id = drive_info.id.clone();
    let preset_id = preset.id.clone();
    let disc_sectors = (drive_info.total_sectors > 0).then_some(drive_info.total_sectors);
    let is_erasable = drive_info.disc == drive::DiscUse::Erasable;

    *bridge.burn_job.lock().unwrap() = Some(McpBurnStatus {
        running: true,
        phase: "compose".into(),
        percent: 0.0,
        message: "正在生成镜像…".into(),
        error: None,
        drive_id: drive_id.clone(),
        preset_id: preset_id.clone(),
        iso_path: iso_path.clone(),
        speed,
        verify,
        perform_opc,
        write_mode: write_mode.as_str().into(),
        burn_engine: burn_engine.as_str().into(),
        auto_clean_iso,
        test_write: false,
        max_sectors: None,
    });

    let app_bg = app.clone();
    let cancel = state.fresh_cancel();
    let held = state.hold();
    let drive_id_bg = drive_id.clone();
    let iso_path_bg = iso_path.clone();
    std::thread::spawn(move || {
        let drive_id = drive_id_bg;
        let iso_path = iso_path_bg;
        let _held = held;
        let bridge_bg = app_bg.state::<crate::Studio>().bridge().clone();
        let run_res: Result<(), String> = (|| {
            let image_sectors = preset.image_sectors(disc_sectors);
            let shared = design::shared_codebook(preset.channel_bit_length_nm * 1e-3);
            let planned = match &scene.data {
                Some(d) => data_area::plan(d, &preset, image_sectors, HOLO_VOLUME)?,
                None => None,
            };
            let drawn = data_area::picture_preset(&preset, planned.as_ref());
            let sol = turntable::solve(&scene, &opts, &shared.0, &shared.1, &drawn)?;
            let flat = if sol.flat.pictures.is_empty() {
                None
            } else {
                Some(Flat::load(sol.flat.clone(), &scene, None)?)
            };
            design::build_iso(
                &preset,
                image_sectors,
                &shared.0,
                &sol.solved,
                flat.as_ref().map(|f| (f, tone)),
                planned.as_ref(),
                &iso_path,
                &cancel,
                &|p| {
                    let _ = app_bg.emit("carve://progress", &p);
                    update_burn_job(&bridge_bg, |st| {
                        st.phase = "compose".into();
                        st.percent = p.percent;
                        st.message = format!("生成镜像 {:.0}%", p.percent);
                    });
                },
            )?;

            drive::check_burnable(&drive_id, &iso_path)?;
            if is_erasable {
                drive::erase(&drive_id, &cancel, &mut |p| {
                    let _ = app_bg.emit("burn://progress", &p);
                    update_burn_job(&bridge_bg, |st| {
                        st.phase = "erase".into();
                        if let Some(pct) = p.percent {
                            st.percent = pct;
                        }
                        if !p.message.is_empty() {
                            st.message = p.message.clone();
                        }
                    });
                })?;
                if cancel.load(AtomicOrdering::Relaxed) {
                    return Err("已取消".into());
                }
            }

            #[cfg(target_os = "windows")]
            {
                let reporter = app_bg.clone();
                let bridge_cb = bridge_bg.clone();
                drive::windows::burn(&drive_id, &iso_path, speed, verify, perform_opc, write_mode, burn_engine, cancel.clone(), move |percent, phase_msg| {
                    let p = drive::burner::BurnProgress {
                        percent: Some(percent),
                        message: phase_msg.to_string(),
                        ..Default::default()
                    };
                    let _ = reporter.emit("burn://progress", p);
                    update_burn_job(&bridge_cb, |st| {
                        st.phase = "write".into();
                        st.percent = percent;
                        st.message = phase_msg.to_string();
                    });
                })?;
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (perform_opc, write_mode, burn_engine);
                let argv = drive::burner::burn_command(&drive_id, &iso_path, speed, verify)?;
                let mut emit = |p: drive::burner::BurnProgress| {
                    let _ = app_bg.emit("burn://progress", &p);
                    update_burn_job(&bridge_bg, |st| {
                        st.phase = "write".into();
                        if let Some(pct) = p.percent {
                            st.percent = pct;
                        }
                        if !p.message.is_empty() {
                            st.message = p.message.clone();
                        }
                    });
                };
                drive::burner::burn(&argv, &cancel, &mut emit)?;
            }
            Ok(())
        })();

        if auto_clean_iso {
            let _ = std::fs::remove_file(&iso_path);
        }
        match run_res {
            Ok(()) => update_burn_job(&bridge_bg, |st| {
                st.running = false;
                st.phase = "done".into();
                st.percent = 100.0;
                st.message = "刻录完成".into();
            }),
            Err(e) => update_burn_job(&bridge_bg, |st| {
                st.running = false;
                st.phase = "failed".into();
                st.error = Some(e.clone());
                st.message = e;
            }),
        }
    });

    Ok(json!({
        "ok": true,
        "started": true,
        "driveId": drive_id,
        "presetId": preset_id,
        "speed": speed,
        "verify": verify,
        "performOpc": perform_opc,
        "writeMode": write_mode.as_str(),
        "burnEngine": burn_engine.as_str(),
        "autoCleanIso": auto_clean_iso,
        "isoPath": iso_path,
    }))
}

fn execute_get_burn_trace(app: &AppHandle, args: Value) -> Result<Value, String> {
    let tail_lines = args
        .get("tailLines")
        .and_then(Value::as_u64)
        .map_or(200, |v| (v as usize).clamp(1, 5000));
    let file = args.get("file").and_then(Value::as_str).unwrap_or("all");
    let mut logs = crate::read_burn_debug_logs_json(app, tail_lines, file)?;
    if let Some(obj) = logs.as_object_mut() {
        obj.insert("burnJob".into(), execute_burn_status(app)?);
    }
    Ok(logs)
}

fn execute_debug_simulate_burn(app: &AppHandle, args: Value) -> Result<Value, String> {
    let state = app.state::<crate::Studio>();
    if state.is_holding() {
        return Err("Another burn or calibration job is currently holding the optical drive.".into());
    }
    let bridge = state.bridge().clone();
    if bridge.burn_job.lock().unwrap().as_ref().is_some_and(|j| j.running) {
        return Err("Another MCP burn or simulation job is already running.".into());
    }

    let burn_dir = crate::burn_logs_dir(app)?;
    let iso_path = match args.get("isoPath").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => custom.to_string(),
        None => burn_dir.join("holo.iso").to_string_lossy().into_owned(),
    };
    let meta = std::fs::metadata(&iso_path)
        .map_err(|e| format!("ISO file not found at '{iso_path}': {e} (export or compose holo.iso first, or pass 'isoPath')"))?;
    if meta.len() == 0 {
        return Err(format!("ISO file '{iso_path}' is empty."));
    }

    let engine_str = args.get("burnEngine").and_then(Value::as_str).unwrap_or("native");
    let burn_engine = match engine_str.trim().to_ascii_lowercase().as_str() {
        "native" | "scsi" => drive::WindowsBurnEngine::NativeScsi,
        "growisofs" => drive::WindowsBurnEngine::Growisofs,
        other => {
            return Err(format!(
                "Unsupported simulation burnEngine '{other}': Test Write only supports 'native' or 'growisofs'."
            ));
        }
    };
    if let Some(wm) = args.get("writeMode").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        if !wm.eq_ignore_ascii_case("dao") {
            return Err(format!(
                "Unsupported simulation writeMode '{wm}': MMC-5 DVD-R Test Write only supports 'dao'."
            ));
        }
    }
    let write_mode = drive::DvdrWriteMode::Dao;
    let speed = args
        .get("speed")
        .and_then(Value::as_u64)
        .map_or(8, |v| (v as u8).clamp(1, 24));
    let max_sectors = args
        .get("maxSectors")
        .and_then(Value::as_u64)
        .map(|v| (v as u32).max(16));
    let full_cdb_trace = args.get("fullCdbTrace").and_then(Value::as_bool).unwrap_or(true);
    let force_opc = args.get("forceOpcInTestWrite").and_then(Value::as_bool).unwrap_or(false);

    // Hardcode test_write = true so this debug tool can never write physical pits to a disc.
    let debug = drive::BurnDebugOptions {
        test_write: true,
        max_sectors,
        full_cdb_trace,
        force_opc_in_test_write: force_opc,
    };

    let drives = drive::list_drives_fresh();
    let drive_info = if let Some(did) = args.get("driveId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        drives
            .into_iter()
            .find(|d| d.id == did)
            .ok_or_else(|| format!("Optical drive not found: {did}"))?
    } else {
        drives
            .into_iter()
            .find(|d| d.disc == drive::DiscUse::Blank && d.media_type.eq_ignore_ascii_case("DVD-R"))
            .ok_or("No optical drive holding a blank DVD-R was found (Test Write requires a blank DVD-R).")?
    };

    if drive_info.disc != drive::DiscUse::Blank || !drive_info.media_type.eq_ignore_ascii_case("DVD-R") {
        return Err(format!(
            "Test Write simulation requires a blank DVD-R, but drive {} has media='{}' state={:?}.",
            drive_info.id, drive_info.media_type, drive_info.disc
        ));
    }

    let drive_id = drive_info.id.clone();
    *bridge.burn_job.lock().unwrap() = Some(McpBurnStatus {
        running: true,
        phase: "simulate".into(),
        percent: 0.0,
        message: "初始化模拟刻录 (Test Write)…".into(),
        error: None,
        drive_id: drive_id.clone(),
        preset_id: "debug-simulate".into(),
        iso_path: iso_path.clone(),
        speed,
        verify: false,
        perform_opc: force_opc,
        write_mode: write_mode.as_str().into(),
        burn_engine: burn_engine.as_str().into(),
        auto_clean_iso: false,
        test_write: true,
        max_sectors,
    });

    let app_bg = app.clone();
    let cancel = state.fresh_cancel();
    let held = state.hold();
    let drive_id_bg = drive_id.clone();
    let iso_path_bg = iso_path.clone();
    let debug_bg = debug.clone();
    std::thread::spawn(move || {
        let _held = held;
        let bridge_bg = app_bg.state::<crate::Studio>().bridge().clone();
        let run_res: Result<(), String> = (|| {
            #[cfg(target_os = "windows")]
            {
                let reporter = app_bg.clone();
                let bridge_cb = bridge_bg.clone();
                drive::windows::burn_with_debug(
                    &drive_id_bg,
                    &iso_path_bg,
                    speed,
                    false,
                    force_opc,
                    write_mode,
                    burn_engine,
                    debug_bg,
                    cancel.clone(),
                    move |percent, phase_msg| {
                        let p = drive::burner::BurnProgress {
                            percent: Some(percent),
                            message: phase_msg.to_string(),
                            ..Default::default()
                        };
                        let _ = reporter.emit("burn://progress", p);
                        update_burn_job(&bridge_cb, |st| {
                            st.phase = "simulate".into();
                            st.percent = percent;
                            st.message = phase_msg.to_string();
                        });
                    },
                )
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (&drive_id_bg, &iso_path_bg, speed, force_opc, write_mode, burn_engine, debug_bg, &cancel);
                Err("Test Write simulation is currently only supported on Windows.".into())
            }
        })();

        match run_res {
            Ok(()) => update_burn_job(&bridge_bg, |st| {
                st.running = false;
                st.phase = "done".into();
                st.percent = 100.0;
                st.message = "模拟刻录完成（激光未写盘）".into();
            }),
            Err(e) => update_burn_job(&bridge_bg, |st| {
                st.running = false;
                st.phase = "failed".into();
                st.error = Some(e.clone());
                st.message = e;
            }),
        }
    });

    Ok(json!({
        "ok": true,
        "started": true,
        "testWrite": true,
        "driveId": drive_id,
        "isoPath": iso_path,
        "burnEngine": burn_engine.as_str(),
        "speed": speed,
        "writeMode": write_mode.as_str(),
        "maxSectors": max_sectors,
        "fullCdbTrace": full_cdb_trace,
        "forceOpcInTestWrite": force_opc,
        "logPaths": {
            "cdbTrace": burn_dir.join("last-burn-cdb-trace.jsonl").to_string_lossy(),
            "scsiLog": burn_dir.join("last-burn-scsi.log").to_string_lossy(),
            "growisofsLog": burn_dir.join("last-burn-growisofs.log").to_string_lossy(),
        },
        "scopeNote": "MMC-5 Test Write exercises real host locks, pre-write CDBs, Lead-In timing, CAV spin-up, and USB-BOT WRITE(10) streaming with laser below dye threshold (0% coaster risk; tray auto-reloads afterward). Because no dye pits are formed, closed-loop dye WOPC pauses at LBA 66,784/83,808 are not triggered in Test Write.",
    }))
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct MockExec;
    impl McpExecutor for MockExec {
        fn status_json(&self) -> Value {
            json!({ "bridge": { "port": DEFAULT_PORT }, "hasScene": false })
        }
        fn scene_json(&self) -> Value {
            json!({ "hasScene": false, "scene": null })
        }
        fn presets_json(&self) -> Result<Value, String> {
            Ok(json!([]))
        }
        fn call_tool(&self, name: &str, _args: Value) -> Result<McpToolOutput, String> {
            if name == "discratcher_render_preview" {
                Ok(McpToolOutput::Content(vec![
                    json!({ "type": "text", "text": "{\"ok\":true}" }),
                    json!({ "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" }),
                ]))
            } else {
                Ok(McpToolOutput::Json(json!({ "called": name })))
            }
        }
    }

    #[test]
    fn natural_cmp_orders_numbers_naturally() {
        assert_eq!(natural_cmp("frame_2.png", "frame_10.png"), Ordering::Less);
        assert_eq!(natural_cmp("frame_10.png", "frame_2.png"), Ordering::Greater);
        assert_eq!(natural_cmp("img1.png", "img1.png"), Ordering::Equal);
        assert_eq!(natural_cmp("A_2.png", "a_10.png"), Ordering::Less);

        let mut list = vec!["frame_10.png", "frame_1.png", "frame_2.png", "frame_20.png"];
        list.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            list,
            vec!["frame_1.png", "frame_2.png", "frame_10.png", "frame_20.png"]
        );
    }

    #[test]
    fn http_host_validation_rejects_dns_rebinding() {
        assert!(is_valid_host(None, 47821));
        assert!(is_valid_host(Some("127.0.0.1:47821"), 47821));
        assert!(is_valid_host(Some("localhost:47821"), 47821));
        assert!(is_valid_host(Some("[::1]:47821"), 47821));
        assert!(!is_valid_host(Some("evil.example:47821"), 47821));
        assert!(!is_valid_host(Some("127.0.0.1:9999"), 47821));
        assert!(!is_valid_host(Some(""), 47821));
    }

    #[test]
    fn http_request_parses_case_insensitive_headers_and_exact_body() {
        let raw = b"POST /mcp HTTP/1.1\r\nHOST: localhost:47821\r\nContent-Type: application/json\r\ncOnTeNt-LeNgTh: 15\r\n\r\n{\"hello\":\"ok!\"}extra";
        let mut cur = Cursor::new(&raw[..]);
        let req = read_http_request(&mut cur, 47821).expect("should parse valid HTTP request");
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/mcp");
        assert_eq!(req.headers.get("content-type").map(String::as_str), Some("application/json"));
        assert_eq!(req.body, br#"{"hello":"ok!"}"#);
    }

    #[test]
    fn http_request_rejects_oversized_content_length_and_bad_host() {
        let too_big = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        let mut cur = Cursor::new(too_big.as_bytes());
        assert!(matches!(
            read_http_request(&mut cur, 47821),
            Err(HttpParseError::PayloadTooLarge(_))
        ));

        let bad_host = b"GET /health HTTP/1.1\r\nHost: attacker.local:47821\r\n\r\n";
        let mut cur2 = Cursor::new(&bad_host[..]);
        assert!(matches!(
            read_http_request(&mut cur2, 47821),
            Err(HttpParseError::Forbidden(_))
        ));
    }

    #[test]
    fn mcp_dispatch_initialize_tools_and_resources() {
        let init_req = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        match dispatch_mcp_bytes_with(init_req, &MockExec) {
            McpHttpOutcome::Json(v) => {
                assert_eq!(v["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
                assert_eq!(v["result"]["serverInfo"]["name"], "discratcher");
            }
            _ => panic!("expected json response"),
        }

        let notif_req = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(matches!(
            dispatch_mcp_bytes_with(notif_req, &MockExec),
            McpHttpOutcome::Accepted
        ));

        let tools_req = br#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
        match dispatch_mcp_bytes_with(tools_req, &MockExec) {
            McpHttpOutcome::Json(v) => {
                let tools = v["result"]["tools"].as_array().unwrap();
                let names: Vec<&str> = tools
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str))
                    .collect();
                assert!(!names.contains(&"blender_import_blend"));
                for expected in [
                    "discratcher_optical_advisor",
                    "discratcher_render_preview",
                    "discratcher_set_params",
                    "discratcher_manage_position",
                    "discratcher_manage_crop",
                    "discratcher_reorder_item",
                    "discratcher_save_design",
                    "discratcher_open_design",
                    "discratcher_list_presets",
                    "discratcher_list_drives",
                    "discratcher_export_iso",
                    "discratcher_burn_status",
                    "discratcher_burn_design",
                    "discratcher_debug_simulate_burn",
                    "discratcher_get_burn_trace",
                ] {
                    assert!(names.contains(&expected), "missing MCP tool {expected}");
                }
            }
            _ => panic!("expected json response"),
        }

        let res_req = br#"{"jsonrpc":"2.0","id":3,"method":"resources/list","params":{}}"#;
        match dispatch_mcp_bytes_with(res_req, &MockExec) {
            McpHttpOutcome::Json(v) => {
                let resources = v["result"]["resources"].as_array().unwrap();
                assert_eq!(resources.len(), 4);
            }
            _ => panic!("expected json response"),
        }

        let param_req = br#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"discratcher://parameters"}}"#;
        match dispatch_mcp_bytes_with(param_req, &MockExec) {
            McpHttpOutcome::Json(v) => {
                let txt = v["result"]["contents"][0]["text"].as_str().unwrap();
                let parsed: Value = serde_json::from_str(txt).unwrap();
                assert!(parsed["lampPresets"]["held"].is_array());
                assert!(parsed["burnSafety"]["servoSafeDither"].is_object());
            }
            _ => panic!("expected json response"),
        }

        let preview_req = br#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"discratcher_render_preview","arguments":{}}}"#;
        match dispatch_mcp_bytes_with(preview_req, &MockExec) {
            McpHttpOutcome::Json(v) => {
                let content = v["result"]["content"].as_array().unwrap();
                assert_eq!(content.len(), 2);
                assert_eq!(content[0]["type"], "text");
                assert_eq!(content[1]["type"], "image");
                assert_eq!(content[1]["mimeType"], "image/png");
            }
            _ => panic!("expected json response"),
        }
    }

    #[test]
    fn record_live_stage_keeps_latest_two_revisions() {
        let base = std::env::temp_dir().join(format!("discratcher-live-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let d1 = base.join("r1");
        let d2 = base.join("r2");
        let d3 = base.join("r3");
        for d in [&d1, &d2, &d3] {
            std::fs::create_dir_all(d).unwrap();
        }
        let state = BridgeState::default();
        state.record_live_stage("blender:live:model:Scene", d1.clone());
        state.record_live_stage("blender:live:model:Scene", d2.clone());
        assert!(d1.exists());
        assert!(d2.exists());
        state.record_live_stage("blender:live:model:Scene", d3.clone());
        assert!(!d1.exists(), "oldest stage dir should be pruned beyond 2 revisions");
        assert!(d2.exists());
        assert!(d3.exists());
        assert_eq!(state.linked_keys(), vec!["blender:live:model:Scene"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn spawn_mock_bridge(responses: Vec<(&'static str, &'static str, &'static str, Value)>) -> (u16, Arc<AtomicBool>, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_bg = alive.clone();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut idx = 0usize;
            while alive_bg.load(AtomicOrdering::Relaxed) && idx < responses.len() {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        if let Ok(req) = read_http_request(&mut stream, port) {
                            let route = format!("{} {}", req.method, req.path);
                            seen.push(route.clone());
                            let (_, status_num, reason, body) = &responses[idx];
                            let code: u16 = status_num.parse().unwrap_or(200);
                            write_json(&mut stream, code, reason, body);
                            if route == "POST /window/takeover" && code == 200 {
                                idx += 1;
                                break;
                            }
                            idx += 1;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            seen
        });
        (port, alive, handle)
    }

    #[test]
    fn startup_coordination_focuses_same_desktop_and_takes_over_hidden_mcp() {
        // 1. Same Default desktop with visible window -> focus & exit
        let (p1, a1, h1) = spawn_mock_bridge(vec![
            ("GET", "200", "OK", json!({ "app": "Discratcher", "pid": 999999u64, "desktop": "Default", "hasWindow": true })),
            ("POST", "200", "OK", json!({ "ok": true, "focused": true })),
        ]);
        assert_eq!(coordinate_existing_instance_with("Default", &[p1]), StartupAction::ExitFocusedExisting);
        a1.store(false, AtomicOrdering::Relaxed);
        assert_eq!(h1.join().unwrap(), vec!["GET /health", "POST /window/focus"]);

        // 2. Hidden exebox desktop -> graceful takeover & normal GUI launch
        let (p2, a2, h2) = spawn_mock_bridge(vec![
            ("GET", "200", "OK", json!({ "app": "Discratcher", "pid": 999999u64, "desktop": "exebox-abc", "hasWindow": true })),
            ("POST", "200", "OK", json!({ "ok": true, "exiting": true })),
        ]);
        assert_eq!(coordinate_existing_instance_with("Default", &[p2]), StartupAction::LaunchNormal);
        a2.store(false, AtomicOrdering::Relaxed);
        assert_eq!(h2.join().unwrap(), vec!["GET /health", "POST /window/takeover"]);

        // 3. Busy takeover (409) -> isolated WebView2 fallback instead of crashing
        let (p3, a3, h3) = spawn_mock_bridge(vec![
            ("GET", "200", "OK", json!({ "app": "Discratcher", "pid": 999999u64, "desktop": "exebox-abc", "hasWindow": true })),
            ("POST", "409", "Conflict", json!({ "ok": false, "busy": true })),
        ]);
        assert_eq!(coordinate_existing_instance_with("Default", &[p3]), StartupAction::LaunchIsolatedFallback);
        a3.store(false, AtomicOrdering::Relaxed);
        let _ = h3.join();

        // 4. Hidden launcher never steals focus from active interactive GUI
        let (p4, a4, h4) = spawn_mock_bridge(vec![
            ("GET", "200", "OK", json!({ "app": "Discratcher", "pid": 999999u64, "desktop": "Default", "hasWindow": true })),
        ]);
        assert_eq!(coordinate_existing_instance_with("exebox-new", &[p4]), StartupAction::LaunchIsolatedFallback);
        a4.store(false, AtomicOrdering::Relaxed);
        assert_eq!(h4.join().unwrap(), vec!["GET /health"]);
    }
}
