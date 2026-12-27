//! `agentcad import` (commands/import_cmd.py), and the steps that its responses take in cli.py before they are
//! printed.
mod label;
mod refusals;
mod scaffold;

use base::json::{self, Json};
use base::{paths, shlex};
use build_core::Lifecycle;
use changes_core::experimental;
use changes_core::requests::{self, Claim, ImportRequest};
use changes_core::retention::{self, Change};
use cli::Args;
use geom_base::Shape;
use geom_step::assembly::Assembly;
use project::{Ctx, Layout, Outcome, Stop};
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Kind};
use viewer::live::Home;

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// A Python exception that would leave `_import_impl`, with the name of its type.
struct Raised { name: &'static str, error: Error }

enum Fail {
    /// The response is out.
    Done(Stop),
    Raised(Raised),
}
impl From<Error> for Fail {
    fn from(error: Error) -> Fail {
        let name = match error.kind { Kind::Os => "OSError", Kind::Key => "KeyError", Kind::Project => "ProjectError", Kind::Store => "ChangeStoreError", _ => "ValueError" };
        Fail::Raised(Raised { name, error })
    }
}
impl From<project::Fault> for Fail { fn from(fault: project::Fault) -> Fail { Error::from(fault).into() } }

fn runtime_error(message: String) -> Fail { Fail::Raised(Raised { name: "RuntimeError", error: Error::value(&message) }) }

struct Call<'a> {
    ctx: &'a mut Ctx,
    args: &'a Args,
    change: Change,
    /// Set while this call owns the lock of its retry key.
    request: Option<ImportRequest>,
    /// The budgets of `delivery_options`, or None with --full-response.
    policy: Option<Json>,
    on: bool,
    /// The response is a project error.
    project_error: bool,
    open_view: bool,
    started_ns: i64,
}

impl<'a> Call<'a> {
    /// What `click.echo` does to a response of this command, then the status it exits with.
    fn emit(&mut self, payload: Json, code: i32) -> Stop { self.publish(payload, code, false) }

    fn publish(&mut self, mut payload: Json, code: i32, replay: bool) -> Stop {
        let layout = self.ctx.layout.clone();
        if !replay {
            payload = self.change.attach(payload);
            if let (true, Some(attempt)) = (self.on, &self.change.attempt) {
                payload = change_geometry::finish_response(&layout, &attempt.store.root, &attempt.revision_id, self.open_view, payload);
            }
        }
        if self.on { payload = experimental::present(payload); }
        if let (false, Some(request)) = (replay, &self.request) { payload = request.finish_response(payload, code as i64); }
        let mut shown = inspection::presentation::format_response(payload, &layout);
        // Lifecycle decisions use the complete outcome, not what delivery keeps of it.
        if !replay && !self.project_error && !(self.on && self.change.attempt.is_some()) { live_build(&layout, &shown, self.on, self.started_ns); }
        if let Some(policy) = &self.policy {
            let file = self.args.str("file").unwrap_or("");
            shown = inspection::apply_delivery(shown, &layout, &inspection::Delivery {
                policy: policy.clone(), source: paths::text(&paths::resolve(Path::new(file))), argument: file.to_string(), exit_code: code,
            });
        }
        project::say(&shown.dumps());
        log(self.ctx, shown);
        Stop::Exit(code)
    }

    fn fail(&mut self, fields: Vec<(&str, Json)>) -> Fail { let payload = response(fields); Fail::Done(self.emit(payload, 1)) }

    /// An error that left `_import_impl`, as cli.py answers it.
    fn raised(&mut self, raised: Raised) -> Stop {
        let error = raised.error;
        let payload = if error.kind == Kind::Project {
            // Python leaves no session log line for these.
            self.ctx.quiet = true;
            self.project_error = true;
            project::Fault::new(&error.reason, error.message, error.suggestion).payload("import")
        } else {
            response(vec![("status", "error".into()), ("message", format!("Internal error: {}: {}", raised.name, error.message).into())])
        };
        self.emit(payload, 1)
    }

    /// `_pin_source`: the retained copy of the source, when this call keeps changes.
    fn pin(&mut self, path: PathBuf, label: Option<&str>, name: &str) -> Result<PathBuf, Fail> {
        let suffix = geom_step::suffix(&paths::text(&path)).to_lowercase();
        if !self.ctx.layout.manifest_path().is_file() || !matches!(suffix.as_str(), ".step" | ".stp" | ".brep") || !path.is_file() { return Ok(path); }
        let source = match std::fs::read(&path) { Ok(s) => s, Err(_) => return Ok(path) };
        let chosen = label.filter(|l| !l.is_empty()).map(|l| l.to_string()).unwrap_or_else(|| stem(self.args.str("file").unwrap_or("")));
        let chosen = label::safe(if chosen.is_empty() { "import" } else { &chosen });
        let model = json::obj(vec![("command", "import".into()), ("validation_profile", self.args.str("validation_profile").unwrap_or("deliverable").into()),
            ("runtime", self.args.str("runtime").map(|r| r.to_string()).into())]);
        if self.change.begin("import", &chosen, &source, name, &model, None)? {
            if let Some(attempt) = &self.change.attempt {
                if let Some(request) = &self.request { request.bind_attempt(attempt)?; }
            }
            // Optional viewer availability can't prevent a retained edit.
            if let Ok(home) = Home::for_layout(&self.ctx.layout) { let _ = change_geometry::enable(&home, &self.ctx.layout.build_root); }
        }
        match &self.change.attempt { Some(a) => Ok(a.source_path()?), None => Ok(path) }
    }
}

fn response(fields: Vec<(&str, Json)>) -> Json {
    let mut payload = json::obj(vec![("command", "import".into())]);
    payload.update(json::obj(fields));
    payload
}

/// `_record_live_build`: what the live viewer shows about an import that left no new page.
fn live_build(layout: &Layout, result: &Json, on: bool, started_ns: i64) {
    let home = match Home::for_layout(layout) { Ok(home) => home, Err(_) => return };
    // Viewer availability can't change a CAD result.
    if !on { let _ = viewer::live::use_standard(&home, &layout.build_root); }
    let status = at(result, "status").str().unwrap_or("");
    let blocked = matches!(status, "checks_failed" | "checks_pending" | "checks_unavailable" | "not_promoted" | "staged");
    let failed = blocked || matches!(status, "error" | "failed" | "validation_error" | "invalid_geometry" | "timeout");
    let unavailable = status == "success" && at(result, "version").truthy() && !at(result, "viewer").truthy();
    if !(failed || unavailable) { return; }
    let label = if at(result, "label").truthy() { versioning::py_str(at(result, "label")) } else { "unlabeled".to_string() };
    let attempt = if blocked { status } else if failed { "failed" } else { "preview_unavailable" };
    let _ = viewer::live::record_failure(&home, &layout.build_root, &label, attempt, started_ns);
}

/// `Ctx::log`, which only sees what `Ctx::emit` printed.
fn log(ctx: &Ctx, result: Json) {
    if ctx.quiet || std::env::var("AGENTCAD_NO_LOG").map(|v| !v.is_empty()).unwrap_or(false) { return; }
    let args = ctx.argv.get(1..).map(|a| a.to_vec()).unwrap_or_default();
    let line = json::obj(vec![
        ("timestamp", base::clock::utc_iso().into()), ("command", ctx.command.as_str().into()),
        ("args", json::obj(vec![("argv", json::arr(args))])), ("result", result),
    ]);
    let folder = ctx.layout.build_root.join(".agentcad");
    if std::fs::create_dir_all(&folder).is_err() { return; }
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(folder.join("session.jsonl")) {
        let _ = file.write_all(format!("{}\n", line.dumps()).as_bytes());
    }
}

/// `Path(file).stem`.
fn stem(file: &str) -> String {
    let name = geom_step::name(file);
    let suffix = geom_step::suffix(file);
    name[..name.len() - suffix.len()].to_string()
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let started_ns = base::clock::now_ns();
    let file = args.str("file").unwrap_or("").to_string();
    let on = args.flag("experimental_changes");
    let init = args.flag("init_flag");
    let key = args.str("idempotency_key");

    // Python words usage errors, and answers a key of an older release that ran without inspection.
    let background = args.flag("inspection_background");
    let wait = args.num("inspection_wait_timeout");
    if (background && wait.is_some()) || wait.map(|w| !w.is_finite()).unwrap_or(false) { return Err(Stop::Defer); }
    if let Some(key) = key { if legacy_retry(ctx, key) { return Err(Stop::Defer); } }
    let runtime = args.str("runtime");
    if init && !ctx.layout.manifest_path().exists() {
        if runtime == Some("cadquery") && !has_cadquery() { return Err(Stop::Defer); }
        if agent_setup::needs_python(&ctx.layout.project_root) { return Err(Stop::Defer); }
    }

    let (stage, defer_checks) = (args.flag("stage"), args.flag("defer_checks"));
    let checks = args.str("checks_file");
    if !on && (stage || defer_checks || checks.is_some()) { return Err(experimental::stop(ctx, experimental::required(experimental::DEFAULT_REQUIRED), false)); }
    if let Err(e) = experimental::guard_history(&ctx.layout.build_root, on) { return Err(experimental::stop(ctx, e, on)); }
    let manifest_there = ctx.layout.manifest_path().exists();
    if ctx.layout.configured() && (!init || manifest_there) {
        if let Err(f) = ctx.layout.read_manifest(false) { return Err(experimental::fault(ctx, f, on)); }
    }
    if let Err(f) = ctx.layout.preflight() { return Err(experimental::fault(ctx, f, on)); }

    let full = args.flag("full_response");
    let values = json::obj(["context_window", "response_budget", "response_text_budget", "image_budget", "vision_profile"]
        .iter().map(|name| (*name, args.get(name).clone())).collect());
    let budgets = match inspection::policy_values(&values) {
        Ok(found) => found,
        Err(why) => return Err(experimental::stop(ctx, Error::project("invalid_delivery_budget", &why, "Use agentcad docs editing for inspection budget controls."), on)),
    };
    if full && budgets.is_some() { return Err(Stop::Defer); }
    let policy = if full { None } else { Some(budgets.unwrap_or_else(|| Json::Obj(Vec::new()))) };

    let mut change = Change::new(ctx.layout.clone(), on);
    change.measure = Some(change_geometry::measure);
    change.stage = stage;
    change.defer_checks = defer_checks;
    let open_view = args.flag("open_view");
    let mut call = Call { ctx, args, change, request: None, policy, on, project_error: false, open_view, started_ns };
    match retention::requirements(checks, defer_checks, stage, false) {
        Ok(found) => call.change.requirements = found,
        Err(error) => return Err(call.raised(Raised { name: "ProjectError", error })),
    }

    let key = match key {
        Some(k) => k.to_string(),
        None => return outcome(&mut call, PathBuf::from(&file)).map_err(|fail| match fail { Fail::Done(stop) => stop, Fail::Raised(r) => call.raised(r) }),
    };
    let label = match args.str("label") { Some(l) => l.to_string(), None => stem(&file) };
    let mut semantic = json::obj(vec![
        ("label", label::safe(&label).into()), ("runtime", runtime.map(|r| r.to_string()).into()),
        ("validation_profile", args.str("validation_profile").unwrap_or("deliverable").into()),
        ("open_view", open_view.into()), ("auto_diff", args.flag("auto_diff").into()),
        ("inspection_image", args.flag("inspection_image").into()), ("show_report", args.flag("show_report").into()),
        ("max_images", Json::Int(args.int("max_images").unwrap_or(9))), ("text_budget", Json::Int(args.int("text_budget").unwrap_or(2000))),
    ]);
    if checks.is_some() { semantic.set("requirements", call.change.requirements.clone()); }
    if defer_checks { semantic.set("defer_checks", true.into()); }
    if stage { semantic.set("stage", true.into()); }

    let mut request = match ImportRequest::new(call.ctx.layout.clone(), &key, &file, semantic, on) {
        Ok(r) => r,
        Err(error) => return Err(call.raised(Raised { name: "ProjectError", error })),
    };
    let lock = match request.begin() {
        Ok(Claim::Execute(lock)) => lock,
        Ok(Claim::Replay(reply)) => {
            let stop = call.publish(reply.payload, reply.code as i32, true);
            return if reply.code == 0 { Ok(()) } else { Err(stop) };
        }
        Err(error) => return Err(call.raised(Raised { name: "ProjectError", error })),
    };
    let source = request.source_path.clone();
    call.request = Some(request);
    let done = outcome(&mut call, source).map_err(|fail| match fail {
        Fail::Done(stop) => stop,
        Fail::Raised(r) if r.error.kind == Kind::Project => call.raised(r),
        Fail::Raised(r) => interrupted(&mut call, r),
    });
    drop(lock);
    done
}

/// A response with status 0 ends the command without an error.
fn outcome(call: &mut Call, source: PathBuf) -> Result<(), Fail> {
    match import(call, source) {
        Err(Fail::Done(Stop::Exit(0))) => Ok(()),
        other => other,
    }
}

/// `ImportRequest._run` after an unexpected error: the committed version, else "interrupted".
fn interrupted(call: &mut Call, raised: Raised) -> Stop {
    let mut request = match call.request.take() { Some(r) => r, None => return call.raised(raised) };
    let found = request.recover();
    call.request = Some(request);
    let mut payload = match found { Ok(p) => p, Err(error) => return call.raised(Raised { name: "ProjectError", error }) };
    let mut warnings = at(&payload, "warnings").items().to_vec();
    warnings.push(format!("Import stopped: {}: {}", raised.name, raised.error.message).into());
    payload.set("warnings", Json::Arr(warnings));
    let code = if matches!(at(&payload, "status").str(), Some("success") | Some("staged")) { 0 } else { 1 };
    call.emit(payload, code)
}

/// Whether this key was saved by a release that ran without inspection, or its record can't be read.
fn legacy_retry(ctx: &Ctx, key: &str) -> bool {
    if !requests::valid_key(key) { return false; }
    let id = format!("import_{}", versioning::sha256_hex(key.as_bytes()));
    let path = match ctx.layout.artifact_path(&format!(".agentcad/import_requests/{}/request.json", id)) { Ok(p) => p, Err(_) => return false };
    if !path.exists() { return false; }
    match requests::read(&path, &id) {
        Ok(record) => match record.get("semantic") {
            Some(semantic) => semantic.is_obj() && semantic.get("experimental_inspect").and_then(|v| v.bool()) == Some(false) || !semantic.is_obj(),
            None => true,
        },
        Err(_) => true,
    }
}

/// Whether CadQuery is in the site-packages of the interpreter that goes with this program.
fn has_cadquery() -> bool {
    let python = match std::env::var("AGENTCAD_PYTHON") {
        Ok(p) => PathBuf::from(p),
        Err(_) => match std::env::current_exe() { Ok(here) => paths::resolve(&here).with_file_name("python"), Err(_) => return false },
    };
    let lib = match python.parent().and_then(|bin| bin.parent()) { Some(p) => p.join("lib"), None => return false };
    ["python3.10", "python3.11", "python3.12"].iter().any(|v| lib.join(v).join("site-packages/cadquery/__init__.py").is_file())
}

/// `_bootstrap_manifest`.
fn bootstrap(call: &mut Call, runtime: Option<&str>) -> Result<(), Fail> {
    let layout = &call.ctx.layout;
    let root = layout.project_root.clone();
    let runtime = runtime.unwrap_or("build123d");
    let mut manifest = json::obj(vec![
        ("name", root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default().into()), ("version", data::version().into()),
        ("created", base::clock::utc_iso().into()), ("runtime", runtime.into()), ("versions", Json::Arr(Vec::new())),
    ]);
    if layout.configured() { manifest.set("project_root", paths::text(&root).into()); }
    {
        let _lock = versioning::version_lock(&layout.build_root)?;
        if !layout.manifest_path().exists() { versioning::atomic_write_json(&layout.manifest_path(), &manifest)?; }
    }
    match agent_setup::install_all(&root, runtime) {
        Ok(_) => Ok(()),
        Err(agent_setup::Failure::Fault(fault)) => Err(fault.into()),
        Err(_) => Err(runtime_error("Could not install the agent guide.".to_string())),
    }
}

/// `_export_step`: an assembly keeps its document; other shapes go into a compound.
fn export_step(document: Option<&Assembly>, shape: Shape, path: &Path) -> Result<(), String> {
    match document {
        Some(assembly) => geom_step::assembly::write(assembly, path),
        None => {
            let compound = geom_base::int(&geom_base::ask("import_compound", shape, vec![])?, "shape");
            geom_step::write_step(Shape(compound), path)
        }
    }
}

/// The STEP file as `output.step` and every later reader of it see it.
fn measured(path: &Path, shape: Shape, profile: &str) -> Result<(Json, Json), Fail> {
    geom_build::validated_metrics(shape, profile, Some(&paths::text(path))).map_err(runtime_error)
}

fn file_hash(path: &Path) -> Result<String, Fail> { Ok(versioning::sha256_hex(&versioning::read_bytes(path)?)) }

/// `shutil.copy2`. The error is `str(OSError)`.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| geom_manifest::os_text(&e, &paths::text(from)))
}

fn import(call: &mut Call, source: PathBuf) -> Result<(), Fail> {
    let args = call.args;
    let file = args.str("file").unwrap_or("").to_string();
    let runtime = args.str("runtime");
    let init = args.flag("init_flag");
    let profile = args.str("validation_profile").unwrap_or("deliverable").to_string();
    let auto_diff = args.flag("auto_diff");
    let manifest_path = call.ctx.layout.manifest_path();

    if let Some(runtime) = runtime {
        if manifest_path.exists() {
            return Err(call.fail(vec![("status", "error".into()),
                ("message", "--runtime only applies when --init creates a new agentcad.json; the manifest already exists.".into()),
                ("suggestion", format!("Run `agentcad import {file}` to use the project's recorded runtime, or use `agentcad import --init --runtime {runtime} {file}` in a fresh directory. To override the engine for one script, use `agentcad run --runtime {runtime} <script>`.").into())]));
        }
        if !init {
            return Err(call.fail(vec![("status", "error".into()), ("message", "--runtime requires --init to create agentcad.json.".into()),
                ("suggestion", format!("Use `agentcad import --init --runtime {runtime} {file}` to bootstrap the project and import in one command.").into())]));
        }
    }

    let original = geom_step::name(&file);
    let given = args.str("label");
    let mut path = call.pin(source, given, &original)?;

    let detection = geom_step::detect::detect(&paths::text(&path));
    if at(&detection, "category").str() != Some("tier0_brep") {
        let payload = refusals::not_tier0(&file, &detection);
        return Err(Fail::Done(call.emit(payload, 1)));
    }

    if !manifest_path.exists() {
        if !init {
            return Err(call.fail(vec![("status", "error".into()), ("message", "agentcad.json not found in current directory.".into()),
                ("suggestion", format!("Run `agentcad init` first, or use `agentcad import --init {file}` to bootstrap a manifest and import in one command.").into())]));
        }
        bootstrap(call, runtime)?;
    }

    let manifest = call.ctx.layout.read_manifest(false)?;
    let versions = at(&manifest, "versions").items().to_vec();
    path = call.pin(path, given, &original)?;

    let label = match given { Some(l) => l.to_string(), None => { let s = stem(&file); if s.is_empty() { "import".to_string() } else { s } } };
    let label = label::safe(&label);
    let ext = geom_step::suffix(&paths::text(&path)).to_lowercase();

    let shown = geom_step::posix(&paths::text(&path));
    let mut assembly_warning = None;
    let mut document = None;
    let loaded = if ext.as_str() == ".step" || ext.as_str() == ".stp" {
        match geom_step::assembly::read(&shown) {
            Ok(found) => { let shape = found.shape; document = Some(found); Ok(shape) }
            Err(why) => {
                assembly_warning = Some(format!("Source assembly metadata unavailable: {}", why));
                geom_step::load(&shown, None)
            }
        }
    } else {
        geom_step::load(&shown, None)
    };
    let shape = match loaded {
        Ok(shape) => shape,
        Err(why) => return Err(call.fail(vec![("status", "malformed".into()), ("format_detected", at(&detection, "format").clone()),
            ("extension", at(&detection, "extension").clone()), ("size_bytes", at(&detection, "size_bytes").clone()), ("message", why.into()),
            ("suggestion", "If re-exporting from your CAD tool doesn't help, run `agentcad inspect <file>` for more diagnostic detail.".into())])),
    };

    let (mut metrics, mut validation) = measured(&path, shape, &profile)?;
    let build_root = call.ctx.layout.build_root.clone();

    if let Some(invalid) = geom_build::invalid_geometry_payload("import", &metrics, Some(&validation)) {
        let reservation = versioning::reserve_version(&build_root, &label, "_invalid")?;
        let dir_name = reservation.dir_name.clone();
        let copied = reservation.path.join(format!("source{}", ext));
        if let Err(why) = copy(&path, &copied) {
            let _ = std::fs::remove_dir_all(&reservation.path);
            return Err(call.fail(vec![("status", "error".into()), ("format_detected", at(&detection, "format").clone()),
                ("message", format!("Could not copy source file: {}", why).into())]));
        }
        let mut meta = invalid;
        meta.update(json::obj(vec![
            ("version_recorded", true.into()), ("version", reservation.number.into()), ("label", label.as_str().into()), ("source", "import".into()),
            ("original_filename", original.as_str().into()), ("sha256", file_hash(&path)?.into()), ("tool_version", data::version().into()),
            ("created", base::clock::utc_iso().into()), ("outputs", json::obj(vec![("source", format!("{}/source{}", dir_name, ext).into())])),
        ]));
        let mut entry = json::obj(vec![("version", reservation.number.into()), ("label", label.as_str().into()), ("status", "invalid_geometry".into()),
            ("source", "import".into()), ("path", format!("{}/", dir_name).into())]);
        if let Some(request) = &call.request { requests::mark_core(&mut meta, &mut entry, "import_request", &request.request_id, &request.fingerprint); }
        if let Err(e) = call.change.prepare(&mut meta, None) {
            let _ = std::fs::remove_dir_all(&reservation.path);
            return Err(e.into());
        }
        changes_core::promotion::commit_version(&reservation, &mut meta, &entry, false, call.on)?;
        meta.set("path", format!("{}/", dir_name).into());
        return Err(Fail::Done(call.emit(meta, 1)));
    }

    // Requirements and delivery must use the same STEP bytes.
    let mut diagnostic = None;
    if let Some(directory) = call.change.attempt.as_ref().map(|a| a.directory.clone()) {
        let target = directory.join("import-normalized.step");
        let exported = export_step(document.as_ref(), shape, &target);
        call.change.capture_geometry(&target)?;
        exported.map_err(runtime_error)?;
        let reloaded = geom_step::load(&paths::text(&target), None).map_err(|why| Fail::from(Error::value(&why)))?;
        let found = measured(&target, reloaded, &profile)?;
        metrics = found.0;
        validation = found.1;
        let mut candidate = response(vec![("status", "success".into()), ("metrics", metrics.clone()), ("validation", validation.clone()),
            ("validation_profile", profile.as_str().into())]);
        if let Some(blocked) = call.change.assess(&mut candidate, &target)? {
            let _ = std::fs::remove_file(&target);
            let code = if at(&blocked, "status").str() == Some("staged") { 0 } else { 1 };
            return Err(Fail::Done(call.emit(blocked, code)));
        }
        diagnostic = Some(target);
    }

    let reservation = versioning::reserve_version(&build_root, &label, "")?;
    let dir_name = reservation.dir_name.clone();
    let version_dir = reservation.path.clone();
    let number = reservation.number;
    if let Err(why) = copy(&path, &version_dir.join(format!("source{}", ext))) {
        let _ = std::fs::remove_dir_all(&version_dir);
        return Err(call.fail(vec![("status", "error".into()), ("format_detected", at(&detection, "format").clone()),
            ("message", format!("Could not copy source file: {}", why).into())]));
    }

    let step = version_dir.join("output.step");
    let written = match &diagnostic {
        Some(file) => std::fs::rename(file, &step).map_err(|e| geom_manifest::os_text(&e, &paths::text(file))),
        None => export_step(document.as_ref(), shape, &step),
    };
    if let Err(why) = written {
        call.change.capture_geometry(&step)?;
        let _ = std::fs::remove_dir_all(&version_dir);
        return Err(call.fail(vec![("status", "malformed".into()), ("format_detected", at(&detection, "format").clone()),
            ("message", format!("Imported the file but couldn't re-export to STEP: {}", why).into()),
            ("suggestion", "Geometry may have non-manifold features; try cleaning the source.".into())]));
    }

    let previous = build_core::find_prev_success(&versions).cloned();
    let previous_dir = match &previous { Some(p) => Some(call.ctx.layout.version_dir(p)?), None => None };
    let has_previous_step = previous_dir.as_ref().map(|d| d.join("output.step").exists()).unwrap_or(false);
    let sha256 = file_hash(&path)?;
    let created = base::clock::utc_iso();
    let open_view = call.open_view;
    let pending = || json::obj(vec![("status", "pending".into())]);
    let mut meta = response(vec![
        ("status", "success".into()), ("core", json::obj(vec![("status", "success".into()), ("committed_at", created.as_str().into())])),
        ("version", number.into()), ("label", label.as_str().into()), ("source", "import".into()),
        ("original_filename", original.as_str().into()), ("sha256", sha256.as_str().into()), ("tool_version", data::version().into()),
        ("created", created.as_str().into()),
        ("outputs", json::obj(vec![("step", format!("{}/output.step", dir_name).into()), ("source", format!("{}/source{}", dir_name, ext).into())])),
        ("metrics", metrics), ("validation", validation), ("validation_profile", profile.as_str().into()),
        ("artifacts", json::obj(vec![
            ("preview", pending()), ("viewer_glb", pending()),
            ("diff", build_core::artifact_state(auto_diff && has_previous_step,
                if !auto_diff { "Automatic comparison disabled with --no-diff." } else { "No previous successful STEP to compare." })),
            ("viewer", pending()), ("browser", build_core::artifact_state(open_view, "Browser launch disabled with --no-view.")),
            ("edit_scaffold", pending()), ("geometry_manifest", pending()), ("inspection_image", pending()), ("inspection_report", pending()),
        ])),
    ]);
    let comparing = auto_diff && has_previous_step;
    if comparing { meta.set("comparison_phases", compare::Recorder::new().entries.clone()); }
    let mut entry = json::obj(vec![("version", number.into()), ("label", label.as_str().into()), ("status", "success".into()), ("source", "import".into()),
        ("path", format!("{}/", dir_name).into())]);
    if let Some(request) = &call.request { requests::mark_core(&mut meta, &mut entry, "import_request", &request.request_id, &request.fingerprint); }
    if let Err(e) = call.change.prepare(&mut meta, Some(&step)) {
        let _ = std::fs::remove_dir_all(&version_dir);
        return Err(e.into());
    }
    if let Err(e) = changes_core::promotion::commit_version(&reservation, &mut meta, &entry, true, call.on) {
        if e.reason.as_str() != "promotion_refused" { return Err(e.into()); }
        let _ = std::fs::remove_dir_all(&version_dir);
        let mut payload = changes_core::promotion::refused_payload("import", &e);
        payload.set("label", label.as_str().into());
        return Err(Fail::Done(call.emit(payload, 1)));
    }

    let life = RefCell::new(Lifecycle::new(version_dir.join("meta.json"), meta));
    if let Some(warning) = &assembly_warning { life.borrow_mut().add_warning(warning)?; }
    finish(call, &life, Built { shape, document, version_dir, dir_name, number, label, original, sha256, previous, previous_dir, comparing })
}

/// What the optional work after the commit starts from.
struct Built {
    shape: Shape,
    document: Option<Assembly>,
    version_dir: PathBuf,
    dir_name: String,
    number: i64,
    label: String,
    original: String,
    sha256: String,
    previous: Option<Json>,
    previous_dir: Option<PathBuf>,
    comparing: bool,
}

/// `_attempt_artifact`: a failure of optional work is recorded and never fails the import.
fn attempted(life: &RefCell<Lifecycle>, name: &str, kind: &str, done: Result<(), String>) -> Result<bool, Fail> {
    let mut life = life.borrow_mut();
    match done {
        Ok(()) => { life.set_artifact(name, "success", None)?; Ok(true) }
        Err(why) => {
            let message = format!("{}: {}", kind, why);
            life.set_artifact(name, "failed", Some(&message))?;
            life.add_warning(&format!("Optional {} work failed; core STEP remains successful: {}", name, message))?;
            Ok(false)
        }
    }
}

fn put(life: &RefCell<Lifecycle>, group: Option<&str>, key: &str, value: Json) -> Result<(), Fail> {
    let mut life = life.borrow_mut();
    match group {
        Some(group) => {
            if let Some(found) = life.meta.get_mut(group) { found.set(key, value); }
        }
        None => life.meta.set(key, value),
    }
    Ok(life.persist()?)
}

fn finish(call: &mut Call, life: &RefCell<Lifecycle>, built: Built) -> Result<(), Fail> {
    let args = call.args;
    let layout = call.ctx.layout.clone();
    let step = built.version_dir.join("output.step");
    let dir_name = built.dir_name.clone();
    let inside = |name: &str| format!("{}/{}", dir_name, name);

    // IDs come from the normalized geometry, before any rendering.
    let units: Vec<String> = built.document.as_ref().map(|d| d.source_length_units.clone()).unwrap_or_default();
    let made = geom_manifest::create_manifest(&step, built.number, &json::obj(vec![
        ("sha256", built.sha256.as_str().into()), ("filename", built.original.as_str().into()), ("length_units", json::arr(units)),
        ("assembly_metadata", if built.document.is_some() { "preserved_source_document" } else { "derived_normalized_geometry" }.into()),
    ]));
    let (geometry, failure) = match made { Ok(data) => (Some(data), Ok(())), Err(why) => (None, Err(why)) };
    let manifest_ok = attempted(life, "geometry_manifest", "ValueError", failure)?;
    if let Some(data) = &geometry {
        put(life, Some("outputs"), "geometry_manifest", inside("geometry_manifest.json").into())?;
        put(life, None, "geometry_manifest", geom_manifest::summary(&layout.response_path(&step), data))?;
    }

    let recorded = call.ctx.layout.read_manifest(false)?;
    let project_runtime = at(&recorded, "runtime").str().filter(|r| !r.is_empty()).unwrap_or("build123d").to_string();
    let scaffold_path = layout.project_root.join("edit.py");
    let mut scaffold_written = false;
    if !scaffold_path.exists() {
        let build_dir = if layout.configured() { Some(paths::text(&layout.build_root)) } else { None };
        let text = scaffold::edit(&layout.response_path(&built.version_dir), &built.original, &built.label, &project_runtime,
            build_dir.as_ref().map(|s| s.as_str()), manifest_ok);
        let done = std::fs::write(&scaffold_path, text).map_err(|e| geom_manifest::os_text(&e, &paths::text(&scaffold_path)));
        scaffold_written = attempted(life, "edit_scaffold", "OSError", done)?;
        if scaffold_written { put(life, None, "scaffold", "edit.py".into())?; }
    } else {
        life.borrow_mut().set_artifact("edit_scaffold", "skipped", Some("edit.py already exists."))?;
    }

    // A failure of analysis or media can't undo the committed version.
    let inspected = match &geometry {
        Some(data) => inspect(call, life, &built, &step, data)?,
        None => {
            life.borrow_mut().set_artifact("inspection_report", "skipped", Some("Geometry manifest was unavailable."))?;
            life.borrow_mut().set_artifact("inspection_image", "skipped", Some("Geometry manifest was unavailable."))?;
            None
        }
    };

    let preview = built.version_dir.join("preview.png");
    let done = render::compose::render_composite_4view(built.shape.0, &preview, 512, &[], true);
    let preview_ok = attempted(life, "preview", "RuntimeError", done.map(|_| ()))?;
    if preview_ok { put(life, None, "preview", inside("preview.png").into())?; }

    let glb = built.version_dir.join("output.glb");
    let done = geom_export::glb(built.shape, &paths::text(&glb), geom_export::LINEAR_DEFLECTION, &[]);
    let glb_ok = attempted(life, "viewer_glb", "RuntimeError", done.map(|_| ()))?;
    if glb_ok { put(life, Some("outputs"), "glb", inside("output.glb").into())?; }

    let previous_label = built.previous.as_ref().map(|p| versioning::py_str(at(p, "label"))).unwrap_or_default();
    let mut diff = Json::Null;
    let mut recorder = None;
    if built.comparing {
        let entries = at(&life.borrow().meta, "comparison_phases").clone();
        recorder = Some(compare::Recorder::over(entries, Box::new(|event: compare::Event| {
            if let compare::Event::Finished(_, entries) = event {
                let mut life = life.borrow_mut();
                life.meta.set("comparison_phases", entries.clone());
                let _ = life.persist();
            }
        })));
    }
    if let Some(recorder) = &mut recorder {
        let prior = built.previous_dir.clone().unwrap_or_default().join("output.step");
        let phase = recorder.start("source_loading");
        let shape = match geom_step::load(&paths::text(&prior), None) {
            Ok(shape) => { recorder.finish(phase, "success", ""); Some(shape) }
            Err(why) => {
                recorder.finish(phase, "failed", &format!("ValueError: {}", why));
                life.borrow_mut().add_warning(&format!("Could not load the prior comparison source; core STEP remains successful: ValueError: {}", why))?;
                None
            }
        };
        let mut warnings = Vec::new();
        diff = compare::automatic(&compare::Automatic {
            previous: shape, current: built.shape, previous_parts: &[], current_parts: &[], previous_label: &previous_label,
            label: &built.label, version_dir: &built.version_dir, dir_name: &dir_name, imported: true,
        }, recorder, &mut |note| { if let compare::Note::Warning(text) = note { warnings.push(text); } });
        for warning in warnings { life.borrow_mut().add_warning(&warning)?; }
        if compare::useful(&diff) {
            put(life, None, "diff", diff.clone())?;
            life.borrow_mut().set_artifact("diff", "success", None)?;
        } else {
            life.borrow_mut().set_artifact("diff", "unavailable", Some("Comparison artifacts could not be generated."))?;
        }
    }

    let auto_diff = args.flag("auto_diff");
    let prior_glb = built.previous_dir.as_ref().map(|d| d.join("output.glb")).filter(|p| auto_diff && p.exists());
    let home = Home::for_layout(&layout)?;
    let label_json: Json = built.label.as_str().into();
    let number: Json = built.number.into();
    let current_model = json::obj(vec![("version", number.clone()), ("label", label_json.clone())]);
    let mut models = json::obj(vec![("a", current_model.clone())]);
    if let (Some(_), Some(previous)) = (&prior_glb, &built.previous) {
        models.set("a", json::obj(vec![("version", need(previous, "version")?.clone()), ("label", need(previous, "label")?.clone())]));
        models.set("b", current_model);
    }
    let context = viewer::canonical::build_viewer_context(&home, &viewer::canonical::Context {
        root: Some(layout.build_root.clone()), label: Some(label_json.clone()), kind: "version".to_string(), version: Some(number.clone()),
        revision_id: None, receipt_sha256: None, view_id: None, source: None, models: Some(models), live_url: None,
        ensure_live_url: call.open_view && glb_ok,
    }).map_err(runtime_error)?;
    put(life, None, "viewer_context", context.clone())?;

    let mut viewer_ok = false;
    if glb_ok {
        let mut page = viewer::render::Page::default();
        page.glb_a = Some(prior_glb.clone().unwrap_or_else(|| glb.clone()));
        page.glb_b = prior_glb.as_ref().map(|_| glb.clone());
        page.label_a = Some(if prior_glb.is_some() { previous_label.clone() } else { built.label.clone() });
        page.label_b = prior_glb.as_ref().map(|_| built.label.clone());
        page.default_mode = if prior_glb.is_some() { "side-by-side" } else { "single-a" }.to_string();
        page.preview_png = if preview_ok { Some(preview.clone()) } else { None };
        let image = |key: &str, name: &str| diff.get(key).filter(|v| v.truthy()).map(|_| built.version_dir.join(name));
        page.diff_side_png = image("side_by_side", "diff_side.png");
        page.diff_overlay_png = image("overlay", "diff_overlay.png");
        page.diff_volume_png = image("volume_png", "diff_volume.png");
        page.viewer_context = Some(context);
        let phase = recorder.as_mut().map(|r| r.start("viewer_generation"));
        let done = viewer::render::render_unified(&built.version_dir.join("viewer.html"), &page);
        if let (Some(recorder), Some(phase)) = (recorder.as_mut(), phase) {
            match &done {
                Ok(()) => recorder.finish(phase, "success", ""),
                Err(why) => recorder.finish(phase, "failed", &format!("OSError: {}", why)),
            }
        }
        viewer_ok = attempted(life, "viewer", "OSError", done)?;
        if viewer_ok { put(life, None, "viewer", inside("viewer.html").into())?; }
    } else {
        life.borrow_mut().set_artifact("viewer", "skipped", Some("Viewer GLB was unavailable."))?;
    }
    drop(recorder);

    let (project_viewer, opened) = build_core::open_viewer(&mut life.borrow_mut(), &home, &layout.build_root, &built.version_dir, viewer_ok, call.open_view, Some(call.started_ns))?;
    if call.open_view && !viewer_ok { life.borrow_mut().set_artifact("browser", "skipped", Some("Viewer artifact was unavailable."))?; }
    life.borrow_mut().finish_pending("Optional artifact was not needed.")?;

    let mut response = life.borrow().meta.clone();
    if let (true, Some(report)) = (args.flag("show_report"), inspected) { response.set("inspection", report); }
    let step_argument = shlex::quote(&layout.response_path(&step));
    let root_arg = if layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&layout.build_root))) } else { String::new() };
    response.set("viewer_opened", opened.into());
    if let Some(shown) = project_viewer.filter(|v| v.truthy()) {
        response.set("project_viewer", shown.clone());
        response.set("viewer_capabilities", viewer::canonical::viewer_capabilities(&shown, prior_glb.is_some(), false, preview_ok || diff.truthy(), false));
        response.set("context", viewer::canonical::viewer_handoff_context(&layout, &number, None, &label_json, Some(&layout.response_path(&step)), &[]));
        if at(&shown, "url").truthy() {
            let hint = format!("Live project: {} \u{2014} updates automatically. Version snapshot: {}.", versioning::py_str(at(&shown, "url")), need_str(&response, "viewer")?);
            response.set("hint", hint.into());
        }
    }
    if scaffold_written { response.set("scaffold", "edit.py".into()); }
    let measure = format!("agentcad measure {}{} \u{2014} check dimensions before editing", step_argument, root_arg);
    let first = if scaffold_written {
        format!("agentcad docs editing{} \u{2014} read the imported-Part contract, then modify and run edit.py", root_arg)
    } else {
        format!("agentcad viewer open{} \u{2014} open or reuse the canonical live viewer with comments", root_arg)
    };
    let mut actions = vec![first, measure];
    if manifest_ok {
        let sample = at(at(at(&response, "geometry_manifest"), "sample_ids"), "face");
        if sample.truthy() {
            actions[1] = format!("agentcad inspect {} --id {} --image{} \u{2014} highlight this ID; add --isolate to show only the target",
                step_argument, versioning::py_str(sample), root_arg);
        }
    }
    response.set("next_actions", json::arr(actions));
    response.set("more_at", "agentcad docs editing".into());
    Err(Fail::Done(call.emit(response, 0)))
}

/// The durable inspection report and its sampled images.
fn inspect(call: &mut Call, life: &RefCell<Lifecycle>, built: &Built, step: &Path, geometry: &Json) -> Result<Option<Json>, Fail> {
    let args = call.args;
    let layout = call.ctx.layout.clone();
    let images = args.flag("inspection_image");
    let max_images = args.int("max_images").unwrap_or(9);
    let request = inspection::Request {
        step: step.to_path_buf(), output_root: built.version_dir.clone(), layout: &layout, images, max_images,
        text_budget: if args.flag("show_report") { args.int("text_budget").unwrap_or(2000) } else { 2000 },
        meta: Some(life.borrow().meta.clone()), background: args.flag("inspection_background"), wait_timeout: args.num("inspection_wait_timeout"),
        job_id: None, action: None, response_extra: Json::Obj(Vec::new()),
    };
    // Recovery must find the same job even if the caller dies during analysis.
    let found = inspection::request_report(&request, &mut |job| {
        let mut life = life.borrow_mut();
        life.meta.set("inspection_job", job.clone());
        let _ = life.persist();
    });
    let found = match found {
        Ok(found) => found,
        Err(failure) => {
            attempted(life, "inspection_report", &failure.kind, Err(failure.message.clone()))?;
            life.borrow_mut().set_artifact("inspection_image", "skipped", Some("Inspection analysis unavailable."))?;
            return Ok(None);
        }
    };
    attempted(life, "inspection_report", "", Ok(()))?;
    let job = found.job;
    life.borrow_mut().meta.set("inspection_job", job.clone());
    life.borrow_mut().meta.set("inspection_wait_expired", found.expired.into());
    let (payload, prepared) = match found.result {
        Some(result) => result,
        None => {
            let status = versioning::py_str(at(&job, "status"));
            let mut life = life.borrow_mut();
            life.set_artifact("inspection_report", &status, Some("Use inspection_job.actions to wait, resume or cancel analysis."))?;
            life.set_artifact("inspection_image", &status, Some("Inspection images are managed by the durable job."))?;
            life.persist()?;
            return Ok(None);
        }
    };
    let relative = |path: &Path| -> Result<String, Fail> {
        let full = paths::resolve(path);
        let inside = full.strip_prefix(&layout.build_root).map_err(|_| Fail::from(Error::value(&format!("{} is outside the build directory", paths::text(&full)))))?;
        Ok(paths::text(inside))
    };
    let report = relative(Path::new(&need_str(&prepared, "report")?))?;
    let bundle = relative(Path::new(&need_str(&prepared, "bundle")?))?;
    put(life, Some("outputs"), "inspection_report", report.into())?;
    put(life, Some("outputs"), "inspection_bundle", bundle.into())?;
    let overall = need(&prepared, "media")?.items().iter().find(|row| at(row, "id").str() == Some("overall")).cloned();
    match overall {
        Some(overall) => {
            let mut image = PathBuf::from(need_str(&overall, "png")?);
            if !image.is_absolute() { image = layout.project_root.join(image); }
            let png = relative(&image)?;
            put(life, Some("outputs"), "inspection_image", png.as_str().into())?;
            let mut labeled = Vec::new();
            for (_, group) in need(need(&prepared, "analysis")?, "samples")?.entries() {
                for row in group.items() { labeled.push(need(row, "id")?.clone()); }
            }
            let metadata = relative(&image.with_extension("json"))?;
            put(life, None, "inspection_image", json::obj(vec![("png", png.into()), ("metadata", metadata.into()),
                ("manifest_id", need(geometry, "manifest_id")?.clone()), ("labeled_ids", Json::Arr(labeled)), ("labels_complete", false.into()),
                ("size", json::arr(vec![Json::Int(1024), Json::Int(1024)]))]))?;
            life.borrow_mut().set_artifact("inspection_image", "success", None)?;
        }
        None => {
            let mut life = life.borrow_mut();
            if !images || max_images == 0 { life.set_artifact("inspection_image", "skipped", Some("Inspection images disabled or capped at zero."))?; }
            else { life.set_artifact("inspection_image", "failed", Some("Overall image unavailable; see inspection bundle omissions."))?; }
        }
    }
    life.borrow_mut().persist()?;
    Ok(Some(payload))
}
