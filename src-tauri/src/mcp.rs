//! A door for an AI assistant: a Model Context Protocol server on this machine only, off until the
//! user opens it in the settings. It speaks the protocol and carries each tool's call to the page,
//! which holds the design; what the tools do is in `src/holo/aiTools.ts`.
//!
//! No tool here burns, erases, ejects, measures or stops a job, and none may be added: a disc is
//! written only when the user presses the button for it.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// One address for good, so what is pasted into an assistant's settings keeps working.
const PORT: u16 = 41837;
/// Longest a tool may take. A render waits for the design's solve, seconds on a slow machine.
const ANSWER_WAIT: Duration = Duration::from_secs(120);
const MAX_BODY: u64 = 8 << 20;
/// Versions of the protocol spoken here, newest first.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const TOOLS: &str = include_str!("mcp_tools.json");
const GUIDE: &str = include_str!("mcp_guide.md");

type Answer = Result<Value, String>;

#[derive(Default)]
pub struct Mcp {
    server: Mutex<Option<Arc<tiny_http::Server>>>,
    /// Why it is not running although it is turned on.
    trouble: Mutex<Option<String>>,
    next: AtomicU64,
    /// Calls the page has yet to answer.
    waiting: Mutex<HashMap<u64, mpsc::Sender<Answer>>>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Config {
    enabled: bool,
    token: String,
}

fn config(app: &AppHandle) -> Config {
    crate::data_file(app, "mcp.json").ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn keep(app: &AppHandle, c: &Config) -> Result<(), String> {
    let path = crate::data_file(app, "mcp.json")?;
    crate::write_atomic(&path, &serde_json::to_vec(c).map_err(|e| e.to_string())?)?;
    // The token lets a program change the design: for this user's eyes only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(serde::Serialize)]
pub struct McpState {
    enabled: bool,
    running: bool,
    url: String,
    token: String,
    trouble: Option<String>,
}

fn state_of(app: &AppHandle) -> McpState {
    let (c, m) = (config(app), app.state::<Mcp>());
    let running = m.server.lock().unwrap().is_some();
    let trouble = m.trouble.lock().unwrap().clone();
    McpState { enabled: c.enabled, running, url: format!("http://127.0.0.1:{PORT}/mcp"), token: c.token, trouble }
}

#[tauri::command]
pub fn mcp_state(app: AppHandle) -> McpState {
    state_of(&app)
}

/// Open or close the door. `renew` makes a new token, shutting out whoever had the old one.
#[tauri::command]
pub async fn mcp_enable(app: AppHandle, on: bool, renew: Option<bool>) -> Result<McpState, String> {
    crate::blocking(move || {
        let mut c = config(&app);
        if c.token.is_empty() || renew.unwrap_or(false) {
            c.token = new_token()?;
        }
        c.enabled = on;
        keep(&app, &c)?;
        stop(&app);
        // Just closed, the port can take a moment to be free again.
        for _ in 0..20 {
            start_if_enabled(&app);
            if app.state::<Mcp>().trouble.lock().unwrap().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(state_of(&app))
    })
    .await
}

/// The page's answer to the call `id`.
#[tauri::command]
pub fn mcp_reply(mcp: State<Mcp>, id: u64, result: Option<Value>, error: Option<String>) {
    if let Some(to) = mcp.waiting.lock().unwrap().remove(&id) {
        let _ = to.send(match error {
            Some(e) => Err(e),
            None => Ok(result.unwrap_or(Value::Null)),
        });
    }
}

fn stop(app: &AppHandle) {
    if let Some(s) = app.state::<Mcp>().server.lock().unwrap().take() {
        s.unblock();
    }
}

pub fn start_if_enabled(app: &AppHandle) {
    let c = config(app);
    let mcp = app.state::<Mcp>();
    *mcp.trouble.lock().unwrap() = None;
    if !c.enabled || c.token.is_empty() {
        return;
    }
    match tiny_http::Server::http(("127.0.0.1", PORT)) {
        Ok(server) => {
            let server = Arc::new(server);
            *mcp.server.lock().unwrap() = Some(server.clone());
            let page = app.clone();
            serve(server, PORT, c.token, Arc::new(move |name: &str, args: Value| ask_page(&page, name, args)));
        }
        Err(e) => *mcp.trouble.lock().unwrap() = Some(e.to_string()),
    }
}

/// Hand a tool's call to the page and wait for its answer.
fn ask_page(app: &AppHandle, name: &str, args: Value) -> Answer {
    let mcp = app.state::<Mcp>();
    let id = mcp.next.fetch_add(1, Ordering::Relaxed);
    let (tell, told) = mpsc::channel();
    mcp.waiting.lock().unwrap().insert(id, tell);
    let sent = app.emit("mcp://call", json!({ "id": id, "name": name, "args": args })).map_err(|e| e.to_string());
    let answer = sent.and_then(|()| told.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| Err("Discratcher did not answer in time".into())));
    mcp.waiting.lock().unwrap().remove(&id);
    answer
}

type Call = Arc<dyn Fn(&str, Value) -> Answer + Send + Sync>;

fn serve(server: Arc<tiny_http::Server>, port: u16, token: String, call: Call) {
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let (token, call) = (token.clone(), call.clone());
            // A render takes seconds; a ping meanwhile is still answered.
            std::thread::spawn(move || answer(request, port, &token, &call));
        }
    });
}

fn answer(mut request: tiny_http::Request, port: u16, token: &str, call: &Call) {
    let (status, body) = match refusal(&request, port, token) {
        Some(status) => (status, None),
        None => {
            let mut text = String::new();
            match request.as_reader().take(MAX_BODY + 1).read_to_string(&mut text) {
                Ok(n) if n as u64 > MAX_BODY => (413, None),
                Err(_) => (400, None),
                Ok(_) => match serde_json::from_str(&text) {
                    Err(e) => (400, Some(failure(Value::Null, -32700, &e.to_string()))),
                    // Notifications have no answer.
                    Ok(message) => reply(&message, &**call).map_or((202, None), |v| (200, Some(v))),
                },
            }
        }
    };
    let header = |name: &str, value: &str| tiny_http::Header::from_bytes(name, value).expect("a plain header");
    let mut response = tiny_http::Response::from_string(body.map_or(String::new(), |b| b.to_string())).with_status_code(status).with_header(header("Content-Type", "application/json"));
    if status == 401 {
        response = response.with_header(header("WWW-Authenticate", "Bearer"));
    }
    if status == 405 {
        response = response.with_header(header("Allow", "POST"));
    }
    let _ = request.respond(response);
}

/// Who is not let in, as an HTTP status. A web page the user visits could reach this address too,
/// under a name of its own or with its origin named: neither passes, whatever it knows.
fn refusal(request: &tiny_http::Request, port: u16, token: &str) -> Option<u16> {
    let header = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
    let here = |host: &str| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    if !header("Host").is_some_and(here) || header("Origin").is_some_and(|o| !o.strip_prefix("http://").is_some_and(here)) {
        return Some(403);
    }
    if request.url().split('?').next() != Some("/mcp") {
        return Some(404);
    }
    let given = header("Authorization").and_then(|a| a.strip_prefix("Bearer ")).unwrap_or("");
    // Compared in full whatever differs, so the time taken tells nothing.
    let differs = given.bytes().zip(token.bytes()).fold(given.len() ^ token.len(), |d, (a, b)| d | (a ^ b) as usize);
    if token.is_empty() || differs != 0 {
        return Some(401);
    }
    // No stream of its own to offer on GET, and no session to end on DELETE.
    (*request.method() != tiny_http::Method::Post).then_some(405)
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to one message, or to several sent together; none to a notification.
fn reply(message: &Value, call: &dyn Fn(&str, Value) -> Answer) -> Option<Value> {
    if let Some(all) = message.as_array() {
        let answers: Vec<Value> = all.iter().filter_map(|m| reply(m, call)).collect();
        return (!answers.is_empty()).then(|| Value::Array(answers));
    }
    let id = message.get("id")?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str()? {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            json!({
                "protocolVersion": VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "discratcher", "title": "Discratcher", "version": env!("CARGO_PKG_VERSION") },
                "instructions": GUIDE,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools().as_array().is_some_and(|t| t.iter().any(|t| t["name"] == name)) {
                return Some(failure(id, -32602, &format!("Unknown tool: {name}")));
            }
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            // What a tool could not do is for the assistant to read, not a broken protocol.
            call(name, args).unwrap_or_else(|e| json!({ "content": [{ "type": "text", "text": e }], "isError": true }))
        }
        other => return Some(failure(id, -32601, &format!("Unknown method: {other}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Value {
    serde_json::from_str(TOOLS).expect("mcp_tools.json is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpStream;

    fn echo(name: &str, args: Value) -> Answer {
        if name == "undo" { Err("nothing to undo".into()) } else { Ok(json!({ "content": [{ "type": "text", "text": args.to_string() }] })) }
    }

    #[test]
    fn it_speaks_the_protocol() {
        let hello = reply(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }), &echo).unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        assert!(hello["result"]["capabilities"]["tools"].is_object());
        let newer = reply(&json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2099-01-01" } }), &echo).unwrap();
        assert_eq!(newer["result"]["protocolVersion"], VERSIONS[0]);
        assert!(reply(&json!({ "method": "notifications/initialized" }), &echo).is_none());
        let done = reply(&json!({ "id": "a", "method": "tools/call", "params": { "name": "get_design", "arguments": { "x": 1 } } }), &echo).unwrap();
        assert_eq!((&done["id"], &done["result"]["content"][0]["text"]), (&json!("a"), &json!("{\"x\":1}")));
        let failed = reply(&json!({ "id": 2, "method": "tools/call", "params": { "name": "undo" } }), &echo).unwrap();
        assert_eq!(failed["result"]["isError"], true);
        assert_eq!(reply(&json!({ "id": 3, "method": "nope" }), &echo).unwrap()["error"]["code"], -32601);
    }

    /// An assistant can design, but never touch a disc: not by a tool listed, nor by one guessed.
    #[test]
    fn no_tool_touches_a_disc() {
        let tools = tools();
        let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for word in ["burn", "erase", "eject", "calibrat", "cancel", "write", "delete", "job"] {
            assert!(!names.iter().any(|n| n.contains(word)), "{word}: {names:?}");
        }
        for t in tools.as_array().unwrap() {
            assert!(t["description"].as_str().is_some_and(|d| d.len() > 20) && t["inputSchema"]["type"] == "object", "{t}");
        }
        let never = |name: &str, _: Value| -> Answer { panic!("{name} reached the page") };
        for name in ["burn_iso_to_drive", "eject_disc", "start_calibration", "cancel_job", ""] {
            let got = reply(&json!({ "id": 1, "method": "tools/call", "params": { "name": name } }), &never).unwrap();
            assert_eq!(got["error"]["code"], -32602);
        }
    }

    #[test]
    fn only_this_machine_with_the_token_is_let_in() {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        serve(server.clone(), port, "secret".into(), Arc::new(echo));
        let ask = |head: &str, method: &str, path: &str| -> u16 {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "{method} {path} HTTP/1.1\r\nConnection: close\r\n{head}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text.split(' ').nth(1).unwrap().parse().unwrap()
        };
        let host = format!("Host: 127.0.0.1:{port}\r\n");
        let key = "Authorization: Bearer secret\r\n";
        assert_eq!(ask(&format!("{host}{key}"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("Host: localhost:{port}\r\n{key}"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("{host}{key}"), "GET", "/mcp"), 405);
        assert_eq!(ask(&format!("{host}{key}"), "POST", "/other"), 404);
        assert_eq!(ask(&host, "POST", "/mcp"), 401);
        assert_eq!(ask(&format!("{host}Authorization: Bearer secre\r\n"), "POST", "/mcp"), 401);
        assert_eq!(ask(&format!("{host}Authorization: Bearer secrets\r\n"), "POST", "/mcp"), 401);
        assert_eq!(ask(&format!("Host: evil.example:{port}\r\n{key}"), "POST", "/mcp"), 403);
        assert_eq!(ask(&format!("{host}{key}Origin: https://evil.example\r\n"), "POST", "/mcp"), 403);
        server.unblock();
    }
}
