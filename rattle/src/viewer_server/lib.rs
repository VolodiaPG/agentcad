//! The loopback viewer service (viewer_service.py). It shares its state files with the Python one.
//!
//! A panic ends the whole service, so nothing here indexes or slices what a client sent without checking it first.
pub mod http;

use base::json::{self, Json};
use base::paths;
use http::{Connection, Read1, Request};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use versioning::{Error, Kind};
use viewer::live::{self, Home};
use viewer::util::{self, resolve};
use viewer::{config, proc};

static STOPPING: AtomicBool = AtomicBool::new(false);

struct Shared {
    secret: String,
    instance: String,
    port: u16,
    home: Home,
    /// (the tabs that follow each project, when each project was last claimed for a new tab)
    guard: Mutex<(Json, Vec<(String, Instant)>)>,
}

/// Runs the service and ends the process, if this is the command line that asks for it.
pub fn maybe_serve() {
    if std::env::args().nth(1).map(|a| a.as_str() == viewer::SERVICE_ARG).unwrap_or(false) {
        match serve() {
            Ok(()) => std::process::exit(0),
            Err(e) => { eprintln!("agentcad viewer service: {}", e); std::process::exit(1); }
        }
    }
}

fn serve() -> Result<(), String> {
    let home = Home::ambient();
    // Held for the process's lifetime, so that there is one service.
    let _service = home.locked("service")?;
    let settings = live::configuration(&home)?;
    let empty = || json::obj(vec![]);
    let clients = util::read_json(&home.file("clients.json")?)?.unwrap_or_else(empty);
    let listener = TcpListener::bind(format!("127.0.0.1:{}", settings.port).as_str()).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    {
        let _lock = home.locked("registry")?;
        let path = home.file("config.json")?;
        let mut value = util::read_json(&path)?.unwrap_or_else(empty);
        value.set("port", Json::Int(port as i64));
        value.set("secret", settings.secret.as_str().into());
        util::write_json(&path, &value)?;
    }
    let shared = Arc::new(Shared { secret: settings.secret.clone(), instance: util::random_hex(16), port, home, guard: Mutex::new((clients, Vec::new())) });
    loop {
        let accepted = listener.accept();
        if STOPPING.load(Ordering::SeqCst) { return Ok(()); }
        let stream = match accepted { Ok((s, _)) => s, Err(_) => { std::thread::sleep(Duration::from_millis(100)); continue; } };
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(move || handle(&shared, stream));
    }
}

fn reply(connection: &mut Connection, request: &Request, status: u16, body: Json) {
    connection.reply(request.bare, status, "application/json", body.dumps().as_bytes());
}
fn error(connection: &mut Connection, request: &Request, status: u16, message: &str) { reply(connection, request, status, json::obj(vec![("error", message.into())])); }
fn message(connection: &mut Connection, request: &Request, status: u16, text: &str) { reply(connection, request, status, json::obj(vec![("message", text.into())])); }
fn page(connection: &mut Connection, request: &Request, data: &[u8]) { connection.reply(request.bare, 200, "text/html; charset=utf-8", data); }

fn handle(shared: &Shared, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut connection = Connection::new(stream);
    let request = match connection.request() {
        Read1::Request(r) => r,
        Read1::Refuse(status) => { connection.reply(false, status, "text/html;charset=utf-8", b""); return; }
        Read1::Close => return,
    };
    let get = request.method.as_str() == "GET";
    if !get && request.method.as_str() != "POST" { connection.reply(request.bare, 501, "text/html;charset=utf-8", b""); return; }
    // Only this origin may ask, which stops other sites in the user's browser and DNS rebinding.
    let host = format!("127.0.0.1:{}", shared.port);
    let origin = format!("http://{}", host);
    if request.header("Host") != Some(host.as_str())
        || request.header("Origin").unwrap_or(origin.as_str()) != origin.as_str()
        || request.header("Sec-Fetch-Site") == Some("cross-site") {
        error(&mut connection, &request, 403, "Local same-origin requests only");
        return;
    }
    if get { do_get(shared, &mut connection, &request) } else { do_post(shared, &mut connection, &request) }
}

fn admin(shared: &Shared, connection: &mut Connection, request: &Request) -> bool {
    let wanted = format!("Bearer {}", shared.secret);
    if request.header("Authorization").map(|a| util::same_secret(a, &wanted)).unwrap_or(false) { return true; }
    error(connection, request, 403, "Unauthorized");
    false
}

/// `[a-f0-9]{64}`
fn is_token(text: &str) -> bool { text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

/// `/projects/<token>/<route>`
fn project_route(path: &str) -> Option<(&str, &str)> {
    let (token, route) = path.strip_prefix("/projects/")?.split_once('/')?;
    if is_token(token) { Some((token, route)) } else { None }
}

fn word(text: &str, max: usize, extra: &str) -> bool {
    !text.is_empty() && text.len() <= max && text.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn revision_id(text: &str) -> bool { text.strip_prefix("r_").map(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).unwrap_or(false) }

fn do_get(shared: &Shared, connection: &mut Connection, request: &Request) {
    let (path, query) = http::split(&request.target);
    if path.as_str() == "/favicon.svg" || path.as_str() == "/favicon.ico" {
        connection.reply(request.bare, 200, "image/svg+xml", viewer::favicon_svg().as_bytes());
        return;
    }
    if path.as_str() == "/health" {
        if admin(shared, connection, request) {
            reply(connection, request, 200, json::obj(vec![
                ("protocol", Json::Int(viewer::protocol())), ("instance", shared.instance.as_str().into()), ("version", data::version().into()),
                ("cad_loaded", false.into()), ("feedback_recipient", viewer::feedback_url().into()),
            ]));
        }
        return;
    }
    let (token, route) = match project_route(&path) { Some(p) => p, None => return error(connection, request, 404, "Unknown project") };
    if project_get(shared, connection, request, token, route, &query).is_err() {
        error(connection, request, 503, "Viewer artifact unavailable; retry after rebuilding");
    }
}

fn root_of(record: &Json) -> Result<PathBuf, ()> { record.get("root").and_then(|r| r.str()).map(|r| PathBuf::from(util::pure(r))).ok_or(()) }

/// Err becomes a 503.
fn project_get(shared: &Shared, connection: &mut Connection, request: &Request, token: &str, route: &str, query: &str) -> Result<(), ()> {
    let record = util::read_json(&shared.home.record_path(token).map_err(|_| ())?).map_err(|_| ())?.filter(|r| !r.is_null());
    if let Some(r) = record.as_ref().filter(|r| r.truthy()) {
        let root = root_of(r)?;
        if resolve(&root) != root || !root.is_dir() {
            evict_project_clients(shared, token)?;
            error(connection, request, 403, "Project path changed");
            return Ok(());
        }
    }
    let record = match record {
        Some(r) => r,
        None => {
            evict_project_clients(shared, token)?;
            error(connection, request, 404, "Unknown project");
            return Ok(());
        }
    };
    if route.is_empty() {
        page(connection, request, viewer::page().as_bytes());
    } else if route == "review/comments" {
        if let Some(root) = review_root(connection, request, token, &record)? {
            let list = Json::Arr(reviews::list_comments(&root, None).map_err(|_| ())?);
            reply(connection, request, 200, json::obj(vec![("comments", list)]));
        }
    } else if route == "feedback/policy" {
        if let Some(root) = feedback_root(connection, request, token, &record)? {
            reply(connection, request, 200, sharing_policy(&root, &viewer::feedback_url()));
        }
    } else if route == "state" {
        state(shared, connection, request, token, &record, query)?;
    } else if truthy(&record, "working_snapshots") && route.strip_prefix("evidence/").and_then(|r| r.strip_suffix(".json")).map(|r| revision_id(r)).unwrap_or(false) {
        let revision = route.strip_prefix("evidence/").and_then(|r| r.strip_suffix(".json")).unwrap_or("");
        let found = python(json::obj(vec![("op", "evidence".into()), ("root", record.get("root").cloned().ok_or(())?), ("revision", revision.into())]))?;
        connection.reply(request.bare, 200, "application/json", &found);
    } else if let Some(item) = record.get("revision_artifacts").and_then(|a| a.get(route)) {
        let found = python(json::obj(vec![("op", "artifact".into()), ("root", record.get("root").cloned().ok_or(())?), ("item", item.clone())]))?;
        page(connection, request, &found);
    } else if let Some(id) = route.strip_prefix("views/").and_then(|r| r.strip_suffix("/viewer.html")).filter(|id| word(id, 80, "_-")) {
        let item = match record.get("views").and_then(|v| v.get(id)) { Some(i) => i, None => { error(connection, request, 404, "Unknown viewer"); return Ok(()); } };
        let root = root_of(&record)?;
        let state_dir = root.join(".agentcad");
        let views = state_dir.join("views");
        let file = root.join(util::pure(item.get("html").and_then(|h| h.str()).ok_or(())?));
        if resolve(&root) != root || resolve(&state_dir) != state_dir || resolve(&views) != views || resolve(&file) != file
            || !paths::is_relative_to(&resolve(&file), &resolve(&views)) {
            error(connection, request, 403, "Viewer path changed");
            return Ok(());
        }
        let data = std::fs::read(&file).map_err(|_| ())?;
        if item.get("sha256").and_then(|s| s.str()) != Some(proc::sha256(&data).as_str()) {
            error(connection, request, 503, "Viewer artifact changed; reopen the view");
            return Ok(());
        }
        page(connection, request, &data);
    } else {
        // Only this exact registered snapshot: never a source, a listing or a redirected link.
        let number = route.strip_prefix("artifacts/").and_then(|r| r.strip_suffix("viewer.html"))
            .and_then(|r| { let mut c = r.chars(); c.next_back().filter(|x| *x == '/')?; Some(c.as_str()) })
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_numeric()));
        let source = number.and_then(|n| record.get("versions").and_then(|v| v.get(n))).and_then(|s| s.str());
        let source = match source { Some(s) => s, None => { error(connection, request, 404, "Unknown viewer"); return Ok(()); } };
        let file = PathBuf::from(util::pure(source));
        let root = root_of(&record)?;
        if resolve(&file) != file || file.parent().and_then(|p| p.parent()) != Some(root.as_path()) || resolve(&root) != root {
            error(connection, request, 403, "Viewer path changed");
            return Ok(());
        }
        page(connection, request, &std::fs::read(&file).map_err(|_| ())?);
    }
    Ok(())
}

fn truthy(value: &Json, key: &str) -> bool { value.get(key).map(|v| v.truthy()).unwrap_or(false) }
fn field(value: &Json, key: &str) -> Json { value.get(key).cloned().unwrap_or(Json::Null) }

fn prune(tabs: &Json, now: f64, from_past_only: bool) -> Json {
    Json::Obj(tabs.entries().iter().filter(|(_, seen)| {
        let age = now - seen.num().unwrap_or(0.0);
        age < 90.0 && (!from_past_only || age >= 0.0)
    }).cloned().collect())
}

fn persist_clients(shared: &Shared, clients: &mut Json) -> Result<(), ()> {
    let now = util::now();
    let kept: Vec<(String, Json)> = clients.entries().iter().map(|(token, tabs)| (token.clone(), prune(tabs, now, true))).filter(|(_, tabs)| tabs.truthy()).collect();
    *clients = Json::Obj(kept);
    util::write_json(&shared.home.file("clients.json").map_err(|_| ())?, clients).map_err(|_| ())
}

/// Forgets the tabs of a project that is gone, so that they don't count as open.
fn evict_project_clients(shared: &Shared, token: &str) -> Result<(), ()> {
    let mut guard = shared.guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let removed = guard.0.remove(token);
    guard.1.retain(|(t, _)| t.as_str() != token);
    if removed.map(|tabs| tabs.truthy()).unwrap_or(false) { persist_clients(shared, &mut guard.0)?; }
    Ok(())
}

fn state(shared: &Shared, connection: &mut Connection, request: &Request, token: &str, record: &Json, query: &str) -> Result<(), ()> {
    let client = http::query_value(query, "client").unwrap_or_default();
    let view_id = http::query_value(query, "view");
    let version = http::query_value(query, "version");
    let revision = http::query_value(query, "revision");
    // A pinned tab stays put, so it must not keep a new build from opening a tab that follows.
    let pinned = view_id.is_some() || version.is_some() || revision.is_some();
    if !pinned && word(&client, 64, "-") {
        let mut guard = shared.guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = util::now();
        let mut tabs = guard.0.get(token).cloned().unwrap_or_else(|| json::obj(vec![]));
        tabs.set(&client, now.into());
        let tabs = prune(&tabs, now, false);
        guard.0.set(token, tabs);
        guard.1.retain(|(t, _)| t.as_str() != token);
        persist_clients(shared, &mut guard.0)?;
    }
    let attempt = field(record, "attempt");
    let latest_build = field(record, "latest");
    if let Some(id) = &view_id {
        if !word(id, 80, "_-") { error(connection, request, 400, "Invalid canonical view id"); return Ok(()); }
        let item = match record.get("views").and_then(|v| v.some(id)) { Some(i) => i.clone(), None => { error(connection, request, 404, "Unknown viewer"); return Ok(()); } };
        reply(connection, request, 200, json::obj(vec![("latest", item.clone()), ("pinned_view", item.clone()),
            ("viewer_config", field(&item, "viewer_config")), ("latest_build", latest_build), ("attempt", attempt)]));
        return Ok(());
    }
    if let Some(number) = &version {
        if number.is_empty() || !number.chars().all(|c| c.is_numeric()) { error(connection, request, 400, "Invalid version number"); return Ok(()); }
        if record.get("versions").and_then(|v| v.get(number)).is_none() { error(connection, request, 404, "Unknown viewer"); return Ok(()); }
        let parsed: i64 = number.parse().map_err(|_| ())?;
        let mut label = record.get("version_labels").and_then(|l| l.get(number)).cloned().unwrap_or(Json::Null);
        if !label.truthy() && latest_build.get("version").and_then(|v| v.num()) == Some(parsed as f64) { label = field(&latest_build, "label"); }
        let item = json::obj(vec![("version", Json::Int(parsed)), ("label", if label.truthy() { label } else { format!("v{}", number).into() }),
            ("artifact", format!("artifacts/{}/viewer.html", number).into())]);
        reply(connection, request, 200, json::obj(vec![("latest", item.clone()), ("pinned_version", item), ("latest_build", latest_build), ("attempt", attempt)]));
        return Ok(());
    }
    let latest = ["active", "latest", "last_view"].iter().map(|k| field(record, k)).find(|v| v.truthy()).unwrap_or_else(|| field(record, "last_view"));
    let mut result = json::obj(vec![("latest", latest), ("viewer_config", field(record, "viewer_config")),
        ("viewer_config_reset_nonce", field(record, "viewer_config_reset_nonce")), ("latest_build", latest_build), ("attempt", attempt)]);
    if truthy(record, "experimental_changes") || (revision.as_ref().map(|r| !r.is_empty()).unwrap_or(false) && truthy(record, "working_snapshots")) {
        if let Some(r) = &revision {
            if !revision_id(r) { error(connection, request, 400, "Use an exact retained revision ID for a pin"); return Ok(()); }
        }
        // The change workflow is experimental and stays in Python.
        let found = python(json::obj(vec![("op", "state".into()), ("root", record.get("root").cloned().ok_or(())?),
            ("record", record.clone()), ("revision", revision.clone().into())]))?;
        result.update(json::parse(&String::from_utf8_lossy(&found)).map_err(|_| ())?);
        if let Some(r) = &revision {
            result.set("viewer_config", record.get("revision_viewer_configs").and_then(|c| c.get(r)).cloned().unwrap_or(Json::Null));
        }
    }
    reply(connection, request, 200, result);
    Ok(())
}

const HELPER: &str = "
import json, sys
from pathlib import Path
q = json.load(sys.stdin)
if q['op'] == 'send':
    from agentcad.commands.feedback import _send_remote, deliver_payload
    try:
        result = deliver_payload(Path(q['root']), q['payload'], _send_remote)
    except (ValueError, TypeError) as exc:
        print(exc, end='')
        sys.exit(4)
else:
    from agentcad import working_viewer as w
    if q['op'] == 'artifact':
        sys.stdout.buffer.write(w.artifact(q['root'], q['item']))
        sys.exit(0)
    result = w.state(q['root'], q['record'], q['revision']) if q['op'] == 'state' else w.evidence(q['root'], q['revision'])
sys.stdout.write(json.dumps(result))
";

fn run_python(question: &Json) -> Result<(i32, Vec<u8>), ()> {
    proc::capture(&proc::python(HELPER), question.dumps().as_bytes()).map_err(|_| ())
}

fn python(question: Json) -> Result<Vec<u8>, ()> {
    match run_python(&question)? { (0, out) => Ok(out), _ => Err(()) }
}

/// Ok(None) means that the refusal has been sent.
fn guarded(connection: &mut Connection, request: &Request, token: &str, record: &Json, header: &str, refusal: (&str, &str, &str), parts: &[&str], use_message: bool) -> Result<Option<PathBuf>, ()> {
    let send = |connection: &mut Connection, status: u16, text: &str| {
        if use_message { message(connection, request, status, text) } else { error(connection, request, status, text) }
    };
    // A project's capability grants access to that project alone.
    if !util::same_secret(request.header(header).unwrap_or(""), token) { send(connection, 403, refusal.0); return Ok(None); }
    if !record.truthy() { send(connection, 404, "Unknown project"); return Ok(None); }
    let root = root_of(record)?;
    if resolve(&root) != root || !root.is_dir() { send(connection, 403, refusal.1); return Ok(None); }
    for part in parts {
        let path = root.join(part);
        if resolve(&path) != path { send(connection, 403, refusal.2); return Ok(None); }
    }
    Ok(Some(root))
}

fn feedback_root(connection: &mut Connection, request: &Request, token: &str, record: &Json) -> Result<Option<PathBuf>, ()> {
    guarded(connection, request, token, record, "X-AgentCAD-Feedback-Token",
        ("Invalid feedback capability", "Project path changed", "Feedback path changed"),
        &[".agentcad", ".agentcad/feedback-sharing.json", ".agentcad/feedback"], false)
}

fn review_root(connection: &mut Connection, request: &Request, token: &str, record: &Json) -> Result<Option<PathBuf>, ()> {
    guarded(connection, request, token, record, "X-AgentCAD-Review-Token",
        ("Invalid review capability", "Project path changed", "Review path changed"),
        &[".agentcad", ".agentcad/reviews", ".agentcad/reviews/comments.json", ".agentcad/reviews/screenshots", ".agentcad/reviews-write.lock"], true)
}

/// feedback_policy.py `sharing_policy`
fn sharing_policy(root: &Path, recipient: &str) -> Json {
    let saved = project::read_json(&root.join(".agentcad/feedback-sharing.json")).unwrap_or_else(|_| json::obj(vec![]));
    let scope = paths::text(&resolve(root));
    let enabled = saved.get("policy_version").and_then(|v| v.num()) == Some(1.0) && saved.get("enabled") == Some(&Json::Bool(true))
        && saved.get("recipient").and_then(|r| r.str()) == Some(recipient) && saved.get("scope").and_then(|s| s.str()) == Some(scope.as_str());
    json::obj(vec![("enabled", enabled.into()), ("policy_version", Json::Int(1)), ("scope", scope.into()), ("recipient", recipient.into()),
        ("fields", json::arr(vec!["summary", "agentcad_version"])), ("brief_limit", Json::Int(2000))])
}

/// `int(self.headers.get("Content-Length", "0"))`
fn length(request: &Request) -> Result<i64, String> {
    let text = request.header("Content-Length").unwrap_or("0");
    let clean = util::strip(text);
    let digits = clean.strip_prefix('+').or_else(|| clean.strip_prefix('-')).unwrap_or(clean);
    let valid = !digits.is_empty() && digits.split('_').all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()));
    if !valid { return Err(format!("invalid literal for int() with base 10: {}", util::repr_str(text))); }
    let value = digits.replace('_', "").parse::<i64>().unwrap_or(i64::MAX);
    Ok(if clean.starts_with('-') { -value } else { value })
}

/// `json.loads(bytes)` for UTF-8 with or without its mark.
fn parse_body(data: &[u8]) -> Result<Json, String> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    json::parse(text)
}

fn do_post(shared: &Shared, connection: &mut Connection, request: &Request) {
    let (path, _) = http::split(&request.target);
    if let Some((token, route)) = project_route(&path) {
        if route == "feedback/policy" || route == "feedback/diagnostics" { return feedback_post(shared, connection, request, token, route); }
        if let Some(rest) = route.strip_prefix("review/") { return review_post(shared, connection, request, token, rest); }
    }
    let size = length(request).ok().filter(|n| *n >= 0 && *n <= 4096);
    let size = match size { Some(n) => n as usize, None => return error(connection, request, 400, "Invalid request") };
    // A client that stops sending gets no answer.
    let body = match connection.body(size) { Ok(b) => b, Err(()) => return };
    let payload = match parse_body(&body) { Ok(p) => p, Err(_) => return error(connection, request, 400, "Invalid request") };
    let invalid = |connection: &mut Connection| error(connection, request, 400, "Invalid request");
    if let Some((token, "leave")) = project_route(&path) {
        if !payload.is_obj() { return invalid(connection); }
        let client = match payload.get("client") { None => "", Some(Json::Str(s)) => s.as_str(), Some(_) => return invalid(connection) };
        let saved = {
            let mut guard = shared.guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(tabs) = guard.0.get_mut(token) { tabs.remove(client); }
            persist_clients(shared, &mut guard.0)
        };
        if saved.is_ok() { reply(connection, request, 200, json::obj(vec![("status", "disconnected".into())])); }
        return;
    }
    if !admin(shared, connection, request) { return; }
    if path.as_str() == "/stop" {
        reply(connection, request, 200, json::obj(vec![("status", "stopping".into())]));
        STOPPING.store(true, Ordering::SeqCst);
        // Wakes the accept loop.
        let _ = TcpStream::connect(format!("127.0.0.1:{}", shared.port).as_str());
        return;
    }
    if !payload.is_obj() { return invalid(connection); }
    let token = match payload.get("project") { Some(Json::Str(s)) if is_token(s) => s.clone(), _ => return invalid(connection) };
    let record = match shared.home.record_path(&token).and_then(|p| util::read_json(&p)) {
        Ok(r) => r.unwrap_or_else(|| json::obj(vec![])),
        Err(_) => return invalid(connection),
    };
    if !record.is_obj() { return invalid(connection); }
    if !live::has_viewer(&record) { return error(connection, request, 404, "Unknown project"); }
    let answer = {
        let mut guard = shared.guard.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        if path.as_str() == "/open" {
            let seen_now = util::now();
            let watching = guard.0.get(&token).map(|tabs| tabs.entries().iter().any(|(_, seen)| { let age = seen_now - seen.num().unwrap_or(0.0); age >= 0.0 && age < 90.0 })).unwrap_or(false);
            let claimed = guard.1.iter().any(|(t, at)| *t == token && now.duration_since(*at) < Duration::from_secs(5));
            let reused = watching || claimed;
            if !reused {
                guard.1.retain(|(t, _)| *t != token);
                guard.1.push((token.clone(), now));
            }
            let version = record.get("latest").and_then(|l| l.get("version")).cloned().unwrap_or(Json::Null);
            Some(json::obj(vec![("reused", reused.into()), ("version", version)]))
        } else if path.as_str() == "/release" {
            guard.1.retain(|(t, _)| *t != token);
            Some(json::obj(vec![("status", "released".into())]))
        } else { None }
    };
    match answer { Some(a) => reply(connection, request, 200, a), None => error(connection, request, 404, "Unknown operation") }
}

/// The body of a feedback or review POST: 1 to 2,000,000 bytes.
enum Body { Data(Vec<u8>), Bad(String), Gone }

fn large_body(connection: &mut Connection, request: &Request, too_big: &str) -> Body {
    match length(request) {
        Err(e) => Body::Bad(e),
        Ok(n) if n <= 0 || n > 2_000_000 => Body::Bad(too_big.to_string()),
        Ok(n) => match connection.body(n as usize) { Ok(b) => Body::Data(b), Err(()) => Body::Gone },
    }
}

fn record_of(shared: &Shared, token: &str) -> Result<Json, ()> {
    let path = shared.home.record_path(token).map_err(|_| ())?;
    Ok(util::read_json(&path).map_err(|_| ())?.unwrap_or(Json::Null))
}

fn feedback_post(shared: &Shared, connection: &mut Connection, request: &Request, token: &str, route: &str) {
    let unavailable = "Feedback unavailable; retry shortly";
    let record = match record_of(shared, token) { Ok(r) => r, Err(()) => return error(connection, request, 503, unavailable) };
    let root = match feedback_root(connection, request, token, &record) { Ok(Some(r)) => r, Ok(None) => return, Err(()) => return };
    let data = match large_body(connection, request, "Feedback request is too large or empty") {
        Body::Data(d) => d,
        Body::Bad(e) => return error(connection, request, 400, &e),
        Body::Gone => return error(connection, request, 503, unavailable),
    };
    let body = match parse_body(&data) { Ok(b) => b, Err(e) => return error(connection, request, 400, &e) };
    if !body.is_obj() || body.get("human_authorized") != Some(&Json::Bool(true)) { return error(connection, request, 400, "Explicit human authorization is required"); }
    let recipient = viewer::feedback_url();
    // A choice is valid only for the recipient that the human was shown.
    if body.get("recipient").and_then(|r| r.str()) != Some(recipient.as_str()) { return error(connection, request, 400, "Recipient changed; review the sharing panel again"); }
    if route == "feedback/policy" {
        let enabled = match body.get("enabled") { Some(Json::Bool(b)) => *b, _ => return error(connection, request, 400, "enabled must be a boolean") };
        let saved = json::obj(vec![("policy_version", Json::Int(1)), ("enabled", enabled.into()), ("recipient", recipient.as_str().into()),
            ("scope", paths::text(&resolve(&root)).into())]);
        if util::write_json(&root.join(".agentcad/feedback-sharing.json"), &saved).is_err() { return error(connection, request, 503, unavailable); }
        return reply(connection, request, 200, sharing_policy(&root, &recipient));
    }
    let payload = match body.get("payload") {
        Some(p) if p.is_obj() && p.truthy() => p.clone(),
        _ => return error(connection, request, 400, "Reviewed diagnostic payload must be a nonempty JSON object"),
    };
    let question = json::obj(vec![("op", "send".into()), ("root", paths::text(&root).into()), ("payload", payload)]);
    match run_python(&question) {
        Ok((0, out)) => connection.reply(request.bare, 200, "application/json", &out),
        Ok((4, out)) => error(connection, request, 400, &String::from_utf8_lossy(&out)),
        _ => error(connection, request, 503, unavailable),
    }
}

fn review_post(shared: &Shared, connection: &mut Connection, request: &Request, token: &str, route: &str) {
    let unavailable = "Review unavailable; retry shortly";
    let record = match record_of(shared, token) { Ok(r) => r, Err(()) => return message(connection, request, 503, unavailable) };
    let root = match review_root(connection, request, token, &record) { Ok(Some(r)) => r, Ok(None) => return, Err(()) => return };
    let data = match large_body(connection, request, "Review request is too large or empty") {
        Body::Data(d) => d,
        Body::Bad(e) => return message(connection, request, 400, &e),
        Body::Gone => return message(connection, request, 503, unavailable),
    };
    let payload = match parse_body(&data) { Ok(p) => p, Err(e) => return message(connection, request, 400, &e) };
    if !payload.is_obj() { return message(connection, request, 400, "Review request must be an object"); }
    let comment = |c: Json| json::obj(vec![("comment", c)]);
    // The page sends any JSON value, and these take text.
    let text = |what: &str| match payload.get("message") {
        None => Ok(""),
        Some(Json::Null) if what == "Message" => Ok(""),
        Some(Json::Str(s)) => Ok(s.as_str()),
        Some(_) => Err(Error::value(&format!("{} must be text (maximum 20000 characters)", what))),
    };
    let outcome = if route == "comments" {
        let status = if payload.get("send") == Some(&Json::Bool(true)) { "open" } else { "draft" };
        reviews::create_comment(&root, &payload, "human", Some(status)).map(|c| (201, comment(c)))
    } else if route == "submit" {
        let ids = match payload.get("comment_ids") {
            None | Some(Json::Null) => Some(Vec::new()),
            Some(Json::Arr(items)) => items.iter().map(|i| i.str().map(|s| s.to_string())).collect::<Option<Vec<String>>>(),
            Some(_) => None,
        };
        ids.ok_or_else(|| Error::value("comment_ids must be a list of comment ids")).and_then(|ids| reviews::submit_drafts(&root, &ids)).map(|r| (200, r))
    } else {
        // comments/C<digits>/<action>
        let parsed = route.strip_prefix("comments/").and_then(|r| r.split_once('/'))
            .filter(|(id, _)| id.strip_prefix('C').map(|n| !n.is_empty() && n.chars().all(|c| c.is_numeric())).unwrap_or(false))
            .filter(|(_, action)| ["update", "delete", "reply", "resolve", "reopen"].iter().any(|a| a == action));
        let (id, action) = match parsed { Some(p) => p, None => return message(connection, request, 404, "Unknown review operation") };
        let done = if action == "update" { reviews::update_draft_comment(&root, id, &payload) }
            else if action == "delete" { reviews::delete_draft_comment(&root, id) }
            else if action == "reply" { text("Reply").and_then(|t| reviews::reply_to_comment(&root, id, t, "human", &Json::Null)) }
            else { text("Message").and_then(|t| reviews::transition_comment(&root, id, action, &Json::Null, Some("human"), t)) };
        done.map(|c| (200, comment(c)))
    };
    match outcome {
        Ok((status, body)) => reply(connection, request, status, body),
        Err(e) => match e.kind {
            Kind::Key => message(connection, request, 404, "Comment not found"),
            Kind::Value => message(connection, request, 400, &e.message),
            Kind::Type => message(connection, request, 400, "Invalid comment request"),
            _ => message(connection, request, 503, unavailable),
        },
    }
}
