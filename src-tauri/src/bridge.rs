//! Loopback HTTP REST bridge for external plugins, file importers, and automation.

use base64::Engine as _;
use disc_core::artwork;
use disc_core::carver::Tone;
use disc_core::drive;
use disc_core::holo::{advisor, data_area, design, flat::Flat, model3d, project, turntable};
use disc_core::media::Media;
use disc_core::preset::DiscGeometryPreset;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

pub const DEFAULT_PORT: u16 = 47821;
pub const MAX_PORT: u16 = 47830;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeBurnStatus {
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
    pub auto_clean_iso: bool,
}

#[derive(Default)]
pub struct BridgeState {
    pub port: Mutex<Option<u16>>,
    pub last_error: Mutex<Option<String>>,
    pub live_stage_history: Mutex<HashMap<String, VecDeque<PathBuf>>>,
    pub burn_job: Mutex<Option<BridgeBurnStatus>>,
}

impl BridgeState {
    pub fn current_url(&self) -> Option<String> {
        self.port.lock().unwrap().map(|p| format!("http://127.0.0.1:{p}"))
    }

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
pub struct BridgeStatus {
    pub running: bool,
    pub port: Option<u16>,
    pub bridge_url: Option<String>,
    pub bridge_file: Option<String>,
    pub linked_keys: Vec<String>,
    pub last_error: Option<String>,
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

/// Starts the loopback Local Bridge HTTP REST server on a background thread.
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

pub fn bridge_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("bridge.json"))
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
    let path = bridge_file_path(app)?;
    let plugins_dir = crate::plugins::plugins_dir(app)
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let payload = json!({
        "version": 1,
        "pluginApiVersion": crate::plugins::PLUGIN_API_VERSION,
        "app": "Discratcher",
        "appVersion": env!("CARGO_PKG_VERSION"),
        "port": port,
        "pid": std::process::id(),
        "desktop": current_desktop_name(),
        "url": format!("http://127.0.0.1:{port}"),
        "pluginsDir": plugins_dir,
    });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &bytes)
}

pub fn get_status(app: &AppHandle) -> BridgeStatus {
    let state = app.state::<crate::Studio>();
    let bridge = state.bridge();
    let port = *bridge.port.lock().unwrap();
    let last_error = bridge.last_error.lock().unwrap().clone();
    BridgeStatus {
        running: port.is_some(),
        port,
        bridge_url: port.map(|p| format!("http://127.0.0.1:{p}")),
        bridge_file: bridge_file_path(app)
            .ok()
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned()),
        linked_keys: bridge.linked_keys(),
        last_error,
    }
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
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Accept\r\nConnection: close\r\n",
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

fn parse_json_body(body: &[u8]) -> Result<Value, String> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).map_err(|e| format!("Invalid JSON: {e}"))
}

fn respond_result(stream: &mut TcpStream, res: Result<Value, String>) {
    match res {
        Ok(val) => write_json(stream, 200, "OK", &val),
        Err(e) => write_json(stream, 400, "Bad Request", &json!({ "ok": false, "error": e })),
    }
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
            let installed_plugins = crate::plugins::health_summary(app);
            write_json(
                &mut stream,
                200,
                "OK",
                &json!({
                    "ok": true,
                    "app": "Discratcher",
                    "version": env!("CARGO_PKG_VERSION"),
                    "pluginApiVersion": crate::plugins::PLUGIN_API_VERSION,
                    "pid": std::process::id(),
                    "desktop": current_desktop_name(),
                    "hasWindow": has_window,
                    "busy": busy,
                    "port": bound_port,
                    "hasScene": has_scene,
                    "options": options,
                    "linkedKeys": linked_keys,
                    "installedPlugins": installed_plugins,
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
        ("GET", "/status") => {
            write_json(&mut stream, 200, "OK", &execute_status(app));
        }
        ("GET", "/scene") => {
            write_json(&mut stream, 200, "OK", &execute_get_scene(app, None).unwrap_or_else(|e| json!({ "ok": false, "error": e })));
        }
        ("POST", "/scene") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let dir = v.get("designDir").and_then(Value::as_str).map(str::to_string);
                execute_get_scene(app, dir.as_deref())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/scene/command") => {
            let res = parse_json_body(&req.body).and_then(|v| execute_scene_command(app, v));
            respond_result(&mut stream, res);
        }
        ("GET", "/presets") => {
            let res = crate::user_presets(app).and_then(|p| serde_json::to_value(p).map_err(|e| e.to_string()));
            respond_result(&mut stream, res);
        }
        ("GET", "/drives") => {
            let drives = drive::list_drives_fresh();
            respond_result(&mut stream, serde_json::to_value(drives).map_err(|e| e.to_string()));
        }
        ("POST", "/advisor") => {
            let res = parse_json_body(&req.body).and_then(|v| execute_optical_advisor(app, v));
            respond_result(&mut stream, res);
        }
        ("POST", "/render-preview") => {
            let res = parse_json_body(&req.body).and_then(|v| execute_render_preview(app, v));
            respond_result(&mut stream, res);
        }
        ("POST", "/export-iso") => {
            let res = parse_json_body(&req.body).and_then(|v| execute_export_iso(app, v));
            respond_result(&mut stream, res);
        }
        ("GET", "/burn/status") => {
            respond_result(&mut stream, execute_burn_status(app));
        }
        ("POST", "/burn/start") => {
            let res = parse_json_body(&req.body).and_then(|v| execute_burn_design(app, v));
            respond_result(&mut stream, res);
        }
        ("POST", "/burn/cancel") => {
            app.state::<crate::Studio>().cancel.store(true, AtomicOrdering::Relaxed);
            write_json(&mut stream, 200, "OK", &json!({ "ok": true, "cancelled": true }));
        }
        ("GET", "/plugins") => {
            let res = crate::plugins::list_plugins(app, false)
                .and_then(|list| serde_json::to_value(list).map_err(|e| e.to_string()));
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/refresh") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let info = crate::plugins::refresh_status(app, &id)?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/install") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let info = if let Some(path) = v.get("path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    crate::plugins::install_from_path(app, path)?
                } else if let Some(src) = v.get("source").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    tauri::async_runtime::block_on(crate::plugins::install_from_url(app.clone(), src.to_string()))?
                } else {
                    return Err("Missing 'source' or 'path'".into());
                };
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/update") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let info = tauri::async_runtime::block_on(crate::plugins::update_plugin(app.clone(), id))?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/remove") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let uninstall_host = v.get("uninstallHost").and_then(Value::as_bool).unwrap_or(false);
                crate::plugins::remove_plugin(app, &id, uninstall_host)?;
                Ok(json!({ "ok": true, "id": id, "removed": true }))
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/enable") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let enabled = v.get("enabled").and_then(Value::as_bool).ok_or("Missing required 'enabled'")?;
                let info = crate::plugins::set_enabled(app, &id, enabled)?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/host-path") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let path = req_str(&v, "path")?;
                let info = crate::plugins::set_host_path(app, &id, path)?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/install-addon") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let info = crate::plugins::install_host_addon(app, &id)?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/uninstall-addon") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let info = crate::plugins::uninstall_host_addon(app, &id)?;
                serde_json::to_value(info).map_err(|e| e.to_string())
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/launch") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let target = req_str(&v, "target")?;
                crate::plugins::launch_plugin(app, &id, &target)?;
                Ok(json!({ "ok": true, "id": id, "target": target }))
            });
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/action") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let id = req_str(&v, "id")?;
                let action_id = req_str(&v, "actionId")?;
                crate::plugins::run_custom_action(app, &id, &action_id)
            });
            respond_result(&mut stream, res);
        }
        ("GET", "/plugins/importers") => {
            let res = crate::plugins::file_importers(app)
                .and_then(|list| serde_json::to_value(list).map_err(|e| e.to_string()));
            respond_result(&mut stream, res);
        }
        ("POST", "/plugins/import-file") => {
            let res = parse_json_body(&req.body).and_then(|v| {
                let file_path = req_str(&v, "filePath")?;
                let options = v.get("options").cloned();
                crate::plugins::import_file(app, &file_path, options)
            });
            respond_result(&mut stream, res);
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
    let dir = crate::cache_root(app)?
        .join("bridge-imports")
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

    let _ = app.emit("bridge://import", &payload);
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

    let _ = app.emit("bridge://import", &payload);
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

    let _ = app.emit("bridge://import", &payload);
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

/// Dispatch an untagged `{ "kind": "model"|"picture"|"sequence", ... }` import payload
/// returned by an external plugin file-importer script into the standard staging & UI queue.
pub fn execute_import_payload(app: &AppHandle, payload: Value) -> Result<Value, String> {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("Plugin import payload missing 'kind'")?;
    match kind {
        "model" => {
            let req: ImportModelReq =
                serde_json::from_value(payload).map_err(|e| format!("Invalid model import payload: {e}"))?;
            execute_import_model(app, req)
        }
        "picture" => {
            let req: ImportPictureReq =
                serde_json::from_value(payload).map_err(|e| format!("Invalid picture import payload: {e}"))?;
            execute_import_picture(app, req)
        }
        "sequence" => {
            let req: ImportSequenceReq =
                serde_json::from_value(payload).map_err(|e| format!("Invalid sequence import payload: {e}"))?;
            execute_import_sequence(app, req)
        }
        other => Err(format!("Unsupported import kind from plugin: {other}")),
    }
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


fn req_str(v: &Value, key: &str) -> Result<String, String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("Missing required '{key}'"))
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
                    Some("picture") => {
                        let has_frames = item
                            .get("frames")
                            .and_then(Value::as_array)
                            .is_some_and(|a| !a.is_empty());
                        if has_frames {
                            sequences += 1;
                        } else {
                            pictures += 1;
                        }
                    }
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

fn execute_status(app: &AppHandle) -> Value {
    let status = get_status(app);
    let plugins = crate::plugins::health_summary(app);
    let state = app.state::<crate::Studio>();
    let live_scene = state.live_scene.lock().unwrap().clone();
    let options = state.live_options.lock().unwrap().clone();
    let design_dir = state.live_design_dir.lock().unwrap().clone();
    let preset_id = state.live_preset_id.lock().unwrap().clone();
    let linked_keys = state.bridge().linked_keys();
    let counts = count_scene_items(live_scene.as_ref());

    json!({
        "bridge": status,
        "installedPlugins": plugins,
        "hasScene": live_scene.is_some(),
        "designDir": design_dir,
        "activePresetId": preset_id,
        "options": options,
        "linkedKeys": linked_keys,
        "itemCounts": counts,
    })
}

fn execute_get_scene(app: &AppHandle, design_dir: Option<&str>) -> Result<Value, String> {
    if let Some(dir) = design_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let (scene, resolved) = project::open(Path::new(dir))?;
        return Ok(json!({
            "hasScene": true,
            "scene": scene,
            "designDir": resolved.map(|p| p.to_string_lossy().into_owned()),
        }));
    }
    let state = app.state::<crate::Studio>();
    let live_scene = state.live_scene.lock().unwrap().clone();
    let options = state.live_options.lock().unwrap().clone();
    let dir = state.live_design_dir.lock().unwrap().clone();
    let preset_id = state.live_preset_id.lock().unwrap().clone();
    Ok(json!({
        "hasScene": live_scene.is_some(),
        "scene": live_scene,
        "options": options,
        "designDir": dir,
        "activePresetId": preset_id,
    }))
}

fn execute_scene_command(app: &AppHandle, mut args: Value) -> Result<Value, String> {
    let op = args
        .get("op")
        .and_then(Value::as_str)
        .ok_or("Missing required 'op'")?
        .to_string();

    let default_focus = matches!(op.as_str(), "new_design" | "open_design");
    let focus = args
        .as_object_mut()
        .and_then(|o| o.remove("focus"))
        .and_then(|v| v.as_bool())
        .unwrap_or(default_focus);

    match op.as_str() {
        "new_design" | "set_params" | "set_lighting" | "save_design" => {}
        "manage_position" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or("Missing required 'action'")?;
            if !matches!(action, "add" | "update" | "remove" | "select" | "reorder" | "duplicate") {
                return Err(format!("Invalid position action: {action}"));
            }
        }
        "manage_crop" => {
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
        }
        "update_item" => {
            req_str(&args, "id")?;
            if args.get("patch").is_none() {
                return Err("Missing required 'patch'".into());
            }
        }
        "reorder_item" | "remove_item" => {
            req_str(&args, "id")?;
        }
        "open_design" => {
            let path = req_str(&args, "path")?;
            if !Path::new(&path).exists() {
                return Err(format!("Design path does not exist: {path}"));
            }
        }
        _ => return Err(format!("Unknown scene command op: {op}")),
    }

    app.emit("bridge://scene-command", &args)
        .map_err(|e| e.to_string())?;
    if focus {
        focus_main_window(app);
    }
    Ok(json!({ "ok": true, "command": args }))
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

fn execute_render_preview(app: &AppHandle, args: Value) -> Result<Value, String> {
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
    let planned = data_area::plan_scene(&scene, &preset, preset.image_sectors(None))
        .ok()
        .flatten();
    let drawn = data_area::picture_preset(&preset, planned.as_ref());
    let shared = design::codebook_for(&scene, preset.channel_bit_length_nm * 1e-3);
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

    let mut summary = json!({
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

    if return_image {
        summary["pngBase64"] = json!(base64::engine::general_purpose::STANDARD.encode(&render.png_bytes));
    }

    Ok(summary)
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

    let disc_image = args
        .get("discImage")
        .or_else(|| args.get("discSectors"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let image_sectors = preset.image_sectors(disc_image);
    let shared = design::codebook_for(&scene, preset.channel_bit_length_nm * 1e-3);
    let planned = data_area::plan_scene(&scene, &preset, image_sectors)?;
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

fn update_burn_job(bridge: &BridgeState, f: impl FnOnce(&mut BridgeBurnStatus)) {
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
        return Err("Another bridge burn job is already running.".into());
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
    let auto_clean_iso = args.get("autoCleanIso").and_then(Value::as_bool).unwrap_or(true);

    let cache_dir = crate::iso_cache_dir(app)?;
    let iso_path = cache_dir.join("bridge-burn.iso").to_string_lossy().into_owned();
    let drive_id = drive_info.id.clone();
    let preset_id = preset.id.clone();
    let disc_image = (drive_info.image_sectors > 0).then_some(drive_info.image_sectors);
    let is_erasable = drive_info.disc == drive::DiscUse::Erasable;

    *bridge.burn_job.lock().unwrap() = Some(BridgeBurnStatus {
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
        auto_clean_iso,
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
            let image_sectors = preset.image_sectors(disc_image);
            let shared = design::codebook_for(&scene, preset.channel_bit_length_nm * 1e-3);
            let planned = data_area::plan_scene(&scene, &preset, image_sectors)?;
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
                drive::windows::burn(&drive_id, &iso_path, speed, verify, cancel.clone(), move |percent, phase_msg| {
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
        "autoCleanIso": auto_clean_iso,
        "isoPath": iso_path,
    }))
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
        let raw = b"POST /scene/command HTTP/1.1\r\nHOST: localhost:47821\r\nContent-Type: application/json\r\ncOnTeNt-LeNgTh: 15\r\n\r\n{\"hello\":\"ok!\"}extra";
        let mut cur = Cursor::new(&raw[..]);
        let req = read_http_request(&mut cur, 47821).expect("should parse valid HTTP request");
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/scene/command");
        assert_eq!(req.headers.get("content-type").map(String::as_str), Some("application/json"));
        assert_eq!(req.body, br#"{"hello":"ok!"}"#);
    }

    #[test]
    fn http_request_rejects_oversized_content_length_and_bad_host() {
        let too_big = format!(
            "POST /advisor HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: {}\r\n\r\n",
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
    fn count_scene_items_tallies_positions_models_pictures_and_sequences() {
        let scene = json!({
            "positions": [
                {
                    "items": [
                        { "kind": "model" },
                        { "kind": "picture", "frames": [] },
                        { "kind": "picture", "frames": [{ "id": "f2" }] }
                    ]
                },
                {
                    "items": [
                        { "kind": "sequence", "frames": ["a.png", "b.png"] }
                    ]
                }
            ]
        });
        assert_eq!(
            count_scene_items(Some(&scene)),
            json!({ "positions": 2, "models": 1, "pictures": 1, "sequences": 2 })
        );
        assert_eq!(
            count_scene_items(None),
            json!({ "positions": 0, "models": 0, "pictures": 0, "sequences": 0 })
        );
    }

    #[test]
    fn req_str_and_parse_json_body_validate_inputs() {
        assert_eq!(parse_json_body(b"  ").unwrap(), json!({}));
        assert!(parse_json_body(b"{bad").is_err());
        assert_eq!(req_str(&json!({ "id": " demo " }), "id").unwrap(), "demo");
        assert!(req_str(&json!({ "id": "  " }), "id").is_err());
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
        state.record_live_stage("plugin:live:model:Scene", d1.clone());
        state.record_live_stage("plugin:live:model:Scene", d2.clone());
        assert!(d1.exists());
        assert!(d2.exists());
        state.record_live_stage("plugin:live:model:Scene", d3.clone());
        assert!(!d1.exists(), "oldest stage dir should be pruned beyond 2 revisions");
        assert!(d2.exists());
        assert!(d3.exists());
        assert_eq!(state.linked_keys(), vec!["plugin:live:model:Scene"]);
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
                        let _ = stream.set_nonblocking(false);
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
    fn startup_coordination_focuses_same_desktop_and_takes_over_hidden_instance() {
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
