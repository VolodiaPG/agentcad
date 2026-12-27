//! Runs a user's CAD script in Python: in the daemon's warm process, or in a fresh one if no daemon listens
//! (src/agentcad/script_worker.py has the other end).
use base::json::{self, Json};
use base::paths;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::os::darwin::process::{Command, Stdio};

unsafe extern "C" {
    fn ac_user() -> i32;
    fn ac_worker_open(folder: *const u8, path: *const u8) -> i32;
    fn ac_worker_close(file: i32);
    fn ac_worker_send(file: i32, data: *const u8, size: usize, milliseconds: i32) -> i32;
    fn ac_worker_receive(file: i32, milliseconds: i32, out: *mut *mut u8, size: *mut usize) -> i32;
    fn ac_worker_free(data: *mut u8);
}

/// The daemon sends a sign of life every 5 s, so a longer silence means that it is gone.
const SILENCE_MS: i32 = 30_000;

pub struct Answer {
    /// The outcome, with the keys of `script_worker.execute`.
    pub result: Json,
    /// The version of agentcad that ran the script. A daemon may be older than the installed package.
    pub version: String,
    pub warm: bool,
}

fn start(python: &Path, code: &str) -> Command {
    let mut command = Command::new(&paths::text(python));
    for argument in base::python::arguments(code) { command.arg(&argument); }
    command
}

/// `sys.prefix`, which keys the daemon: the environment's folder, or what the interpreter says.
fn prefix(python: &Path) -> Option<PathBuf> {
    if let Some(environment) = python.parent().and_then(|bin| bin.parent()) {
        if environment.join("pyvenv.cfg").exists() { return Some(paths::resolve(environment)); }
    }
    let asked = start(python, "import os; print(os.path.realpath(sys.prefix))").output().ok()?;
    Some(PathBuf::from(String::from_utf8_lossy(&asked.stdout).trim().to_string()))
}

/// The daemon's socket, and the private folder that has to hold it unless the user chose the path.
fn socket(python: &Path) -> Option<(Option<String>, String)> {
    if let Ok(path) = std::env::var("AGENTCAD_SOCKET_PATH") { if !path.is_empty() { return Some((None, path)); } }
    let folder = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(root) if !root.is_empty() => format!("{}/agentcad", root),
        _ => format!("/tmp/agentcad-{}", unsafe { ac_user() }),
    };
    let tag = base::sha256::hex(paths::text(&prefix(python)?).as_bytes())[..8].to_string();
    Some((Some(folder.clone()), format!("{}/daemon-{}.sock", folder, tag)))
}

/// The caller's `AGENTCAD_*` settings, without those of the daemon process itself.
fn settings() -> Json {
    let mut out = Vec::new();
    for (key, value) in std::env::vars() {
        let own = key.starts_with("AGENTCAD_DAEMON") || key.as_str() == "AGENTCAD_SOCKET_PATH" || key.as_str() == "AGENTCAD_PID_PATH";
        if key.starts_with("AGENTCAD_") && !own { out.push((key, Json::Str(value))); }
    }
    Json::Obj(out)
}

fn terminated(text: &str) -> Vec<u8> { let mut v = text.as_bytes().to_vec(); v.push(0); v }

/// Ok(None): no daemon took the request, so it is safe to run the script elsewhere.
fn ask_daemon(python: &Path, request: &Json) -> Result<Option<Json>, String> {
    let (folder, path) = match socket(python) { Some(s) => s, None => return Ok(None) };
    let folder = folder.map(|f| terminated(&f));
    let path = terminated(&path);
    let parent = match &folder { Some(f) => f.as_ptr(), None => std::ptr::null() };
    let file = unsafe { ac_worker_open(parent, path.as_ptr()) };
    if file < 0 { return Ok(None); }
    let answer = exchange(file, request);
    unsafe { ac_worker_close(file) };
    // The script may have run by now, and may have written files. Don't run it twice.
    answer.map(Some)
}

fn exchange(file: i32, request: &Json) -> Result<Json, String> {
    let text = request.dumps();
    let lost = || "The daemon stopped answering while the script ran. Its outcome is unknown.".to_string();
    if unsafe { ac_worker_send(file, text.as_ptr(), text.len(), SILENCE_MS) } != 0 { return Err(lost()); }
    loop {
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut size = 0usize;
        if unsafe { ac_worker_receive(file, SILENCE_MS, &mut data, &mut size) } != 0 { return Err(lost()); }
        let frame = unsafe { std::slice::from_raw_parts(data as *const u8, size).to_vec() };
        unsafe { ac_worker_free(data) };
        let frame = json::parse(&String::from_utf8_lossy(&frame)).map_err(|_| lost())?;
        if frame.get("type").and_then(|t| t.str()) != Some("progress") { return Ok(frame); }
        let seconds = frame.get("elapsed_s").and_then(|s| s.num()).map(|s| format!(" ({}s)", base::pyfmt::general(s))).unwrap_or_default();
        eprintln!("[agentcad] daemon command still running{}\u{2026}", seconds);
    }
}

fn fresh_process(python: &Path, request: &Json) -> Result<Json, String> {
    let mut child = start(python, "from agentcad.script_worker import main; main()").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()
        .map_err(|e| format!("Cannot start {}: {}", paths::text(python), e))?;
    let text = request.dumps();
    if let Some(mut input) = child.stdin.take() { input.write_all(text.as_bytes()).map_err(|e| e.to_string())?; }
    let mut answer = String::new();
    if let Some(mut output) = child.stdout.take() { output.read_to_string(&mut answer).map_err(|e| e.to_string())?; }
    let status = child.wait().map_err(|e| e.to_string())?;
    json::parse(&answer).map_err(|_| match status.code() {
        Some(code) => format!("The script's process ended without an answer (exit status {}).", code),
        None => format!("The script's process ended without an answer (signal {}).", status.signal().unwrap_or(0)),
    })
}

/// Runs a script. `request` has the keys that script_worker.py documents, but for `type`, `cwd` and `env`.
pub fn run(mut request: Json, use_daemon: bool) -> Result<Answer, String> {
    let python = base::python::interpreter().map(PathBuf::from).ok_or("Cannot find the Python that has agentcad installed. Set AGENTCAD_PYTHON to it.")?;
    request.set("type", "script".into());
    request.set("cwd", paths::text(&paths::cwd()).into());
    request.set("env", settings());
    let use_daemon = use_daemon && !std::env::var("AGENTCAD_DAEMON").map(|v| !v.is_empty()).unwrap_or(false);
    let warm = if use_daemon { ask_daemon(&python, &request)? } else { None };
    // An older daemon doesn't know this request, and says so without doing anything.
    let warm = warm.filter(|a| a.get("type").and_then(|t| t.str()) == Some("script_result"));
    let is_warm = warm.is_some();
    let answer = match warm {
        Some(a) => a,
        None => { request.set("spawn_daemon", use_daemon.into()); fresh_process(&python, &request)? }
    };
    let result = answer.get("result").cloned().ok_or("The script's process gave no result.")?;
    Ok(Answer { result, version: answer.get("version").and_then(|v| v.str()).unwrap_or("").to_string(), warm: is_warm })
}
