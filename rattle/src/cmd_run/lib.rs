//! `agentcad run` (commands/run.py). The script runs in Python (worker), everything around it here.
mod beside;
mod build;
mod reply;
mod script;
mod text;
mod track;

use base::json::{self, Json};
use base::{paths, shlex};
use changes_core::experimental;
use changes_core::requests::{Claim, RunRequest};
use changes_core::retention::{self, Change};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use reply::Invocation;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use track::{Shared, Tracker};
use viewer::live::{self, Home};

/// Why the pipeline stopped before its success response.
pub(crate) enum Fail {
    /// A response that ends the run with status 1, or 0.
    Respond(Json, i32),
    /// An exception: a committed core stays successful, anything else is an internal error.
    Raise(String),
    /// A project or history error.
    Error(versioning::Error),
    /// Nothing was done: the Python command runs instead.
    Defer,
}
impl From<String> for Fail { fn from(m: String) -> Fail { Fail::Raise(m) } }
impl From<versioning::Error> for Fail {
    fn from(e: versioning::Error) -> Fail {
        match e.kind {
            versioning::Kind::Project | versioning::Kind::Unported => Fail::Error(e),
            versioning::Kind::Os => Fail::Raise(format!("OSError: {}", e.message)),
            versioning::Kind::Key => Fail::Raise(format!("KeyError: {}", e.message)),
            _ => Fail::Raise(format!("ValueError: {}", e.message)),
        }
    }
}
impl From<project::Fault> for Fail { fn from(f: project::Fault) -> Fail { Fail::Error(f.into()) } }
pub(crate) type Step<T> = Result<T, Fail>;

/// One run that reached its script.
pub(crate) struct Run {
    pub call: Invocation,
    pub total: Instant,
    pub shared: Shared,
    pub change: Option<Change>,
    pub request: Option<RunRequest>,
    pub manifest: Json,
}

impl Run {
    pub fn heartbeat(&self, message: &str) {
        eprintln!("[agentcad] {} (+{:.1}s)", message, self.total.elapsed().as_secs_f64());
    }

    pub fn track(&self) -> std::sync::MutexGuard<'_, Tracker> {
        match self.shared.lock() { Ok(t) => t, Err(poisoned) => poisoned.into_inner() }
    }
}

fn candidates() -> Vec<String> {
    let mut names: Vec<String> = match std::fs::read_dir(paths::cwd()) {
        Ok(entries) => entries.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".py")).collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names.truncate(5);
    names
}

/// Prints a response of this command and notes it for the session log.
fn emit(ctx: &mut Ctx, payload: Json, call: &Invocation, change: Option<&mut Change>, request: Option<&RunRequest>, open_view: bool) -> Json {
    let shown = reply::finish(reply::contract(payload, call), call, change, request, open_view);
    ctx.emit(shown.clone());
    shown
}

/// A project error that leaves the command, as the CLI group words it for `run`.
fn refuse(ctx: &mut Ctx, call: &Invocation, mut failure: project::Fault, change: Option<&mut Change>) -> Stop {
    let mut payload = failure.payload("run");
    failure.next_actions = None;
    payload.set("label", call.label.clone().into());
    payload.set("artifact_created", false.into());
    payload.set("outputs", json::obj(vec![("step", Json::Null)]));
    let shown = reply::finish(payload, call, change, None, false);
    ctx.quiet = true;
    ctx.emit(shown);
    Stop::Exit(1)
}

fn fault(ctx: &mut Ctx, call: &Invocation, error: versioning::Error, change: Option<&mut Change>) -> Stop {
    if error.kind == versioning::Kind::Unported { return Stop::Defer; }
    if error.kind != versioning::Kind::Project { return experimental::stop(ctx, error, call.experimental); }
    refuse(ctx, call, project::Fault::new(&error.reason, error.message, error.suggestion), change)
}

/// The viewer's note about a run that didn't produce a new snapshot (`cli.py`).
fn note_viewer(call: &Invocation, result: &Json, started_ns: i64) {
    let home = match Home::for_layout(&call.layout) { Ok(h) => h, Err(_) => return };
    let root = call.layout.build_root.clone();
    if !call.experimental { let _ = live::use_standard(&home, &root); }
    if call.warm { return; }
    let status = result.get("status").and_then(|s| s.str()).unwrap_or("");
    let blocked = matches!(status, "checks_failed" | "checks_pending" | "checks_unavailable" | "not_promoted" | "staged");
    let failed = blocked || matches!(status, "error" | "failed" | "validation_error" | "invalid_geometry" | "timeout");
    let unavailable = status == "success" && result.get("version").map(|v| v.truthy()).unwrap_or(false)
        && !result.get("viewer").map(|v| v.truthy()).unwrap_or(false) && !result.get("sketch_only").map(|v| v.truthy()).unwrap_or(false);
    if failed || unavailable {
        let attempt = if blocked { status } else if failed { "failed" } else { "preview_unavailable" };
        let label = result.get("label").and_then(|l| l.str()).filter(|l| !l.is_empty()).unwrap_or("unlabeled");
        let _ = live::record_failure(&home, &root, label, attempt, started_ns);
    }
}

pub use beside::maybe_draw;

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let total = Instant::now();
    let started_ns = base::clock::now_ns();
    let experimental = args.flag("experimental_changes");
    let dry_run = args.flag("dry_run");
    let status_only = args.flag("request_status");
    let script = args.str("script").map(|s| s.to_string());
    let key = args.str("idempotency_key").map(|s| s.to_string());
    let label = args.str("label").map(|s| s.to_string());
    let legacy = args.str("legacy_output").map(|s| s.to_string());
    let output = label.clone().filter(|l| !l.is_empty()).or(legacy.clone());
    let cad_file = script.as_ref().map(|s| geom_step::detect::is_recognized_cad_extension(s)).unwrap_or(false);
    // A CAD file is for `import`, and Click words a missing or doubled argument.
    if !status_only && (script.is_none() || cad_file || (label.is_some() && legacy.is_some()) || (output.is_none() && !dry_run)) {
        return Err(Stop::Defer);
    }

    let mut call = Invocation { layout: ctx.layout.clone(), argv: ctx.argv.clone(), script: script.clone().unwrap_or_default(), label: output.clone(),
        legacy_output: legacy.is_some(), runtime: None, runtime_source: None, script_output: String::new(), stage: args.flag("stage"), experimental,
        dry_run, warm: false, recovery: String::new(), source: None,
        model: json::obj(vec![("runtime", Json::Null), ("params", args.str("params").map(|s| s.to_string()).into()),
            ("validation_profile", args.str("validation_profile").unwrap_or("deliverable").into())]) };

    ctx.quiet = dry_run || status_only;

    // project_options and change_options, which run before the command.
    let needs_flag = args.flag("stage") || args.str("checks_file").is_some() || args.flag("defer_checks") || status_only || (key.is_some() && !cad_file);
    if needs_flag && !experimental { return Err(fault(ctx, &call, experimental::required(experimental::DEFAULT_REQUIRED), None)); }
    if !dry_run && !status_only {
        if let Err(e) = experimental::guard_history(&ctx.layout.build_root, experimental) { return Err(fault(ctx, &call, e, None)); }
    }
    let writes = !dry_run && !status_only;
    if ctx.layout.configured() { if let Err(f) = ctx.layout.read_manifest(false) { return Err(refuse(ctx, &call, f, None)); } }
    if writes { if let Err(f) = ctx.layout.preflight() { return Err(refuse(ctx, &call, f, None)); } }
    let requirements = match retention::requirements(args.str("checks_file"), args.flag("defer_checks"), args.flag("stage"), dry_run) {
        Ok(r) => r,
        Err(e) => return Err(fault(ctx, &call, e, None)),
    };

    if status_only {
        let key = match key.filter(|k| !k.is_empty()) {
            Some(k) => k,
            None => return Err(fault(ctx, &call, versioning::Error::project("run_key_required", "Run status requires --idempotency-key.",
                "Read a saved run with agentcad run --idempotency-key KEY --status."), None)),
        };
        let allowed = ["request_status", "idempotency_key", "build_dir", "no_daemon", "experimental_inspect", "experimental_changes"];
        let others = ["script", "label", "legacy_output", "render", "export", "preview", "auto_diff", "open_view", "params", "dry_run",
            "runtime", "validation_profile", "stage", "checks_file", "defer_checks"];
        if others.iter().any(|n| !allowed.contains(n) && args.given(n)) || script.is_some() {
            return Err(fault(ctx, &call, versioning::Error::project("run_status_options", "Status accepts only a key and optional build directory.",
                "Omit SCRIPT and build options when reading a saved run."), None));
        }
        let reply = RunRequest::new(ctx.layout.clone(), &key, None).and_then(|mut r| r.lookup());
        return match reply {
            Ok(reply) => {
                let shown = reply::finish(reply.payload, &call, None, None, false);
                ctx.emit(shown);
                if reply.code == 0 { Ok(()) } else { Err(Stop::Exit(reply.code as i32)) }
            }
            Err(e) => Err(fault(ctx, &call, e, None)),
        };
    }
    let script = script.unwrap_or_default();
    if key.is_some() && dry_run {
        return Err(fault(ctx, &call, versioning::Error::project("run_key_needs_retention", "Retry keys require a retained run, not --dry-run.",
            "Remove --dry-run to save the attempt, or omit the key for a dry run."), None));
    }
    if let Some(name) = &output {
        if let Err(e) = versioning::validate_version_label(name) {
            let next = reply::retry_command(&call, args, None, &[], &[("label", Some("first".to_string()))]);
            let mut failure = project::Fault::new(&e.reason, e.message, e.suggestion);
            failure.next_actions = Some(vec![next]);
            return Err(refuse(ctx, &call, failure, None));
        }
    }
    call.recovery = reply::retry_command(&call, args, Some(&script), &[], &[("label", Some(output.clone().unwrap_or("LABEL".to_string())))]);

    if let Some(export) = args.str("export") {
        let formats = script::export_formats(export);
        let invalid: Vec<&str> = formats.iter().map(|f| f.as_str()).filter(|f| !matches!(*f, "stl" | "glb" | "obj")).collect();
        if formats.is_empty() || !invalid.is_empty() {
            let (message, next) = if formats.is_empty() {
                (text::NO_FORMATS.to_string(), reply::retry_command(&call, args, None, &["--export"], &[]))
            } else {
                let kept: Vec<&str> = formats.iter().map(|f| f.as_str()).filter(|f| !invalid.contains(f)).collect();
                (format!("Unsupported format(s): {}. Supported: stl, glb, obj. STEP is always produced by a successful run; read outputs.step. --export is only for mesh formats.", invalid.join(", ")),
                    reply::retry_command(&call, args, None, &[], &[("export", if kept.is_empty() { None } else { Some(kept.join(",")) })]))
            };
            let payload = json::obj(vec![("command", "run".into()), ("status", "error".into()), ("message", message.into()), ("next_actions", json::arr(vec![next]))]);
            let shown = emit(ctx, payload, &call, None, None, false);
            note_viewer(&call, &shown, started_ns);
            return Err(Stop::Exit(1));
        }
    }

    // `_validate_run_input`
    let path = Path::new(&script);
    if !(path.is_file() && paths::text(path).to_lowercase().ends_with(".py") && path.extension().is_some()) {
        let (kind, mut message) = if !path.exists() { ("script_not_found", format!("Script file '{}' not found.", script)) }
            else if !path.is_file() { ("invalid_script_path", format!("Script path '{}' is not a file.", script)) }
            else { ("invalid_script_type", format!("Expected a Python CAD script (.py), got '{}'. Shell scripts cannot be executed by agentcad run.", script)) };
        let found = candidates();
        let actions = if found.is_empty() {
            message.push_str(" No Python scripts in this directory; write one first.");
            vec!["agentcad docs quickstart".to_string()]
        } else {
            message.push_str(&format!(" Python scripts here: {}.", found.join(", ")));
            found.iter().take(3).map(|n| reply::retry_command(&call, args, Some(n), &[], &[])).collect()
        };
        let payload = json::obj(vec![("command", "run".into()), ("status", "error".into()), ("error_kind", kind.into()), ("message", message.into()),
            ("next_actions", json::arr(actions))]);
        let shown = emit(ctx, payload, &call, None, None, false);
        note_viewer(&call, &shown, started_ns);
        return Err(Stop::Exit(1));
    }

    let manifest = ctx.manifest()?;
    let mut request = None;
    let mut held = None;
    if let Some(key) = &key {
        let semantic = script::semantic(args, &output, &requirements);
        let claim = RunRequest::new(ctx.layout.clone(), key, Some((&script, semantic)))
            .and_then(|mut r| r.begin().map(|claim| (r, claim)));
        match claim {
            Ok((_, Claim::Replay(reply))) => {
                ctx.emit(reply::finish(reply.payload, &call, None, None, false));
                return if reply.code == 0 { Ok(()) } else { Err(Stop::Exit(reply.code as i32)) };
            }
            Ok((r, Claim::Execute(lock))) => { request = Some(r); held = Some(lock); }
            Err(e) => return Err(fault(ctx, &call, e, None)),
        }
    }

    let mut change = None;
    if experimental && !dry_run {
        let mut retained = Change::new(ctx.layout.clone(), true);
        retained.measure = Some(change_geometry::measure);
        retained.requirements = requirements;
        retained.defer_checks = args.flag("defer_checks");
        retained.stage = args.flag("stage");
        change = Some(retained);
    }
    let shared: Shared = Arc::new(Mutex::new(Tracker::default()));
    if let Some(seconds) = track::timeout_seconds() { track::watch(&shared, &call, seconds); }
    let mut run = Run { call, total, shared, change, request, manifest };

    let outcome = build::execute(&mut run, args);
    let (payload, status) = match outcome {
        Ok(payload) => (payload, 0),
        Err(Fail::Respond(payload, status)) => (payload, status),
        Err(Fail::Defer) => return Err(Stop::Defer),
        Err(Fail::Error(e)) => {
            run.track().discard_reservation();
            if run.request.is_some() && e.kind == versioning::Kind::Project {
                (project::Fault::new(&e.reason, e.message, e.suggestion).payload("run"), 1)
            } else {
                return Err(fault(ctx, &run.call, e, run.change.as_mut()));
            }
        }
        Err(Fail::Raise(message)) => {
            let recovered = run.track().recover(&message, None, &run.call);
            match recovered {
                Some(response) => (response, 0),
                None => {
                    run.track().discard_reservation();
                    (json::obj(vec![("command", "run".into()), ("status", "error".into()), ("message", format!("Internal error: {}", message).into())]), 1)
                }
            }
        }
    };
    // The watchdog waits on this lock, so it can't print a second response.
    let tracker = run.shared.lock();
    let shown = emit(ctx, payload, &run.call, run.change.as_mut(), run.request.as_ref(), args.flag("open_view"));
    if !dry_run { note_viewer(&run.call, &shown, started_ns); }
    drop(tracker);
    drop(held);
    // Ends here, so that no detached thread and no kernel teardown delays the exit.
    ctx.log();
    std::process::exit(status);
}
