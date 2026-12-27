//! The MCP server over standard input and output (mcp/server.py and the parts of the `mcp` package that a client
//! can see). Local tools run one at a time, in the order of their requests. Cloud tools run beside them.
pub mod tools;
pub mod validate;
pub mod wire;

use base::json::{self, Json};
use cloud::python::field;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

const SERVER: &str = include_str!("server.json");
const VIEWER: &str = include_str!("image_viewer.html");

const CLOSED_LOCAL: [&str; 22] = ["render", "deliver_image", "import_cad", "inspect", "run", "run_status", "promote", "changes_list",
    "changes_show", "changes_compare", "changes_restore", "changes_repair", "viewer", "view", "review_list", "review_show",
    "review_comment", "review_reply", "review_mark_addressed", "review_resolve", "review_reopen", "feedback"];

struct Output {
    /// The requests of cloud tools that have no response yet.
    running: Mutex<Vec<String>>,
    writer: Mutex<()>,
}

impl Output {
    fn send(&self, message: &Json) {
        let line = wire::line(message);
        let guard = self.writer.lock();
        let mut out = std::io::stdout();
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
        drop(guard);
    }

    /// Takes a request off the list; false if it was canceled.
    fn finish(&self, key: &str) -> bool {
        let mut running = self.running.lock().unwrap();
        match running.iter().position(|k| k.as_str() == key) { Some(i) => { running.remove(i); true } None => false }
    }
}

fn response(id: &Json, result: Json) -> Json { json::obj(vec![("jsonrpc", "2.0".into()), ("id", id.clone()), ("result", result)]) }

fn failure(id: &Json, code: i64, message: &str, data: Option<&str>) -> Json {
    let mut error = json::obj(vec![("code", Json::Int(code)), ("message", message.into())]);
    if let Some(d) = data { error.set("data", d.into()); }
    json::obj(vec![("jsonrpc", "2.0".into()), ("id", id.clone()), ("error", error)])
}

/// What the server logs when a line is not a message.
fn complaint() -> Json {
    json::obj(vec![("method", "notifications/message".into()),
        ("params", json::obj(vec![("level", "error".into()), ("logger", "mcp.server.exception_handler".into()), ("data", "Internal Server Error".into())])),
        ("jsonrpc", "2.0".into())])
}

fn is_text(value: &Json) -> bool { value.str().is_some() }
fn is_url(value: &Json) -> bool {
    match value.str() {
        Some(s) => s.split_once(':').map(|(scheme, _)| !scheme.is_empty() && scheme.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))).unwrap_or(false),
        None => false,
    }
}
fn optional(value: &Json, check: fn(&Json) -> bool) -> bool { value.is_null() || check(value) }

/// Whether the request is one of the protocol's, with parameters of the right shape.
fn known(method: &str, params: &Json) -> bool {
    let p = |k: &str| field(params, k);
    let object = params.is_obj();
    match method {
        "ping" => true,
        "tools/list" | "resources/list" | "prompts/list" | "resources/templates/list" | "tasks/list" => optional(p("cursor"), is_text),
        "initialize" => object && (is_text(p("protocolVersion")) || p("protocolVersion").int().is_some()) && p("capabilities").is_obj()
            && is_text(field(p("clientInfo"), "name")) && is_text(field(p("clientInfo"), "version")),
        "tools/call" => object && is_text(p("name")) && optional(p("arguments"), Json::is_obj),
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => object && is_url(p("uri")),
        "prompts/get" => object && is_text(p("name")) && optional(p("arguments"), Json::is_obj),
        "logging/setLevel" => object && matches!(p("level").str(), Some("debug") | Some("info") | Some("notice") | Some("warning")
            | Some("error") | Some("critical") | Some("alert") | Some("emergency")),
        "completion/complete" => object && p("ref").is_obj() && p("argument").is_obj(),
        "tasks/get" | "tasks/result" | "tasks/cancel" => object && is_text(p("taskId")),
        _ => false,
    }
}

struct Server {
    data: Json,
    output: Arc<Output>,
    ready: bool,
    /// Whether the client says that it can show the image viewer.
    viewer: bool,
}

impl Server {
    fn tool(&self, name: &str) -> Option<&Json> {
        field(&self.data, "tools").items().iter().find(|t| field(t, "name").str() == Some(name))
    }

    fn call(&self, id: &Json, params: &Json) {
        let name = field(params, "name").str().unwrap_or("").to_string();
        let given = if field(params, "arguments").is_obj() { field(params, "arguments").clone() } else { Json::Obj(Vec::new()) };
        let refuse = |message: &str| self.output.send(&response(id, tools::text_result(message, true)));
        for key in ["experimental_geometry_search", "experimental_inspect", "experimental_changes"] {
            if let Some(v) = given.get(key) {
                if v.bool().is_none() { return refuse(&format!("Invalid {} arguments: {} must be a boolean.", name, key)); }
            }
        }
        let tool = match self.tool(&name) { Some(t) => t, None => return refuse(&format!("Unknown tool: {}", name)) };
        let cloud_tool = name.starts_with("cloud_");
        if cloud_tool || CLOSED_LOCAL.iter().any(|n| *n == name.as_str()) {
            let mut schema = field(tool, "inputSchema").clone();
            schema.set("additionalProperties", false.into());
            if !validate::conforms(&given, &schema) {
                return refuse(&if cloud_tool { "Invalid cloud arguments. Use the tool's declared parameters; local-only options are unavailable.".to_string() }
                    else { format!("Invalid {} arguments. Use the tool's declared parameters.", name) });
            }
        }
        let arguments = match validate::arguments(&name, field(field(&self.data, "args"), &name), &given) {
            Ok(a) => a,
            Err(message) => return refuse(&format!("Error executing tool {}: {}", name, message)),
        };
        if cloud_tool {
            let key = id.dumps();
            self.output.running.lock().unwrap().push(key.clone());
            let output = self.output.clone();
            let id = id.clone();
            let _ = std::thread::spawn(move || {
                let result = tools::cloud(&name, &arguments);
                if output.finish(&key) { output.send(&response(&id, result)); }
            });
            return;
        }
        match tools::call(&name, &arguments, self.viewer) {
            Ok(result) => self.output.send(&response(id, result)),
            Err(message) => refuse(&format!("Error executing tool {}: {}", name, message)),
        }
    }

    fn request(&mut self, id: &Json, method: &str, params: &Json) {
        let invalid = failure(id, -32602, "Invalid request parameters", Some(""));
        if !known(method, params) { return self.output.send(&invalid); }
        if method == "initialize" {
            let mut result = field(&self.data, "initialize").clone();
            let asked = field(params, "protocolVersion");
            if matches!(asked.str(), Some("2024-11-05") | Some("2025-03-26") | Some("2025-06-18") | Some("2025-11-25")) {
                result.set("protocolVersion", asked.clone());
            }
            let capabilities = field(params, "capabilities");
            let ui = match capabilities.some("extensions").and_then(|e| e.some("io.modelcontextprotocol/ui")) {
                Some(v) => Some(v),
                None => capabilities.some("experimental").and_then(|e| e.some("io.modelcontextprotocol/ui")),
            };
            let mime = field(field(&self.data, "viewer"), "mimeType");
            self.viewer = ui.map(|u| field(u, "mimeTypes").items().iter().any(|m| m == mime)).unwrap_or(false);
            self.ready = true;
            return self.output.send(&response(id, result));
        }
        if method == "ping" { return self.output.send(&response(id, Json::Obj(Vec::new()))); }
        if !self.ready { return self.output.send(&invalid); }
        let listed = |key: &str, value: Json| response(id, json::obj(vec![(key, value)]));
        match method {
            "tools/list" => self.output.send(&listed("tools", field(&self.data, "tools").clone())),
            "resources/list" => self.output.send(&listed("resources", field(&self.data, "resources").clone())),
            "resources/templates/list" => self.output.send(&listed("resourceTemplates", Json::Arr(Vec::new()))),
            "prompts/list" => self.output.send(&listed("prompts", Json::Arr(Vec::new()))),
            "prompts/get" => self.output.send(&failure(id, 0, &format!("Unknown prompt: {}", field(params, "name").str().unwrap_or("")), None)),
            "resources/read" => {
                let mut uri = field(params, "uri").str().unwrap_or("").to_string();
                // A web address without a path gets one when it is parsed.
                if let Some((scheme, rest)) = uri.split_once("://") {
                    if (scheme == "http" || scheme == "https") && !rest.contains('/') { uri.push('/'); }
                }
                if field(field(&self.data, "viewer"), "uri").str() != Some(uri.as_str()) {
                    return self.output.send(&failure(id, 0, &format!("Unknown resource: {}", uri), None));
                }
                let resource = &field(&self.data, "resources").items()[0];
                let content = json::obj(vec![("uri", uri.into()), ("mimeType", field(resource, "mimeType").clone()),
                    ("_meta", field(resource, "_meta").clone()), ("text", VIEWER.into())]);
                self.output.send(&listed("contents", Json::Arr(vec![content])))
            }
            "tools/call" => self.call(id, params),
            _ => self.output.send(&failure(id, -32601, "Method not found", None)),
        }
    }

    fn line(&mut self, text: &str) {
        let message = match json::parse(text) { Ok(m) => m, Err(_) => return self.output.send(&complaint()) };
        if !message.is_obj() || field(&message, "jsonrpc").str() != Some("2.0") { return self.output.send(&complaint()); }
        let params = field(&message, "params");
        let id = message.get("id");
        if let Some(method) = field(&message, "method").str() {
            if params.is_null() || params.is_obj() {
                match id {
                    Some(Json::Int(_)) | Some(Json::Str(_)) => {
                        let id = id.cloned().unwrap_or(Json::Null);
                        return self.request(&id, method, params);
                    }
                    // Without a usable id, the message is a notification.
                    _ => {
                        if method == "notifications/cancelled" {
                            if let Some(target) = params.some("requestId") {
                                if self.output.finish(&target.dumps()) { self.output.send(&failure(target, 0, "Request cancelled", None)); }
                            }
                        }
                        return;
                    }
                }
            }
        }
        // A response to a request that this server never sends, or no message at all.
        self.output.send(&complaint())
    }
}

/// Reads requests until standard input ends. Cloud calls that still run then are dropped, as in Python.
pub fn serve() {
    let output = Arc::new(Output { running: Mutex::new(Vec::new()), writer: Mutex::new(()) });
    let mut server = Server { data: json::parse(SERVER).unwrap_or(Json::Null), output, ready: false, viewer: false };
    let input = std::io::stdin();
    let mut reader = input.lock();
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let text = String::from_utf8_lossy(&bytes).to_string();
        server.line(text.trim_end_matches(|c: char| c == '\n' || c == '\r'));
    }
}
