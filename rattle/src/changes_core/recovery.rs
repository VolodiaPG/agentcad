//! Recovery of saved work as staged successors: status, replay, refusals and the plan (change_recovery.py).
//! `restore` copies saved bytes into new staged work. `repair` runs a script, which is not ported.
use crate::history::ChangeHistory;
use crate::retention::Change;
use crate::requests::{self, Reply};
use crate::store::{Attempt, ChangeStore, Measure};
use base::json::{self, Json};
use base::{paths, shlex};
use project::Layout;
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn error(reason: &str, message: &str) -> Error {
    Error::project(reason, message, "Inspect saved work with agentcad changes list; see agentcad docs changes.")
}

/// What a restore needs from the geometry and viewer crates, which this crate doesn't link.
pub struct Tools {
    pub measure: Measure,
    /// `validated_metrics(load_cad_shape(path), profile, source_path=path)`.
    pub validate: fn(&Path, &str) -> std::result::Result<(Json, Json), String>,
    /// `working_viewer.enable`.
    pub enable: fn(&Layout),
    /// `working_viewer.finish_response` of a revision.
    pub finish: fn(&Layout, &str, Json) -> Json,
}

/// The frozen inputs of one recovery.
struct Plan { record: Json, source: Vec<u8>, snapshots: Vec<(String, Vec<u8>)> }

pub struct RecoveryRequest {
    pub action: String,
    pub key: String,
    pub layout: Layout,
    pub store: ChangeStore,
    pub request_id: String,
    pub directory: PathBuf,
    record: Option<Json>,
}

fn restored_response(reference: Json) -> Json {
    json::obj(vec![
        ("status", "success".into()), ("change", reference),
        ("message", "Saved source, model and available artifact bytes were restored into new staged work. The accepted model is unchanged.".into()),
        ("notes", json::arr(vec!["Current intended requirements apply. Copied artifacts are historical evidence and may embed original IDs/paths; prepare a fresh review with view."])),
    ])
}

fn conflict(message: &str) -> Error { error("idempotency_conflict", message) }

impl RecoveryRequest {
    pub fn new(layout: Layout, action: &str, key: &str) -> Result<RecoveryRequest> {
        if !requests::valid_key(key) {
            return Err(error("invalid_idempotency_key", "Use 1–128 letters, digits, '.', '_', ':', or '-', starting with a letter or digit."));
        }
        let store = ChangeStore::new(&layout.build_root);
        let request_id = format!("recovery_{}", versioning::sha256_hex(key.as_bytes()));
        let directory = store.path(&format!(".agentcad/changes/recovery_requests/{}", request_id))?;
        Ok(RecoveryRequest { action: action.to_string(), key: key.to_string(), layout, store, request_id, directory, record: None })
    }

    fn fingerprint(&self) -> Json { self.record.as_ref().map(|r| at(r, "fingerprint").clone()).unwrap_or(Json::Null) }

    fn read(&self, name: &str) -> Result<Json> {
        let record = requests::read(&self.directory.join(name), &self.request_id).map_err(|e| {
            if e.kind == versioning::Kind::Project { error("recovery_request_unavailable", &format!("Cannot verify saved recovery record {}: {}", name, e.message)) } else { e }
        })?;
        if name != "request.json" && !crate::contract::same(at(&record, "fingerprint"), &self.fingerprint()) {
            return Err(error("recovery_request_unavailable", "Recovery records disagree about the original request."));
        }
        Ok(record)
    }

    fn save(&self, name: &str, fields: Vec<(&str, Json)>) -> Result<()> {
        let mut body = json::obj(vec![("schema_version", Json::Int(1)), ("request_id", self.request_id.as_str().into()), ("fingerprint", self.fingerprint())]);
        body.update(json::obj(fields));
        requests::save(&self.directory.join(name), body)
    }

    fn binding(&self) -> Result<Option<String>> {
        if self.directory.join("attempt.json").exists() { return Ok(Some(need_str(&self.read("attempt.json")?, "revision_id")?)); }
        // `begin` seals the provenance before the sidecar is written.
        for (name, path) in self.store.attempt_names()? {
            if !path.join("request.json").exists() { continue; }
            let request = self.store.attempt(&name)?.read("request.json", "attempt_request")?;
            if at(at(&request, "recovery"), "request_id").str() == Some(self.request_id.as_str()) { return Ok(Some(name)); }
        }
        Ok(None)
    }

    fn present(&self, mut payload: Json) -> Result<Json> {
        let record = self.record.as_ref().ok_or_else(|| Error::value("no recovery request"))?;
        let plan = need(record, "plan")?;
        let change = at(&payload, "change");
        let revision = at(change, "revision_id").str().map(|s| s.to_string()).filter(|s| !s.is_empty());
        let has_geometry = at(change, "geometry").truthy();
        let root = format!(" --build-dir {}", shlex::quote(&paths::text(&self.layout.build_root)));
        let actions: Vec<String> = match &revision {
            Some(r) => if has_geometry {
                vec![format!("agentcad changes compare {} {}{} — compare saved evidence", need_str(plan, "source_revision_id")?, r, root),
                    format!("agentcad view {}{} — prepare a fixed candidate review", r, root)]
            } else {
                vec![format!("agentcad changes show {}{} — inspect saved failure evidence", r, root)]
            },
            None => Vec::new(),
        };
        payload.update(json::obj(vec![
            ("command", "changes".into()), ("action", self.action.as_str().into()), ("current_advanced", false.into()),
            ("viewer_opened", false.into()), ("recovery", need(plan, "provenance")?.clone()),
            ("idempotency", json::obj(vec![("key", self.key.as_str().into()), ("request_id", self.request_id.as_str().into()),
                ("request", paths::text(&self.directory.join("request.json")).into())])),
            ("next_actions", json::arr(actions)), ("more_at", "agentcad docs changes".into()),
        ]));
        Ok(payload)
    }

    fn replay(&self) -> Result<Reply> {
        let (mut payload, code) = if self.directory.join("response.json").exists() {
            let saved = self.read("response.json")?;
            (need(&saved, "payload")?.clone(), need(&saved, "exit_code")?.int().unwrap_or(1))
        } else {
            let attempt: Option<Attempt> = match self.binding()? { Some(r) => Some(self.store.attempt(&r)?), None => None };
            let outcome = match &attempt { Some(a) => at(&self.store.read(&a.revision_id)?, "outcome").clone(), None => Json::Null };
            match (&attempt, outcome.truthy()) {
                (Some(attempt), true) => {
                    let reference = attempt.reference(true)?;
                    let response = if self.action.as_str() == "restore" { restored_response(reference) } else {
                        let mut out = need(&outcome, "response")?.clone();
                        out.set("change", reference);
                        out
                    };
                    let payload = self.present(response)?;
                    let code = if matches!(at(&payload, "status").str(), Some("success") | Some("staged")) { 0 } else { 1 };
                    (payload, code)
                }
                _ => {
                    let mut response = json::obj(vec![("status", "error".into()), ("reason", "recovery_interrupted".into()),
                        ("message", "The original recovery stopped. It has not been executed again. Inspect its retained evidence; use a new key only for a deliberate new attempt.".into())]);
                    if let Some(attempt) = &attempt { response.set("change", attempt.reference(true)?); }
                    (self.present(response)?, 1)
                }
            }
        };
        payload.set("replayed", true.into());
        payload.set("current_advanced", false.into());
        Ok(Reply { payload, code })
    }

    /// `--status`. It writes nothing but the lock file that it opens.
    pub fn status(&mut self) -> Result<Reply> {
        let lock_path = self.directory.join("execution.lock");
        if !lock_path.is_file() { return Err(error("recovery_request_not_found", "No recovery exists for this key in the selected build directory.")); }
        let lock = requests::locked(&lock_path, 0)?;
        if self.directory.join("request.json").exists() {
            let record = self.read("request.json")?;
            let action = need_str(&record, "action")?;
            self.record = Some(record);
            if action != self.action { return Err(conflict("This key belongs to a different recovery operation.")); }
        }
        if lock.is_none() { return Ok(self.in_progress()); }
        if self.record.is_none() { self.record = Some(self.read("request.json")?); }
        self.replay()
    }

    fn in_progress(&self) -> Reply {
        let payload = json::obj(vec![
            ("command", "changes".into()), ("action", self.action.as_str().into()), ("status", "in_progress".into()),
            ("current_advanced", false.into()),
            ("idempotency", json::obj(vec![("key", self.key.as_str().into()), ("request_id", self.request_id.as_str().into())])),
            ("message", "The original recovery is still running. Read this key with --status; do not start another request.".into()),
            ("more_at", "agentcad docs changes".into()),
        ]);
        Reply { payload, code: 0 }
    }

    /// `run` up to the point where CAD executes: a reply for a key that is in use, or None for new work whose
    /// plan is good. It creates nothing for new work.
    pub fn check(&mut self, revision: &str, source: Option<&str>, label: &str, params: Option<&str>) -> Result<Option<Reply>> {
        versioning::validate_version_label(label)?;
        let semantic = self.semantic(revision, source, label, params)?;
        let fingerprint = requests::digest(&semantic);
        if !self.directory.join("request.json").exists() {
            // Python holds the lock while it plans. Planning only reads, so nothing has to exist yet.
            let refusal = self.plan(revision, source);
            if let Err(e) = refusal {
                std::fs::create_dir_all(&self.directory).map_err(|e| Error::os(e, &self.directory))?;
                let _lock = requests::locked(&self.directory.join("execution.lock"), requests::WAIT_MS)?;
                if !self.directory.join("request.json").exists() { return Err(e); }
            } else {
                return Ok(None);
            }
        }
        let lock = requests::locked(&self.directory.join("execution.lock"), requests::WAIT_MS)?;
        if self.directory.join("request.json").exists() {
            let record = self.read("request.json")?;
            let same = need(&record, "fingerprint")?.str() == Some(fingerprint.as_str()) && need(&record, "action")?.str() == Some(self.action.as_str());
            self.record = Some(record);
            if !same { return Err(conflict("This recovery key already names different inputs. Use --status for the original result, or a new key for new work.")); }
        }
        if lock.is_none() { return Ok(Some(self.in_progress())); }
        Ok(Some(self.replay()?))
    }

    fn semantic(&self, revision: &str, source: Option<&str>, label: &str, params: Option<&str>) -> Result<Json> {
        let mut semantic = json::obj(vec![("action", self.action.as_str().into()), ("revision", revision.into()),
            ("label", label.into()), ("params", params.map(|p| p.to_string()).into())]);
        if self.action.as_str() == "repair" {
            let path = paths::resolve(Path::new(source.unwrap_or("")));
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if crate::store::suffix(&name).to_lowercase().as_str() != ".py" {
                return Err(error("invalid_repair_source", "Repair requires an edited Python CAD script. Use restore to recover an imported CAD snapshot."));
            }
            let bytes = versioning::read_bytes(&path)?;
            semantic.set("source_path", paths::text(&path).into());
            semantic.set("source_sha256", versioning::sha256_hex(&bytes).into());
        }
        Ok(semantic)
    }

    /// Freezes the source and the intended policy together. It only reads. `source` is the file of a repair.
    fn plan(&self, revision: &str, source: Option<&str>) -> Result<Plan> {
        let history = ChangeHistory::new(&self.layout.build_root);
        let _lock = versioning::version_lock(&self.store.root)?;
        let (selection, _) = history.selection()?;
        let revision = history.resolve(revision, &selection)?;
        let (saved, core) = history.saved(&revision)?;
        let request = need(&saved, "request")?;
        let selected = at(&selection, "working_revision_id").str();
        let mut policy = match selected {
            Some(s) => at(&self.store.attempt(s)?.read("request.json", "attempt_request")?, "check_policy").clone(),
            None => Json::Null,
        };
        let policy_revision = match selected { Some(s) if policy.truthy() => s.to_string(), _ => revision.clone() };
        if !policy.truthy() { policy = at(request, "check_policy").clone(); }
        let mut model = need(request, "model")?.clone();
        if policy.truthy() {
            let first = need(&policy, "checks")?.items().first().ok_or_else(|| Error::value("list index out of range"))?;
            let profile = need(need(first, "settings")?, "validation_profile")?.clone();
            model.set("validation_profile", profile);
        }
        let attempt = self.store.attempt(&revision)?;
        let snapshot = |descriptor: &Json| -> Result<Vec<u8>> {
            let data = versioning::read_bytes(&attempt.verify(descriptor)?)?;
            if at(descriptor, "sha256").str() != Some(versioning::sha256_hex(&data).as_str()) {
                return Err(Error::store("Saved evidence changed during recovery capture."));
            }
            Ok(data)
        };
        let mut snapshots = Vec::new();
        let mut artifacts = Vec::new();
        let restore = self.action.as_str() == "restore";
        let bytes = if restore {
            let bytes = snapshot(need(request, "source")?)?;
            if let Some(geometry) = at(at(at(&saved, "candidate"), "deliverables"), "cad").items().first() {
                snapshots.push(("geometry.step".to_string(), snapshot(geometry)?));
            }
            for (i, artifact) in at(at(&saved, "outcome"), "artifacts").items().iter().enumerate() {
                let name = format!("artifacts/{}{}", i, crate::store::suffix(&need_str(artifact, "path")?));
                snapshots.push((name.clone(), snapshot(artifact)?));
                artifacts.push(json::obj(vec![("file", name.into()), ("role", need(artifact, "role")?.clone()), ("name", need(artifact, "name")?.clone())]));
            }
            bytes
        } else {
            if need(request, "command")?.str() != Some("run") {
                return Err(error("repair_requires_script",
                    "This revision was imported. Restore its CAD snapshot, or run an edited Python script as a separate staged change."));
            }
            versioning::read_bytes(&paths::resolve(Path::new(source.unwrap_or(""))))?
        };
        let source_name = match source {
            Some(path) if !restore => Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default().into(),
            _ => need(need(request, "source")?, "name")?.clone(),
        };
        let provenance = json::obj(vec![
            ("action", self.action.as_str().into()), ("source_revision_id", revision.as_str().into()),
            ("source_request_sha256", need(request, "content_sha256")?.clone()), ("request_id", self.request_id.as_str().into()),
            ("requirements_revision_id", policy_revision.into()), ("source_sha256", versioning::sha256_hex(&bytes).into()),
            ("original_model", need(request, "model")?.clone()),
        ]);
        let unavailable = at(&saved, "outcome").get("unavailable_artifacts").cloned().unwrap_or(Json::Arr(Vec::new()));
        let record = json::obj(vec![
            ("source_revision_id", revision.as_str().into()), ("source_name", source_name), ("selection", self.store.state()?),
            ("policy", policy), ("model", model), ("command", need(request, "command")?.clone()), ("core", core),
            ("artifacts", Json::Arr(artifacts)), ("unavailable_artifacts", unavailable), ("provenance", provenance),
        ]);
        Ok(Plan { record, source: bytes, snapshots })
    }

    /// New work of a key that `check` found free.
    pub fn restore(&mut self, revision: &str, label: &str, tools: &Tools) -> Result<Reply> {
        let semantic = self.semantic(revision, None, label, None)?;
        let fingerprint = requests::digest(&semantic);
        std::fs::create_dir_all(&self.directory).map_err(|e| Error::os(e, &self.directory))?;
        let lock = requests::locked(&self.directory.join("execution.lock"), requests::WAIT_MS)?;
        if self.directory.join("request.json").exists() {
            let record = self.read("request.json")?;
            let same = need(&record, "fingerprint")?.str() == Some(fingerprint.as_str()) && need(&record, "action")?.str() == Some(self.action.as_str());
            self.record = Some(record);
            if !same { return Err(conflict("This recovery key already names different inputs. Use --status for the original result, or a new key for new work.")); }
        }
        if lock.is_none() { return Ok(self.in_progress()); }
        if self.record.is_some() { return self.replay(); }
        let plan = self.plan(revision, None)?;
        let record = json::obj(vec![("schema_version", Json::Int(1)), ("request_id", self.request_id.as_str().into()),
            ("fingerprint", fingerprint.into()), ("action", self.action.as_str().into()), ("semantic", semantic), ("plan", plan.record.clone())]);
        let name = need_str(&plan.record, "source_name")?;
        let name = Path::new(&name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let snapshot = self.directory.join("sources").join(name);
        crate::store::write_bytes_once(&snapshot, &plan.source)?;
        for (name, data) in &plan.snapshots { crate::store::write_bytes_once(&self.directory.join(name), data)?; }
        requests::save(&self.directory.join("request.json"), record.clone())?;
        self.record = Some(record);
        let mut change = Change::new(self.layout.clone(), true);
        change.stage = true;
        change.measure = Some(tools.measure);
        match self.copy(&mut change, &plan, label, &snapshot, tools) {
            Ok(reference) => self.complete(restored_response(reference), &change, tools),
            Err(e) => {
                if e.kind == versioning::Kind::Unported { return Err(e); }
                let mut payload = if e.kind == versioning::Kind::Project {
                    project::Fault::new(&e.reason, e.message, e.suggestion).payload("changes")
                } else {
                    let reason = if e.reason.is_empty() { "recovery_failed" } else { e.reason.as_str() };
                    json::obj(vec![("status", "error".into()), ("reason", reason.into()), ("message", e.message.as_str().into())])
                };
                if let Some(attempt) = &change.attempt { payload.set("change", attempt.reference(true)?); }
                let mut reply = self.complete(payload, &change, tools)?;
                reply.code = 1;
                Ok(reply)
            }
        }
    }

    fn copy(&self, change: &mut Change, plan: &Plan, label: &str, snapshot: &Path, tools: &Tools) -> Result<Json> {
        let record = &plan.record;
        let mut response = need(record, "core")?.clone();
        for key in ["change", "outputs", "preview", "viewer", "viewer_glb", "renders", "diff", "next_actions", "suggestion", "promotion"] { response.remove(key); }
        if response.get("status").is_none() { response.set("status", "interrupted".into()); }
        let command = need_str(record, "command")?;
        response.set("command", command.as_str().into());
        response.set("label", label.into());
        response.set("outputs", json::obj(vec![("step", Json::Null)]));
        for group in ["parts", "groups"] {
            if let Some(Json::Arr(items)) = response.get_mut(group) { for part in items.iter_mut() { part.remove("preview"); } }
        }
        let model = need(record, "model")?;
        let geometry = plan.snapshots.iter().any(|(n, _)| n.as_str() == "geometry.step").then(|| self.directory.join("geometry.step"));
        if let Some(geometry) = &geometry {
            let profile = at(model, "validation_profile").str().unwrap_or("deliverable");
            match (tools.validate)(geometry, profile) {
                Ok((metrics, validation)) => { response.set("metrics", metrics); response.set("validation", validation); }
                Err(why) => {
                    // A faithfully kept failed export is evidence: its bytes stay, and it can't be promoted.
                    response.set("metrics", Json::Null);
                    response.set("validation", json::obj(vec![("is_valid", Json::Null), ("status", "unavailable".into()), ("reason", why.into())]));
                }
            }
        }
        let extra = (need(record, "provenance")?.clone(), need(record, "selection")?.clone(), need(record, "policy")?.clone());
        let source = versioning::read_bytes(snapshot)?;
        if change.begin(&command, label, &source, &need_str(record, "source_name")?, model, Some(extra))? {
            if let Some(attempt) = &change.attempt {
                self.save("attempt.json", vec![("revision_id", attempt.revision_id.as_str().into())])?;
            }
            (tools.enable)(&self.layout);
        }
        let attempt = change.attempt.as_ref().ok_or_else(|| Error::value("The project manifest is missing."))?;
        attempt.prepare(&response, geometry.as_deref())?;
        let mut artifacts = Vec::new();
        for item in need(record, "artifacts")?.items() {
            let file = need_str(item, "file")?;
            let target = attempt.directory.join(&file);
            let data = plan.snapshots.iter().find(|(n, _)| *n == file).map(|(_, d)| d).ok_or_else(|| Error::key(&file))?;
            crate::store::write_bytes_once(&target, data)?;
            artifacts.push(attempt.artifact(&target, &need_str(item, "role")?, &need_str(item, "name")?)?);
        }
        attempt.finish(&response, Some((artifacts, need(record, "unavailable_artifacts")?.items().to_vec())))
    }

    fn complete(&self, payload: Json, change: &Change, tools: &Tools) -> Result<Reply> {
        let mut full = json::obj(vec![("command", "changes".into())]);
        full.update(payload);
        if let Some(attempt) = &change.attempt { full = (tools.finish)(&self.layout, &attempt.revision_id, full); }
        let result = self.present(full)?;
        let code = if matches!(at(&result, "status").str(), Some("success") | Some("staged")) { 0 } else { 1 };
        self.save("response.json", vec![("payload", result.clone()), ("exit_code", Json::Int(code))])?;
        Ok(Reply { payload: result, code })
    }
}
