//! Project viewer registration and process ownership (project_viewer.py). The state files are shared with Python.
use crate::util::{self, hmac_hex, random_hex, read_json, resolve, write_json};
use crate::{config, proc};
use base::host::Lock;
use base::json::{self, Json};
use base::{clock, paths};
use project::Layout;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where the service's state lives: a configured build root has its own.
#[derive(Debug, Clone)]
pub struct Home { dir: Option<PathBuf> }

impl Home {
    /// Without a command's layout, as in the service itself.
    pub fn ambient() -> Home { Home { dir: None } }

    pub fn for_layout(layout: &Layout) -> Result<Home, project::Fault> {
        Ok(Home { dir: if layout.configured() { Some(layout.artifact_path(".agentcad/viewer")?) } else { None } })
    }

    pub fn runtime_dir(&self, create: bool) -> Result<PathBuf, String> {
        let path = match &self.dir {
            Some(d) => d.clone(),
            None => match std::env::var("AGENTCAD_VIEWER_HOME") {
                Ok(v) => PathBuf::from(util::pure(&v)),
                Err(_) => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".to_string())).join(".cache/agentcad/viewer"),
            },
        };
        if create && !path.is_dir() {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() { std::fs::create_dir_all(parent).map_err(|e| util::os_error(&e, &path))?; }
            }
            if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&path) {
                if !path.is_dir() { return Err(util::os_error(&e, &path)); }
            }
        }
        Ok(resolve(&path))
    }

    pub fn file(&self, name: &str) -> Result<PathBuf, String> { Ok(self.runtime_dir(true)?.join(name)) }

    /// An `flock` that ends with the returned value, and with the process.
    pub fn locked(&self, name: &str) -> Result<Lock, String> {
        let path = self.file(&format!("{}.lock", name))?;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Ok(lock) = Lock::acquire(&path, false) { return Ok(lock); }
            if Instant::now() >= deadline { return Err(format!("Viewer {} is busy; retry shortly.", name)); }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Callers on the HTTP boundary must validate tokens before they make a path from one.
    pub fn record_path(&self, token: &str) -> Result<PathBuf, String> { self.file(&format!("project-{}.json", token)) }

    pub fn has_config(&self) -> bool { self.runtime_dir(false).map(|d| d.join("config.json").is_file()).unwrap_or(false) }
}

#[derive(Debug, Clone)]
pub struct Config { pub port: i64, pub secret: String }

fn config_of(value: &Json) -> Result<Config, String> {
    let secret = value.get("secret").and_then(|s| s.str()).ok_or_else(|| "Viewer configuration has no secret.".to_string())?;
    Ok(Config { port: value.get("port").and_then(|p| p.int()).unwrap_or(0), secret: secret.to_string() })
}

pub fn configuration(home: &Home) -> Result<Config, String> {
    let _lock = home.locked("registry")?;
    let path = home.file("config.json")?;
    match read_json(&path)? {
        Some(value) if !value.is_null() => config_of(&value),
        _ => {
            let value = json::obj(vec![("port", Json::Int(0)), ("secret", random_hex(32).into())]);
            write_json(&path, &value)?;
            config_of(&value)
        }
    }
}

fn token_for(secret: &str, root: &Path) -> String { hmac_hex(secret.as_bytes(), paths::text(&resolve(root)).as_bytes()) }

pub fn project_token(home: &Home, root: &Path) -> Result<String, String> { Ok(token_for(&configuration(home)?.secret, root)) }

/// The record of a project, or an empty object.
pub fn record(home: &Home, token: &str) -> Result<Json, String> {
    Ok(read_json(&home.record_path(token)?)?.unwrap_or_else(|| json::obj(vec![])))
}

fn new_record(home: &Home, token: &str, root: &Path) -> Result<Json, String> {
    Ok(read_json(&home.record_path(token)?)?.unwrap_or_else(|| json::obj(vec![("root", paths::text(root).into()), ("versions", json::obj(vec![]))])))
}

/// `d.setdefault(key, {})`
fn child<'a>(value: &'a mut Json, key: &str) -> Result<&'a mut Json, String> {
    if value.get(key).is_none() { value.set(key, json::obj(vec![])); }
    value.get_mut(key).filter(|v| v.is_obj()).ok_or_else(|| format!("Viewer record field {} is not an object.", key))
}

/// What a viewer may be opened for.
pub fn has_viewer(record: &Json) -> bool {
    ["latest", "experimental_changes", "views"].iter().any(|k| record.get(k).map(|v| v.truthy()).unwrap_or(false))
}

fn attempt_started(record: &Json) -> f64 { record.get("attempt").and_then(|a| a.get("started_ns")).and_then(|n| n.num()).unwrap_or(0.0) }

fn attempt(status: &str, label: Json, started_ns: i64) -> Json {
    json::obj(vec![("status", status.into()), ("label", label), ("started_ns", Json::Int(started_ns)), ("finished_at", util::now().into())])
}

/// Registers a complete, successful viewer snapshot of a version. Version N never gives way to N-1.
pub fn publish(home: &Home, root: &Path, version_dir: &Path, started_ns: i64) -> Result<bool, String> {
    let root = resolve(root);
    let version_dir = if version_dir.is_absolute() { PathBuf::from(util::pure(&paths::text(version_dir))) } else { paths::cwd().join(version_dir) };
    let meta = read_json(&version_dir.join("meta.json"))?.unwrap_or_else(|| json::obj(vec![]));
    let viewer_ok = meta.get("artifacts").and_then(|a| a.get("viewer")).and_then(|v| v.get("status")).and_then(|s| s.str()) == Some("success");
    if meta.get("status").and_then(|s| s.str()) != Some("success") || !viewer_ok
        || !version_dir.join("viewer.html").is_file() || !version_dir.join("output.glb").is_file() { return Ok(false); }
    if version_dir.parent() != Some(root.as_path()) || resolve(&version_dir) != version_dir {
        return Err("Viewer snapshot must be inside the project.".to_string());
    }
    let token = project_token(home, &root)?;
    let _lock = home.locked("registry")?;
    let mut record = new_record(home, &token, &root)?;
    let number = meta.get("version").and_then(|v| v.num()).ok_or_else(|| "'version'".to_string())? as i64;
    let label = meta.get("label").cloned().ok_or_else(|| "'label'".to_string())?;
    child(&mut record, "versions")?.set(&number.to_string(), paths::text(&version_dir.join("viewer.html")).into());
    child(&mut record, "version_labels")?.set(&number.to_string(), label.clone());
    let latest = record.get("latest").and_then(|l| l.get("version")).and_then(|v| v.num()).unwrap_or(0.0);
    if number as f64 >= latest {
        let item = json::obj(vec![("version", Json::Int(number)), ("label", label.clone()), ("artifact", format!("artifacts/{}/viewer.html", number).into())]);
        record.set("latest", item.clone());
        record.set("active", item);
        record.remove("viewer_config");
    }
    if started_ns as f64 >= attempt_started(&record) { record.set("attempt", attempt("success", label, started_ns)); }
    write_json(&home.record_path(&token)?, &record)?;
    Ok(true)
}

/// A failed run never makes or starts a viewer: it only notes itself beside a registered good build.
pub fn record_failure(home: &Home, root: &Path, label: &str, status: &str, started_ns: i64) -> Result<(), String> {
    if !home.file("config.json")?.exists() { return Ok(()); }
    let token = project_token(home, root)?;
    let _lock = home.locked("registry")?;
    let path = home.record_path(&token)?;
    if let Some(mut record) = read_json(&path)? {
        if record.truthy() && started_ns as f64 >= attempt_started(&record) {
            record.set("attempt", attempt(status, label.into(), started_ns));
            write_json(&path, &record)?;
        }
    }
    Ok(())
}

/// An ordinary edit returns the unpinned page to the standard build follow (working_viewer.py `use_standard`).
pub fn use_standard(home: &Home, root: &Path) -> Result<(), String> {
    if !home.has_config() { return Ok(()); }
    let token = project_token(home, root)?;
    let _lock = home.locked("registry")?;
    let path = home.record_path(&token)?;
    if let Some(mut record) = read_json(&path)? {
        if record.get("experimental_changes").map(|v| v.truthy()).unwrap_or(false) {
            record.set("experimental_changes", false.into());
            write_json(&path, &record)?;
        }
    }
    Ok(())
}

/// One request to the service. Err for no connection, a status other than 200, or an answer that is not JSON.
pub fn request(config: &Config, route: &str, payload: Option<&Json>, timeout: Duration) -> Result<Json, String> {
    let address: std::net::SocketAddr = format!("127.0.0.1:{}", config.port).parse().map_err(|_| "invalid port".to_string())?;
    let mut stream = TcpStream::connect_timeout(&address, timeout).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let body = payload.map(|p| p.dumps()).unwrap_or_default();
    let mut head = format!("{} /{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nConnection: close\r\n",
        if payload.is_some() { "POST" } else { "GET" }, route, config.port, config.secret);
    if payload.is_some() { head.push_str(&format!("Content-Length: {}\r\n", body.len())); }
    head.push_str("\r\n");
    head.push_str(&body);
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut answer = Vec::new();
    let mut piece = [0u8; 4096];
    loop {
        let size = stream.read(&mut piece).map_err(|e| e.to_string())?;
        if size == 0 { break; }
        answer.extend_from_slice(&piece[..size]);
        // The answers are short; anything longer is not this service.
        if answer.len() > 1_000_000 { return Err("answer too long".to_string()); }
    }
    let text = String::from_utf8(answer).map_err(|e| e.to_string())?;
    let (head, body) = text.split_once("\r\n\r\n").ok_or_else(|| "no HTTP answer".to_string())?;
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if !head.starts_with("HTTP/") || status != "200" { return Err(format!("HTTP Error {}", status)); }
    json::parse(body)
}

fn timeout() -> Duration { Duration::from_millis(500) }

const MISMATCH: &str = "Viewer protocol mismatch. Run 'agentcad viewer stop', then reopen the viewer with this installation.";
const RECIPIENT: &str = "Viewer feedback recipient differs from this invocation. Run 'agentcad viewer stop', then 'agentcad viewer open' with the intended AGENTCAD_FEEDBACK_URL (and the same --build-dir, if set). Review the destination and sharing choice in the reopened viewer.";

pub fn service_status(home: &Home, require_protocol: bool) -> Result<Json, String> {
    let config = { let _lock = home.locked("registry")?; read_json(&home.file("config.json")?)? };
    let port = config.as_ref().and_then(|c| c.get("port")).cloned().unwrap_or(Json::Null);
    if let Some(value) = &config {
        if port.truthy() {
            if let Ok(state) = request(&config_of(value)?, "health", None, timeout()) {
                if state.is_obj() {
                    if require_protocol && state.get("protocol").and_then(|p| p.int()) != Some(crate::protocol()) { return Err(MISMATCH.to_string()); }
                    let mut out = json::obj(vec![("running", true.into()), ("port", port)]);
                    out.update(state);
                    return Ok(out);
                }
            }
        }
    }
    Ok(json::obj(vec![("running", false.into()), ("port", port)]))
}

fn running(state: &Json) -> bool { state.get("running") == Some(&Json::Bool(true)) }

/// Asks the service to stop and waits for it.
fn stop_and_wait(home: &Home) -> Result<bool, String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if !running(&service_status(home, false)?) { return Ok(true); }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(false)
}

pub fn ensure_service(home: &Home) -> Result<Config, String> {
    let _startup = home.locked("startup")?;
    let state = service_status(home, false)?;
    if running(&state) {
        let protocol = state.get("protocol").cloned().unwrap_or(Json::Null);
        let same_recipient = state.get("feedback_recipient").and_then(|r| r.str()) == Some(crate::feedback_url().as_str());
        if protocol.int() == Some(crate::protocol()) {
            if !same_recipient { return Err(RECIPIENT.to_string()); }
            return configuration(home);
        }
        // An older service is stopped through its authenticated endpoint. A newer one is left alone, and no
        // process is ever signalled from a number read off the disk.
        if state.get("feedback_recipient").is_some() && !same_recipient { return Err(RECIPIENT.to_string()); }
        let older = protocol.int().map(|p| p > 0 && p < crate::protocol()).unwrap_or(false);
        if !older { return Err(MISMATCH.to_string()); }
        let config = configuration(home)?;
        if request(&config, "stop", Some(&json::obj(vec![])), timeout()).is_err() { return Err(MISMATCH.to_string()); }
        if !stop_and_wait(home)? {
            return Err("Viewer protocol mismatch and the previous viewer did not stop in time. Run 'agentcad viewer stop', then reopen the viewer with this installation.".to_string());
        }
    }
    configuration(home)?;
    let folder = home.runtime_dir(true)?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let words = vec!["/usr/bin/env".to_string(), format!("AGENTCAD_VIEWER_HOME={}", paths::text(&folder)),
        paths::text(&program), crate::SERVICE_ARG.to_string()];
    let child = proc::spawn_detached(&words, &folder, &folder.join("service.log")).map_err(|e| format!("Cannot start the viewer service (errno {}).", e))?;
    // The child may first wait up to eight seconds for the previous service's lock.
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        if running(&service_status(home, true)?) { return configuration(home); }
        if !child.running() { break; }
        std::thread::sleep(Duration::from_millis(50));
    }
    // A child that this call started is safe to stop.
    child.terminate();
    Err(format!("Could not start viewer on its saved port. Another process may own it. See {}; the saved URL was preserved.",
        paths::text(&folder.join("service.log"))))
}

pub fn stop_service(home: &Home) -> Result<Json, String> {
    let _startup = home.locked("startup")?;
    let stopped = json::obj(vec![("status", "stopped".into()), ("running", false.into())]);
    if !running(&service_status(home, false)?) { return Ok(stopped); }
    let config = configuration(home)?;
    request(&config, "stop", Some(&json::obj(vec![])), timeout())?;
    if stop_and_wait(home)? { return Ok(stopped); }
    Err("Viewer is still stopping; retry status shortly.".to_string())
}

pub fn make_view_id() -> String { format!("v_{}", random_hex(8)) }

fn view_id_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= 80 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The saved address of a project, if a port is known.
pub fn live_project_url(home: &Home, root: &Path, view_id: Option<&str>, revision_id: Option<&str>, version: Option<&Json>) -> Result<Option<String>, String> {
    let value = match read_json(&home.runtime_dir(false)?.join("config.json"))? { Some(v) if v.truthy() => v, _ => return Ok(None) };
    if !value.get("port").map(|p| p.truthy()).unwrap_or(false) { return Ok(None); }
    let config = config_of(&value)?;
    let mut url = format!("http://127.0.0.1:{}/projects/{}/", config.port, token_for(&config.secret, root));
    if let Some(id) = view_id.filter(|v| !v.is_empty()) { url.push_str(&format!("?view={}", id)); }
    else if let Some(id) = revision_id.filter(|v| !v.is_empty()) { url.push_str(&format!("?revision={}", id)); }
    else if let Some(number) = version.filter(|v| !v.is_null()) { url.push_str(&format!("?version={}", util::str_of(number))); }
    Ok(Some(url))
}

/// Copies a viewer page under `<root>/.agentcad/views/` and records it.
pub fn publish_view(home: &Home, root: &Path, html_path: &Path, label: &str, kind: &str, view_id: Option<&str>, metadata: &Json, activate: bool) -> Result<Json, String> {
    let root = resolve(root);
    let source = resolve(html_path);
    if !source.is_file() { return Err("Viewer HTML file does not exist.".to_string()); }
    let data = std::fs::read(&source).map_err(|e| util::os_error(&e, &source))?;
    let digest = proc::sha256(&data);
    let id = match view_id.filter(|v| !v.is_empty()) { Some(v) => v.to_string(), None => format!("v_{}", &digest[..16]) };
    if !view_id_ok(&id) { return Err(format!("Invalid canonical view id: {}", id)); }
    let state_dir = root.join(".agentcad");
    let views = state_dir.join("views");
    for directory in [&root, &state_dir, &views] {
        if directory.exists() && resolve(directory) != *directory { return Err("Viewer state path changed.".to_string()); }
    }
    let target = views.join(format!("{}.html", id));
    if target.exists() && resolve(&target) != target { return Err("Viewer artifact path changed.".to_string()); }
    if !target.exists() || proc::sha256(&std::fs::read(&target).map_err(|e| util::os_error(&e, &target))?) != digest {
        util::write_private(&target, &data).map_err(|e| util::os_error(&e, &target))?;
    }
    let token = project_token(home, &root)?;
    let mut item = json::obj(vec![
        ("view_id", id.as_str().into()), ("kind", kind.into()), ("label", label.into()),
        ("artifact", format!("views/{}/viewer.html", id).into()), ("html", format!(".agentcad/views/{}.html", id).into()), ("sha256", digest.into()),
    ]);
    item.update(metadata.clone());
    let _lock = home.locked("registry")?;
    let mut record = new_record(home, &token, &root)?;
    child(&mut record, "views")?.set(&id, item.clone());
    record.set("last_view", item.clone());
    if activate {
        record.set("active", item.clone());
        match item.get("viewer_config").filter(|c| c.truthy()) {
            Some(c) => record.set("viewer_config", c.clone()),
            None => { record.remove("viewer_config"); }
        }
    }
    write_json(&home.record_path(&token)?, &record)?;
    Ok(item)
}

/// Opens `url`, unless a live tab of the project is already there. Returns (opened, reused, latest version).
fn claim_and_open(config: &Config, token: &str, url: &str) -> Result<(bool, bool, Json), String> {
    let claim = request(config, "open", Some(&json::obj(vec![("project", token.into())])), timeout())?;
    let reused = claim.get("reused").ok_or_else(|| "'reused'".to_string())?.truthy();
    let version = claim.get("version").cloned().unwrap_or(Json::Null);
    let mut opened = false;
    if !reused {
        opened = proc::open_browser(url);
        if !opened { request(config, "release", Some(&json::obj(vec![("project", token.into())])), timeout())?; }
    }
    Ok((opened, reused, version))
}

fn base_url(config: &Config, token: &str) -> String { format!("http://127.0.0.1:{}/projects/{}/", config.port, token) }

pub fn open_view(home: &Home, root: &Path, view_id: &str, launch_browser: bool, pinned: bool) -> Result<Json, String> {
    let root = resolve(root);
    let token = project_token(home, &root)?;
    let record = record(home, &token)?;
    let item = record.get("views").and_then(|v| v.get(view_id)).filter(|v| v.truthy()).cloned()
        .ok_or_else(|| format!("Unknown canonical view '{}'.", view_id))?;
    let config = ensure_service(home)?;
    let base = base_url(&config, &token);
    let pinned_url = format!("{}?view={}", base, view_id);
    let artifact = item.get("artifact").and_then(|a| a.str()).ok_or_else(|| "'artifact'".to_string())?;
    let direct_url = format!("{}{}", base, artifact);
    let use_pinned = pinned || record.get("experimental_changes").map(|v| v.truthy()).unwrap_or(false);
    let url = if use_pinned { pinned_url.clone() } else { base };
    let mut opened = false;
    let mut reused = false;
    if launch_browser {
        if use_pinned { opened = proc::open_browser(&url); }
        else { let result = claim_and_open(&config, &token, &url)?; opened = result.0; reused = result.1; }
    }
    Ok(json::obj(vec![
        ("url", url.as_str().into()), ("canonical_url", url.as_str().into()), ("pinned_url", pinned_url.into()), ("direct_url", direct_url.into()),
        ("view_id", view_id.into()), ("kind", item.get("kind").cloned().unwrap_or("view".into())), ("label", item.get("label").cloned().unwrap_or(Json::Null)),
        ("comments_enabled", true.into()), ("opened", opened.into()), ("reused", reused.into()),
    ]))
}

fn unavailable(message: String, comments: bool) -> Json {
    let mut out = json::obj(vec![("status", "unavailable".into()), ("opened", false.into()), ("reused", false.into())]);
    if comments { out.set("comments_enabled", false.into()); }
    out.set("message", format!("Project viewer unavailable: {}", message).into());
    out
}

/// Publishes a page and hands it to the live viewer. A failure is part of the answer, not an error.
pub fn handoff_view(home: &Home, root: &Path, html_path: &Path, label: &str, kind: &str, view_id: Option<&str>, metadata: &Json, open_browser: bool, pinned: bool) -> Json {
    let result = publish_view(home, root, html_path, label, kind, view_id, metadata, !pinned)
        .and_then(|item| open_view(home, root, item.get("view_id").and_then(|v| v.str()).unwrap_or(""), open_browser, pinned));
    match result { Ok(v) => v, Err(e) => unavailable(e, true) }
}

pub fn open_project(home: &Home, root: &Path) -> Result<Json, String> {
    let token = project_token(home, root)?;
    if !has_viewer(&record(home, &token)?) { return Err("No completed project viewer. Run a build with viewing enabled first.".to_string()); }
    let config = ensure_service(home)?;
    let url = base_url(&config, &token);
    let (opened, reused, version) = claim_and_open(&config, &token, &url)?;
    Ok(json::obj(vec![("url", url.as_str().into()), ("canonical_url", url.as_str().into()), ("latest_version", version),
        ("comments_enabled", true.into()), ("opened", opened.into()), ("reused", reused.into())]))
}

/// Persists or clears the project's ViewerConfig.
pub fn set_viewer_config(home: &Home, root: &Path, viewer_config: Option<&Json>, clear: bool) -> Result<Json, String> {
    let token = project_token(home, root)?;
    let normalized = match viewer_config { Some(c) if !clear => config::normalize(c, true)?, _ => Json::Null };
    let _lock = home.locked("registry")?;
    let mut record = record(home, &token)?;
    if !has_viewer(&record) { return Err("No completed project viewer. Run a build or 'agentcad view <file>' first.".to_string()); }
    if clear || normalized.is_null() {
        record.remove("viewer_config");
        record.set("viewer_config_reset_nonce", config::make_config_nonce().into());
    } else {
        record.set("viewer_config", normalized.clone());
    }
    write_json(&home.record_path(&token)?, &record)?;
    Ok(normalized)
}

/// Applies a ViewerConfig to the live project viewer.
pub fn configure_project(home: &Home, root: &Path, viewer_config: Option<&Json>, launch_browser: bool, clear: bool) -> Result<Json, String> {
    let root = resolve(root);
    let applied = set_viewer_config(home, &root, viewer_config, clear)?;
    let token = project_token(home, &root)?;
    let config = ensure_service(home)?;
    let url = base_url(&config, &token);
    let mut opened = false;
    let mut reused = false;
    if launch_browser {
        let result = claim_and_open(&config, &token, &url)?;
        opened = result.0;
        reused = result.1;
    }
    Ok(json::obj(vec![("url", url.as_str().into()), ("canonical_url", url.as_str().into()), ("comments_enabled", true.into()),
        ("opened", opened.into()), ("reused", reused.into()), ("viewer_config", applied)]))
}

/// What `run` and `import` call after a build. It never fails the build. `started_ns` is when the command began.
pub fn handoff(home: &Home, root: &Path, version_dir: &Path, open_view: bool, started_ns: Option<i64>) -> Option<Json> {
    let result = publish(home, root, version_dir, started_ns.unwrap_or_else(|| clock::now_ns()))
        .and_then(|done| if done && open_view { open_project(home, root).map(Some) } else { Ok(None) });
    match result { Ok(v) => v, Err(e) => Some(unavailable(e, false)) }
}
