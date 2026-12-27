//! A door for an AI assistant: a Model Context Protocol server on this machine only, off until the
//! user opens it in the settings. It speaks the protocol and carries each tool's call to the page,
//! which holds the design; what the tools do is in `src/holo/aiTools.ts` and `discTools.ts`.
//!
//! The tools that burn, erase, eject, measure or stop a job stay shut until the user turns on
//! `Allow::disc`, which no update may turn on for them: anything on this machine can connect.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// The port until the user chooses another. Never picked by itself: an assistant is set up with it.
const DEFAULT_PORT: u16 = 41837;
/// Ports below this belong to the system.
const LOWEST_PORT: u16 = 1024;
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

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Config {
    enabled: bool,
    port: u16,
    /// Absent from settings kept before there was a choice: all of it then stays allowed.
    allow: Allow,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: false, port: DEFAULT_PORT, allow: Allow::default() }
    }
}

/// What the user lets an assistant do.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Allow {
    view: bool,
    edit: bool,
    render: bool,
    /// Opening and saving designs, and exporting an image.
    files: bool,
    /// Choosing a calibration, and opening the burn page for the user to start.
    prepare: bool,
    /// Burning, erasing, ejecting, measuring and stopping, with no button pressed.
    disc: bool,
}

impl Default for Allow {
    fn default() -> Self {
        Self { view: true, edit: true, render: true, files: true, prepare: true, disc: false }
    }
}

impl Allow {
    const NONE: Self = Self { view: false, edit: false, render: false, files: false, prepare: false, disc: false };

    /// Whether `tool` may be used; one not known here may not. Changing a design takes its items'
    /// ids and gives their settings back, so it needs viewing too; so does opening one, which shows it,
    /// and starting a job, which is followed with `get_job`.
    fn permits(self, tool: &str) -> bool {
        match tool {
            "get_design" | "get_setup" | "list_calibrations" | "get_job" => self.view,
            "new_design" | "update_design" | "set_design" | "add_item" | "update_item" | "add_group" | "update_group" | "add_crop" | "update_crop" | "remove_items" | "make_parallax" | "undo" | "redo" => {
                self.view && self.edit
            }
            "render" | "export_render" => self.render,
            "list_designs" | "open_design" | "save_design" | "export_iso" => self.view && self.files,
            "use_calibration" | "prepare_burn" => self.view && self.prepare,
            "burn_disc" | "erase_disc" | "eject_disc" | "measure_disc" | "stop_job" => self.view && self.disc,
            _ => false,
        }
    }
}

fn config(app: &AppHandle) -> Config {
    crate::data_file(app, "mcp.json").ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn keep(app: &AppHandle, c: &Config) -> Result<(), String> {
    let path = crate::data_file(app, "mcp.json")?;
    crate::write_atomic(&path, &serde_json::to_vec(c).map_err(|e| e.to_string())?)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpState {
    enabled: bool,
    running: bool,
    port: u16,
    default_port: u16,
    url: String,
    allow: Allow,
    trouble: Option<String>,
}

fn state_of(app: &AppHandle) -> McpState {
    let (c, m) = (config(app), app.state::<Mcp>());
    let running = m.server.lock().unwrap().is_some();
    let trouble = m.trouble.lock().unwrap().clone();
    McpState { enabled: c.enabled, running, port: c.port, default_port: DEFAULT_PORT, url: format!("http://127.0.0.1:{}/mcp", c.port), allow: c.allow, trouble }
}

#[tauri::command]
pub fn mcp_state(app: AppHandle) -> McpState {
    state_of(&app)
}

/// Open or close the door.
#[tauri::command]
pub async fn mcp_enable(app: AppHandle, on: bool) -> Result<McpState, String> {
    reopen(app, move |c| c.enabled = on).await
}

/// Choose the port; what was set up with the old one has to be set up again.
#[tauri::command]
pub async fn mcp_port(app: AppHandle, port: u16) -> Result<McpState, String> {
    if port < LOWEST_PORT {
        return Err(format!("端口须在 {LOWEST_PORT} 到 {} 之间", u16::MAX));
    }
    reopen(app, move |c| c.port = port).await
}

/// Change the settings and start again with them.
async fn reopen(app: AppHandle, change: impl FnOnce(&mut Config) + Send + 'static) -> Result<McpState, String> {
    crate::blocking(move || {
        let mut c = config(&app);
        change(&mut c);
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

/// Choose what an assistant may do. It holds from the next call on, for those already connected too.
#[tauri::command]
pub fn mcp_allow(app: AppHandle, allow: Allow) -> Result<McpState, String> {
    let mut c = config(&app);
    c.allow = allow;
    keep(&app, &c)?;
    Ok(state_of(&app))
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
    if !c.enabled {
        return;
    }
    match tiny_http::Server::http(("127.0.0.1", c.port)) {
        Ok(server) => {
            let server = Arc::new(server);
            *mcp.server.lock().unwrap() = Some(server.clone());
            let page = app.clone();
            let allowed = move || {
                let c = config(&page);
                if c.enabled { c.allow } else { Allow::NONE }
            };
            let page = app.clone();
            serve(server, c.port, Arc::new(allowed), Arc::new(move |name: &str, args: Value| ask_page(&page, name, args)));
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
type Allowed = Arc<dyn Fn() -> Allow + Send + Sync>;

fn serve(server: Arc<tiny_http::Server>, port: u16, allowed: Allowed, call: Call) {
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let (allowed, call) = (allowed.clone(), call.clone());
            // A render takes seconds; a ping meanwhile is still answered.
            std::thread::spawn(move || answer(request, port, &allowed, &call));
        }
    });
}

fn answer(mut request: tiny_http::Request, port: u16, allowed: &Allowed, call: &Call) {
    let (status, body) = match refusal(&request, port) {
        Some(status) => (status, None),
        None => {
            let mut text = String::new();
            match request.as_reader().take(MAX_BODY + 1).read_to_string(&mut text) {
                Ok(n) if n as u64 > MAX_BODY => (413, None),
                Err(_) => (400, None),
                Ok(_) => match serde_json::from_str(&text) {
                    Err(e) => (400, Some(failure(Value::Null, -32700, &e.to_string()))),
                    // Notifications have no answer.
                    Ok(message) => reply(&message, allowed(), &**call).map_or((202, None), |v| (200, Some(v))),
                },
            }
        }
    };
    let header = |name: &str, value: &str| tiny_http::Header::from_bytes(name, value).expect("a plain header");
    let mut response = tiny_http::Response::from_string(body.map_or(String::new(), |b| b.to_string())).with_status_code(status).with_header(header("Content-Type", "application/json"));
    if status == 405 {
        response = response.with_header(header("Allow", "POST"));
    }
    let _ = request.respond(response);
}

/// Who is not let in, as an HTTP status. There is no password, so this is all that keeps out a web
/// page the user visits, which can reach this address too: under a name of its own, with its origin
/// named, or with a form's content type, the only kinds it may send without asking first.
fn refusal(request: &tiny_http::Request, port: u16) -> Option<u16> {
    let header = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
    let here = |host: &str| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    if !header("Host").is_some_and(here) || header("Origin").is_some_and(|o| !o.strip_prefix("http://").is_some_and(here)) {
        return Some(403);
    }
    if request.url().split('?').next() != Some("/mcp") {
        return Some(404);
    }
    // No stream of its own to offer on GET, and no session to end on DELETE.
    if *request.method() != tiny_http::Method::Post {
        return Some(405);
    }
    let kind = header("Content-Type").and_then(|c| c.split(';').next()).unwrap_or("");
    (!kind.trim().eq_ignore_ascii_case("application/json")).then_some(415)
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to one message, or to several sent together; none to a notification.
fn reply(message: &Value, allow: Allow, call: &dyn Fn(&str, Value) -> Answer) -> Option<Value> {
    if let Some(all) = message.as_array() {
        let answers: Vec<Value> = all.iter().filter_map(|m| reply(m, allow, call)).collect();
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
            // Still listed: a connected assistant could not be told of a list that changed.
            if !allow.permits(name) {
                return Some(json!({ "jsonrpc": "2.0", "id": id, "result": refused(name) }));
            }
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            // What a tool could not do is for the assistant to read, not a broken protocol.
            call(name, args).unwrap_or_else(|e| trouble_with(&e))
        }
        other => return Some(failure(id, -32601, &format!("Unknown method: {other}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn trouble_with(why: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": why }], "isError": true })
}

fn refused(tool: &str) -> Value {
    trouble_with(&format!("The person has not allowed {tool}. They can turn it on in Discratcher, under Settings > MCP and models."))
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
        let hello = reply(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }), Allow::default(), &echo).unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        assert!(hello["result"]["capabilities"]["tools"].is_object());
        let newer = reply(&json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2099-01-01" } }), Allow::default(), &echo).unwrap();
        assert_eq!(newer["result"]["protocolVersion"], VERSIONS[0]);
        assert!(reply(&json!({ "method": "notifications/initialized" }), Allow::default(), &echo).is_none());
        let done = reply(&json!({ "id": "a", "method": "tools/call", "params": { "name": "get_design", "arguments": { "x": 1 } } }), Allow::default(), &echo).unwrap();
        assert_eq!((&done["id"], &done["result"]["content"][0]["text"]), (&json!("a"), &json!("{\"x\":1}")));
        let failed = reply(&json!({ "id": 2, "method": "tools/call", "params": { "name": "undo" } }), Allow::default(), &echo).unwrap();
        assert_eq!(failed["result"]["isError"], true);
        assert_eq!(reply(&json!({ "id": 3, "method": "nope" }), Allow::default(), &echo).unwrap()["error"]["code"], -32601);
    }

    const ALL: Allow = Allow { disc: true, ..DEFAULT };
    const DEFAULT: Allow = Allow { view: true, edit: true, render: true, files: true, prepare: true, disc: false };

    /// Until the user allows it an assistant can design but not touch a disc: not by a tool listed, nor by one guessed.
    #[test]
    fn no_tool_touches_a_disc_unasked() {
        assert_eq!(Allow::default(), DEFAULT);
        for t in tools().as_array().unwrap() {
            assert!(t["description"].as_str().is_some_and(|d| d.len() > 20) && t["inputSchema"]["type"] == "object", "{t}");
        }
        let never = |name: &str, _: Value| -> Answer { panic!("{name} reached the page") };
        for name in ["burn_disc", "erase_disc", "eject_disc", "measure_disc", "stop_job"] {
            let got = reply(&json!({ "id": 1, "method": "tools/call", "params": { "name": name } }), Allow::default(), &never).unwrap();
            assert_eq!(got["result"]["isError"], true, "{name}");
        }
        for name in ["burn_iso_to_drive", "start_calibration", "cancel_job", ""] {
            let got = reply(&json!({ "id": 1, "method": "tools/call", "params": { "name": name } }), ALL, &never).unwrap();
            assert_eq!(got["error"]["code"], -32602);
        }
    }

    #[test]
    fn only_what_is_allowed_reaches_the_page() {
        let used = |allow: Allow| -> Vec<String> {
            let tools = tools();
            let names = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string());
            names
                .filter(|name| {
                    let reached = std::cell::Cell::new(false);
                    let page = |_: &str, _: Value| -> Answer {
                        reached.set(true);
                        Ok(json!({}))
                    };
                    let got = reply(&json!({ "id": 1, "method": "tools/call", "params": { "name": name } }), allow, &page).unwrap();
                    assert_eq!(got["result"]["isError"] == true, !reached.get(), "{name}");
                    reached.get()
                })
                .collect()
        };
        // Every tool listed belongs to something the user can choose.
        assert_eq!(used(ALL).len(), tools().as_array().unwrap().len());
        assert!(used(Allow { disc: true, ..Allow::NONE }).is_empty());
        assert!(used(Allow { prepare: true, ..Allow::NONE }).is_empty());
        assert_eq!(used(Allow { view: true, prepare: true, ..Allow::NONE }), ["get_design", "get_setup", "list_calibrations", "use_calibration", "prepare_burn", "get_job"]);
        assert!(used(Allow::NONE).is_empty());
        assert_eq!(used(Allow { view: true, ..Allow::NONE }), ["get_design", "get_setup", "list_calibrations", "get_job"]);
        assert_eq!(used(Allow { render: true, ..Allow::NONE }), ["render", "export_render"]);
        assert_eq!(used(Allow { view: true, files: true, ..Allow::NONE }), ["get_design", "get_setup", "list_designs", "open_design", "save_design", "list_calibrations", "export_iso", "get_job"]);
        assert!(used(Allow { files: true, ..Allow::NONE }).is_empty());
        assert!(!used(Allow { files: false, ..Allow::default() }).iter().any(|n| n.ends_with("_designs") || n == "open_design" || n == "save_design"));
        assert!(used(Allow { edit: true, ..Allow::NONE }).is_empty());
    }

    #[test]
    fn settings_from_before_keep_working() {
        // With the token there once was, and from before there was a choice, or that of files or discs:
        // what reaches a disc stays shut.
        let c: Config = serde_json::from_str(r#"{"enabled":true,"token":"x"}"#).unwrap();
        assert_eq!((c.enabled, c.port, c.allow), (true, DEFAULT_PORT, Allow::default()));
        let c: Config = serde_json::from_str(r#"{"enabled":true,"token":"x","allow":{"view":true,"edit":false,"render":true}}"#).unwrap();
        assert_eq!(c.allow, Allow { edit: false, ..Allow::default() });
        assert!(!serde_json::to_string(&c).unwrap().contains("token"));
    }

    /// The page answers every tool listed, and nothing it answers is left unlisted.
    #[test]
    fn the_page_has_every_tool() {
        fn tools_in<'a>(page: &'a str, first: &str) -> &'a str {
            &page[page.find(&format!("  return {{\n    {first}")).expect("the tools")..]
        }
        let ai_page = include_str!("../../src/holo/aiTools.ts").replace("\r\n", "\n");
        let disc_page = include_str!("../../src/holo/discTools.ts").replace("\r\n", "\n");
        let mut made: Vec<&str> = tools_in(&ai_page, "get_design:")
            .lines()
            .chain(tools_in(&disc_page, "async list_calibrations(").lines())
            .filter_map(|l| l.strip_prefix("    ").filter(|l| !l.starts_with(' ')))
            .filter_map(|l| l.strip_prefix("async ").and_then(|l| l.split_once('(')).or_else(|| l.split_once(": async ")).map(|(name, _)| name))
            .collect();
        let tools = tools();
        let mut listed: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        listed.sort();
        made.sort();
        assert_eq!(made, listed);
    }

    #[test]
    fn only_this_machine_is_let_in() {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        serve(server.clone(), port, Arc::new(Allow::default), Arc::new(echo));
        let ask = |head: &str, method: &str, path: &str| -> u16 {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "{method} {path} HTTP/1.1\r\nConnection: close\r\n{head}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text.split(' ').nth(1).unwrap().parse().unwrap()
        };
        let host = format!("Host: 127.0.0.1:{port}\r\n");
        let json = "Content-Type: application/json\r\n";
        assert_eq!(ask(&format!("{host}{json}"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("Host: localhost:{port}\r\n{json}"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("{host}{json}Origin: http://localhost:{port}\r\n"), "POST", "/mcp"), 200);
        // Set up when there was a token, and still sending it.
        assert_eq!(ask(&format!("{host}{json}Authorization: Bearer old\r\n"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("{host}Content-Type: Application/JSON; charset=utf-8\r\n"), "POST", "/mcp"), 200);
        assert_eq!(ask(&format!("{host}{json}"), "GET", "/mcp"), 405);
        assert_eq!(ask(&format!("{host}{json}"), "POST", "/other"), 404);
        // What a web page can send without asking first.
        for kind in ["", "Content-Type: text/plain\r\n", "Content-Type: text/plain; x=application/json\r\n", "Content-Type: application/x-www-form-urlencoded\r\n"] {
            assert_eq!(ask(&format!("{host}{kind}"), "POST", "/mcp"), 415, "{kind}");
        }
        assert_eq!(ask(json, "POST", "/mcp"), 403);
        assert_eq!(ask(&format!("Host: evil.example:{port}\r\n{json}"), "POST", "/mcp"), 403);
        for origin in ["https://evil.example", "http://localhost:1", "null"] {
            assert_eq!(ask(&format!("{host}{json}Origin: {origin}\r\n"), "POST", "/mcp"), 403, "{origin}");
            // Nor is it told it may ask again.
            assert_eq!(ask(&format!("{host}Origin: {origin}\r\nAccess-Control-Request-Method: POST\r\n"), "OPTIONS", "/mcp"), 403);
        }
        server.unblock();
    }
}
