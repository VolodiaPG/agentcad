//! server.py's tools: the command line of each, and what is done with the command's response.
use crate::wire;
use base::json::{self, Json};
use base::paths;
use cloud::python::{env_set, field, repr};
use std::io::Write;
use std::os::darwin::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

const HELPER: &str = include_str!("helper.py");

fn beside(name: &str) -> Option<String> {
    let here = std::env::current_exe().map(|p| paths::resolve(&p)).unwrap_or_default();
    let found = here.with_file_name(name);
    if found.exists() { Some(paths::text(&found)) } else { None }
}

/// The native agentcad that runs the commands: AGENTCAD_CLI, the one beside this program, or the build folder's.
fn program() -> String {
    if let Some(path) = env_set("AGENTCAD_CLI") { return path; }
    if let Some(path) = beside("agentcad") { return path; }
    let here = std::env::current_exe().map(|p| paths::resolve(&p)).unwrap_or_default();
    match here.parent().and_then(|p| p.parent()) {
        Some(build) => paths::text(&build.join("agentcad").join("agentcad")),
        None => "agentcad".to_string(),
    }
}

struct Ran { status: i32, stdout: String, stderr: String }

fn execute(name: &str, args: &[String], cwd: Option<&str>, input: Option<&str>) -> Result<Ran, String> {
    let mut command = Command::new(name);
    for a in args {
        if a.contains('\0') { return Err("embedded null byte".to_string()); }
        command.arg(a);
    }
    if let Some(dir) = cwd { command.current_dir(dir); }
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("cannot start {}: {}", name, e))?;
    if let Some(text) = input {
        // A command that has stopped reading is not an error here.
        if let Some(mut pipe) = child.stdin.take() { let _ = pipe.write_all(text.as_bytes()); }
    }
    let done = child.wait_with_output().map_err(|e| format!("cannot read {}: {}", name, e))?;
    let status = match done.status.code() { Some(c) => c, None => -done.status.signal().unwrap_or(1) };
    Ok(Ran { status, stdout: String::from_utf8_lossy(&done.stdout).to_string(), stderr: String::from_utf8_lossy(&done.stderr).to_string() })
}

/// `os.chdir(cwd)` would fail: the message of its OSError.
fn entered(cwd: &str) -> Result<(), String> {
    let failed = |number: i32, text: &str| Err(format!("[Errno {}] {}: {}", number, text, repr(&Json::from(cwd))));
    match std::fs::metadata(cwd) {
        Ok(m) => if m.is_dir() { Ok(()) } else { failed(20, "Not a directory") },
        Err(e) => match e.raw_os_error() {
            Some(20) => failed(20, "Not a directory"),
            Some(13) => failed(13, "Permission denied"),
            Some(62) => failed(62, "Too many levels of symbolic links"),
            Some(63) => failed(63, "File name too long"),
            _ => failed(2, "No such file or directory"),
        },
    }
}

static WARMED: AtomicBool = AtomicBool::new(false);

/// Starts the daemon once, so that the CAD library is loaded by the time a script has to run. One that runs already
/// is kept. Like the daemon that `agentcad run` starts, it stays until `agentcad daemon stop`. This doesn't go through
/// `agentcad daemon start`, which would leave a line in the project's log.
fn warm_up() {
    if env_set("AGENTCAD_DAEMON").is_some() || WARMED.swap(true, Ordering::SeqCst) { return; }
    let python = match base::python::interpreter() { Some(p) => p, None => return };
    let mut command = Command::new(&python);
    for a in base::python::arguments("from agentcad.daemon import start_daemon; start_daemon()") { command.arg(&a); }
    // Without it, a script only takes longer.
    let _ = command.current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// `_invoke`: runs one command and reads its response.
fn invoke(args: Vec<String>, cwd: Option<&str>, input: Option<&str>) -> Result<Json, String> {
    let cwd = cwd.filter(|c| !c.is_empty());
    if let Some(dir) = cwd { entered(dir)?; }
    // Reading the documentation says nothing about a script to come.
    if args.first().map(|a| a.as_str() != "docs").unwrap_or(false) { warm_up(); }
    let ran = execute(&program(), &args, cwd, input)?;
    if let Ok(Json::Obj(items)) = json::parse(&ran.stdout) {
        let mut result = Json::Obj(items);
        // Scripts run in the CLI's warm process. Python's server is such a process itself, and doesn't mention one.
        result.remove("via");
        result.set("_exit_code", Json::Int(ran.status as i64));
        return Ok(result);
    }
    let mut message = ran.stdout.trim().to_string();
    if message.is_empty() { message = ran.stderr.trim().to_string(); }
    if message.is_empty() { message = "No output".to_string(); }
    Ok(json::obj(vec![("status", "error".into()), ("message", message.into()),
        ("exit_code", Json::Int(ran.status as i64)), ("_exit_code", Json::Int(ran.status as i64))]))
}

/// The answer of a tool: the protocol's `CallToolResult`.
pub fn text_result(text: &str, is_error: bool) -> Json {
    json::obj(vec![("content", Json::Arr(vec![json::obj(vec![("type", "text".into()), ("text", text.into())])])), ("isError", is_error.into())])
}

fn plain(result: &Json) -> Json { text_result(&wire::pretty(result), false) }

fn helper(tool: &str, arguments: &Json, result: Option<&Json>, ui: bool) -> Result<Json, String> {
    let request = json::obj(vec![("tool", tool.into()), ("arguments", arguments.clone()),
        ("result", match result { Some(r) => r.clone(), None => Json::Null }), ("ui", ui.into())]);
    let ran = execute(&base::python::interpreter().unwrap_or("python3".to_string()), &base::python::arguments(HELPER), None, Some(&request.dumps()))?;
    let last = ran.stdout.trim_end().rsplit('\n').next().unwrap_or("");
    match json::parse(last) {
        Ok(value) => Ok(value),
        Err(_) => Err(format!("The Python helper failed: {}", ran.stderr.trim().rsplit('\n').next().unwrap_or(""))),
    }
}

/// `image_reference`, for the views that `render` writes. Anything unusual is left to Python.
fn image_reference(source: &str) -> Option<Json> {
    let path = std::path::Path::new(source);
    if !source.to_ascii_lowercase().ends_with(".png") { return None; }
    if path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()) == Some("inspection".to_string()) { return None; }
    let info = std::fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() < 8 || info.len() > 128 * 1024 * 1024 { return None; }
    let data = std::fs::read(path).ok()?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") { return None; }
    Some(json::obj(vec![("source_path", source.into()), ("sha256", base::sha256::hex(&data).into()),
        ("mime_type", "image/png".into()), ("total_bytes", data.len().into())]))
}

/// `str(Path(os.path.abspath(Path(cwd) / file)))`.
fn absolute_under(cwd: &str, file: &str) -> String {
    let whole = if file.starts_with('/') { file.to_string() } else { format!("{}/{}", cwd, file) };
    let whole = if whole.starts_with('/') { whole } else { format!("{}/{}", paths::text(&paths::cwd()), whole) };
    let mut parts: Vec<&str> = Vec::new();
    for part in whole.split('/') {
        if part.is_empty() || part == "." { continue; }
        if part == ".." { parts.pop(); continue; }
        parts.push(part);
    }
    format!("/{}", parts.join("/"))
}

/// Whether `_with_images` has work beyond putting the response in a text block.
fn needs_python(result: &Json, media: &Json) -> bool {
    let delivery = field(result, "delivery");
    media.truthy() || field(delivery, "scope").str() == Some("complete_response")
        || matches!(field(delivery, "status").str(), Some("snapshot_unavailable") | Some("resource_limit"))
}

struct Line { words: Vec<String> }

impl Line {
    fn new(words: &[&str]) -> Line { Line { words: words.iter().map(|w| w.to_string()).collect() } }
    fn word(&mut self, w: &str) { self.words.push(w.to_string()); }
    fn flag(&mut self, on: bool, name: &str) { if on { self.word(name); } }
    /// `if value is not None: args.extend([name, str(value)])`.
    fn option(&mut self, name: &str, value: &Json) {
        if value.is_null() { return; }
        self.word(name);
        let text = cloud::python::str_of(value);
        self.words.push(text);
    }
    /// `if value: ...`.
    fn truthy(&mut self, name: &str, value: &Json) { if value.truthy() { self.option(name, value); } }
    fn json(&mut self, name: &str, value: &Json) {
        if value.is_null() { return; }
        self.word(name);
        self.words.push(value.dumps());
    }
    fn delivery(&mut self, a: &Json) {
        for (key, name) in [("context_window", "--context-window"), ("response_budget", "--response-budget"),
                ("response_text_budget", "--response-text-budget"), ("image_budget", "--image-budget")] {
            self.option(name, field(a, key));
        }
        let profile = field(a, "vision_profile");
        if profile.is_obj() { self.json("--vision-profile", profile); } else { self.option("--vision-profile", profile); }
    }
}

/// Runs one local tool with validated arguments `a`. An Err is the message of the exception that Python raises.
pub fn call(tool: &str, a: &Json, ui: bool) -> Result<Json, String> {
    let get = |k: &str| field(a, k);
    let flag = |k: &str| field(a, k).truthy();
    let off = |k: &str| field(a, k).bool() == Some(false);
    let text = |k: &str| field(a, k).str().unwrap_or("").to_string();
    let cwd_text = text("cwd");
    let cwd = if get("cwd").is_null() { None } else { Some(cwd_text.as_str()) };
    let mut review_prefix = vec!["review".to_string()];
    if !get("build_dir").is_null() { review_prefix.push("--build-dir".to_string()); review_prefix.push(text("build_dir")); }
    let experimental = |line: &mut Line| line.flag(flag("experimental_changes"), "--experimental-changes");
    // `_build_args` appends the build root at the end.
    let run = |mut line: Line, input: Option<&str>| {
        line.option("--build-dir", field(a, "build_dir"));
        invoke(line.words, cwd, input)
    };
    let review = |rest: Line| {
        let mut words = review_prefix.clone();
        words.extend(rest.words);
        invoke(words, cwd, None)
    };
    let result = match tool {
        "feedback" => {
            if !get("reviewed_payload").is_null() && (!get("message").is_null() || !get("report").is_null()) {
                return Ok(plain(&json::obj(vec![("command", "feedback".into()), ("status", "error".into()), ("_exit_code", Json::Int(2)),
                    ("message", "Supply reviewed_payload alone with send=True.".into())])));
            }
            let mut tail: Vec<String> = Vec::new();
            let mut input: Option<String> = None;
            if !get("reviewed_payload").is_null() {
                tail.push("--send-diagnostics".to_string()); tail.push("-".to_string());
                input = Some(get("reviewed_payload").dumps());
            }
            if !get("report").is_null() {
                tail.push("--file".to_string()); tail.push("-".to_string());
                input = Some(text("report"));
            }
            let mut line = Line::new(&["feedback"]);
            line.option("--max-entries", get("max_entries"));
            line.flag(flag("local_only"), "--local-only");
            line.flag(flag("send"), "--send");
            line.flag(flag("diagnostics"), "--diagnostics");
            line.option("--build-dir", get("build_dir"));
            line.words.extend(tail);
            if !get("message").is_null() { line.word("--"); line.word(&text("message")); }
            invoke(line.words, cwd, input.as_ref().map(|s| s.as_str()))?
        }
        "import_cad" => {
            let mut line = Line::new(&["import", &text("file")]);
            experimental(&mut line);
            line.flag(flag("experimental_inspect"), "--experimental-inspect");
            line.flag(get("report").bool() == Some(true), "--report");
            line.flag(get("report_images").bool() == Some(true), "--inspection-image");
            line.flag(flag("full_response"), "--full-response");
            line.option("--idempotency-key", get("idempotency_key"));
            line.option("--label", get("label"));
            line.flag(flag("initialize"), "--init");
            line.option("--runtime", get("runtime"));
            line.option("--validation-profile", get("validation_profile"));
            line.flag(off("view"), "--no-view");
            line.flag(off("diff"), "--no-diff");
            line.flag(off("report"), "--no-report");
            line.flag(off("report_images"), "--no-inspection-image");
            if get("max_images").int() != Some(9) { line.option("--max-images", get("max_images")); }
            if get("text_budget").int() != Some(2000) { line.option("--text-budget", get("text_budget")); }
            line.option("--checks", get("checks_file"));
            line.flag(flag("defer_checks"), "--defer-checks");
            line.flag(flag("stage"), "--stage");
            line.flag(flag("inspection_background"), "--inspection-background");
            line.option("--inspection-wait-timeout", get("inspection_wait_timeout"));
            line.delivery(a);
            let result = run(line, None)?;
            if needs_python(&result, field(field(&result, "inspection"), "media")) { return helper(tool, a, Some(&result), ui); }
            return Ok(plain(&result));
        }
        "run" => {
            let mut line = Line::new(&["run", &text("script")]);
            experimental(&mut line);
            line.flag(flag("experimental_inspect"), "--experimental-inspect");
            line.option("--label", get("output"));
            line.truthy("--render", get("render"));
            line.truthy("--export", get("export"));
            line.flag(!flag("preview"), "--no-preview");
            line.flag(!flag("diff"), "--no-diff");
            line.flag(!flag("view"), "--no-view");
            line.truthy("--params", get("params"));
            line.flag(flag("dry_run"), "--dry-run");
            line.truthy("--checks", get("checks_file"));
            line.flag(flag("defer_checks"), "--defer-checks");
            line.flag(flag("stage"), "--stage");
            line.option("--idempotency-key", get("idempotency_key"));
            run(line, None)?
        }
        "run_status" => {
            let mut line = Line::new(&["run", "--idempotency-key", &text("idempotency_key"), "--status"]);
            experimental(&mut line);
            line.flag(flag("experimental_inspect"), "--experimental-inspect");
            run(line, None)?
        }
        "deliver_image" => return helper(tool, a, None, ui),
        "render" => {
            let mut line = Line::new(&["render", &text("step_file"), "--view", &text("view")]);
            line.option("--highlight", get("highlight"));
            line.option("--section", get("section"));
            line.flag(flag("section_flip"), "--section-flip");
            line.option("--zoom", get("zoom"));
            line.truthy("--name", get("name"));
            line.truthy("--focus", get("focus"));
            line.flag(flag("no_fit"), "--no-fit");
            let mut result = run(line, None)?;
            if field(&result, "status").str() == Some("success") && field(&result, "renders").truthy() {
                if ui || !get("delivery_dir").is_null() { return helper(tool, a, Some(&result), ui); }
                let mut references = Vec::new();
                for (view, path) in field(&result, "renders").entries() {
                    let source = absolute_under(&cwd_text, path.str().unwrap_or(""));
                    match image_reference(&source) {
                        Some(mut reference) => { reference.set("view", view.as_str().into()); references.push(reference); }
                        None => return helper(tool, a, Some(&result), ui),
                    }
                }
                result.set("image_artifacts", Json::Arr(references));
            } else if ui {
                return helper(tool, a, Some(&result), ui);
            }
            result
        }
        "export" => run(Line::new(&["export", &text("step_file"), "--format", &text("formats")]), None)?,
        "measure" => {
            let mut line = Line::new(&["measure", &text("file")]);
            line.flag(flag("features"), "--features");
            line.flag(flag("cylinders_only"), "--cylinders-only");
            line.option("--diameter", get("diameter"));
            if get("tolerance").num() != Some(0.5) { line.option("--tolerance", get("tolerance")); }
            line.truthy("--axis", get("axis"));
            line.option("--limit", get("limit"));
            line.flag(flag("no_limit"), "--no-limit");
            run(line, None)?
        }
        "inspect" => {
            if !get("delivery_dir").is_null() && (!flag("image") || flag("report") || !get("artifact").is_null() || !get("job_id").is_null()
                    || flag("background") || !get("response_snapshot").is_null()) {
                return Ok(plain(&json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("_exit_code", Json::Int(1)),
                    ("reason", "invalid_workspace_delivery_mode".into()),
                    ("message", "delivery_dir requires a direct image=True request. Deliver saved report/job/artifact PNGs with deliver_image and their SHA-256.".into())])));
            }
            let mut line = Line::new(&["inspect", &text("file")]);
            line.flag(flag("experimental_geometry_search"), "--experimental-geometry-search");
            line.json("--query", get("query"));
            line.option("--search-snapshot", get("search_snapshot"));
            line.option("--cursor", get("cursor"));
            line.option("--search-id", get("search_id"));
            if get("page_size").int() != Some(10) { line.option("--page-size", get("page_size")); }
            if get("search_images").int() != Some(10) { line.option("--search-images", get("search_images")); }
            line.flag(flag("experimental_inspect"), "--experimental-inspect");
            line.option("--artifact", get("artifact"));
            if flag("artifact_offset") { line.option("--artifact-offset", get("artifact_offset")); }
            if get("artifact_bytes").int() != Some(3072) { line.option("--artifact-bytes", get("artifact_bytes")); }
            line.option("--artifact-sha256", get("artifact_sha256"));
            line.option("--artifact-expires-at", get("artifact_expires_at"));
            line.flag(flag("full_response"), "--full-response");
            line.flag(flag("report"), "--report");
            line.flag(flag("background"), "--background");
            line.option("--wait-timeout", get("wait_timeout"));
            line.option("--job", get("job_id"));
            line.option("--job-action", get("job_action"));
            line.option("--response-snapshot", get("response_snapshot"));
            line.flag(!flag("report_images"), "--no-images");
            if flag("report") || get("max_images").int() != Some(9) { line.option("--max-images", get("max_images")); }
            if flag("report") || get("text_budget").int() != Some(2000) { line.option("--text-budget", get("text_budget")); }
            line.option("--id", get("entity_id"));
            line.flag(flag("image"), "--image");
            line.flag(flag("isolate"), "--isolate");
            line.flag(flag("ids"), "--ids");
            line.flag(flag("summary"), "--summary");
            line.flag(flag("cavity"), "--cavity");
            line.option("--limit", get("limit"));
            line.flag(flag("no_limit"), "--no-limit");
            line.delivery(a);
            let result = run(line, None)?;
            let image_made = field(field(&result, "image"), "status").str() == Some("success");
            let report = match result.get("inspection") { Some(r) => r, None => &result };
            let searching = field(&result, "operation").str() == Some("geometry_search");
            let media = if searching { field(&result, "media") } else if flag("report") { field(report, "media") } else { &Json::Null };
            if ui || needs_python(&result, media) || (image_made && (flag("image") || result.get("region_map").is_some())) {
                return helper(tool, a, Some(&result), ui);
            }
            if result.get("region_map").is_none() && field(field(&result, "delivery"), "scope").str() == Some("geometry_search") {
                let mut answer = text_result(&result.dumps(), false);
                answer.set("structuredContent", wire::without_nulls(&result));
                let flagged = answer.remove("isError").unwrap_or(Json::Bool(false));
                answer.set("isError", flagged);
                return Ok(answer);
            }
            result
        }
        "check_spec" => {
            let mut line = Line::new(&["check-spec", &text("file")]);
            experimental(&mut line);
            if !get("spec_file").is_null() { line.word(&text("spec_file")); }
            line.flag(flag("complete"), "--complete");
            run(line, None)?
        }
        "promote" => {
            let mut line = Line::new(&["promote"]);
            experimental(&mut line);
            if !get("revision").is_null() { line.word(&text("revision")); }
            line.option("--idempotency-key", get("idempotency_key"));
            line.option("--target", get("target"));
            line.flag(flag("status"), "--status");
            run(line, None)?
        }
        "changes_list" => {
            let mut line = Line::new(&["changes", "list"]);
            line.option("--limit", get("limit"));
            experimental(&mut line);
            line.option("--before", get("before"));
            run(line, None)?
        }
        "changes_show" => { let mut line = Line::new(&["changes", "show", &text("revision")]); experimental(&mut line); run(line, None)? }
        "changes_compare" => {
            let mut line = Line::new(&["changes", "compare", &text("baseline"), &text("revision")]);
            experimental(&mut line);
            run(line, None)?
        }
        "changes_restore" | "changes_repair" => {
            let repair = tool == "changes_repair";
            let mut line = Line::new(&["changes", if repair { "repair" } else { "restore" }]);
            experimental(&mut line);
            if !get("revision").is_null() { line.word(&text("revision")); }
            if repair && !get("source").is_null() { line.word(&text("source")); }
            line.option("--idempotency-key", get("idempotency_key"));
            line.option("--label", get("label"));
            if repair { line.option("--params", get("params")); }
            line.flag(flag("status"), "--status");
            run(line, None)?
        }
        "docs" => {
            let mut line = Line::new(&["docs"]);
            if flag("section") { line.word(&text("section")); }
            line.truthy("--runtime", get("runtime"));
            run(line, None)?
        }
        "context" => { let mut line = Line::new(&["context"]); experimental(&mut line); run(line, None)? }
        "recover" => {
            let mut line = Line::new(&["recover", &text("version_dir")]);
            experimental(&mut line);
            line.flag(flag("make_current"), "--make-current");
            run(line, None)?
        }
        "diff" => run(Line::new(&["diff", &text("ref1"), &text("ref2")]), None)?,
        "viewer" => {
            let mut line = Line::new(&["viewer", &text("action")]);
            experimental(&mut line);
            line.option("--revision", get("revision"));
            line.json("--config-json", get("config"));
            line.flag(flag("reset_config"), "--reset-config");
            line.flag(!flag("open_browser"), "--no-open");
            run(line, None)?
        }
        "view" => {
            let mut line = Line::new(&["view", &text("file")]);
            experimental(&mut line);
            if !get("file_b").is_null() { line.word(&text("file_b")); }
            line.flag(flag("overlay"), "--overlay");
            line.flag(flag("measure"), "--measure");
            line.option("--spec", get("spec_file"));
            line.flag(flag("validation"), "--validation");
            line.json("--config-json", get("config"));
            line.flag(!flag("open_browser"), "--no-open");
            run(line, None)?
        }
        "review_list" => { let mut line = Line::new(&["list"]); line.option("--status", get("status")); review(line)? }
        "review_show" => review(Line::new(&["show", &text("comment_id")]))?,
        "review_comment" => {
            let mut line = Line::new(&["comment", "--message", &text("message"), "--part", &text("part_id"), "--scope", &text("scope"), "--version", &text("version")]);
            match get("point_mm") {
                Json::Null => {}
                Json::Arr(items) => {
                    if items.len() != 3 || items.iter().any(|v| v.num().is_none()) {
                        return Ok(plain(&json::obj(vec![("command", "review".into()), ("status", "error".into()),
                            ("message", "point_mm must be a [x, y, z] list of 3 finite numbers or an 'X,Y,Z' string.".into()), ("_exit_code", Json::Int(1))])));
                    }
                    let parts: Vec<String> = items.iter().map(|v| repr(v)).collect();
                    line.word(&format!("--point-mm={}", parts.join(",")));
                }
                other => line.word(&format!("--point-mm={}", other.str().unwrap_or(""))),
            }
            review(line)?
        }
        "review_reply" => {
            let mut line = Line::new(&["reply", &text("comment_id"), "--message", &text("message")]);
            line.option("--version", get("version"));
            review(line)?
        }
        "review_mark_addressed" => {
            let mut line = Line::new(&["mark-addressed", &text("comment_id"), "--version", &text("version")]);
            line.option("--message", get("message"));
            review(line)?
        }
        "review_resolve" => {
            let mut line = Line::new(&["resolve", &text("comment_id")]);
            line.option("--message", get("message"));
            line.option("--version", get("version"));
            review(line)?
        }
        "review_reopen" => {
            let mut line = Line::new(&["reopen", &text("comment_id")]);
            line.option("--message", get("message"));
            review(line)?
        }
        _ => return Err(format!("Unknown tool: {}", tool)),
    };
    Ok(plain(&result))
}

/// The cloud tools run in the server's own process, through the same client as the CLI.
pub fn cloud(tool: &str, a: &Json) -> Json {
    let operation = match tool {
        "cloud_create_project" => "create_project",
        "cloud_import" => "import_step",
        "cloud_change_download" => "change_download",
        other => other.strip_prefix("cloud_").unwrap_or(other),
    };
    let mut args = a.clone();
    if matches!(operation, "run" | "import_step" | "check_spec" | "download" | "stage" | "change_download") {
        let chosen = field(a, "cwd").str().filter(|c| !c.is_empty()).map(|c| cloud::account::expand(c))
            .unwrap_or_else(|| paths::text(&paths::cwd()));
        args.set("cwd", paths::text(&paths::resolve(std::path::Path::new(&chosen))).into());
    }
    let mut result = cloud::client::cloud_call(operation, "local_mcp", &args);
    let failed = matches!(field(&result, "status").str(), Some("error") | Some("failed"));
    result.set("_exit_code", Json::Int(if failed { 1 } else { 0 }));
    plain(&result)
}
