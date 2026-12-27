//! Read-only history and comparisons of retained changes (change_history.py).
use crate::promotion::{current_target, fields_of, legacy_current, PromotionStore};
use crate::store::ChangeStore;
use crate::{checks, contract};
use base::json::{self, Json};
use base::paths;
use std::path::Path;
use versioning::{need, need_str, py_str, Error, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

pub fn history_error(reason: &str, message: &str) -> Error {
    Error::project(reason, message, "Use changes list to find a retained revision ID in the same build directory; see agentcad docs changes.")
}

fn policy_ref(policy: &Json) -> Json {
    if !policy.truthy() { return Json::Null; }
    json::obj(vec![("policy_id", at(policy, "policy_id").clone()), ("version", at(policy, "version").clone()), ("sha256", at(policy, "content_sha256").clone())])
}

fn delta(before: &Json, after: &Json) -> Json {
    let finite = |v: &Json| match v { Json::Int(_) => true, Json::Float(f) => f.is_finite(), _ => false };
    let difference = match (before, after) {
        (Json::Int(a), Json::Int(b)) => b.checked_sub(*a).map(Json::Int).unwrap_or(Json::Null),
        _ => if finite(before) && finite(after) { Json::Float(after.num().unwrap_or(0.0) - before.num().unwrap_or(0.0)) } else { Json::Null },
    };
    json::obj(vec![("baseline", before.clone()), ("candidate", after.clone()), ("delta", difference)])
}

fn head(value: &Json) -> (String, bool) {
    let text = if value.truthy() { py_str(value) } else { String::new() };
    match text.char_indices().nth(2000) { Some((i, _)) => (text[..i].to_string(), true), None => (text, false) }
}

/// The rows of a list under their `check_id`.
fn by_id<'a>(rows: &'a [Json], id: &str) -> Option<&'a Json> { rows.iter().rev().find(|r| at(r, "check_id").str() == Some(id)) }

fn ids(rows: &[Json]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rows { if let Some(id) = at(r, "check_id").str() { if !out.iter().any(|o| o.as_str() == id) { out.push(id.to_string()); } } }
    out.sort();
    out
}

struct Record { saved: Json, checked: Json, core: Json }

pub struct ChangeHistory { pub store: ChangeStore, pub promotions: PromotionStore }

impl ChangeHistory {
    pub fn new(build_root: &Path) -> ChangeHistory {
        ChangeHistory { store: ChangeStore::new(build_root), promotions: PromotionStore::new(build_root) }
    }

    /// The current selections, and the promotion state.
    pub fn selection(&self) -> Result<(Json, Json)> {
        let manifest = self.promotions.manifest()?;
        let state = self.promotions.state(&manifest)?;
        let accepted = current_target(&manifest, &state, "cad");
        let working = self.store.state()?;
        let selection = json::obj(vec![
            ("working_revision_id", at(&working, "revision_id").clone()),
            ("selection_generation", need(&working, "selection_generation")?.clone()),
            ("accepted_revision_id", at(&accepted, "revision_id").clone()),
            ("accepted_version", at(&legacy_current(&manifest), "version").clone()),
        ]);
        Ok((selection, state))
    }

    pub fn resolve(&self, reference: &str, selection: &Json) -> Result<String> {
        if reference == "working" || reference == "accepted" {
            let revision = at(selection, &format!("{}_revision_id", reference));
            return match revision.str() {
                Some(r) => if !r.is_empty() { Ok(r.to_string()) } else { Err(unavailable(reference)) },
                None => Err(unavailable(reference)),
            };
        }
        if !checks::is_revision(reference) {
            return Err(history_error("invalid_revision_reference",
                "Use a returned r_ revision ID, working, or accepted. Labels and file paths are not retained revision identities."));
        }
        Ok(reference.to_string())
    }

    fn record(&self, revision: &str) -> Result<Record> {
        let found = (|| -> Result<Record> {
            let saved = self.store.read(revision)?;
            let checked = self.store.read_checks(revision)?;
            let core = if at(&saved, "candidate").truthy() {
                need(&self.store.attempt(revision)?.read("core.json", "attempt_core")?, "response")?.clone()
            } else {
                Json::Obj(Vec::new())
            };
            Ok(Record { saved, checked, core })
        })();
        found.map_err(|e| if e.caught() {
            history_error("change_evidence_unavailable", &format!("Cannot verify retained change {}: {}", revision, e.message))
        } else { e })
    }

    /// The retained source, requirements and core response of a revision.
    pub fn saved(&self, revision: &str) -> Result<(Json, Json)> {
        let record = self.record(revision)?;
        Ok((record.saved, record.core))
    }

    fn summary(&self, record: &Record, selection: &Json) -> Json {
        let request = at(&record.saved, "request");
        let receipt = at(&record.checked, "receipt");
        let outcome = at(&record.saved, "outcome");
        let candidate = at(&record.saved, "candidate");
        let mut out = json::obj(Vec::new());
        for name in ["revision_id", "parent_revision_id", "selection_generation", "started_ns", "label", "command", "promotion_mode"] {
            out.set(name, at(request, name).clone());
        }
        out.set("lifecycle", at(&record.saved, "status").clone());
        out.set("result_status", at(at(outcome, "response"), "status").clone());
        out.set("core_available", (!candidate.is_null()).into());
        out.set("geometry_available", at(at(candidate, "deliverables"), "cad").truthy().into());
        out.set("validation_state", if receipt.truthy() { at(receipt, "validation_state").clone() } else { "pending".into() });
        out.set("check_lifecycle", at(&record.checked, "lifecycle").clone());
        out.set("blocker_count", at(receipt, "blockers").items().len().into());
        out.set("warning_count", at(receipt, "warnings").items().len().into());
        out.set("is_working", contract::same(at(request, "revision_id"), at(selection, "working_revision_id")).into());
        out.set("is_accepted", contract::same(at(request, "revision_id"), at(selection, "accepted_revision_id")).into());
        out.set("integrity", "verified".into());
        out
    }

    fn artifact(&self, artifact: &Json) -> Result<Json> {
        if !artifact.truthy() { return Ok(Json::Null); }
        let mut out = artifact.clone();
        out.set("path", paths::text(&self.store.root.join(need_str(artifact, "path")?)).into());
        Ok(out)
    }

    fn checks(&self, record: &Record) -> Result<Json> {
        let receipt = at(&record.checked, "receipt");
        let specs = at(at(&record.saved, "policy"), "checks").items();
        let mut rows = Vec::new();
        for result in at(receipt, "checks").items() {
            let id = need_str(result, "check_id")?;
            let spec = by_id(specs, &id).ok_or_else(|| Error::key(&id))?;
            let mut row = json::obj(Vec::new());
            for name in ["check_id", "state", "definition_version", "definition_sha256", "settings", "observed", "evidence", "actions"] {
                row.set(name, need(result, name)?.clone());
            }
            row.set("require_completion", need(spec, "require_completion")?.clone());
            row.set("blocks_on_failure", need(spec, "blocks_on_failure")?.clone());
            rows.push(row);
        }
        let list = |name: &str| Json::Arr(at(receipt, name).items().to_vec());
        Ok(json::obj(vec![
            ("lifecycle", at(&record.checked, "lifecycle").clone()), ("receipt", at(&record.checked, "receipt_path").clone()),
            ("validation_state", if receipt.truthy() { at(receipt, "validation_state").clone() } else { "pending".into() }),
            ("promotion_ready", if receipt.truthy() { at(receipt, "promotion_ready").clone() } else { false.into() }),
            ("results", Json::Arr(rows)), ("blockers", list("blockers")), ("warnings", list("warnings")),
        ]))
    }

    fn describe(&self, revision: &str, selection: &Json, state: &Json) -> Result<Json> {
        let record = self.record(revision)?;
        let request = at(&record.saved, "request");
        let outcome = at(&record.saved, "outcome");
        let candidate = at(&record.saved, "candidate");
        let attempt = self.store.attempt(revision)?;
        let geometry = at(at(candidate, "deliverables"), "cad").items().first();
        let response = at(outcome, "response");
        let mut diagnostics = json::obj(Vec::new());
        let mut truncated = false;
        for name in ["message", "error", "script_output"] {
            let (text, cut) = head(at(response, name));
            truncated = truncated || cut;
            diagnostics.set(name, text.into());
        }
        let file = |name: &str, present: bool| -> Json { if present { paths::text(&attempt.directory.join(name)).into() } else { Json::Null } };
        let outcome_path = file("outcome.json", outcome.truthy());
        let found: &[Json] = if at(response, "status").str() == Some("validation_error") { at(response, "checks").items() } else { &[] };
        let mut listed = Vec::new();
        for (i, check) in found.iter().enumerate() {
            let mut row = json::obj(Vec::new());
            for name in ["check", "severity", "message"] {
                let (text, cut) = head(at(check, name));
                truncated = truncated || cut;
                if i < 20 { row.set(name, text.into()); }
            }
            if i < 20 { listed.push(row); }
        }
        diagnostics.set("path", outcome_path.clone());
        diagnostics.set("truncated", (truncated || found.len() > 20).into());
        diagnostics.set("static_checks", Json::Arr(listed));
        diagnostics.set("static_check_count", found.len().into());
        diagnostics.set("static_checks_omitted", (if found.len() > 20 { found.len() - 20 } else { 0 }).into());
        let artifacts = at(outcome, "artifacts").items();
        let mut promotions = Vec::new();
        for (_, operation) in need(state, "operations")?.entries() {
            if at(at(at(operation, "request"), "candidate"), "revision_id").str() != Some(revision) { continue; }
            let mut fields = fields_of(operation);
            fields.remove("current_advanced");
            promotions.push(fields);
        }
        let checks = self.checks(&record)?;
        let policy = if at(&record.saved, "policy").truthy() { at(&record.saved, "policy") } else { at(request, "check_policy") };
        let has_core = candidate.truthy();
        let mut shown = Vec::new();
        for a in artifacts.iter().take(50) { shown.push(self.artifact(a)?); }
        let list = |name: &str| record.core.get(name).cloned().unwrap_or_else(|| Json::Arr(Vec::new()));
        let mut out = json::obj(vec![
            ("change", self.summary(&record, selection)), ("selection", selection.clone()),
            ("source", self.artifact(need(request, "source")?)?),
            ("geometry", match geometry { Some(g) => self.artifact(g)?, None => Json::Null }),
            ("model", need(request, "model")?.clone()),
        ]);
        if at(request, "recovery").truthy() { out.set("recovery", at(request, "recovery").clone()); }
        out.update(json::obj(vec![
            ("policy", policy.clone()), ("checks", checks), ("metrics", at(&record.core, "metrics").clone()),
            ("parts", list("parts")), ("groups", list("groups")), ("params", at(&record.core, "params").clone()),
            ("diagnostics", diagnostics),
            ("records", json::obj(vec![
                ("request", paths::text(&attempt.directory.join("request.json")).into()), ("core", file("core.json", has_core)),
                ("candidate", file("candidate.json", has_core)), ("policy", file("policy.json", at(&record.saved, "policy").truthy())),
                ("original_receipt", file("receipt.json", at(&record.saved, "receipt").truthy())), ("outcome", outcome_path),
                ("promotion_history", paths::text(&self.store.root.join("agentcad.json")).into()),
            ])),
            ("artifacts", Json::Arr(shown)), ("artifact_count", artifacts.len().into()),
            ("artifacts_omitted", (if artifacts.len() > 50 { artifacts.len() - 50 } else { 0 }).into()),
            ("unavailable_artifacts", outcome.get("unavailable_artifacts").cloned().unwrap_or_else(|| Json::Arr(Vec::new()))),
            ("promotions", Json::Arr(promotions.iter().take(20).cloned().collect())), ("promotion_count", promotions.len().into()),
            ("promotions_omitted", (if promotions.len() > 20 { promotions.len() - 20 } else { 0 }).into()),
        ]));
        Ok(out)
    }

    pub fn show(&self, reference: &str) -> Result<Json> {
        let (selection, state) = self.selection()?;
        let revision = self.resolve(reference, &selection)?;
        self.describe(&revision, &selection, &state)
    }

    pub fn list(&self, limit: i64, before: Option<&str>) -> Result<Json> {
        if limit < 1 || limit > 100 { return Err(history_error("invalid_history_limit", "History limit must be an integer from 1 through 100.")); }
        let (selection, _) = self.selection()?;
        let mut index: Vec<(i64, String, Option<String>)> = Vec::new();
        for (name, path) in self.store.attempt_names()? {
            if !path.is_dir() { continue; }
            let found = self.store.attempt(&name).and_then(|a| a.read("request.json", "attempt_request")).and_then(|request| {
                let generation = need(&request, "selection_generation")?.int().unwrap_or(0);
                if need(&request, "revision_id")?.str() != Some(name.as_str()) || generation < 1 {
                    return Err(Error::store("Invalid request identity or selection generation."));
                }
                Ok(generation)
            });
            match found {
                Ok(generation) => index.push((generation, name, None)),
                Err(e) => if e.caught() { index.push((-1, name, Some(e.message))); } else { return Err(e); },
            }
        }
        index.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let mut start = 0;
        if let Some(before) = before {
            match index.iter().position(|item| item.1.as_str() == before) {
                Some(i) => start = i + 1,
                None => return Err(history_error("invalid_history_cursor", "Use next_before from a history page in this build directory.")),
            }
        }
        let total = index.len();
        let remaining = total - start;
        let mut changes = Vec::new();
        let mut last = Json::Null;
        for (_, revision, error) in index.into_iter().skip(start).take(limit as usize) {
            let found = match error {
                Some(message) => Err(history_error("change_evidence_unavailable", &message)),
                None => self.record(&revision),
            };
            let row = match found {
                Ok(record) => self.summary(&record, &selection),
                Err(e) => {
                    if e.kind != versioning::Kind::Project { return Err(e); }
                    json::obj(vec![
                        ("revision_id", revision.as_str().into()), ("integrity", "unavailable".into()), ("message", e.message.as_str().into()),
                        ("is_working", (at(&selection, "working_revision_id").str() == Some(revision.as_str())).into()),
                        ("is_accepted", (at(&selection, "accepted_revision_id").str() == Some(revision.as_str())).into()),
                    ])
                }
            };
            last = revision.as_str().into();
            changes.push(row);
        }
        let next = if remaining > limit as usize { last } else { Json::Null };
        let count = changes.len();
        Ok(json::obj(vec![
            ("selection", selection), ("changes", Json::Arr(changes)), ("count", count.into()), ("total", total.into()),
            ("limit", limit.into()), ("next_before", next),
        ]))
    }

    pub fn compare(&self, baseline: &str, revision: &str) -> Result<Json> {
        let (selection, state) = self.selection()?;
        let first = self.resolve(baseline, &selection)?;
        let base = self.describe(&first, &selection, &state)?;
        let second = self.resolve(revision, &selection)?;
        let candidate = self.describe(&second, &selection, &state)?;
        let before = at(&base, "metrics");
        let after = at(&candidate, "metrics");
        let axis = |m: &Json, a: &str| at(at(m, "dimensions"), a).clone();
        let mut dimensions = json::obj(Vec::new());
        for a in ["x", "y", "z"] { dimensions.set(a, delta(&axis(before, a), &axis(after, a))); }
        let metrics = json::obj(vec![
            ("dimensions", dimensions), ("volume", delta(at(before, "volume"), at(after, "volume"))),
            ("surface_area", delta(at(before, "surface_area"), at(after, "surface_area"))),
            ("units", json::obj(vec![("dimensions", "mm".into()), ("volume", "mm^3".into()), ("surface_area", "mm^2".into())])),
            ("baseline_reliable", at(before, "reliable").clone()), ("candidate_reliable", at(after, "reliable").clone()),
        ]);
        let old_specs = at(at(&base, "policy"), "checks").items();
        let new_specs = at(at(&candidate, "policy"), "checks").items();
        let old_checks = at(at(&base, "checks"), "results").items();
        let new_checks = at(at(&candidate, "checks"), "results").items();
        let old_geometry = at(&base, "geometry");
        let new_geometry = at(&candidate, "geometry");
        let both = old_geometry.truthy() && new_geometry.truthy();
        let geometry = json::obj(vec![
            ("baseline", old_geometry.clone()), ("candidate", new_geometry.clone()),
            ("status", (if both { "not_run" } else { "unavailable" }).into()),
            ("same_bytes", if both { contract::same(at(old_geometry, "sha256"), at(new_geometry, "sha256")).into() } else { Json::Null }),
            ("message", "Stored measurements and check verdicts are evidence summaries, not an occupied-space comparison. Missing candidate geometry is never replaced by the accepted model.".into()),
        ]);
        let pair = |name: &str| -> Json {
            json::obj(vec![("baseline", at(&base, name).clone()), ("candidate", at(&candidate, name).clone()),
                ("changed", (!contract::same(at(&base, name), at(&candidate, name))).into())])
        };
        let old_ids = ids(old_specs);
        let new_ids = ids(new_specs);
        let added: Vec<String> = new_ids.iter().filter(|i| !old_ids.contains(i)).cloned().collect();
        let removed: Vec<String> = old_ids.iter().filter(|i| !new_ids.contains(i)).cloned().collect();
        let differs = |id: &str| match (by_id(old_specs, id), by_id(new_specs, id)) { (Some(a), Some(b)) => !contract::same(a, b), _ => true };
        let changed: Vec<String> = old_ids.iter().filter(|i| new_ids.contains(i) && differs(i)).cloned().collect();
        let mut union = old_ids.clone();
        for i in &new_ids { if !union.contains(i) { union.push(i.clone()); } }
        union.sort();
        let rows: Vec<Json> = union.iter().map(|id| json::obj(vec![
            ("check_id", id.as_str().into()), ("baseline", by_id(old_checks, id).cloned().unwrap_or(Json::Null)),
            ("candidate", by_id(new_checks, id).cloned().unwrap_or(Json::Null)), ("definition_changed", differs(id).into()),
        ])).collect();
        let old_policy = policy_ref(at(&base, "policy"));
        let new_policy = policy_ref(at(&candidate, "policy"));
        let policy_changed = !contract::same(&old_policy, &new_policy);
        Ok(json::obj(vec![
            ("selection", selection.clone()), ("baseline", at(&base, "change").clone()), ("candidate", at(&candidate, "change").clone()),
            ("source", json::obj(vec![
                ("baseline", at(&base, "source").clone()), ("candidate", at(&candidate, "source").clone()),
                ("same_bytes", contract::same(at(at(&base, "source"), "sha256"), at(at(&candidate, "source"), "sha256")).into()),
            ])),
            ("model", pair("model")), ("params", pair("params")), ("metrics", metrics), ("geometry_comparison", geometry),
            ("policy", json::obj(vec![
                ("baseline", old_policy), ("candidate", new_policy), ("changed", policy_changed.into()),
                ("change", at(at(&candidate, "policy"), "change").clone()), ("added_checks", json::arr(added)),
                ("removed_checks", json::arr(removed)), ("changed_checks", json::arr(changed)),
            ])),
            ("checks", Json::Arr(rows)),
        ]))
    }
}

fn unavailable(reference: &str) -> Error {
    history_error(if reference == "accepted" { "accepted_change_unavailable" } else { "working_change_unavailable" },
        &format!("No retained {} revision is available. Older accepted numbered versions may have no retained change ID; use an explicit retained ID or diff saved CAD files.", reference))
}
