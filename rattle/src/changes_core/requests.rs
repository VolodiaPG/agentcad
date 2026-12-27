//! Durable retry identities of `run` and `import` (run_requests.py, import_requests.py). A command calls `begin`,
//! prints a saved reply, or runs while it holds the returned lock.
use crate::promotion::PromotionStore;
use crate::store::{Attempt, ChangeStore};
use crate::{experimental, intent};
use base::host::Lock;
use base::json::{self, Json};
use base::{paths, shlex};
use project::Layout;
use std::io::Write;
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Kind, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && key.as_bytes()[0].is_ascii_alphanumeric()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// `_digest`: ASCII JSON with sorted keys.
pub fn digest(value: &Json) -> String { versioning::sha256_hex(value.dumps_canonical().as_bytes()) }

pub fn save(path: &Path, mut body: Json) -> Result<()> {
    let checksum = digest(&body);
    body.set("checksum", checksum.into());
    versioning::atomic_write_json(path, &body)
}

fn checked(path: &Path, request_id: &str) -> Result<Json> {
    let mut data = versioning::read_json(path)?;
    let sum = need(&data, "checksum")?.clone();
    data.remove("checksum");
    if sum.str() != Some(digest(&data).as_str()) || !crate::contract::same(need(&data, "schema_version")?, &Json::Int(1))
        || need(&data, "request_id")?.str() != Some(request_id) { return Err(Error::value("record integrity check failed")); }
    Ok(data)
}

/// `import_requests._read`.
pub fn read(path: &Path, request_id: &str) -> Result<Json> {
    checked(path, request_id).map_err(|e| if e.caught() {
        Error::project("import_request_unavailable", &format!("Cannot read import retry record {}: {}", paths::text(path), e.message),
            "Restore the retry record; do not use a new key unless another import is intended.")
    } else { e })
}

/// `_locked(path, wait_seconds=...)`. None means that another process holds the lock.
pub fn locked(path: &Path, wait_ms: i64) -> Result<Option<Lock>> { versioning::file_lock(path, wait_ms, 50) }

pub const WAIT_MS: i64 = 10_000;

fn write_synced(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::File::create(path).and_then(|mut file| { file.write_all(data)?; file.sync_all() }).map_err(|e| Error::os(e, path))
}

fn exit_code(payload: &Json) -> i64 { if matches!(at(payload, "status").str(), Some("success") | Some("staged")) { 0 } else { 1 } }

/// A response to print, and its exit status.
pub struct Reply { pub payload: Json, pub code: i64 }

pub enum Claim {
    /// The key already has a result, or another process runs it. Print the reply. This is a replay.
    Replay(Reply),
    /// The request is saved. Run the command while this lock is alive.
    Execute(Lock),
}

/// The tag that version records carry.
pub fn mark_core(meta: &mut Json, entry: &mut Json, key: &str, request_id: &str, fingerprint: &str) {
    let tag = json::obj(vec![("request_id", request_id.into()), ("fingerprint", fingerprint.into())]);
    meta.set(key, tag.clone());
    entry.set(key, tag);
}

pub struct RunRequest {
    pub layout: Layout,
    pub store: ChangeStore,
    pub key: String,
    pub request_id: String,
    relative: String,
    pub directory: PathBuf,
    pub semantic: Json,
    pub fingerprint: Option<String>,
    pub source: Vec<u8>,
    pub replayed: bool,
}

impl RunRequest {
    /// `script` is the source and the options that a new request pins.
    pub fn new(layout: Layout, key: &str, script: Option<(&str, Json)>) -> Result<RunRequest> {
        if !valid_key(key) {
            return Err(Error::project("invalid_idempotency_key",
                "Run key must be 1–128 letters, digits, '.', '_', ':', or '-', starting with a letter or digit.",
                "Save one key per intended run; use a new key for an edited script."));
        }
        layout.read_manifest(false)?;
        let store = ChangeStore::new(&layout.build_root);
        let request_id = format!("run_{}", versioning::sha256_hex(key.as_bytes()));
        let relative = format!(".agentcad/run_requests/{}", request_id);
        let directory = store.path(&relative)?;
        let mut request = RunRequest { layout, store, key: key.to_string(), request_id, relative, directory,
            semantic: Json::Null, fingerprint: None, source: Vec::new(), replayed: false };
        if let Some((script, semantic)) = script {
            request.source = versioning::read_bytes(Path::new(script)).map_err(|e| request.unavailable(&format!("Cannot read run source: {}", e.message)))?;
            let mut semantic = semantic;
            semantic.set("script", paths::text(&paths::resolve(Path::new(script))).into());
            semantic.set("source_sha256", versioning::sha256_hex(&request.source).into());
            semantic.set("project_root", paths::text(&request.layout.project_root).into());
            semantic.set("execution_cwd", paths::text(&paths::resolve(&paths::cwd())).into());
            request.fingerprint = Some(digest(&semantic));
            request.semantic = semantic;
        }
        Ok(request)
    }

    pub fn path(&self, name: &str) -> Result<PathBuf> { self.store.path(&format!("{}/{}", self.relative, name)) }

    fn unavailable(&self, message: &str) -> Error {
        Error::project("run_request_unavailable", message,
            "Inspect and restore the saved run records. Use a new key only to deliberately execute another run.")
    }

    pub fn read(&self, name: &str) -> Result<Json> {
        let found = self.path(name).and_then(|path| checked(&path, &self.request_id)).and_then(|body| {
            if let Some(expected) = &self.fingerprint {
                if need(&body, "fingerprint")?.str() != Some(expected.as_str()) { return Err(Error::value("record does not match the original request")); }
            }
            Ok(body)
        });
        found.map_err(|e| if e.caught() { self.unavailable(&format!("Cannot read saved run {}: {}", name, e.message)) } else { e })
    }

    fn save(&self, name: &str, fields: Vec<(&str, Json)>) -> Result<()> {
        let mut body = json::obj(vec![("schema_version", Json::Int(1)), ("request_id", self.request_id.as_str().into()),
            ("fingerprint", self.fingerprint.clone().into())]);
        body.update(json::obj(fields));
        save(&self.path(name)?, body)
    }

    fn reference(&self, state: &str) -> Result<Json> {
        Ok(json::obj(vec![("key", self.key.as_str().into()), ("request_id", self.request_id.as_str().into()), ("state", state.into()),
            ("replayed", self.replayed.into()), ("request", paths::text(&self.path("request.json")?).into())]))
    }

    pub fn bind_attempt(&self, attempt: &Attempt) -> Result<()> {
        self.save("attempt.json", vec![("revision_id", attempt.revision_id.as_str().into())])
    }

    /// Saves the terminal response.
    pub fn complete(&self, mut payload: Json) -> Result<Reply> {
        let code = exit_code(&payload);
        let state = if at(&payload, "reason").str() == Some("run_interrupted") { "interrupted" } else { "complete" };
        payload.set("idempotency", self.reference(state)?);
        self.save("response.json", vec![("payload", payload.clone()), ("exit_code", Json::Int(code))])?;
        Ok(Reply { payload, code })
    }

    /// `finish_response` for the response of an executed request.
    pub fn finish_response(&self, payload: Json) -> Json {
        match self.complete(payload.clone()) {
            Ok(reply) => reply.payload,
            Err(e) => {
                let mut out = payload;
                let mut reference = self.reference("recording_failed").unwrap_or_else(|_| Json::Obj(Vec::new()));
                reference.set("message", e.message.into());
                out.set("idempotency", reference);
                let mut warnings = at(&out, "warnings").items().to_vec();
                warnings.push("Run result was not cached; retry the same key to recover saved evidence.".into());
                out.set("warnings", Json::Arr(warnings));
                out
            }
        }
    }

    /// Reads saved outcomes and commits without changing a saved revision.
    fn recover(&self) -> Result<Json> {
        let mut attempt = None;
        if self.path("attempt.json")?.exists() {
            let binding = self.read("attempt.json")?;
            let revision = need_str(&binding, "revision_id")?;
            let found = self.store.attempt(&revision)?;
            let saved = self.store.read(&revision)?;
            if at(&saved, "outcome").truthy() {
                let mut out = need(at(&saved, "outcome"), "response")?.clone();
                out.set("change", found.reference(true)?);
                return Ok(out);
            }
            attempt = Some(found);
        }
        let tag = json::obj(vec![("request_id", self.request_id.as_str().into()), ("fingerprint", self.fingerprint.clone().into())]);
        for entry in at(&self.layout.read_manifest(false)?, "versions").items() {
            if !crate::contract::same(at(entry, "run_request"), &tag) { continue; }
            self.layout.version_dir(entry)?;
            let path = need_str(entry, "path")?;
            let meta_path = self.store.path(&paths::text(&Path::new(&path).join("meta.json")))?;
            let meta = versioning::read_json(&meta_path)?;
            if !crate::contract::same(at(&meta, "run_request"), &tag) { return Err(self.unavailable("Version metadata does not match its run request.")); }
            let mut result = meta.clone();
            result.set("command", "run".into());
            result.set("path", path.into());
            if at(&meta, "promotion_request_key").truthy() {
                result.update(PromotionStore::new(&self.layout.build_root).response_fields(&need_str(&meta, "promotion_request_key")?)?);
            }
            interrupt(&mut result, "Run stopped before this artifact finished; it was not resumed.");
            let mut warnings = at(&result, "warnings").items().to_vec();
            warnings.push("Recovered the existing version. CAD and optional artifact work were not rerun.".into());
            result.set("warnings", Json::Arr(warnings));
            if let Some(attempt) = &attempt { result.set("change", attempt.reference(true)?); }
            return Ok(result);
        }
        let mut result = json::obj(vec![
            ("command", "run".into()), ("status", "error".into()), ("reason", "run_interrupted".into()),
            ("message", "The original run stopped before a version or terminal result was recorded. It has not been executed again.".into()),
            ("suggestion", "Inspect the saved source and any diagnostic geometry. Use a new key only to deliberately start another run.".into()),
            ("source", paths::text(&self.path("source.py")?).into()), ("outputs", json::obj(vec![("step", Json::Null)])),
        ]);
        if let Some(attempt) = &attempt { result.set("change", attempt.reference(true)?); }
        Ok(result)
    }

    fn load_response(&self) -> Result<Reply> {
        if self.path("response.json")?.exists() {
            let record = self.read("response.json")?;
            return Ok(Reply { payload: need(&record, "payload")?.clone(), code: need(&record, "exit_code")?.int().unwrap_or(1) });
        }
        let payload = self.recover()?;
        let code = exit_code(&payload);
        Ok(Reply { payload, code })
    }

    /// The saved response as this call shows it.
    fn saved_reply(&self, reply: Reply, status_only: bool, state: Option<&str>) -> Result<Reply> {
        let mut payload = reply.payload;
        let original = at(at(&payload, "idempotency"), "state").str().map(|s| s.to_string());
        let recovered = if at(&payload, "reason").str() == Some("run_interrupted") { "interrupted" } else { "recovered" };
        let state = state.map(|s| s.to_string()).or(original).unwrap_or_else(|| recovered.to_string());
        let mut reference = self.reference(&state)?;
        reference.set("status_only", status_only.into());
        payload.set("idempotency", reference);
        payload.set("current_advanced", false.into());
        payload.set("more_at", "agentcad docs run-retries".into());
        let mut outputs = payload.get("outputs").cloned().unwrap_or_else(|| Json::Obj(Vec::new()));
        if outputs.get("step").is_none() { outputs.set("step", Json::Null); }
        payload.set("outputs", outputs.clone());
        payload.set("artifact_created", (!at(&outputs, "step").is_null()).into());
        if at(&outputs, "step").truthy() {
            let original_readiness = at(&payload, "delivery_readiness").clone();
            let step = self.layout.artifact_path(&need_str(&outputs, "step")?)?;
            intent::project_intent(&mut payload, &step)?;
            if at(&payload, "intent_validation").truthy() {
                payload.set("original_delivery_readiness", original_readiness);
                add_note(&mut payload, "Delivery readiness includes current specification evidence; the saved execution result is unchanged.");
            }
        }
        payload.set("viewer_opened", false.into());
        close_viewer(&mut payload);
        add_note(&mut payload, "This is the original run's saved result, not a new build or acceptance. Its version, artifacts and check results may differ from current work.");
        Ok(Reply { payload, code: reply.code })
    }

    fn running(&self, status_only: bool) -> Result<Reply> {
        let words: Vec<String> = ["agentcad", "run", "--idempotency-key", self.key.as_str(), "--status", "--build-dir"].iter()
            .map(|s| s.to_string()).chain(std::iter::once(paths::text(&self.layout.build_root))).collect();
        let payload = json::obj(vec![
            ("command", "run".into()), ("status", "in_progress".into()), ("outputs", json::obj(vec![("step", Json::Null)])),
            ("message", "The original run still owns execution; no second run was started.".into()), ("suggestion", shlex::join(&words).into()),
        ]);
        self.saved_reply(Reply { payload, code: 1 }, status_only, Some("in_progress"))
    }

    /// `--status`: reads by key without source, records or selection.
    pub fn lookup(&mut self) -> Result<Reply> {
        let found = self.look();
        found.map_err(|e| if matches!(e.kind, Kind::Project | Kind::Unported) { e }
            else { self.unavailable(&format!("Cannot read saved run evidence: {}", e.message)) })
    }

    fn look(&mut self) -> Result<Reply> {
        self.replayed = true;
        if !self.path("request.json")?.exists() {
            return Err(Error::project("run_request_not_found", "No saved run has this key in the selected build root.",
                "Check the key and build directory; status does not start a run."));
        }
        let saved = self.read("request.json")?;
        self.fingerprint = Some(need_str(&saved, "fingerprint")?);
        let lock = locked(&self.path("execution.lock")?, 0)?;
        if lock.is_none() { return self.running(true); }
        let reply = self.load_response()?;
        self.saved_reply(reply, true, None)
    }

    /// Claims the key for a new execution. The source and request are durable when it returns `Execute`.
    pub fn begin(&mut self) -> Result<Claim> {
        let found = self.claim();
        found.map_err(|e| if matches!(e.kind, Kind::Project | Kind::Unported) { e }
            else { self.unavailable(&format!("Cannot recover saved run evidence: {}", e.message)) })
    }

    fn claim(&mut self) -> Result<Claim> {
        std::fs::create_dir_all(&self.directory).map_err(|e| Error::os(e, &self.directory))?;
        let lock = locked(&self.path("execution.lock")?, WAIT_MS)?;
        let exists = self.path("request.json")?.exists();
        if exists {
            // Read without the expected fingerprint, so that a conflict differs from damage.
            let expected = self.fingerprint.take();
            let saved = self.read("request.json")?;
            self.fingerprint = expected;
            if need(&saved, "fingerprint")?.str() != self.fingerprint.as_ref().map(|s| s.as_str()) {
                return Err(Error::project("idempotency_conflict", "This run key is already bound to different source or options.",
                    "Read the original result with run --status --idempotency-key KEY, or use a new key for the edited run."));
            }
        }
        let lock = match lock {
            Some(l) => l,
            None => { self.replayed = true; return Ok(Claim::Replay(self.running(false)?)); }
        };
        if exists {
            self.replayed = true;
            let mut reply = self.load_response()?;
            if !self.path("response.json")?.exists() { reply = self.complete(reply.payload)?; }
            return Ok(Claim::Replay(self.saved_reply(reply, false, None)?));
        }
        write_synced(&self.path("source.py")?, &self.source)?;
        self.save("request.json", vec![("semantic", self.semantic.clone())])?;
        Ok(Claim::Execute(lock))
    }
}

fn add_note(payload: &mut Json, note: &str) {
    let mut notes = at(payload, "notes").items().to_vec();
    notes.push(note.into());
    payload.set("notes", Json::Arr(notes));
}

fn close_viewer(payload: &mut Json) {
    if at(payload, "project_viewer").truthy() {
        if let Some(viewer) = payload.get_mut("project_viewer") { viewer.set("opened", false.into()); }
    }
}

/// Marks pending artifacts as interrupted. True if there was one.
fn interrupt(result: &mut Json, message: &str) -> bool {
    let mut found = false;
    if let Some(Json::Obj(items)) = result.get_mut("artifacts") {
        for (_, artifact) in items.iter_mut() {
            if artifact.get("status").and_then(|s| s.str()) == Some("pending") {
                found = true;
                artifact.set("status", "interrupted".into());
                artifact.set("message", message.into());
            }
        }
    }
    found
}

pub struct ImportRequest {
    pub layout: Layout,
    pub key: String,
    pub request_id: String,
    pub directory: PathBuf,
    pub semantic: Json,
    pub fingerprint: String,
    pub source: Vec<u8>,
    pub source_path: PathBuf,
    pub replayed: bool,
    recovery: bool,
}

fn import_unavailable(message: &str, suggestion: &str) -> Error { Error::project("import_request_unavailable", message, suggestion) }

fn conflict() -> Error {
    Error::project("idempotency_conflict", "This import key is already bound to a different source or options.",
        "Retry with the original bytes/options, or choose a new key for a new import.")
}

impl ImportRequest {
    pub fn new(layout: Layout, key: &str, file: &str, semantic: Json, experimental: bool) -> Result<ImportRequest> {
        if !valid_key(key) {
            return Err(Error::project("invalid_idempotency_key",
                "Import key must be 1–128 letters, digits, '.', '_', ':', or '-', starting with a letter or digit.",
                "Use one key per intended import and preserve it for retries."));
        }
        let request_id = format!("import_{}", versioning::sha256_hex(key.as_bytes()));
        let directory = layout.artifact_path(&format!(".agentcad/import_requests/{}", request_id))?;
        if directory.join("attempt.json").exists() && !experimental {
            return Err(experimental::required("This import retry belongs to an experimental retained change."));
        }
        let path = Path::new(file);
        let read = if path.is_file() { versioning::read_bytes(path) } else { Err(Error::value("source is not a readable regular file")) };
        let source = read.map_err(|e| Error::project("import_source_unavailable", &format!("Cannot read import source {}: {}", file, e.message),
            "Keep the original source available with identical bytes when retrying."))?;
        let mut semantic = semantic;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        semantic.set("source_filename", name.as_str().into());
        semantic.set("source_sha256", versioning::sha256_hex(&source).into());
        semantic.set("project_root", paths::text(&layout.project_root).into());
        let fingerprint = digest(&semantic);
        let source_path = directory.join(format!("source{}", crate::store::suffix(&name).to_lowercase()));
        Ok(ImportRequest { layout, key: key.to_string(), request_id, directory, semantic, fingerprint, source, source_path, replayed: false, recovery: false })
    }

    pub fn reference(&self, state: &str) -> Json {
        json::obj(vec![("key", self.key.as_str().into()), ("request_id", self.request_id.as_str().into()), ("state", state.into()),
            ("replayed", self.replayed.into()), ("request", paths::text(&self.directory.join("request.json")).into())])
    }

    fn record(&self, name: &str, fields: Vec<(&str, Json)>) -> Result<()> {
        let mut body = json::obj(vec![("schema_version", Json::Int(1)), ("request_id", self.request_id.as_str().into()),
            ("fingerprint", self.fingerprint.as_str().into())]);
        body.update(json::obj(fields));
        save(&self.directory.join(name), body)
    }

    pub fn bind_attempt(&self, attempt: &Attempt) -> Result<()> {
        self.record("attempt.json", vec![("revision_id", attempt.revision_id.as_str().into())])
    }

    pub fn complete(&self, mut payload: Json, code: i64) -> Result<Json> {
        let mut state = if self.recovery { "recovered" } else { "complete" };
        if at(&payload, "reason").str() == Some("import_interrupted") { state = "interrupted"; }
        payload.set("idempotency", self.reference(state));
        self.record("response.json", vec![("exit_code", Json::Int(code)), ("payload", payload.clone())])?;
        Ok(payload)
    }

    /// `finish_response` for the response of an executed request.
    pub fn finish_response(&self, payload: Json, code: i64) -> Json {
        match self.complete(payload.clone(), code) {
            Ok(done) => done,
            Err(e) => {
                let mut out = payload;
                let mut reference = self.reference("recording_failed");
                reference.set("message", e.message.into());
                out.set("idempotency", reference);
                let mut warnings = at(&out, "warnings").items().to_vec();
                warnings.push("Import result could not be cached; retry the same key to recover it.".into());
                out.set("warnings", Json::Arr(warnings));
                out
            }
        }
    }

    /// A terminal retained outcome, else the committed version, else "interrupted".
    pub fn recover(&mut self) -> Result<Json> {
        self.recovery = true;
        let mut attempt = None;
        let attempt_path = self.directory.join("attempt.json");
        if attempt_path.exists() {
            let binding = read(&attempt_path, &self.request_id)?;
            if need(&binding, "fingerprint")?.str() != Some(self.fingerprint.as_str()) {
                return Err(import_unavailable("Retained attempt does not match this import request.", "Restore the retry records before continuing."));
            }
            let store = ChangeStore::new(&self.layout.build_root);
            let revision = need_str(&binding, "revision_id")?;
            let found = store.attempt(&revision)?;
            let saved = store.read(&revision)?;
            if at(&saved, "outcome").truthy() {
                let mut out = need(at(&saved, "outcome"), "response")?.clone();
                out.set("change", found.reference(false)?);
                return Ok(out);
            }
            attempt = Some(found);
        }
        if self.layout.manifest_path().exists() {
            let tag = json::obj(vec![("request_id", self.request_id.as_str().into()), ("fingerprint", self.fingerprint.as_str().into())]);
            for entry in at(&self.layout.read_manifest(false)?, "versions").items() {
                if !crate::contract::same(at(entry, "import_request"), &tag) { continue; }
                let version_dir = self.layout.version_dir(entry)?;
                let meta = versioning::read_json(&version_dir.join("meta.json"))?;
                if !crate::contract::same(at(&meta, "import_request"), &tag) {
                    return Err(import_unavailable("Committed version metadata does not match its import request.",
                        "Restore the original metadata; no import was started."));
                }
                let mut result = meta.clone();
                if at(&meta, "promotion_request_key").truthy() {
                    result.update(PromotionStore::new(&self.layout.build_root).response_fields(&need_str(&meta, "promotion_request_key")?)?);
                }
                let interrupted = interrupt(&mut result, "Import stopped before this artifact finished.");
                let mut warnings = at(&result, "warnings").items().to_vec();
                warnings.push((if interrupted { "Recovered the existing version. Optional work was interrupted and has not been resumed." }
                    else { "Recovered the existing version after its response was interrupted." }).into());
                result.set("warnings", Json::Arr(warnings));
                // Only mutable artifact state changes. Geometry, issued IDs and selections stay.
                versioning::atomic_write_json(&version_dir.join("meta.json"), &result)?;
                result.set("path", need(entry, "path")?.clone());
                result.set("viewer_opened", false.into());
                if at(at(&result, "outputs"), "step").truthy() {
                    let words = vec!["agentcad".to_string(), "inspect".to_string(), paths::text(&version_dir.join("output.step")),
                        "--ids".to_string(), "--build-dir".to_string(), paths::text(&self.layout.build_root)];
                    result.set("next_actions", json::arr(vec![shlex::join(&words)]));
                }
                return self.finish_recovery(result, attempt);
            }
        }
        let payload = json::obj(vec![
            ("command", "import".into()), ("status", "error".into()), ("reason", "import_interrupted".into()),
            ("message", "The original import stopped before a version was committed. It has not been run again.".into()),
            ("suggestion", "Inspect the retained request/source and any change attempt. Use a new key only to deliberately start another import.".into()),
            ("source", paths::text(&self.source_path).into()),
            ("notes", json::arr(vec!["Any change.geometry is retained diagnostic geometry, not an accepted version."])),
        ]);
        self.finish_recovery(payload, attempt)
    }

    fn finish_recovery(&self, mut payload: Json, attempt: Option<Attempt>) -> Result<Json> {
        if self.replayed {
            if let Some(attempt) = attempt {
                payload.remove("change");
                let change = attempt.finish(&payload, None)?;
                payload.set("change", change);
            }
        }
        Ok(payload)
    }

    /// Claims the key for a new execution. The source and request are durable when it returns `Execute`.
    /// Python ends an exception of the operation with `recover`.
    pub fn begin(&mut self) -> Result<Claim> {
        self.claim().map_err(|e| if matches!(e.kind, Kind::Project | Kind::Unported) { e }
            else { import_unavailable(&format!("Cannot recover import retry evidence: {}", e.message), "Restore the retry records; no second import was started.") })
    }

    fn claim(&mut self) -> Result<Claim> {
        std::fs::create_dir_all(&self.directory).map_err(|e| Error::os(e, &self.directory))?;
        let lock = locked(&self.directory.join("execution.lock"), WAIT_MS)?;
        let request_path = self.directory.join("request.json");
        let lock = match lock {
            Some(l) => l,
            None => {
                if request_path.exists() && need(&read(&request_path, &self.request_id)?, "fingerprint")?.str() != Some(self.fingerprint.as_str()) {
                    return Err(conflict());
                }
                self.replayed = true;
                let payload = json::obj(vec![
                    ("command", "import".into()), ("status", "in_progress".into()),
                    ("message", "This import is still running. Retry the same key and original options; no second import was started.".into()),
                    ("idempotency", self.reference("in_progress")),
                ]);
                return Ok(Claim::Replay(Reply { payload, code: 1 }));
            }
        };
        if request_path.exists() {
            let saved = read(&request_path, &self.request_id)?;
            if need(&saved, "fingerprint")?.str() != Some(self.fingerprint.as_str()) { return Err(conflict()); }
            let kept = versioning::sha256_hex(&versioning::read_bytes(&self.source_path)?);
            if need(&self.semantic, "source_sha256")?.str() != Some(kept.as_str()) {
                return Err(import_unavailable("The retained import source no longer matches its request.",
                    "Restore the retained source before retrying; no import was started."));
            }
            self.replayed = true;
            let response_path = self.directory.join("response.json");
            let (mut payload, code) = if response_path.exists() {
                let saved = read(&response_path, &self.request_id)?;
                if need(&saved, "fingerprint")?.str() != Some(self.fingerprint.as_str()) {
                    return Err(import_unavailable("The import response does not match its request.", "Restore the retry records before continuing."));
                }
                let mut payload = need(&saved, "payload")?.clone();
                let code = need(&saved, "exit_code")?.int().unwrap_or(1);
                payload.get_mut("idempotency").ok_or_else(|| Error::key("idempotency"))?.set("replayed", true.into());
                (payload, code)
            } else {
                let payload = self.recover()?;
                let code = exit_code(&payload);
                (self.complete(payload, code)?, code)
            };
            if payload.get("viewer_opened").is_some() { payload.set("viewer_opened", false.into()); }
            close_viewer(&mut payload);
            return Ok(Claim::Replay(Reply { payload, code }));
        }
        // A stop before request.json exists can't have started CAD.
        write_synced(&self.source_path, &self.source)?;
        self.record("request.json", vec![("semantic", self.semantic.clone())])?;
        Ok(Claim::Execute(lock))
    }
}
