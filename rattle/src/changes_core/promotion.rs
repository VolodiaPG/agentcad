//! Durable promotion decisions, committed with the accepted version (change_promotion.py), and `commit_version`
//! of versioning.py, which goes through them.
use crate::store::{sealed, suffix, write_bytes_once, ChangeStore};
use crate::{contract, experimental, intent};
use base::json::{self, Json};
use base::paths;
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Reservation, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn request_hash(request_key: &str) -> Result<String> {
    if request_key.trim().is_empty() || request_key.chars().count() > 200 {
        return Err(Error::store("Use a nonempty promotion request key of at most 200 characters."));
    }
    Ok(versioning::sha256_hex(request_key.as_bytes()))
}

/// The version that the `current` label of a manifest selects.
pub fn legacy_current(manifest: &Json) -> Json {
    let label = at(manifest, "current");
    let entry = at(manifest, "versions").items().iter().rev()
        .find(|v| contract::same(at(v, "label"), label) && at(v, "status").str() == Some("success"));
    json::obj(vec![("current", label.clone()), ("version", entry.cloned().unwrap_or(Json::Null))])
}

/// The accepted retained revision of a target, or Json::Null.
pub fn current_target(manifest: &Json, state: &Json, target: &str) -> Json {
    let found = at(at(state, "targets"), target);
    if target == "cad" && found.truthy() && !contract::same(at(found, "version"), at(&legacy_current(manifest), "version")) {
        // A legacy writer selected another model, which has no known retained ID.
        return Json::Null;
    }
    found.clone()
}

pub fn refused(receipt: &Json) -> Error {
    let mut error = Error::project("promotion_refused", "The candidate was retained but not accepted; inspect the promotion receipt.",
        "Inspect the working selection and accepted revision, then rerun the current script or import to create a successor.");
    error.data = Some(receipt.clone());
    error
}

/// `PromotionRefused.payload(command)`.
pub fn refused_payload(command: &str, error: &Error) -> Json {
    json::obj(vec![
        ("command", command.into()), ("status", "not_promoted".into()), ("message", error.message.as_str().into()),
        ("promotion", error.data.clone().unwrap_or(Json::Null)), ("current_advanced", false.into()),
        ("outputs", json::obj(vec![("step", Json::Null)])), ("suggestion", error.suggestion.as_str().into()),
        ("more_at", "agentcad docs check-spec".into()),
    ])
}

/// `_response_fields(operation)`.
pub fn fields_of(operation: &Json) -> Json {
    let result = at(operation, "result");
    let before = at(at(operation, "legacy_before"), "version").clone();
    let after = if at(result, "kind").str() == Some("promotion_receipt") { at(operation, "accepted_version").clone() } else { before.clone() };
    json::obj(vec![
        ("promotion", result.clone()), ("current_advanced", (at(result, "outcome").str() == Some("promoted")).into()),
        ("accepted_version_before", before), ("accepted_version_after", after),
    ])
}

fn automatic_pending(request: &Json) -> Result<Json> {
    contract::make_operation_status(request, "pending", vec![json::obj(vec![
        ("kind", "declared_checks".into()), ("revision_id", need(need(request, "candidate")?, "revision_id")?.clone()),
        ("action", "complete_checks".into()),
    ])])
}

fn reconcile(reason: &str, generation: Json, before: &Json, candidate: Json, policy: Json, revision: &str, message: &str) -> Json {
    json::obj(vec![
        ("reason", reason.into()),
        ("observed", json::obj(vec![("candidate", candidate), ("policy", policy), ("selection_generation", generation), ("promoted_revision_id", before.clone())])),
        ("actions", Json::Arr(vec![json::obj(vec![("action", "reconcile".into()), ("revision_id", revision.into()), ("message", message.into())])])),
    ])
}

/// What `_materialize` returns.
struct Materialized { reservation: Reservation, meta: Json, entry: Json }

#[derive(Debug, Clone)]
pub struct PromotionStore { pub changes: ChangeStore, pub root: PathBuf }

impl PromotionStore {
    pub fn new(build_root: &Path) -> PromotionStore {
        let changes = ChangeStore::new(build_root);
        let root = changes.root.clone();
        PromotionStore { changes, root }
    }

    pub fn manifest(&self) -> Result<Json> {
        let path = self.changes.path("agentcad.json")?;
        let found = versioning::read_json(&path).and_then(|manifest| {
            if !manifest.is_obj() || !matches!(manifest.get("versions"), Some(Json::Arr(_))) {
                return Err(Error::value("project history must contain versions"));
            }
            Ok(manifest)
        });
        found.map_err(|e| Error::store(&format!("Cannot read promotion history: {}", e.message)))
    }

    /// The verified promotion state of a manifest.
    pub fn state(&self, manifest: &Json) -> Result<Json> {
        let state = match manifest.get("promotion_state") {
            Some(s) => s,
            None => return sealed("promotion_state", vec![
                ("project_id", format!("p_{}", versioning::uuid4_hex()?).into()),
                ("targets", Json::Obj(Vec::new())), ("operations", Json::Obj(Vec::new())),
            ]),
        };
        verified_state(state).map_err(|e| if e.caught() { Error::store(&format!("Cannot read promotion state: {}", e.message)) } else { e })
    }

    fn write(&self, manifest: &mut Json, state: &Json) -> Result<()> {
        manifest.set("promotion_state", sealed("promotion_state", vec![
            ("project_id", need(state, "project_id")?.clone()), ("targets", need(state, "targets")?.clone()),
            ("operations", need(state, "operations")?.clone()),
        ])?);
        versioning::atomic_write_json(&self.root.join("agentcad.json"), manifest)
    }

    pub fn find(&self, request_key: &str) -> Result<Option<Json>> {
        let state = self.state(&self.manifest()?)?;
        Ok(at(&state, "operations").get(&request_hash(request_key)?).cloned())
    }

    pub fn read(&self, request_key: &str) -> Result<Json> {
        self.find(request_key)?.ok_or_else(|| Error::store("Unknown promotion request key; use the original build directory."))
    }

    pub fn accepted(&self, target: &str) -> Result<Json> {
        let manifest = self.manifest()?;
        Ok(current_target(&manifest, &self.state(&manifest)?, target))
    }

    /// The original decision of a key, or an empty object.
    pub fn response_fields(&self, request_key: &str) -> Result<Json> {
        Ok(match self.find(request_key)? { Some(op) => fields_of(&op), None => Json::Obj(Vec::new()) })
    }

    /// Pins the predecessor before CAD execution, under the version lock.
    pub fn automatic_seed(&self, revision: &str) -> Result<Json> {
        let mut manifest = self.manifest()?;
        let state = self.state(&manifest)?;
        if manifest.get("promotion_state").is_none() { self.write(&mut manifest, &state)?; }
        let accepted = current_target(&manifest, &state, "cad");
        Ok(json::obj(vec![
            ("request_key", format!("auto:{}", revision).into()), ("project_id", need(&state, "project_id")?.clone()),
            ("expected_promoted_revision_id", at(&accepted, "revision_id").clone()), ("legacy_before", legacy_current(&manifest)),
        ]))
    }

    /// Enrolls a deferred attempt again if execution stopped just after its core was sealed.
    pub fn ensure_automatic(&self, revision: &str) -> Result<()> {
        if !at(&self.changes.attempt(revision)?.read("request.json", "attempt_request")?, "automatic_promotion").truthy() { return Ok(()); }
        let saved = self.changes.read(revision)?;
        let pending = at(at(&saved, "receipt"), "blockers").items().iter().any(|r| at(r, "reason").str() == Some("required_check_pending"));
        if at(at(&saved, "request"), "automatic_promotion").truthy() && pending {
            self.begin(revision, &format!("auto:{}", revision), "cad", true)?;
        }
        Ok(())
    }

    /// The live operation, apart from the immutable execution result.
    pub fn automatic_fields(&self, revision: &str, original: bool) -> Result<Json> {
        let key = format!("auto:{}", revision);
        let manifest = self.manifest()?;
        let state = self.state(&manifest)?;
        let mut operation = match at(&state, "operations").get(&request_hash(&key)?) {
            Some(op) => op.clone(),
            None => return Ok(Json::Obj(Vec::new())),
        };
        if !at(&operation, "automatic_intent").truthy() { return Ok(Json::Obj(Vec::new())); }
        if original {
            let pending = automatic_pending(need(&operation, "request")?)?;
            operation.set("result", pending);
        }
        let accepted = if at(at(&operation, "result"), "outcome").str() == Some("promoted") { at(&operation, "accepted_version").clone() } else { Json::Null };
        let now = current_target(&manifest, &state, "cad");
        let mut out = fields_of(&operation);
        out.set("current_advanced", false.into());
        out.set("request_key", key.into());
        out.set("accepted_revision_now", at(&now, "revision_id").clone());
        out.set("accepted_version_now", at(&legacy_current(&manifest), "version").clone());
        out.set("working_revision_now", self.changes.working_revision_id()?);
        let outputs = if accepted.truthy() {
            let plan = at(&operation, "materialization");
            if plan.truthy() { at(at(plan, "meta"), "outputs").clone() }
            else { json::obj(vec![("step", format!("{}output.step", need_str(&accepted, "path")?).into())]) }
        } else {
            json::obj(vec![("step", Json::Null)])
        };
        out.set("outputs", outputs);
        Ok(out)
    }

    pub fn complete_automatic(&self, revision: &str) -> Result<Json> {
        self.ensure_automatic(revision)?;
        let key = format!("auto:{}", revision);
        let automatic = self.find(&key)?.map(|op| at(&op, "automatic_intent").truthy()).unwrap_or(false);
        if !automatic { return Ok(Json::Obj(Vec::new())); }
        let (promotion, replayed) = self.promote(revision, &key, "cad")?;
        let mut out = self.automatic_fields(revision, false)?;
        out.set("current_advanced", (!replayed && at(&promotion, "outcome").str() == Some("promoted")).into());
        out.set("replayed", replayed.into());
        Ok(out)
    }

    fn cancel_in(&self, manifest: &Json, state: &mut Json) -> Result<bool> {
        let selection = self.changes.state()?;
        let mut changed = false;
        let keys: Vec<String> = need(state, "operations")?.entries().iter().map(|(k, _)| k.clone()).collect();
        for key in keys {
            let operation = at(at(state, "operations"), &key).clone();
            let request = need(&operation, "request")?;
            let revision = need_str(need(request, "candidate")?, "revision_id")?;
            if !at(&operation, "automatic_intent").truthy() || need(need(&operation, "result")?, "kind")?.str() == Some("promotion_receipt") { continue; }
            if need(&selection, "revision_id")?.str() == Some(revision.as_str())
                && contract::same(need(&selection, "selection_generation")?, need(request, "selection_generation")?) { continue; }
            // Cancellation retires the intent. It verifies the records without opening obsolete source or geometry.
            let attempt = self.changes.attempt(&revision)?;
            let candidate = attempt.read_shared("candidate.json", "candidate")?;
            let policy = attempt.read_shared("policy.json", "target_policy")?;
            let name = if attempt.directory.join("checks_complete.json").exists() { "checks_complete.json" } else { "receipt.json" };
            let recorded = attempt.read_shared(name, "change_receipt")?;
            let rebuilt = contract::make_change_receipt(&candidate, &policy, at(&recorded, "checks").items(), Json::Null)?;
            if !contract::same(&rebuilt, &recorded) {
                return Err(Error::store("Cancellation evidence does not match its pinned candidate and policy."));
            }
            let before = at(&current_target(manifest, state, &need_str(request, "target_id")?), "revision_id").clone();
            let checked = contract::make_change_receipt(&candidate, &policy, at(&recorded, "checks").items(), before.clone())?;
            let diagnostic = reconcile("selection_changed", need(&selection, "selection_generation")?.clone(), &before, Json::Null, Json::Null, &revision,
                "Automatic acceptance was cancelled by a newer selection. Inspect the revisions and use a new promotion key for a deliberate attempt.");
            let result = contract::make_promotion_receipt(request, &checked, "not_promoted", before, vec![diagnostic])?;
            let mut operation = operation.clone();
            operation.set("result", result);
            operation.set("accepted_version", at(&legacy_current(manifest), "version").clone());
            put(state, &key, operation);
            changed = true;
        }
        Ok(changed)
    }

    /// For writers of the selection, which hold the version lock.
    pub fn cancel_superseded(&self) -> Result<()> {
        let mut manifest = self.manifest()?;
        let mut state = self.state(&manifest)?;
        if self.cancel_in(&manifest, &mut state)? { self.write(&mut manifest, &state)?; }
        Ok(())
    }

    /// Persists a request under its key before the acceptance starts.
    pub fn begin(&self, revision: &str, request_key: &str, target: &str, automatic: bool) -> Result<Json> {
        let key = request_hash(request_key)?;
        self.changes.path(".agentcad")?;
        let _lock = versioning::version_lock(&self.root)?;
        let mut manifest = self.manifest()?;
        let mut state = self.state(&manifest)?;
        let saved = self.changes.read(revision)?;
        let candidate = at(&saved, "candidate");
        let policy = at(&saved, "policy");
        if candidate.is_null() { return Err(Error::store("Wait for the retained core snapshot before requesting promotion.")); }
        if target != "cad" || need(policy, "target_id")?.str() != Some(target) {
            return Err(Error::store("This adapter can promote only a candidate's pinned CAD target."));
        }
        let project_id = need_str(&state, "project_id")?;
        if let Some(existing) = at(&state, "operations").get(&key) {
            let original = need(existing, "request")?;
            let retry = contract::make_promotion_request(candidate, policy, &project_id, request_key,
                need(original, "selection_generation")?.clone(), need(original, "expected_promoted_revision_id")?.clone())?;
            contract::validate_replay(original, &retry)?;
            return Ok(original.clone());
        }
        let accepted = current_target(&manifest, &state, target);
        let request_record = need(&saved, "request")?;
        let seed = if automatic { at(request_record, "automatic_promotion").clone() } else { Json::Null };
        if automatic && (!seed.truthy() || need(&seed, "project_id")?.str() != Some(project_id.as_str())
            || need(&seed, "request_key")?.str() != Some(request_key) || need(candidate, "promotion_mode")?.str() != Some("automatic"))
        {
            return Err(Error::store("Automatic intent must match its original normal-run request."));
        }
        let expected = if seed.truthy() { need(&seed, "expected_promoted_revision_id")?.clone() } else { at(&accepted, "revision_id").clone() };
        let request = contract::make_promotion_request(candidate, policy, &project_id, request_key,
            need(request_record, "selection_generation")?.clone(), expected)?;
        let result = if automatic { automatic_pending(&request)? } else { contract::make_operation_status(&request, "pending", Vec::new())? };
        let before = if seed.truthy() { need(&seed, "legacy_before")?.clone() } else { legacy_current(&manifest) };
        let mut operation = json::obj(vec![("request", request.clone()), ("result", result), ("legacy_before", before), ("accepted_version", Json::Null)]);
        if automatic { operation.set("automatic_intent", true.into()); }
        put(&mut state, &key, operation);
        self.cancel_in(&manifest, &mut state)?;
        self.write(&mut manifest, &state)?;
        Ok(request)
    }

    /// Checks the pinned evidence and selection again, then accepts or refuses in one write. `prepared` is the
    /// version that the caller reserved. Without it the candidate is copied into a new version.
    pub fn commit(&self, request_key: &str, prepared: Option<(&Reservation, &mut Json, &Json)>) -> Result<Json> {
        let key = request_hash(request_key)?;
        let _lock = versioning::version_lock(&self.root)?;
        let mut manifest = self.manifest()?;
        let mut state = self.state(&manifest)?;
        let mut operation = match at(&state, "operations").get(&key) {
            Some(op) => op.clone(),
            None => return Err(Error::store("Persist the promotion request before attempting acceptance.")),
        };
        let request = need(&operation, "request")?.clone();
        if need(need(&operation, "result")?, "kind")?.str() == Some("promotion_receipt") { return Ok(at(&operation, "result").clone()); }
        let revision = need_str(need(&request, "candidate")?, "revision_id")?;
        let target = need_str(&request, "target_id")?;
        let saved = self.changes.read(&revision)?;
        let candidate = at(&saved, "candidate");
        let policy = at(&saved, "policy");
        let retry = contract::make_promotion_request(candidate, policy, &need_str(&state, "project_id")?, request_key,
            need(&request, "selection_generation")?.clone(), need(&request, "expected_promoted_revision_id")?.clone())?;
        contract::validate_replay(&request, &retry)?;
        let before = at(&current_target(&manifest, &state, &target), "revision_id").clone();
        let evidence = self.changes.read_checks(&revision)?;
        let checked = contract::make_change_receipt(candidate, policy, need(need(&evidence, "receipt")?, "checks")?.items(), before.clone())?;
        let selection = self.changes.state()?;
        let mut reasons: Vec<&str> = Vec::new();
        if need(&selection, "revision_id")?.str() != Some(revision.as_str())
            || !contract::same(need(&selection, "selection_generation")?, need(&request, "selection_generation")?) { reasons.push("selection_changed"); }
        if !contract::same(&before, need(&request, "expected_promoted_revision_id")?)
            || !contract::same(&legacy_current(&manifest), need(&operation, "legacy_before")?) { reasons.push("accepted_target_changed"); }
        let mut diagnostics = Vec::new();
        if !reasons.is_empty() {
            let observed = match at(&selection, "revision_id").str() { Some(r) => self.changes.read(r)?, None => Json::Null };
            let receipt = at(&observed, "receipt");
            for reason in &reasons {
                diagnostics.push(reconcile(reason, at(&selection, "selection_generation").clone(), &before,
                    at(receipt, "candidate").clone(), at(receipt, "policy").clone(), &revision,
                    "Inspect the working and accepted revisions; use a new request key after reconciliation."));
            }
        }
        let promote = at(&checked, "promotion_ready").truthy() && reasons.is_empty();
        let blockers = at(&checked, "blockers").items();
        // Pending is a state of the operation, not a final refusal.
        if at(&operation, "automatic_intent").truthy() && reasons.is_empty() && !blockers.is_empty()
            && blockers.iter().all(|b| at(b, "reason").str() == Some("required_check_pending"))
        {
            return Ok(at(&operation, "result").clone());
        }
        let after = if promote { revision.as_str().into() } else { before.clone() };
        let result = contract::make_promotion_receipt(&request, &checked, if promote { "promoted" } else { "not_promoted" }, after, diagnostics)?;
        let mut own = None;
        if promote {
            let (reservation, mut meta, entry, keep) = match prepared {
                Some((reservation, meta, entry)) => (reservation.clone(), meta.clone(), entry.clone(), Some(meta)),
                None => {
                    let made = self.materialize(&mut manifest, &mut state, &key, &mut operation, &saved)?;
                    (made.reservation, made.meta, made.entry, None)
                }
            };
            self.verify_materialized(&reservation, &meta, &entry, &saved)?;
            versioning::merge_version_entry(&mut manifest, &reservation, &entry, true)?;
            // The metadata is not the authority. A stop before the manifest is replaced leaves an orphan version.
            meta.set("promotion_request_key", request_key.into());
            versioning::atomic_write_json(&reservation.path.join("meta.json"), &meta)?;
            let mut targets = need(&state, "targets")?.clone();
            targets.set(&target, json::obj(vec![
                ("revision_id", revision.as_str().into()), ("candidate", at(&request, "candidate").clone()),
                ("policy", at(&request, "policy").clone()), ("version", entry.clone()),
            ]));
            state.set("targets", targets);
            if let Some(slot) = keep { *slot = meta; own = Some(slot); }
        }
        operation.set("result", result.clone());
        operation.set("accepted_version", at(&legacy_current(&manifest), "version").clone());
        put(&mut state, &key, operation);
        self.write(&mut manifest, &state)?;
        if let Some(slot) = own { slot.set("promotion", result.clone()); }
        Ok(result)
    }

    /// Accepts the retained bytes and resumes the same reservation after an interruption. Returns the receipt
    /// and whether it is a replay.
    pub fn promote(&self, revision: &str, request_key: &str, target: &str) -> Result<(Json, bool)> {
        let key = request_hash(request_key)?;
        let path = self.changes.path(&format!(".agentcad/promotions/{}.lock", key))?;
        versioning::make_parent(&path)?;
        let _lock = versioning::file_lock(&path, 10_000, 10)?
            .ok_or_else(|| Error::value(&format!("Timed out waiting for version lock at {}", paths::text(&path))))?;
        if let Some(known) = self.find(request_key)? {
            let request = need(&known, "request")?;
            if need(need(request, "candidate")?, "revision_id")?.str() != Some(revision) || need(request, "target_id")?.str() != Some(target) {
                return Err(Error::project("promotion_request_conflict", "This key already identifies a different revision or target.",
                    "Use the original revision/target to replay, or a new key for another promotion."));
            }
            if need(need(&known, "result")?, "kind")?.str() == Some("promotion_receipt") { return Ok((at(&known, "result").clone(), true)); }
        }
        self.begin(revision, request_key, target, false)?;
        Ok((self.commit(request_key, None)?, false))
    }

    /// Persists a reservation before bytes are copied. It never runs source CAD.
    fn materialize(&self, manifest: &mut Json, state: &mut Json, key: &str, operation: &mut Json, saved: &Json) -> Result<Materialized> {
        let request = need(saved, "request")?;
        let attempt = self.changes.attempt(&need_str(request, "revision_id")?)?;
        let from_run = need(request, "command")?.str() == Some("run");
        let mut plan = at(operation, "materialization").clone();
        if plan.is_null() {
            let reservation = versioning::reserve_unlocked(&self.root, manifest, &need_str(request, "label")?, "")?;
            let prefix = format!("{}/", reservation.dir_name);
            let source_name = if from_run { "script.py".to_string() } else { format!("source{}", suffix(&paths::text(&attempt.source_path()?))) };
            let core_record = attempt.read("core.json", "attempt_core")?;
            let mut core = need(&core_record, "response")?.clone();
            intent::project_intent(&mut core, &attempt.directory.join("geometry/output.step"))?;
            let script = source_name.as_str() == "script.py";
            let model = need(request, "model")?;
            let profile = model.get("validation_profile").cloned().unwrap_or_else(|| "deliverable".into());
            let mut outputs = json::obj(vec![("step", format!("{}output.step", prefix).into())]);
            outputs.set(if script { "script" } else { "source" }, format!("{}{}", prefix, source_name).into());
            let mut meta = json::obj(vec![
                ("command", "promote".into()), ("status", "success".into()), ("version", reservation.number.into()),
                ("label", reservation.label.as_str().into()), ("source", (if script { "script" } else { "import" }).into()),
                ("runtime", at(model, "runtime").clone()), ("tool_version", data::version().into()),
                ("created", base::clock::utc_iso().into()), ("core", json::obj(vec![("status", "success".into())])),
                ("change", json::obj(vec![("revision_id", attempt.revision_id.as_str().into())])),
                ("metrics", at(&core, "metrics").clone()), ("validation", at(&core, "validation").clone()),
                ("validation_profile", profile), ("outputs", outputs),
                ("promotion_request_key", need(need(operation, "request")?, "request_key")?.clone()),
            ]);
            for field in ["parts", "groups", "params", "delivery_readiness", "geometry_readiness", "intent_validation"] {
                if let Some(value) = core.get(field) { meta.set(field, value.clone()); }
            }
            let readiness = at(&meta, "delivery_readiness");
            if readiness.get("ready").and_then(|r| r.bool()) == Some(false) {
                let found = at(&meta, "intent_validation");
                let message = if found.truthy() && need(found, "status")?.str() != Some("pass") { intent::intent_message(found) }
                    else { intent::readiness_message(readiness) };
                meta.set("message", message.into());
            }
            let entry = json::obj(vec![
                ("version", reservation.number.into()), ("label", reservation.label.as_str().into()), ("status", "success".into()),
                ("source", at(&meta, "source").clone()), ("path", prefix.into()),
            ]);
            plan = json::obj(vec![
                ("number", reservation.number.into()), ("label", reservation.label.as_str().into()),
                ("dir_name", reservation.dir_name.as_str().into()), ("meta", meta), ("entry", entry),
            ]);
            operation.set("materialization", plan.clone());
            // An interrupted request resumes this directory. It does not reserve a second one.
            put(state, key, operation.clone());
            self.write(manifest, state)?;
        }
        let dir_name = need_str(&plan, "dir_name")?;
        let path = self.changes.path(&dir_name)?;
        if path.parent() != Some(self.root.as_path()) || !path.is_dir() {
            return Err(Error::store("The promotion's reserved directory is missing or invalid; restore it before retrying this key."));
        }
        let number = need(&plan, "number")?.int().ok_or_else(|| Error::value("number"))?;
        let reservation = Reservation { number, label: need_str(&plan, "label")?, dir_name: dir_name.clone(), path: path.clone() };
        let meta = need(&plan, "meta")?.clone();
        let entry = need(&plan, "entry")?.clone();
        // Mark the files as unaccepted before output.step is visible to `recover`.
        let mut pending = meta.clone();
        pending.set("status", "pending_promotion".into());
        pending.set("current_advanced", false.into());
        versioning::atomic_write_json(&path.join("meta.json"), &pending)?;
        let source = attempt.source_path()?;
        let source_name = if from_run { "script.py".to_string() } else { format!("source{}", suffix(&paths::text(&source))) };
        write_bytes_once(&self.changes.path(&format!("{}/{}", dir_name, source_name))?, &versioning::read_bytes(&source)?)?;
        let cad = need(need(need(saved, "candidate")?, "deliverables")?, "cad")?.items();
        if cad.len() != 1 { return Err(Error::value("expected exactly one deliverable")); }
        write_bytes_once(&self.changes.path(&format!("{}/output.step", dir_name))?, &versioning::read_bytes(&attempt.verify(&cad[0])?)?)?;
        Ok(Materialized { reservation, meta, entry })
    }

    fn verify_materialized(&self, reservation: &Reservation, meta: &Json, entry: &Json, saved: &Json) -> Result<()> {
        let parent = reservation.path.parent().map(|p| paths::resolve(p));
        let name = reservation.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let request = need(saved, "request")?;
        let revision = need_str(request, "revision_id")?;
        let step = format!("{}/output.step", reservation.dir_name);
        if parent != Some(self.root.clone()) || name != reservation.dir_name
            || !contract::same(at(entry, "version"), &Json::Int(reservation.number))
            || at(entry, "label").str() != Some(reservation.label.as_str())
            || at(entry, "path").str() != Some(format!("{}/", reservation.dir_name).as_str())
            || at(entry, "status").str() != Some("success") || at(meta, "status").str() != Some("success")
            || !contract::same(at(meta, "version"), &Json::Int(reservation.number))
            || at(meta, "label").str() != Some(reservation.label.as_str())
            || at(at(meta, "outputs"), "step").str() != Some(step.as_str())
            || at(at(meta, "change"), "revision_id").str() != Some(revision.as_str())
        {
            return Err(Error::store("Accepted version must match the reserved retained candidate."));
        }
        let attempt = self.changes.attempt(&revision)?;
        for artifact in need(need(need(saved, "candidate")?, "deliverables")?, "cad")?.items() {
            let expected = versioning::read_bytes(&attempt.verify(artifact)?)?;
            if versioning::read_bytes(&self.changes.path(&step)?)? != expected {
                return Err(Error::store("Delivered STEP bytes differ from the checked snapshot."));
            }
        }
        let source = attempt.source_path()?;
        let source_name = if need(request, "command")?.str() == Some("run") { "script.py".to_string() } else { format!("source{}", suffix(&paths::text(&source))) };
        let delivered = self.changes.path(&format!("{}/{}", reservation.dir_name, source_name))?;
        if versioning::read_bytes(&delivered)? != versioning::read_bytes(&source)? {
            return Err(Error::store("Delivered source differs from the retained source snapshot."));
        }
        Ok(())
    }
}

/// `state["operations"][key] = operation`.
fn put(state: &mut Json, key: &str, operation: Json) {
    if let Some(operations) = state.get_mut("operations") { operations.set(key, operation); }
}

fn verified_state(state: &Json) -> Result<Json> {
    let names = ["schema_version", "kind", "content_sha256", "project_id", "targets", "operations"];
    let good = state.is_obj() && state.entries().len() == names.len() && names.iter().all(|n| state.get(n).is_some())
        && contract::same(at(state, "schema_version"), &Json::Int(1)) && at(state, "kind").str() == Some("promotion_state")
        && at(state, "content_sha256").str() == Some(contract::body_digest(state)?.as_str())
        && at(state, "project_id").str().is_some() && at(state, "targets").is_obj() && at(state, "operations").is_obj();
    if !good { return Err(Error::value("promotion state integrity check failed")); }
    for (key, operation) in at(state, "operations").entries() {
        let request = need(operation, "request")?;
        let result = need(operation, "result")?;
        contract::check(request, Some("promotion_request"))?;
        contract::check(result, None)?;
        let bound = ["candidate", "policy", "target_id", "project_id", "request_key", "promotion_mode"];
        if key.as_str() != request_hash(&need_str(request, "request_key")?)?.as_str()
            || !contract::same_at(request, state, "project_id")
            || !matches!(at(result, "kind").str(), Some("operation_status") | Some("promotion_receipt"))
            || !contract::same(at(result, "request_sha256"), at(request, "content_sha256"))
            || bound.iter().any(|f| !contract::same_at(result, request, f))
        {
            return Err(Error::value("operation is not bound to its original request"));
        }
    }
    Ok(state.clone())
}

/// `commit_version`: writes the metadata, then merges the reservation into the manifest. `experimental` is the
/// per-call opt-in. A run that carries a request tag adds it to `meta` and `entry` first (`requests::mark_core`).
pub fn commit_version(reservation: &Reservation, meta: &mut Json, entry: &Json, advance_current: bool, experimental: bool) -> Result<Json> {
    let project_dir = match reservation.path.parent() { Some(p) => p.to_path_buf(), None => PathBuf::from(".") };
    let manifest_path = project_dir.join("agentcad.json");
    let revision = at(at(meta, "change"), "revision_id").clone();
    if advance_current && revision.truthy() {
        let revision = versioning::py_str(&revision);
        let promotions = PromotionStore::new(&project_dir);
        let key = format!("auto:{}", revision);
        promotions.begin(&revision, &key, "cad", false)?;
        let result = promotions.commit(&key, Some((reservation, meta, entry)))?;
        if at(&result, "outcome").str() != Some("promoted") { return Err(refused(&result)); }
        return promotions.manifest();
    }
    let _lock = versioning::version_lock(&project_dir)?;
    if advance_current { experimental::guard_history(&project_dir, experimental)?; }
    let mut manifest = versioning::read_json(&manifest_path)?;
    versioning::merge_version_entry(&mut manifest, reservation, entry, advance_current)?;
    versioning::atomic_write_json(&reservation.path.join("meta.json"), meta)?;
    versioning::atomic_write_json(&manifest_path, &manifest)?;
    Ok(manifest)
}
