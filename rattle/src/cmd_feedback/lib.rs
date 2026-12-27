//! `agentcad feedback` and `agentcad subscribe` (commands/feedback.py, subscribe.py, feedback_policy.py, session_log.py).
//!
//! Every upload goes to the Python command: it alone speaks HTTPS and words the failures.
use base::json::{self, Json};
use base::{paths, shlex};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use std::io::{Read, Write};
use std::path::Path;
use usage::py;

const URL: &str = "https://agentcad.dev/api/feedback";
const TEMPLATE: &str = include_str!("template.md");
const BRIEF_LIMIT: usize = 2000;

unsafe extern "C" {
    fn popen(command: *const u8, mode: *const u8) -> *mut u8;
    fn fread(data: *mut u8, size: usize, count: usize, stream: *mut u8) -> usize;
    fn pclose(stream: *mut u8) -> i32;
}

/// `sys.version` and `platform.platform()` of the interpreter that goes with this program.
fn interpreter() -> Option<(String, String)> {
    let python = std::env::var("AGENTCAD_PYTHON").ok().unwrap_or_else(|| {
        let here = std::env::current_exe().map(|p| paths::resolve(&p)).unwrap_or_default();
        let beside = here.with_file_name("python");
        if beside.exists() { paths::text(&beside) } else { "python3".to_string() }
    });
    let script = "import json,platform,sys;print(json.dumps([sys.version,platform.platform()]))";
    let mut command = format!("{} -I -c {} 2>/dev/null", shlex::quote(&python), shlex::quote(script)).into_bytes();
    command.push(0);
    let stream = unsafe { popen(command.as_ptr(), b"r\0".as_ptr()) };
    if stream.is_null() { return None; }
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let got = unsafe { fread(chunk.as_mut_ptr(), 1, chunk.len(), stream) };
        if got == 0 || got > chunk.len() { break; }
        out.extend_from_slice(&chunk[..got]);
    }
    if unsafe { pclose(stream) } != 0 { return None; }
    let value = json::parse(py::strip(std::str::from_utf8(&out).ok()?)).ok()?;
    let items = value.items();
    if items.len() != 2 { return None; }
    Some((items[0].str()?.to_string(), items[1].str()?.to_string()))
}

fn action(ctx: &Ctx, words: &[&str]) -> String {
    let mut command: Vec<String> = vec!["agentcad".to_string(), "feedback".to_string()];
    for w in words { command.push(w.to_string()); }
    if ctx.layout.configured() { command.push("--build-dir".to_string()); command.push(paths::text(&ctx.layout.build_root)); }
    shlex::join(&command)
}

/// A `click.UsageError` from the command itself: no project fields, no log, status 2.
fn refuse(ctx: &Ctx, kind: &str, message: String) -> Stop {
    project::say(&usage::raised(&cli::spec(), &ctx.argv, kind, message).dumps());
    Stop::Exit(2)
}

fn usage_error(ctx: &Ctx, message: &str) -> Stop { refuse(ctx, "usage_error", message.to_string()) }
fn bad(ctx: &Ctx, option: &str, message: String) -> Stop { refuse(ctx, "invalid_value", format!("Invalid value for {}: {}", option, message)) }

fn read_bytes(name: &str) -> std::io::Result<Vec<u8>> {
    if name != "-" { return std::fs::read(name); }
    let mut data = Vec::new();
    std::io::stdin().read_to_end(&mut data)?;
    Ok(data)
}

/// The `json.load` check of a reviewed payload. It never returns Ok: a good payload is an upload.
fn reviewed(ctx: &Ctx, name: &str) -> Stop {
    // Python has to read standard input itself.
    if name == "-" { return Stop::Defer; }
    let wrong = |why: String| bad(ctx, "--send-diagnostics", format!("Cannot read reviewed JSON: {}", why));
    let text = match read_bytes(name) {
        Ok(data) => match py::utf8(&data) { Ok(t) => py::newlines(t), Err(why) => return wrong(why) },
        Err(e) => return wrong(py::os_error(&e, name)),
    };
    if text.starts_with('\u{feff}') { return wrong("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)".to_string()); }
    match json::parse(&text) {
        Err(why) => wrong(why),
        Ok(value) if !value.is_obj() || !value.truthy() => bad(ctx, "--send-diagnostics", "Reviewed payload must be a nonempty JSON object.".to_string()),
        Ok(_) => Stop::Defer,
    }
}

/// feedback_policy.py `sharing_policy`.
fn policy(root: &Path, recipient: &str) -> Json {
    let saved = std::fs::read_to_string(root.join(".agentcad/feedback-sharing.json")).ok().and_then(|t| json::parse(&t).ok()).unwrap_or(Json::Null);
    let scope = paths::text(&paths::resolve(root));
    let enabled = saved.get("policy_version").map(|v| v.num() == Some(1.0) || v.bool() == Some(true)).unwrap_or(false)
        && saved.get("enabled").and_then(|v| v.bool()) == Some(true)
        && saved.get("recipient").and_then(|v| v.str()) == Some(recipient)
        && saved.get("scope").and_then(|v| v.str()) == Some(scope.as_str());
    json::obj(vec![
        ("enabled", enabled.into()), ("policy_version", 1i64.into()), ("scope", scope.into()), ("recipient", recipient.into()),
        ("fields", json::arr(vec!["summary", "agentcad_version"])), ("brief_limit", BRIEF_LIMIT.into()),
    ])
}

fn line_break(c: char) -> bool { matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}') }

/// `_report_summary`: the first line that is neither comment nor heading.
fn summary(report: &str) -> String {
    let mut text = String::new();
    let mut rest = report;
    while let Some(at) = rest.find("<!--") {
        let end = match rest[at + 4..].find("-->") { Some(e) => at + 4 + e + 3, None => break };
        text.push_str(&rest[..at]);
        rest = &rest[end..];
    }
    text.push_str(rest);
    for line in text.split(line_break) {
        let line = py::strip(line);
        if !line.is_empty() && !line.starts_with('#') { return line.chars().take(240).collect(); }
    }
    "Feedback report".to_string()
}

/// `SessionLogger.get_session_bundle`. Python stops on a damaged line of the log; such a line is left out here.
fn bundle(root: &Path, title: &str, max: i64, python: &(String, String)) -> Json {
    let log = std::fs::read(root.join(".agentcad/session.jsonl")).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
    let entries: Vec<Json> = log.split(|c| c == '\n' || c == '\r').filter_map(|l| json::parse(py::strip(l)).ok())
        .filter(|e| e.get("command").is_some() && e.get("result").map(|r| r.is_obj()).unwrap_or(false)).collect();
    let status = |e: &Json| e.get("result").and_then(|r| r.get("status")).and_then(|s| s.str()).unwrap_or("").to_string();
    let errors = entries.iter().filter(|e| ["failed", "error", "validation_error", "invalid_geometry"].contains(&status(e).as_str())).count();
    let successes = entries.iter().filter(|e| status(e).as_str() == "success").count();
    let (mut sequences, mut retries, mut i) = (0usize, 0usize, 0usize);
    while i < entries.len() {
        let mut j = i + 1;
        while j < entries.len() && entries[j].get("command") == entries[i].get("command") { j += 1; }
        if j - i > 1 { sequences += 1; retries += j - i - 1; }
        i = j;
    }
    let skip = entries.len().saturating_sub(max as usize);
    json::obj(vec![
        ("summary", title.into()),
        ("session_log", Json::Arr(entries[skip..].to_vec())),
        ("friction_signals", json::obj(vec![
            ("total_commands", entries.len().into()), ("errors", errors.into()), ("successes", successes.into()),
            ("retry_sequences", sequences.into()), ("total_retries", retries.into()),
        ])),
        ("environment", json::obj(vec![
            ("python_version", python.0.as_str().into()), ("agentcad_version", data::version().into()), ("platform", python.1.as_str().into()),
        ])),
    ])
}

/// `uuid4().hex`.
fn random_hex() -> Option<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom").ok()?.read_exact(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Some(bytes.iter().map(|b| format!("{:02x}", b)).collect())
}

fn template(ctx: &mut Ctx, output: Option<&str>) -> Outcome {
    let mut response = json::obj(vec![
        ("command", "feedback".into()), ("status", "success".into()), ("mode", "template".into()), ("submitted", false.into()),
        ("more_at", "agentcad docs feedback".into()),
    ]);
    match output {
        Some(output) => {
            let name = py::path(output);
            let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&name).and_then(|mut f| f.write_all(TEMPLATE.as_bytes()));
            if let Err(e) = made {
                return Err(bad(ctx, "--output", format!("Cannot create template {}: {}. Choose a new file; existing files are not overwritten.", name, py::os_error(&e, &name))));
            }
            let at = paths::text(&paths::resolve(Path::new(&name)));
            response.set("template_file", at.as_str().into());
            response.set("hint", "Fill in the report, then record it locally. Add --send only when the human requests sharing. Nothing was sent.".into());
            response.set("next_actions", json::arr(vec![action(ctx, &["--file", &at])]));
        }
        None => {
            response.set("template", TEMPLATE.into());
            response.set("hint", "Save a template, fill it in, then record the file locally. Nothing was sent.".into());
            response.set("next_actions", json::arr(vec![action(ctx, &["--template", "--output", "feedback.md"])]));
        }
    }
    ctx.emit(response);
    Ok(())
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    ctx.quiet = true;
    // Click opens `--file` and `--send-diagnostics` while it parses.
    if let Some((payload, status)) = usage::check(&cli::spec(), &ctx.argv) {
        project::say(&payload.dumps());
        return Err(Stop::Exit(status));
    }
    let message = args.str("message").map(|s| s.to_string());
    let file = args.str("feedback_file").map(|s| s.to_string());
    let (show, output) = (args.flag("show_template"), args.str("output"));
    let (local, send, diagnostics) = (args.flag("local_only"), args.flag("send"), args.flag("diagnostics"));
    let recording = !show && (message.is_some() || file.is_some());
    if recording { agent_setup::group_gate(ctx)?; }
    if local && send { return Err(usage_error(ctx, "--local-only and --send cannot be combined.")); }
    if diagnostics && send { return Err(usage_error(ctx, "--diagnostics only prepares a local preview; review it before --send-diagnostics FILE --send.")); }
    let recipient = std::env::var("AGENTCAD_FEEDBACK_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| URL.to_string());
    let root = ctx.layout.build_root.clone();
    // Decide about an upload before anything is written, and before standard input is read.
    let automatic = file.is_none() && message.as_ref().map(|m| m.chars().count() <= BRIEF_LIMIT && !py::strip(m).is_empty()).unwrap_or(false)
        && policy(&root, &recipient).get("enabled") == Some(&Json::Bool(true));
    let reviewing = args.str("send_diagnostics");
    let usable = recording && output.is_none() && !(message.is_some() && file.is_some()) && reviewing.is_none();
    if usable && !local && !diagnostics && (send || automatic) { return Err(Stop::Defer); }
    let python = if usable { match interpreter() { Some(p) => Some(p), None => return Err(Stop::Defer) } } else { None };
    if recording { agent_setup::preflight(ctx)?; }
    if let Some(reviewing) = reviewing {
        if !send || message.is_some() || file.is_some() || show || output.is_some() || diagnostics || local {
            return Err(usage_error(ctx, "Use --send-diagnostics FILE --send alone, after human review and authorization of the complete payload."));
        }
        return Err(reviewed(ctx, reviewing));
    }
    if (show || (message.is_none() && file.is_none())) && (send || diagnostics || local) {
        return Err(usage_error(ctx, "Provide a MESSAGE or --file for recording, preview, or one-off sharing."));
    }
    if output.is_some() && !show { return Err(usage_error(ctx, "--output requires --template.")); }
    if message.is_some() as i32 + file.is_some() as i32 + show as i32 > 1 {
        return Err(usage_error(ctx, "Choose a MESSAGE, --file, or --template; do not combine them."));
    }
    if show {
        if output.is_some() { return template(ctx, output); }
        let mut out = std::io::stdout();
        let _ = out.write_all(TEMPLATE.as_bytes());
        let _ = out.flush();
        eprintln!("Fill in the report, then record locally with {}.\nTo save it directly as UTF-8: {}\nNothing was sent. Reports stay local unless the human requests --send.",
            action(ctx, &["--file", "feedback.md"]), action(ctx, &["--template", "--output", "feedback.md"]));
        return Ok(());
    }
    if message.is_none() && file.is_none() { return template(ctx, None); }
    let is_report = file.is_some();
    let message = match &file {
        Some(name) => {
            let unreadable = |why: String| bad(ctx, "--file", format!("Cannot read report as UTF-8: {}. Convert the file to UTF-8 before submitting.", why));
            match read_bytes(name) {
                Ok(data) => match py::utf8(&data) { Ok(t) => py::newlines(t), Err(why) => return Err(unreadable(why)) },
                Err(e) => return Err(unreadable(py::os_error(&e, name))),
            }
        }
        None => message.clone().unwrap_or_default(),
    };
    if py::strip(&message).is_empty() {
        return Err(usage_error(ctx, "Feedback cannot be empty. Write an observation or fill in a report with --template."));
    }
    let python = match python { Some(p) => p, None => return Err(Stop::Defer) };
    let folder = root.join(".agentcad").join("feedback");
    agent_setup::make_dirs(&folder).map_err(|_| Stop::Defer)?;
    let now = base::clock::utc_iso();
    let stamp: String = now.chars().take(19).filter(|c| *c != '-' && *c != ':').collect();
    let id = match random_hex() { Some(id) => id, None => return Err(Stop::Defer) };
    let bundle_file = folder.join(format!("{}Z-{}.json", stamp, id));
    let title = if is_report { summary(&message) } else { message.clone() };
    let mut saved = bundle(&root, &title, args.int("max_entries").unwrap_or(10), &python);
    if is_report {
        saved.set("report", message.as_str().into());
        saved.set("report_format", "markdown".into());
    }
    std::fs::write(&bundle_file, format!("{}\n", saved.dumps_indent(2))).map_err(|_| Stop::Defer)?;
    let mut response = json::obj(vec![
        ("command", "feedback".into()), ("status", "success".into()), ("bundle_file", paths::text(&bundle_file).into()),
        ("remote", "skipped".into()), ("submitted", false.into()), ("discord", Json::Null), ("neon_row_id", Json::Null),
        ("sharing", policy(&root, &recipient)), ("mode", if diagnostics { "diagnostic_preview" } else { "observation" }.into()),
    ]);
    if diagnostics {
        response.set("payload", saved.clone());
        response.set("recipient", recipient.as_str().into());
        let at = paths::text(&bundle_file);
        response.set("next_actions", json::arr(vec![action(ctx, &["--send-diagnostics", &at, "--send"])]));
        response.set("hint", "Nothing sent. Review the COMPLETE payload, remove/redact fields in the JSON file, and obtain human authorization before sending.".into());
    }
    if is_report {
        response.set("report_format", "markdown".into());
        response.set("report_chars", message.chars().count().into());
    } else {
        response.set("bundle", saved);
    }
    ctx.emit(response);
    Ok(())
}

/// A valid address is an upload. An invalid one is refused here.
pub fn subscribe(ctx: &mut Ctx, args: &Args) -> Outcome {
    ctx.quiet = true;
    let email = args.str("email").unwrap_or("");
    let normalised = py::strip(email).to_lowercase();
    let mut parts = normalised.split('@');
    let (local, domain, more) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().is_some());
    let inner_dot = domain.char_indices().any(|(i, c)| c == '.' && i > 0 && i + 1 < domain.len());
    let valid = !normalised.chars().any(py::is_space) && !local.is_empty() && !more && inner_dot;
    if valid && normalised.chars().count() <= 254 { return Err(Stop::Defer); }
    // This command has no project options, so Python adds no project fields.
    project::say(&json::obj(vec![
        ("command", "subscribe".into()), ("status", "error".into()), ("error", format!("Invalid email address: {}", py::repr(email)).into()),
    ]).dumps());
    Err(Stop::Exit(1))
}
