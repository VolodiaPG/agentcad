//! Immutable source, core geometry and diagnostics of every attempt (change_store.py).
use crate::promotion::PromotionStore;
use crate::{checks, contract};
use base::json::{self, Json};
use base::paths;
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Kind, Result};

const ATTEMPTS: &str = ".agentcad/changes/attempts";
const WORKING: &str = ".agentcad/changes/working.json";

/// `measure_geometry(path, probe_boxes)` of change_checks.py: `dimensions`, `cylinders` and `material_volumes`.
/// The geometry area supplies it. Err is the text of the exception.
pub type Measure = fn(&Path, &[Json]) -> std::result::Result<Json, String>;

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// `_safe_json`: unusual numbers are kept as text.
fn safe(value: &Json) -> Json {
    match value {
        Json::Obj(items) => Json::Obj(items.iter().map(|(k, v)| (k.clone(), safe(v))).collect()),
        Json::Arr(items) => Json::Arr(items.iter().map(|v| safe(v)).collect()),
        Json::Float(v) => if v.is_finite() { Json::Float(*v) } else { versioning::py_repr(value).into() },
        other => other.clone(),
    }
}

/// `_sealed(kind, **fields)`: the digest is appended, and the order of the fields is kept.
pub fn sealed(kind: &str, fields: Vec<(&str, Json)>) -> Result<Json> {
    let mut record = json::obj(vec![("schema_version", Json::Int(1)), ("kind", kind.into())]);
    record.update(json::obj(fields));
    let mut record = safe(&record);
    let digest = contract::digest(&record)?;
    record.set("content_sha256", digest.into());
    Ok(record)
}

fn is_link(path: &Path) -> bool { std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false) }

pub fn write_bytes_once(path: &Path, data: &[u8]) -> Result<()> {
    if versioning::publish_new(path, data)? { return Ok(()); }
    if !is_link(path) && versioning::read_bytes(path)?.as_slice() == data { return Ok(()); }
    Err(Error::store(&format!("Retained artifact cannot be overwritten: {}", paths::text(path))))
}

fn write_json_once(path: &Path, record: &Json) -> Result<()> {
    if versioning::publish_new(path, &versioning::json_bytes(record))? { return Ok(()); }
    if !is_link(path) && contract::same(&versioning::read_json(path)?, record) { return Ok(()); }
    Err(Error::store(&format!("Retained record cannot be overwritten: {}", paths::text(path))))
}

/// `Path.suffix`.
pub fn suffix(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or("");
    match last.rfind('.') {
        Some(at) => if at > 0 && at + 1 < last.len() { last[at..].to_string() } else { String::new() },
        None => String::new(),
    }
}

#[derive(Debug, Clone)]
pub struct ChangeStore { pub root: PathBuf, pub measure: Option<Measure> }

/// The keyword arguments of `ChangeStore.begin`. Json::Null stands for None.
pub struct Begin {
    pub command: String,
    pub label: String,
    pub source: Vec<u8>,
    pub source_name: String,
    pub model: Json,
    pub legacy_baseline: Json,
    pub staged: bool,
    pub requirements: Json,
    pub defer_checks: bool,
    pub recovery: Json,
    pub expected_selection: Json,
    pub recovery_policy: Json,
}

impl ChangeStore {
    pub fn new(build_root: &Path) -> ChangeStore { ChangeStore { root: paths::resolve(build_root), measure: None } }

    /// A path inside the build directory that no link leads out of it.
    pub fn path(&self, relative: &str) -> Result<PathBuf> {
        let path = self.root.join(relative);
        let resolved = paths::resolve(&path);
        if !paths::is_relative_to(&resolved, &self.root) {
            return Err(Error::store(&format!("Change history path escapes the selected build root: {} (root: {}).",
                paths::text(&resolved), paths::text(&self.root))));
        }
        let mut item = Some(path.clone());
        while let Some(current) = item {
            if current == self.root { break; }
            if is_link(&current) {
                return Err(Error::store(&format!("Change history must not follow symlinks: {}", paths::text(&current))));
            }
            item = current.parent().map(|p| p.to_path_buf());
        }
        Ok(path)
    }

    /// The working selection.
    pub fn state(&self) -> Result<Json> {
        let path = self.path(WORKING)?;
        if !path.exists() {
            return Ok(json::obj(vec![("schema_version", Json::Int(1)), ("revision_id", Json::Null), ("selection_generation", Json::Int(0))]));
        }
        self.read_state(&path).map_err(|e| if e.caught() { Error::store(&format!("Cannot read change working selection: {}", e.message)) } else { e })
    }

    fn read_state(&self, path: &Path) -> Result<Json> {
        let state = versioning::read_json(path)?;
        if !state.is_obj() { return Err(Error::value("working selection must be an object")); }
        let schema = need(&state, "schema_version")?;
        let good = contract::same(schema, &Json::Int(1))
            && need(&state, "selection_generation")?.int().map(|g| g >= 0).unwrap_or(false)
            && { let revision = need(&state, "revision_id")?; revision.is_null() || revision.str().map(|r| checks::is_revision(r)).unwrap_or(false) };
        if !good { return Err(Error::value("invalid working selection")); }
        Ok(state)
    }

    pub fn working_revision_id(&self) -> Result<Json> { Ok(at(&self.state()?, "revision_id").clone()) }

    pub fn attempt(&self, revision: &str) -> Result<Attempt> {
        if !checks::is_revision(revision) { return Err(Error::store("Use a returned retained-change revision ID.")); }
        let directory = self.path(&format!("{}/{}", ATTEMPTS, revision))?;
        Ok(Attempt { store: self.clone(), revision_id: revision.to_string(), directory })
    }

    pub fn begin(&self, args: Begin) -> Result<Attempt> {
        if !self.root.join("agentcad.json").is_file() {
            return Err(Error::store("Initialize the selected build history before retaining changes."));
        }
        if !matches!(args.command.as_str(), "run" | "import") { return Err(Error::store("An attempt needs a run/import command and exact source bytes.")); }
        if !args.model.is_obj() { return Err(Error::store("An attempt needs an explicit promotion mode and model settings.")); }
        self.path(".agentcad/changes")?;
        let revision = format!("r_{}", versioning::uuid4_hex()?);
        let attempt = self.attempt(&revision)?;
        let _lock = versioning::version_lock(&self.root)?;
        let state = self.state()?;
        if !args.expected_selection.is_null() && !contract::same(&state, &args.expected_selection) {
            let mut error = Error::store("Recovery selection changed; inspect the newer work and use a new request key.");
            error.reason = "recovery_selection_changed".to_string();
            return Err(error);
        }
        let mut previous = Json::Null;
        if let Some(parent) = at(&state, "revision_id").str() {
            if !parent.is_empty() {
                previous = at(&self.attempt(parent)?.read("request.json", "attempt_request")?, "check_policy").clone();
            }
        }
        if !args.recovery.is_null() {
            if need(&args.recovery, "source_sha256")?.str() != Some(versioning::sha256_hex(&args.source).as_str()) {
                return Err(Error::store("Recovery source differs from the pinned request bytes."));
            }
            if !previous.is_null() && !contract::same(&previous, &args.recovery_policy) {
                return Err(Error::store("Recovery requirements changed; inspect the selected work before retrying."));
            }
            previous = args.recovery_policy.clone();
        }
        let profile = args.model.get("validation_profile").cloned().unwrap_or_else(|| "deliverable".into());
        let policy = checks::compile_policy(&args.requirements, Some(&previous), true, &profile)?.unwrap_or(Json::Null);
        if args.defer_checks && policy.is_null() { return Err(Error::store("--defer-checks requires declared or inherited requirements.")); }
        let mut inputs = Vec::new();
        let mut errors: Vec<(String, Json)> = Vec::new();
        for spec in at(&policy, "checks").items() {
            if at(at(spec, "settings"), "kind").str() != Some("preserve_cylinders") { continue; }
            let id = need_str(spec, "check_id")?;
            match self.capture_baseline(&attempt, spec, &id) {
                Ok(artifact) => inputs.push(artifact),
                Err(e) => if e.caught() { errors.push((id, e.message.into())); } else { return Err(e); },
            }
        }
        let source_path = attempt.directory.join(format!("source{}", suffix(&args.source_name).to_lowercase()));
        write_bytes_once(&source_path, &args.source)?;
        let promotions = PromotionStore::new(&self.root);
        let automatic = if args.defer_checks && !args.staged { promotions.automatic_seed(&revision)? } else { Json::Null };
        let generation = need(&state, "selection_generation")?.int().and_then(|g| g.checked_add(1)).ok_or_else(|| Error::value("invalid working selection"))?;
        let mut fields = vec![
            ("revision_id", revision.as_str().into()), ("parent_revision_id", at(&state, "revision_id").clone()),
            ("selection_generation", Json::Int(generation)), ("started_ns", Json::Int(base::clock::now_ns())),
            ("command", args.command.as_str().into()), ("label", args.label.as_str().into()), ("model", args.model.clone()),
            ("legacy_baseline", args.legacy_baseline.clone()),
            ("promotion_mode", (if args.staged { "staged" } else { "automatic" }).into()),
            ("source", attempt.artifact(&source_path, "source", &args.source_name)?), ("check_policy", policy),
            ("check_inputs", Json::Arr(inputs)), ("baseline_errors", Json::Obj(errors)), ("defer_checks", args.defer_checks.into()),
        ];
        if !args.recovery.is_null() { fields.push(("recovery", args.recovery.clone())); }
        if automatic.truthy() { fields.push(("automatic_promotion", automatic)); }
        let request = sealed("attempt_request", fields)?;
        write_json_once(&attempt.directory.join("request.json"), &request)?;
        let selection = self.path(WORKING)?;
        let had = selection.exists();
        versioning::atomic_write_json(&selection, &json::obj(vec![
            ("schema_version", Json::Int(1)), ("revision_id", revision.as_str().into()), ("selection_generation", Json::Int(generation)),
        ]))?;
        if let Err(error) = promotions.cancel_superseded() {
            // A begin that did not finish must not leave its attempt as the selected work.
            if had { versioning::atomic_write_json(&selection, &state)?; } else { let _ = std::fs::remove_file(&selection); }
            return Err(error);
        }
        Ok(attempt)
    }

    fn capture_baseline(&self, attempt: &Attempt, spec: &Json, id: &str) -> Result<Json> {
        let baseline_id = need_str(need(spec, "settings")?, "baseline_revision_id")?;
        let baseline = self.read(&baseline_id)?;
        let inputs = need(need(&baseline, "candidate")?, "inputs")?;
        let artifact = inputs.items().iter().find(|a| at(a, "role").str() == Some("geometry")).ok_or_else(|| Error::value(""))?;
        let data = versioning::read_bytes(&self.attempt(&baseline_id)?.verify(artifact)?)?;
        if at(artifact, "sha256").str() != Some(versioning::sha256_hex(&data).as_str()) {
            return Err(Error::store("Preservation baseline changed during capture."));
        }
        let relative = paths::relative_to(&attempt.directory, &self.root).unwrap_or_default();
        let path = self.path(&format!("{}/baselines/{}.step", relative, id))?;
        write_bytes_once(&path, &data)?;
        attempt.artifact(&path, "input", &format!("baseline:{}", id))
    }

    /// Every verified record of one attempt.
    pub fn read(&self, revision: &str) -> Result<Json> {
        self.read_unchecked(revision).map_err(|e| {
            if e.kind != Kind::Store && e.caught() { Error::store(&format!("Cannot read retained change {}: {}", revision, e.message)) } else { e }
        })
    }

    fn read_unchecked(&self, revision: &str) -> Result<Json> {
        let attempt = self.attempt(revision)?;
        let request = attempt.read("request.json", "attempt_request")?;
        if need(&request, "revision_id")?.str() != Some(revision) { return Err(Error::store("Retained request identifies a different attempt.")); }
        attempt.verify(need(&request, "source")?)?;
        for artifact in at(&request, "check_inputs").items() { attempt.verify(artifact)?; }
        if at(&request, "check_policy").truthy() { contract::check(at(&request, "check_policy"), Some("target_policy"))?; }
        let core = if attempt.directory.join("core.json").exists() { attempt.read("core.json", "attempt_core")? } else { Json::Null };
        let (mut candidate, mut receipt, mut policy) = (Json::Null, Json::Null, Json::Null);
        if !core.is_null() {
            candidate = attempt.read_shared("candidate.json", "candidate")?;
            receipt = attempt.read_shared("receipt.json", "change_receipt")?;
            policy = attempt.read_shared("policy.json", "target_policy")?;
            for (name, record) in [("candidate_sha256", &candidate), ("receipt_sha256", &receipt), ("policy_sha256", &policy)] {
                if !contract::same(need(&core, name)?, need(record, "content_sha256")?) {
                    return Err(Error::store("Core record references different retained evidence."));
                }
            }
            let inputs = need(&candidate, "inputs")?.items();
            if need(&candidate, "revision_id")?.str() != Some(revision)
                || !contract::same(need(&candidate, "parent_revision_id")?, need(&request, "parent_revision_id")?)
                || !contract::same(need(&candidate, "model")?, need(&request, "model")?)
                || !contract::same(need(&candidate, "promotion_mode")?, need(&request, "promotion_mode")?)
                || !inputs.iter().any(|a| contract::same(a, at(&request, "source")))
                || at(&request, "check_inputs").items().iter().any(|a| !inputs.iter().any(|b| contract::same(a, b)))
            {
                return Err(Error::store("Candidate does not match its retained attempt."));
            }
            if at(&request, "check_policy").truthy() && !contract::same(&policy, at(&request, "check_policy")) {
                return Err(Error::store("Core policy does not match the original request policy."));
            }
            let pinned = at(&receipt, "candidate");
            let target = need_str(&policy, "target_id")?;
            if !contract::same(at(pinned, "content_sha256"), at(&candidate, "content_sha256"))
                || !contract::same(at(pinned, "model_fingerprint"), at(&candidate, "model_fingerprint"))
                || at(&receipt, "target_id").str() != Some(target.as_str())
                || !contract::same(at(at(&receipt, "policy"), "sha256"), at(&policy, "content_sha256"))
                || !contract::same(at(at(&candidate, "target_policies"), &target), at(&receipt, "policy"))
            {
                return Err(Error::store("Retained receipt, policy, and candidate do not share the same scope."));
            }
            for item in inputs { attempt.verify(item)?; }
        }
        let outcome = if attempt.directory.join("outcome.json").exists() { attempt.read("outcome.json", "attempt_outcome")? } else { Json::Null };
        if !outcome.is_null() && (core.is_null() || !contract::same(need(&outcome, "core_sha256")?, need(&core, "content_sha256")?)) {
            return Err(Error::store("Outcome is not bound to this attempt's core snapshot."));
        }
        if !outcome.is_null() {
            for item in need(&outcome, "artifacts")?.items() { attempt.verify(item)?; }
        }
        Ok(json::obj(vec![
            ("status", (if outcome.is_null() { "in_progress" } else { "completed" }).into()), ("request", request),
            ("candidate", candidate), ("receipt", receipt), ("policy", policy), ("outcome", outcome),
        ]))
    }

    /// The names of the attempt directories.
    pub fn attempt_names(&self) -> Result<Vec<(String, PathBuf)>> {
        let directory = self.path(ATTEMPTS)?;
        if !directory.exists() { return Ok(Vec::new()); }
        Ok(versioning::entries(&directory)?.into_iter().filter(|(name, _)| checks::is_revision(name)).collect())
    }

    pub fn list_attempts(&self) -> Result<Vec<Json>> {
        let mut requests = Vec::new();
        for (name, path) in self.attempt_names()? {
            if path.join("request.json").exists() { requests.push(at(&self.read(&name)?, "request").clone()); }
        }
        requests.sort_by_key(|r| at(r, "selection_generation").int().unwrap_or(0));
        Ok(requests)
    }

    /// The latest check receipt and its lifecycle.
    pub fn read_checks(&self, revision: &str) -> Result<Json> {
        let saved = self.read(revision)?;
        let attempt = self.attempt(revision)?;
        let terminal = attempt.directory.join("checks_complete.json");
        let mut receipt = at(&saved, "receipt").clone();
        let pending = receipt.is_null() || at(&receipt, "checks").items().iter().any(|r| at(r, "state").str() == Some("pending"));
        let mut lifecycle = if pending { "pending" } else { "completed" };
        let mut path = if receipt.is_null() { None } else { Some(attempt.directory.join("receipt.json")) };
        if terminal.exists() {
            receipt = attempt.read_shared("checks_complete.json", "change_receipt")?;
            let core = |r: &Json| Json::Arr(at(r, "checks").items().iter()
                .filter(|c| matches!(at(c, "check_id").str(), Some("execution") | Some("written_geometry"))).cloned().collect());
            if at(&saved, "receipt").is_null() || !contract::same(&core(&receipt), &core(at(&saved, "receipt"))) {
                return Err(Error::store("Completed checks changed original core evidence."));
            }
            lifecycle = "completed";
            path = Some(terminal);
        } else if attempt.directory.join("checks_running.json").exists() {
            let running = attempt.read("checks_running.json", "checks_running")?;
            if !contract::same(need(&running, "candidate_sha256")?, need(at(&saved, "candidate"), "content_sha256")?) {
                return Err(Error::store("Running checks identify another candidate."));
            }
            lifecycle = "running";
        }
        if !receipt.is_null() {
            let rebuilt = contract::make_change_receipt(at(&saved, "candidate"), at(&saved, "policy"), at(&receipt, "checks").items(), Json::Null)?;
            if !contract::same(&rebuilt, &receipt) { return Err(Error::store("Check receipt does not match its pinned candidate and policy.")); }
        }
        Ok(json::obj(vec![
            ("revision_id", revision.into()), ("lifecycle", lifecycle.into()), ("receipt", receipt),
            ("receipt_path", path.map(|p| paths::text(&p)).into()),
        ]))
    }

    /// `complete_checks`. It needs `measure`, and fails before any write without it.
    pub fn complete_checks(&self, revision: &str) -> Result<Json> {
        let mut checked = self.complete_saved_checks(revision)?;
        checked.update(PromotionStore::new(&self.root).complete_automatic(revision)?);
        Ok(checked)
    }

    fn complete_saved_checks(&self, revision: &str) -> Result<Json> {
        let observed = self.read_checks(revision)?;
        if at(&observed, "lifecycle").str() == Some("completed") { return Ok(observed); }
        if self.measure.is_none() { return Err(Error::unported("completing checks needs geometry measurement")); }
        let attempt = self.attempt(revision)?;
        // A lock for each attempt, so that different revisions can evaluate at the same time.
        let _lock = versioning::version_lock(&attempt.directory)?;
        let current = self.read_checks(revision)?;
        if at(&current, "lifecycle").str() == Some("completed") { return Ok(current); }
        let saved = self.read(revision)?;
        let candidate = at(&saved, "candidate");
        if candidate.is_null() {
            return Err(Error::store("The build has not published its core snapshot; wait before completing checks."));
        }
        write_json_once(&attempt.directory.join("checks_running.json"),
            &sealed("checks_running", vec![("candidate_sha256", at(candidate, "content_sha256").clone())])?)?;
        let core = attempt.read("core.json", "attempt_core")?;
        let response = need(&core, "response")?;
        let mut results: Vec<Json> = at(at(&saved, "receipt"), "checks").items().iter()
            .filter(|c| matches!(at(c, "check_id").str(), Some("execution") | Some("written_geometry"))).cloned().collect();
        results.extend(attempt.evaluate(candidate, at(&saved, "policy"), response)?);
        let receipt = contract::make_change_receipt(candidate, at(&saved, "policy"), &results, Json::Null)?;
        write_json_once(&attempt.directory.join("checks_complete.json"), &receipt)?;
        self.read_checks(revision)
    }
}

#[derive(Debug, Clone)]
pub struct Attempt { pub store: ChangeStore, pub revision_id: String, pub directory: PathBuf }

/// `value.get("validation")...get("is_valid", value.get("metrics")...get("is_valid"))`.
fn verdict(response: &Json) -> Json {
    match at(response, "validation").get("is_valid") {
        Some(v) => v.clone(),
        None => at(at(response, "metrics"), "is_valid").clone(),
    }
}

/// The declared output paths of a response, in the order of a Python dict.
fn declare(declared: &mut Vec<(String, String)>, value: &Json, name: &str) {
    match value {
        Json::Str(s) => match declared.iter_mut().find(|(k, _)| k.as_str() == name) {
            Some(slot) => slot.1 = s.clone(),
            None => declared.push((name.to_string(), s.clone())),
        },
        Json::Obj(items) => for (k, v) in items { declare(declared, v, &format!("{}.{}", name, k)); },
        Json::Arr(items) => for (i, v) in items.iter().enumerate() { declare(declared, v, &format!("{}.{}", name, i)); },
        _ => {}
    }
}

impl Attempt {
    fn relative(&self) -> String { paths::relative_to(&self.directory, &self.store.root).unwrap_or_default() }

    fn inside(&self, name: &str) -> Result<PathBuf> { self.store.path(&format!("{}/{}", self.relative(), name)) }

    pub fn read(&self, name: &str, kind: &str) -> Result<Json> { self.load(name, kind, false) }
    pub fn read_shared(&self, name: &str, kind: &str) -> Result<Json> { self.load(name, kind, true) }

    fn load(&self, name: &str, kind: &str, shared: bool) -> Result<Json> {
        let path = self.inside(name)?;
        self.verified(&path, kind, shared)
            .map_err(|e| if e.caught() { Error::store(&format!("Cannot read retained {}: {}", name, e.message)) } else { e })
    }

    fn verified(&self, path: &Path, kind: &str, shared: bool) -> Result<Json> {
        let data = versioning::read_json(path)?;
        if !data.is_obj() { return Err(Error::value("record must be an object")); }
        if shared { return contract::validate(&data, Some(kind)); }
        if at(&data, "kind").str() != Some(kind) || !contract::same(at(&data, "schema_version"), &Json::Int(1))
            || at(&data, "content_sha256").str() != Some(contract::body_digest(&data)?.as_str())
        {
            return Err(Error::value("record integrity check failed"));
        }
        Ok(data)
    }

    pub fn artifact(&self, path: &Path, role: &str, name: &str) -> Result<Json> {
        let data = versioning::read_bytes(path)?;
        let relative = paths::relative_to(path, &self.store.root)
            .ok_or_else(|| Error::value("Retained input points outside its attempt snapshot."))?;
        Ok(json::obj(vec![
            ("name", name.into()), ("role", role.into()), ("path", relative.into()),
            ("sha256", versioning::sha256_hex(&data).into()), ("size_bytes", data.len().into()),
        ]))
    }

    pub fn verify(&self, artifact: &Json) -> Result<PathBuf> {
        let path = self.store.path(&need_str(artifact, "path")?)?;
        if !path.starts_with(&self.directory) { return Err(Error::store("Retained input points outside its attempt snapshot.")); }
        let role = need_str(artifact, "role")?;
        let name = need_str(artifact, "name")?;
        if !contract::same(&self.artifact(&path, &role, &name)?, artifact) {
            return Err(Error::store(&format!("Retained artifact bytes no longer match: {}", paths::text(&path))));
        }
        Ok(path)
    }

    pub fn source_path(&self) -> Result<PathBuf> {
        self.verify(need(&self.read("request.json", "attempt_request")?, "source")?)
    }

    pub fn capture_geometry(&self, path: &Path) -> Result<()> {
        let target = self.inside("geometry/output.step")?;
        write_bytes_once(&target, &versioning::read_bytes(path)?)
    }

    /// Seals the core evidence before the version and the current model are committed.
    pub fn prepare(&self, response: &Json, geometry: Option<&Path>) -> Result<Json> {
        let request = self.read("request.json", "attempt_request")?;
        if self.directory.join("core.json").exists() {
            let saved = self.store.read(&self.revision_id)?;
            if let Some(geometry) = geometry {
                let expected = need(need(need(&saved, "candidate")?, "deliverables")?, "cad")?;
                let kept = match expected.items().first() {
                    Some(first) => at(first, "sha256").str() == Some(versioning::sha256_hex(&versioning::read_bytes(geometry)?).as_str()),
                    None => false,
                };
                if !kept { return Err(Error::store("A prepared geometry snapshot cannot be replaced.")); }
            }
            PromotionStore::new(&self.store.root).ensure_automatic(&self.revision_id)?;
            return self.reference(false);
        }
        let mut inputs = vec![need(&request, "source")?.clone()];
        inputs.extend(at(&request, "check_inputs").items().to_vec());
        for artifact in &inputs { self.verify(artifact)?; }
        let target = self.inside("geometry/output.step")?;
        if let Some(geometry) = geometry { self.capture_geometry(geometry)?; }
        if target.exists() { inputs.push(self.artifact(&target, "geometry", "output.step")?); }
        let model = need(&request, "model")?;
        let profile = model.get("validation_profile").cloned().unwrap_or_else(|| "deliverable".into());
        let declared = at(&request, "check_policy");
        let policy = if declared.truthy() { declared.clone() } else {
            let settings = json::obj(vec![("validation_profile", profile.clone())]);
            let specs = ["execution", "written_geometry"].iter().map(|name| json::obj(vec![
                ("check_id", (*name).into()), ("definition_version", Json::Int(1)), ("settings", settings.clone()),
                ("require_completion", true.into()), ("blocks_on_failure", true.into()),
            ])).collect();
            contract::make_policy("cad", &format!("legacy-core-retention-{}", versioning::py_str(&profile)), 1, specs, None)?
        };
        let source_name = at(&inputs[0], "name").clone();
        let candidate = contract::make_candidate(&self.revision_id, need(&request, "parent_revision_id")?.clone(), inputs, model, &policy,
            need(&request, "label")?.clone(), need(&request, "promotion_mode")?.clone(),
            json::obj(vec![("command", need(&request, "command")?.clone()), ("source_name", source_name)]))?;
        let status = at(response, "status");
        let execution = if matches!(status.str(), Some("success") | Some("invalid_geometry")) { "pass" } else { "fail" };
        let valid = verdict(response);
        let state = if valid.bool() == Some(false) { "fail" } else if !target.exists() || valid.is_null() { "unavailable" } else { "pass" };
        let core_path = paths::relative_to(&self.directory.join("core.json"), &self.store.root).unwrap_or_default();
        let evidence = vec![json::obj(vec![("artifact", core_path.into())])];
        let mut results = vec![
            contract::make_check_result(&candidate, &policy, "execution", execution, status.clone(), evidence.clone(), Vec::new())?,
            contract::make_check_result(&candidate, &policy, "written_geometry", state, valid, evidence, Vec::new())?,
        ];
        if declared.truthy() {
            if at(&request, "defer_checks").truthy() && execution == "pass" && state == "pass" {
                for spec in need(&policy, "checks")?.items() {
                    let id = need_str(spec, "check_id")?;
                    if id.as_str() == "execution" || id.as_str() == "written_geometry" { continue; }
                    results.push(contract::make_check_result(&candidate, &policy, &id, "pending",
                        json::obj(vec![("reason", "Deferred; complete this revision with check-spec --complete.".into())]), Vec::new(),
                        vec![json::obj(vec![("action", "complete_checks".into()), ("revision_id", self.revision_id.as_str().into())])])?);
                }
            } else {
                results.extend(self.evaluate(&candidate, &policy, response)?);
            }
        }
        let receipt = contract::make_change_receipt(&candidate, &policy, &results, Json::Null)?;
        for (name, record) in [("policy.json", &policy), ("candidate.json", &candidate), ("receipt.json", &receipt)] {
            write_json_once(&self.inside(name)?, record)?;
        }
        write_json_once(&self.inside("core.json")?, &sealed("attempt_core", vec![
            ("candidate_sha256", at(&candidate, "content_sha256").clone()), ("receipt_sha256", at(&receipt, "content_sha256").clone()),
            ("policy_sha256", at(&policy, "content_sha256").clone()), ("response", response.clone()),
        ])?)?;
        PromotionStore::new(&self.store.root).ensure_automatic(&self.revision_id)?;
        self.reference(false)
    }

    fn evaluate(&self, candidate: &Json, policy: &Json, response: &Json) -> Result<Vec<Json>> {
        let request = self.read("request.json", "attempt_request")?;
        let mut measurement = None;
        let mut baselines: Vec<(String, Json)> = Vec::new();
        let mut reason = Some("Written geometry is not valid or available.".to_string());
        let measure = self.store.measure.ok_or_else(|| Error::unported("declared checks need geometry measurement"));
        if verdict(response).bool() == Some(true) {
            let measure = measure.clone()?;
            let geometry = need(candidate, "inputs")?.items().iter().find(|a| at(a, "role").str() == Some("geometry"));
            let found = match geometry {
                Some(artifact) => self.verify(artifact).map_err(|e| e.message)
                    .and_then(|path| measure(&path, &checks::probe_boxes(policy))),
                None => Err(String::new()),
            };
            match found {
                Ok(m) => { measurement = Some(m); reason = None; }
                Err(e) => reason = Some(format!("Geometry measurement unavailable: {}", e)),
            }
        }
        for artifact in at(&request, "check_inputs").items() {
            let measure = measure.clone()?;
            let name = need_str(artifact, "name")?;
            // A baseline that can't be measured makes its own check unavailable.
            if let Ok(path) = self.verify(artifact) {
                if let Ok(m) = measure(&path, &[]) {
                    baselines.push((name.strip_prefix("baseline:").unwrap_or(&name).to_string(), m));
                }
            }
        }
        checks::evaluate(candidate, policy, measurement.as_ref(), &baselines, reason.as_ref().map(|s| s.as_str()))
    }

    pub fn finish(&self, response: &Json, restored: Option<(Vec<Json>, Vec<Json>)>) -> Result<Json> {
        if self.directory.join("outcome.json").exists() {
            let saved = self.store.read(&self.revision_id)?;
            if !contract::same(at(at(&saved, "outcome"), "response"), &safe(response)) {
                return Err(Error::store("A completed outcome cannot be replaced with another response."));
            }
            return self.reference(false);
        }
        self.prepare(response, None)?;
        let core = self.read("core.json", "attempt_core")?;
        let (artifacts, unavailable) = match restored {
            None => self.capture_artifacts(response)?,
            Some((artifacts, unavailable)) => {
                for artifact in &artifacts { self.verify(artifact)?; }
                (artifacts, unavailable)
            }
        };
        write_json_once(&self.inside("outcome.json")?, &sealed("attempt_outcome", vec![
            ("core_sha256", at(&core, "content_sha256").clone()), ("response", response.clone()),
            ("artifacts", Json::Arr(artifacts)), ("unavailable_artifacts", Json::Arr(unavailable)),
        ])?)?;
        self.reference(false)
    }

    /// Copies the declared derived outputs, not arbitrary files.
    fn capture_artifacts(&self, response: &Json) -> Result<(Vec<Json>, Vec<Json>)> {
        let mut declared: Vec<(String, String)> = Vec::new();
        let outputs = at(response, "outputs");
        for (name, value) in outputs.entries() {
            if !matches!(name.as_str(), "step" | "source" | "script") { declare(&mut declared, value, &format!("outputs.{}", name)); }
        }
        for name in ["preview", "viewer", "viewer_glb", "renders"] { declare(&mut declared, at(response, name), name); }
        for group in ["parts", "groups"] {
            for (i, item) in at(response, group).items().iter().enumerate() {
                if item.is_obj() { declare(&mut declared, at(item, "preview"), &format!("{}.{}.preview", group, i)); }
            }
        }
        let comparison = at(response, "diff");
        if comparison.is_obj() {
            for name in ["side_by_side", "overlay", "volume_glb", "volume_png"] { declare(&mut declared, at(comparison, name), &format!("diff.{}", name)); }
        }
        let mut artifacts = Vec::new();
        let mut unavailable = Vec::new();
        let sheet = at(response, "inspection_image");
        if sheet.is_obj() { declare(&mut declared, at(sheet, "metadata"), "inspection_image.metadata"); }
        if let Some(bundle) = at(outputs, "inspection_bundle").str() {
            let catalogue = self.store.path(bundle).and_then(|p| versioning::read_json(&p)).and_then(|catalogue| {
                for (i, row) in need(&catalogue, "media")?.items().iter().enumerate() {
                    let png = need_str(row, "png")?;
                    declare(&mut declared, &Json::from(png.as_str()), &format!("inspection.media.{}.png", i));
                    let stem = &png[..png.len() - suffix(&png).len()];
                    declare(&mut declared, &Json::from(format!("{}.json", stem)), &format!("inspection.media.{}.metadata", i));
                }
                Ok(())
            });
            if let Err(e) = catalogue {
                unavailable.push(json::obj(vec![("name", "inspection.media".into()), ("path", bundle.into()), ("reason", e.message.into())]));
            }
        }
        for (name, value) in &declared {
            let copied = self.store.path(value).and_then(|source| {
                if !source.is_file() { return Err(Error::store("Declared output is unavailable.")); }
                let token = versioning::sha256_hex(value.as_bytes());
                let target = self.inside(&format!("artifacts/{}{}", &token[..20], suffix(&paths::text(&source))))?;
                write_bytes_once(&target, &versioning::read_bytes(&source)?)?;
                self.artifact(&target, "input", name)
            });
            match copied {
                Ok(a) => artifacts.push(a),
                Err(e) => if matches!(e.kind, Kind::Os | Kind::Store) {
                    unavailable.push(json::obj(vec![("name", name.as_str().into()), ("path", value.as_str().into()), ("reason", e.message.into())]));
                } else {
                    return Err(e);
                },
            }
        }
        Ok((artifacts, unavailable))
    }

    /// Describes an attempt. `original` pins the checks to the core receipt.
    pub fn reference(&self, original: bool) -> Result<Json> {
        let saved = self.store.read(&self.revision_id)?;
        let request = need(&saved, "request")?;
        let candidate = at(&saved, "candidate");
        let geometry = at(at(candidate, "deliverables"), "cad").items().first();
        let inside = |name: &str, present: &Json| -> Json {
            if present.truthy() { paths::text(&self.directory.join(name)).into() } else { Json::Null }
        };
        let mut reference = json::obj(vec![
            ("revision_id", self.revision_id.as_str().into()), ("parent_revision_id", need(request, "parent_revision_id")?.clone()),
            ("selection_generation", need(request, "selection_generation")?.clone()), ("status", at(&saved, "status").clone()),
            ("request", paths::text(&self.directory.join("request.json")).into()), ("source", paths::text(&self.source_path()?).into()),
            ("geometry", match geometry { Some(g) => paths::text(&self.store.root.join(need_str(g, "path")?)).into(), None => Json::Null }),
            ("candidate", inside("candidate.json", candidate)), ("receipt", inside("receipt.json", at(&saved, "receipt"))),
            ("diagnostics", inside("outcome.json", at(&saved, "outcome"))),
        ]);
        let receipt = at(&saved, "receipt");
        if (at(request, "check_policy").truthy() || at(request, "promotion_mode").str() == Some("staged")) && receipt.truthy() {
            let checked = if original {
                let pending = at(receipt, "checks").items().iter().any(|r| at(r, "state").str() == Some("pending"));
                json::obj(vec![("receipt", receipt.clone()), ("receipt_path", at(&reference, "receipt").clone()),
                    ("lifecycle", (if pending { "pending" } else { "completed" }).into())])
            } else {
                self.store.read_checks(&self.revision_id)?
            };
            let receipt = at(&checked, "receipt");
            reference.set("validation_checks", json::obj(vec![
                ("lifecycle", at(&checked, "lifecycle").clone()), ("receipt", at(&checked, "receipt_path").clone()),
                ("validation_state", at(receipt, "validation_state").clone()), ("promotion_ready", at(receipt, "promotion_ready").clone()),
                ("checks", at(receipt, "checks").clone()), ("blockers", at(receipt, "blockers").clone()), ("warnings", at(receipt, "warnings").clone()),
            ]));
        }
        Ok(reference)
    }
}
