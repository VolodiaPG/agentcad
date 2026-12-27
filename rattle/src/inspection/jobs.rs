//! inspection_jobs.py: version-bound jobs with process ownership and verified stage checkpoints.
use crate::cache::Lease;
use crate::report::{self, REPORT_REVISION};
use crate::util::{self, LOCK_WAIT_MS};
use crate::{Failure, Outcome, Request};
use base::json::{self, Json};
use base::{paths, shlex};
use geom_manifest::digest;
use project::Layout;
use std::path::{Path, PathBuf};

unsafe extern "C" { fn setenv(name: *const u8, value: *const u8, overwrite: i32) -> i32; }

const STARTUP_SECONDS: f64 = 30.0;
/// The first argument of the detached worker.
pub const WORKER_ARG: &str = "__inspection-worker";

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }
fn error(message: &str) -> Failure { Failure::new("JobError", message.to_string()) }
fn canceled() -> Failure { Failure::new("_Canceled", String::new()) }

fn write_record(path: &Path, data: &Json) -> Result<(), Failure> {
    let mut out = data.clone();
    out.set("checksum", digest(data).into());
    util::write_json(path, &out)
}

fn read_record(path: &Path, job_id: &str) -> Result<Json, Failure> {
    let load = || -> Result<Json, String> {
        let content = std::fs::read_to_string(path).map_err(|e| geom_manifest::os_text(&e, &paths::text(path)))?;
        let mut data = json::parse(&content)?;
        let checksum = data.remove("checksum").ok_or_else(|| "'checksum'".to_string())?;
        if checksum.str() != Some(digest(&data).as_str()) || data.get("job_id").and_then(|j| j.str()) != Some(job_id)
            || data.get("schema_version").and_then(|v| v.num()) != Some(1.0) { return Err("record identity or checksum mismatch".to_string()); }
        Ok(data)
    };
    load().map_err(|why| error(&format!("Inspection job evidence unavailable at {}: {}", paths::text(path), why)))
}

fn artifact(path: &str) -> Result<Json, Failure> {
    let path = util::resolve(path);
    let data = std::fs::read(&path).map_err(|e| util::io(e, Path::new(&path)))?;
    Ok(json::obj(vec![("path", path.into()), ("sha256", geom_base::sha256(&data).into())]))
}

fn verify(rows: &[Json]) -> Result<(), Failure> {
    for row in rows {
        let checked = artifact(text(row, "path")).and_then(|now| if geom_manifest::same(&now, row) { Ok(()) } else { Err(Failure::value("hash mismatch".to_string())) });
        checked.map_err(|e| error(&format!("Completed inspection checkpoint unavailable: {}: {}", text(row, "path"), e.message)))?;
    }
    Ok(())
}

pub struct Job { directory: PathBuf, id: String, request: Json }

/// A layout with the two roots that a job recorded.
fn recorded_layout(identity: &Json) -> Layout {
    Layout { project_root: PathBuf::from(text(identity, "project_root")), build_root: PathBuf::from(text(identity, "build_root")), source: "command".to_string() }
}

impl Job {
    fn new(directory: PathBuf, id: &str) -> Result<Job, Failure> {
        let request = read_record(&directory.join("request.json"), id)?;
        if format!("inspection_{}", digest(&field(&request, "identity"))) != id { return Err(error("Inspection job request does not match its ID.")); }
        Ok(Job { directory, id: id.to_string(), request })
    }

    fn identity(&self) -> Json { field(&self.request, "identity") }

    fn prepare(request: &Request) -> Result<Job, Failure> {
        if request.max_images < 0 || request.max_images > 9 { return Err(error("max_images must be between 0 and 9.")); }
        let step = util::resolve(&paths::text(&request.step));
        let output_root = util::resolve(&paths::text(&request.output_root));
        let saved = geom_manifest::read_manifest(Path::new(&step)).map_err(Failure::value)?;
        let meta = match &request.meta { Some(m) => m.clone(), None => report::read_meta(&step) };
        // Freeze only the report's evidence, not the artifacts' changing states.
        let evidence = Json::Obj(["command", "version", "geometry_manifest", "sha256", "validation", "metrics"].iter()
            .filter_map(|k| meta.get(k).map(|v| (k.to_string(), v.clone()))).collect());
        let inputs = report::analysis_inputs(&saved, &evidence);
        let stages = vec!["analysis", if request.images && request.max_images != 0 { "sample_images" } else { "no_images" }, "catalogue"];
        let identity = json::obj(vec![("project_root", paths::text(&request.layout.project_root).into()), ("build_root", paths::text(&request.layout.build_root).into()),
            ("step", step.into()), ("output_root", output_root.as_str().into()), ("manifest_id", field(&saved, "manifest_id")), ("version", field(&saved, "version")),
            ("baseline_sha256", saved.get("baseline").map(|b| field(b, "sha256")).unwrap_or(Json::Null)), ("analysis_revision", digest(&inputs).into()),
            ("report_revision", REPORT_REVISION.into()), ("image_revision", render::sheet::IMAGE_REVISION.into()), ("images", request.images.into()),
            ("max_images", request.max_images.into()), ("requested_stages", json::arr(stages))]);
        let id = format!("inspection_{}", digest(&identity));
        let directory = PathBuf::from(util::join(&output_root, &format!("inspection/jobs/{}", id)));
        util::mkdirs(&directory)?;
        {
            let _held = util::locked(&directory.join("state.lock"), LOCK_WAIT_MS)?.ok_or_else(|| error("Inspection job state is busy; retry the same request."))?;
            if !directory.join("request.json").exists() {
                let state = directory.join("state.json");
                if state.exists() {
                    let prior = read_record(&state, &id)?;
                    if text(&prior, "status") != "stopped" || !field(&prior, "run_token").is_null() {
                        return Err(error("Inspection job request is missing; restore its original evidence before resuming."));
                    }
                } else if util::names(&directory).iter().any(|n| n.starts_with("result_") && n.ends_with(".json")) {
                    return Err(error("Inspection job records are missing; restore the original evidence."));
                }
                let pending = || json::obj(vec![("status", "pending".into())]);
                write_record(&state, &json::obj(vec![("schema_version", Json::Int(1)), ("job_id", id.as_str().into()), ("status", "stopped".into()),
                    ("stages", json::obj(vec![("analysis", pending()), ("catalogue", pending())])), ("cancel_requested", false.into()), ("run_token", Json::Null)]))?;
                write_record(&directory.join("request.json"), &json::obj(vec![("schema_version", Json::Int(1)), ("job_id", id.as_str().into()),
                    ("identity", identity), ("meta", evidence)]))?;
            }
        }
        Job::new(directory, &id)
    }

    fn open(request: &Request, job_id: &str) -> Result<Job, Failure> {
        if !job_id.strip_prefix("inspection_").map(|h| util::is_hex(h, 64)).unwrap_or(false) {
            return Err(error("Use the inspection job ID returned by import or inspect --report."));
        }
        // Standalone reports live beside the baseline, and a returned --build-dir can change `derived_dir`.
        let given = util::resolve(&paths::text(&request.output_root));
        let step = util::resolve(&paths::text(&request.step));
        let folder = |root: &str| PathBuf::from(util::join(root, &format!("inspection/jobs/{}", job_id)));
        let beside = util::parent(&step);
        let (root, directory) = if folder(&given).exists() { (given.clone(), folder(&given)) }
            else if folder(&beside).exists() { (beside.clone(), folder(&beside)) }
            // Python names the folder of an unknown job from the output root as it was given.
            else { (given, folder(&paths::text(&request.output_root))) };
        let job = Job::new(directory, job_id)?;
        let identity = job.identity();
        if text(&identity, "step") != step || text(&identity, "output_root") != root
            || text(&identity, "project_root") != paths::text(&request.layout.project_root) || text(&identity, "build_root") != paths::text(&request.layout.build_root) {
            return Err(error("Inspection job belongs to another baseline or project/build root."));
        }
        Ok(job)
    }

    /// Changes the state under its lock and saves it if the change altered it.
    fn state<T>(&self, change: impl FnOnce(&mut Json) -> Result<T, Failure>) -> Result<T, Failure> {
        let _held = util::locked(&self.directory.join("state.lock"), LOCK_WAIT_MS)?.ok_or_else(|| error("Inspection job state is busy; retry the same job."))?;
        let path = self.directory.join("state.json");
        let mut state = read_record(&path, &self.id)?;
        let original = state.clone();
        let out = change(&mut state)?;
        if state != original { write_record(&path, &state)?; }
        Ok(out)
    }

    fn owned(&self) -> Result<bool, Failure> { Ok(util::locked(&self.directory.join("execution.lock"), 0)?.is_none()) }

    pub fn status(&self) -> Result<Json, Failure> {
        let (snapshot, owned) = self.state(|state| {
            let owned = self.owned()?;
            if text(state, "status") == "running" && !owned {
                let stopped = if field(state, "cancel_requested").truthy() { "canceled" } else { "stopped" };
                state.set("status", stopped.into());
                state.set("message", "Worker stopped; completed checkpoints are retained.".into());
                if let Some(Json::Obj(stages)) = state.get_mut("stages") {
                    for (_, stage) in stages.iter_mut() { if text(stage, "status") == "running" { stage.set("status", "stopped".into()); } }
                }
            }
            let deadline = state.get("launch_deadline").and_then(|d| d.num()).unwrap_or(0.0);
            if text(state, "status") == "queued" && util::now() > deadline && !owned {
                state.set("status", "stopped".into());
                state.set("run_token", Json::Null);
                state.set("message", "Worker did not start within the 30-second startup allowance; resume this job.".into());
            }
            Ok((state.clone(), owned))
        })?;
        let identity = self.identity();
        let base: Vec<String> = ["agentcad", "inspect", text(&identity, "step"), "--report", "--job", &self.id, "--build-dir", text(&identity, "build_root")]
            .iter().map(|s| s.to_string()).collect();
        let stages: Vec<(String, Json)> = snapshot.get("stages").map(|s| s.entries().iter().map(|(name, stage)| {
            let mut row = json::obj(vec![("status", field(stage, "status")), ("completed_artifacts", geom_base::list(stage, "artifacts").len().into())]);
            if let Some(m) = stage.get("message") { row.set("message", m.clone()); }
            (name.clone(), row)
        }).collect()).unwrap_or_default();
        let actions = Json::Obj(["status", "wait", "resume", "cancel"].iter().map(|action| {
            let mut words = base.clone();
            words.push("--job-action".to_string());
            words.push(action.to_string());
            (action.to_string(), shlex::join(&words).into())
        }).collect());
        let configuration = json::obj(["images", "max_images", "report_revision", "image_revision", "requested_stages"].iter().map(|k| (*k, field(&identity, k))).collect());
        Ok(json::obj(vec![("id", self.id.as_str().into()), ("status", field(&snapshot, "status")), ("worker_running", owned.into()),
            ("cancel_requested", field(&snapshot, "cancel_requested")), ("stages", Json::Obj(stages)), ("manifest_id", field(&identity, "manifest_id")),
            ("version", field(&identity, "version")), ("analysis_revision", field(&identity, "analysis_revision")), ("configuration", configuration),
            ("recognition", json::obj(vec![("status", "not_available".into()), ("recognized_feature_count", Json::Null)])),
            ("request", paths::text(&self.directory.join("request.json")).into()), ("checkpoints", paths::text(&self.directory.join("state.json")).into()),
            ("message", field(&snapshot, "message")), ("actions", actions)]))
    }

    fn validate(&self, software: bool) -> Result<(), Failure> {
        let identity = self.identity();
        let saved = geom_manifest::read_manifest(Path::new(text(&identity, "step"))).map_err(Failure::value)?;
        let baseline = saved.get("manifest_id") == identity.get("manifest_id")
            && saved.get("baseline").and_then(|b| b.get("sha256")) == identity.get("baseline_sha256");
        let current = !software || (text(&identity, "report_revision") == REPORT_REVISION && text(&identity, "image_revision") == render::sheet::IMAGE_REVISION
            && digest(&report::analysis_inputs(&saved, &field(&self.request, "meta"))) == text(&identity, "analysis_revision"));
        if !baseline || !current { return Err(error("Baseline or analysis software changed; this job cannot be resumed. Request a new report.")); }
        Ok(())
    }

    fn checkpoint(&self, name: &str, status: &str, list: &[String]) -> Result<(), Failure> {
        let canceled_before = self.state(|state| {
            let canceled_now = field(state, "cancel_requested").truthy();
            if canceled_now && status == "running" { return Err(canceled()); }
            let previous = state.get("stages").and_then(|s| s.get(name)).cloned().unwrap_or_else(|| json::obj(vec![]));
            let complete = text(&previous, "status") == "complete";
            if complete {
                verify(geom_base::list(&previous, "artifacts"))?;
                if status == "running" { return Ok(canceled_now); }
            }
            let mut rows = Vec::new();
            for p in list { rows.push(artifact(p)?); }
            if complete && !geom_manifest::same(&Json::Arr(rows.clone()), &field(&previous, "artifacts")) && name != "catalogue" {
                return Err(error("Completed inspection stage changed; retained evidence cannot be replaced."));
            }
            if let Some(stages) = state.get_mut("stages") {
                stages.set(name, json::obj(vec![("status", status.into()), ("artifacts", Json::Arr(rows))]));
            }
            Ok(canceled_now)
        })?;
        if canceled_before { return Err(canceled()); }
        Ok(())
    }

    fn produce(&self, caller: &Layout) -> Result<(), Failure> {
        self.validate(true)?;
        let identity = self.identity();
        // This is a saved presentation template; the caller's budgets apply only when it is retrieved.
        let layout = recorded_layout(&identity);
        let mut cache = Lease::open(&layout, Some(text(&identity, "output_root")), &[])?;
        let options = report::Options {
            step: text(&identity, "step").to_string(), output_root: text(&identity, "output_root").to_string(),
            images: field(&identity, "images").truthy(), max_images: geom_base::int(&identity, "max_images"), text_budget: 1_000_000,
            meta: Some(field(&self.request, "meta")), layout: caller, relative: false, response_extra: json::obj(vec![]),
        };
        let (payload, prepared) = report::inspection_report(&options, &mut cache, &mut |_, name, status, list| self.checkpoint(name, status, list))?;
        let failed = geom_base::list(&prepared, "omitted").iter().any(|r| text(r, "reason") == "image_failed");
        let result = json::obj(vec![("schema_version", Json::Int(1)), ("job_id", self.id.as_str().into()), ("payload", payload), ("prepared", prepared)]);
        let complete = self.state(|state| {
            if field(state, "cancel_requested").truthy() { return Err(canceled()); }
            let checksum = digest(&result);
            let path = paths::text(&self.directory.join(format!("result_{}.json", &checksum[..16])));
            let mut saved = result.clone();
            saved.set("checksum", checksum.into());
            cache.publish_json(&path, &saved)?;
            state.set("result", artifact(&path)?);
            state.set("status", if failed { "failed" } else { "complete" }.into());
            if failed { state.set("message", "Some inspection images failed; the report remains available. Resume this job to retry unfinished images.".into()); }
            else { state.set("completed_at", util::now().into()); }
            Ok(!failed)
        })?;
        if complete && cache.managed { cache.enforce(0)?; }
        Ok(())
    }

    /// The report's next steps are the caller's: they name a build folder that the caller configured.
    fn work(&self, token: &str, caller: &Layout) -> Result<(), Failure> {
        let _running = match util::locked(&self.directory.join("execution.lock"), 0)? { Some(l) => l, None => return Ok(()) };
        let go = self.state(|state| {
            let status = text(state, "status").to_string();
            if state.get("run_token").and_then(|t| t.str()) != Some(token) || status == "complete" || status == "canceled" { return Ok(false); }
            if status == "queued" && util::now() > state.get("launch_deadline").and_then(|d| d.num()).unwrap_or(0.0) {
                state.set("status", "stopped".into());
                state.set("run_token", Json::Null);
                state.set("message", "Worker startup allowance expired.".into());
                return Ok(false);
            }
            state.set("status", "running".into());
            state.set("message", Json::Null);
            Ok(true)
        })?;
        if !go { return Ok(()); }
        match self.produce(caller) {
            Ok(()) => Ok(()),
            Err(e) if e.kind.as_str() == "_Canceled" => self.state(|state| { state.set("status", "canceled".into()); Ok(()) }),
            Err(e) => self.state(|state| {
                state.set("status", if e.kind.as_str() == "CacheResourceLimit" { "resource_limit" } else { "failed" }.into());
                state.set("message", format!("{}: {}", e.kind, e.message).into());
                if let Some(Json::Obj(stages)) = state.get_mut("stages") {
                    for (_, stage) in stages.iter_mut() {
                        if text(stage, "status") == "running" { stage.set("status", "failed".into()); stage.set("message", e.message.as_str().into()); }
                    }
                }
                Ok(())
            }),
        }
    }

    fn start(&self, background: bool, resume: bool, caller: &Layout) -> Result<(), Failure> {
        self.validate(true)?;
        self.status()?; // Reconciles a released ownership and an expired startup.
        let token = self.state(|state| {
            let status = text(state, "status").to_string();
            if self.owned()? || status == "complete" || status == "queued" { return Ok(None); }
            if ["canceled", "failed", "resource_limit"].iter().any(|s| *s == status.as_str()) && !resume { return Ok(None); }
            let token = versioning::uuid4_hex().map_err(|e| Failure::new("OSError", e.message))?;
            state.set("status", "queued".into());
            state.set("run_token", token.as_str().into());
            state.set("cancel_requested", false.into());
            state.set("launch_deadline", (util::now() + STARTUP_SECONDS).into());
            state.set("message", Json::Null);
            if background {
                if let Err(why) = self.spawn(&token) {
                    state.set("status", "failed".into());
                    state.set("message", format!("Could not start inspection worker: {}", why).into());
                }
                return Ok(None);
            }
            Ok(Some(token))
        })?;
        match token { Some(t) => self.work(&t, caller), None => Ok(()) }
    }

    /// The same program in a session of its own.
    fn spawn(&self, token: &str) -> Result<(), String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let words = vec![paths::text(&program), WORKER_ARG.to_string(), paths::text(&self.directory), self.id.clone(), token.to_string()];
        unsafe { setenv(b"AGENTCAD_DAEMON\0".as_ptr(), b"1\0".as_ptr(), 1) };
        viewer::proc::spawn_detached(&words, Path::new(text(&self.identity(), "project_root")), &self.directory.join("worker.log"))
            .map(|_| ()).map_err(|code| std::io::Error::from_raw_os_error(code).to_string())
    }

    fn cancel(&self) -> Result<(), Failure> {
        self.state(|state| {
            if text(state, "status") == "complete" { return Ok(()); }
            state.set("cancel_requested", true.into());
            if !self.owned()? {
                state.set("status", "canceled".into());
                state.set("run_token", Json::Null);
            } else {
                state.set("message", "Cancellation requested; the current stage may finish before the worker stops.".into());
            }
            Ok(())
        })
    }

    fn wait(&self, timeout: Option<f64>) -> Result<(Json, bool), Failure> {
        let started = std::time::Instant::now();
        loop {
            let snapshot = self.status()?;
            let status = text(&snapshot, "status");
            if status != "queued" && status != "running" && !field(&snapshot, "worker_running").truthy() { return Ok((snapshot, false)); }
            if timeout.map(|t| started.elapsed().as_secs_f64() >= t).unwrap_or(false) { return Ok((snapshot, true)); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn result(&self, request: &Request) -> Result<Option<(Json, Json)>, Failure> {
        let identity = self.identity();
        let used = self.state(|state| {
            let mut list: Vec<String> = Vec::new();
            for (_, stage) in state.get("stages").map(|s| s.entries()).unwrap_or(&[]) {
                for a in geom_base::list(stage, "artifacts") { list.push(text(a, "path").to_string()); }
            }
            if let Some(r) = state.get("result").filter(|r| r.truthy()) { list.push(text(r, "path").to_string()); }
            Ok(list)
        })?;
        let layout = recorded_layout(&identity);
        let mut cache = Lease::open(&layout, Some(text(&identity, "output_root")), &used)?;
        let mut result = match self.saved_result(request)? { Some(r) => r, None => return Ok(None) };
        cache.validate(&used, None)?;
        result.0.set("retention", cache.reference()?);
        Ok(Some((report::compact_report(&result.0)?, result.1)))
    }

    fn saved_result(&self, request: &Request) -> Result<Option<(Json, Json)>, Failure> {
        self.validate(false)?;
        let saved = self.state(|state| {
            let reference = match state.get("result") { Some(r) => r.clone(), None => return Ok(None) };
            verify(&[reference.clone()])?;
            for (_, stage) in state.get("stages").map(|s| s.entries()).unwrap_or(&[]) {
                if text(stage, "status") == "complete" { verify(geom_base::list(stage, "artifacts"))?; }
            }
            Ok(Some(read_record(Path::new(text(&reference, "path")), &self.id)?))
        })?;
        let saved = match saved { Some(s) => s, None => return Ok(None) };
        let mut payload = field(&saved, "payload");
        let mut prepared = field(&saved, "prepared");
        let show = |path: &str| request.layout.response_path(Path::new(path));
        for key in ["manifest", "report", "bundle", "image_root"] {
            let shown = payload.get("inventory").map(|i| show(text(i, key))).unwrap_or_default();
            if let Some(inventory) = payload.get_mut("inventory") { inventory.set(key, shown.into()); }
        }
        let identity = self.identity();
        let mut command = format!("agentcad inspect {}", shlex::quote(&show(text(&identity, "step"))));
        if text(&identity, "build_root") != text(&identity, "project_root") { command.push_str(&format!(" --build-dir {}", shlex::quote(text(&identity, "build_root")))); }
        payload.set("next_actions", json::arr(vec![format!("{} --id ID --image", command), format!("{} --report --no-images", command)]));
        if let Some(inventory) = payload.get_mut("inventory") { inventory.set("retrieve", json::obj(vec![("artifact", "manifest".into())])); }
        if let Some(budget) = payload.get_mut("budget") { budget.set("text_tokens", request.text_budget.into()); }
        payload.update(request.response_extra.clone());
        // Import expects the prepared media paths in the same path basis.
        if let Some(Json::Arr(media)) = prepared.get_mut("media") {
            for row in media.iter_mut() { let shown = show(text(row, "png")); row.set("png", shown.into()); }
        }
        Ok(Some((report::compact_report(&payload)?, prepared)))
    }
}

/// `request_report`
pub fn request_report(request: &Request, on_prepared: &mut dyn FnMut(&Json)) -> Result<Outcome, Failure> {
    if request.wait_timeout.map(|t| !t.is_finite() || t < 0.0).unwrap_or(false) {
        return Err(error("Inspection wait timeout must be a finite nonnegative number of seconds."));
    }
    let job = match request.job_id.as_deref().filter(|j| !j.is_empty()) { Some(id) => Job::open(request, id)?, None => Job::prepare(request)? };
    on_prepared(&job.status()?);
    let action = request.action.as_deref().unwrap_or("");
    if action == "cancel" { job.cancel()?; }
    else if action != "status" && action != "wait" { job.start(request.background || request.wait_timeout.is_some(), action == "resume", request.layout)?; }
    let mut expired = false;
    let observe = action != "status" && action != "cancel";
    let snapshot = if !request.background && observe {
        let (snapshot, over) = job.wait(request.wait_timeout)?;
        expired = over;
        snapshot
    } else { job.status()? };
    let status = text(&snapshot, "status");
    let mut result = None;
    if (status == "complete" || status == "failed") && observe && !(field(&snapshot, "worker_running").truthy() && (request.background || expired)) {
        result = job.result(request)?;
    }
    Ok(Outcome { job: snapshot, result, expired })
}

/// Runs the detached worker and ends the process, if that is what this process was started for.
pub fn maybe_work() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.len() != 4 || argv[0].as_str() != WORKER_ARG { return; }
    let done = Job::new(PathBuf::from(&argv[1]), &argv[2]).and_then(|job| {
        // The worker belongs to no command, so its next steps name no build folder.
        let mut nobody = recorded_layout(&job.identity());
        nobody.source = "default".to_string();
        job.work(&argv[3], &nobody)
    });
    if let Err(e) = done {
        eprintln!("{}: {}", e.kind, e.message);
        std::process::exit(1);
    }
    std::process::exit(0);
}
