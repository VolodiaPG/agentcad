//! Saved specification evidence and delivery readiness: intent_validation.py and the readiness functions of
//! core_build.py.
use crate::store::ChangeStore;
use base::json::{self, Json};
use base::paths;
use std::path::{Path, PathBuf};
use versioning::{need, Error, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// The gating layers of validation.py.
const GATES: [&str; 5] = ["file_parse", "kernel_load", "brep_check", "shell_closure", "mesh_manifold"];
const SPEC_REASONS: [&str; 4] = ["spec_check_failed", "spec_check_stale", "spec_check_incomplete", "spec_evidence_unavailable"];

pub fn delivery_readiness(report: &Json, artifact_sha256: Option<&str>) -> Json {
    let layers = at(report, "layers");
    let mut required: Vec<&str> = GATES.to_vec();
    if at(at(layers, "structure"), "gates").truthy() || at(report, "first_failure").str() == Some("structure") { required.push("structure"); }
    let mut reasons = Vec::new();
    for name in required {
        let status = at(layers, name).get("status").map(|s| versioning::py_str(s)).unwrap_or_else(|| "skipped".to_string());
        if status.as_str() != "pass" {
            let tail = match status.as_str() { "skipped" => "not_checked", "fail" => "failed", other => other };
            reasons.push(format!("{}_{}", name, tail));
        }
    }
    if reasons.is_empty() && at(report, "is_valid").bool() != Some(true) { reasons.push("validation_not_passed".to_string()); }
    let mut result = json::obj(vec![("ready", reasons.is_empty().into()), ("profile", at(report, "profile").clone()), ("blocking_reasons", json::arr(reasons))]);
    if let Some(digest) = artifact_sha256 { result.set("artifact_sha256", digest.into()); }
    result
}

pub fn readiness_message(readiness: &Json) -> String {
    if at(readiness, "ready").truthy() {
        return "The STEP passed every required geometry check. Verify task requirements and review the model before delivery; geometry readiness is not task acceptance.".to_string();
    }
    let labels: Vec<String> = at(readiness, "blocking_reasons").items().iter().map(|r| {
        let reason = versioning::py_str(r);
        for tail in ["not_checked", "failed", "timeout", "error", "blocked"] {
            if let Some(head) = reason.strip_suffix(tail).and_then(|h| h.strip_suffix("_")) {
                return format!("{} ({})", head.replace("_", " "), tail.replace("_", " "));
            }
        }
        reason.replace("_", " ")
    }).collect();
    format!("Intermediate artifact; not ready for delivery. Blocking geometry checks: {}. Complete deliverable validation before delivery. Intentional surfaces may remain intermediate; command success does not waive these checks.", labels.join(", "))
}

pub fn intent_message(intent: &Json) -> String {
    let status = at(intent, "status").str().unwrap_or("");
    let mut message = match status {
        "fail" => "Specification check failed; not ready for delivery. Repair the missing or mismatched requirements and recheck the same specification.",
        "stale" => "Specification evidence is stale; not ready for delivery. Recheck the current geometry against the current specification.",
        "pending" => "Declared specification checks are incomplete; not ready for delivery. Complete the checks before delivery.",
        "unavailable" => "Saved specification evidence is unavailable; not ready for delivery. Restore the saved evidence, then recheck every affected specification.",
        "pass" => "Declared specification checks passed. Geometry validity and other task requirements remain separate.",
        _ => "No specification has been checked.",
    }.to_string();
    if status == "pending" && at(intent, "checks").items().iter().any(|c| at(at(c, "evidence"), "unsupported_requirements").truthy()) {
        message.push_str(" Review unsupported_requirements: express supported measurable checks where possible; repeating unsupported checks cannot complete them.");
    }
    message
}

pub fn combine_readiness(geometry: &Json, intent: &Json) -> Json {
    let mut result = geometry.clone();
    let mut reasons: Vec<Json> = at(&result, "blocking_reasons").items().iter()
        .filter(|r| !SPEC_REASONS.iter().any(|s| r.str() == Some(*s))).cloned().collect();
    let reason = match at(intent, "status").str() {
        Some("fail") => Some("spec_check_failed"), Some("stale") => Some("spec_check_stale"),
        Some("pending") => Some("spec_check_incomplete"), Some("unavailable") => Some("spec_evidence_unavailable"), _ => None,
    };
    if let Some(r) = reason { reasons.push(r.into()); }
    let ready = reasons.is_empty() && at(geometry, "ready").bool() == Some(true);
    result.set("blocking_reasons", Json::Arr(reasons));
    result.set("ready", ready.into());
    result
}

pub fn aggregate_checks(checks: &[Json], artifact_sha256: Option<&str>) -> Json {
    let digest: Json = artifact_sha256.into();
    let mut current = Vec::new();
    for saved in checks {
        let mut check = saved.clone();
        if at(&check, "status").str() != Some("unavailable") {
            let mut stale: Vec<&str> = Vec::new();
            if !crate::contract::same(at(&check, "artifact_sha256"), &digest) { stale.push("artifact_changed"); }
            if at(&check, "spec_file").truthy() {
                match versioning::read_bytes(Path::new(&versioning::py_str(at(&check, "spec_file")))).map(|d| versioning::sha256_hex(&d)) {
                    Ok(found) => if at(&check, "spec_sha256").str() != Some(found.as_str()) { stale.push("spec_changed"); },
                    Err(_) => stale.push("spec_unavailable"),
                }
            }
            if !stale.is_empty() {
                let checked = at(&check, "status").clone();
                check.set("checked_status", checked);
                check.set("status", "stale".into());
                check.set("stale_reasons", json::arr(stale));
            }
        }
        current.push(check);
    }
    let status = ["fail", "stale", "pending", "unavailable"].iter()
        .find(|s| current.iter().any(|c| at(c, "status").str() == Some(**s)))
        .copied().unwrap_or(if current.is_empty() { "unchecked" } else { "pass" });
    json::obj(vec![("status", status.into()), ("artifact_sha256", digest), ("checks", Json::Arr(current))])
}

/// The build directory, metadata file and evidence records of a STEP file.
fn location(step: &Path) -> (PathBuf, Option<PathBuf>, PathBuf, PathBuf) {
    let step = paths::resolve(step);
    let parent_dir = step.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("/"));
    let mut root = parent_dir.clone();
    let mut meta = None;
    if step.file_name().map(|n| n.to_string_lossy().to_string()) == Some("output.step".to_string()) {
        let mut at_parent = Some(parent_dir.clone());
        while let Some(parent) = at_parent {
            let manifest = parent.join("agentcad.json");
            if manifest.is_file() {
                if let Ok(data) = versioning::read_json(&manifest) {
                    let listed = data.get("versions").map(|v| v.items().iter().any(|v| v.get("path").and_then(|p| p.str())
                        .map(|p| paths::resolve(&parent.join(p).join("output.step")) == step).unwrap_or(false))).unwrap_or(false);
                    if listed { root = parent.clone(); meta = Some(step.with_file_name("meta.json")); break; }
                }
            }
            at_parent = parent.parent().map(|p| p.to_path_buf());
        }
    }
    let key = versioning::sha256_hex(paths::text(&step).as_bytes());
    let name = format!(".agentcad/intent/{}.json", key);
    let record = root.join(&name);
    (root, meta, record, parent_dir.join(&name))
}

fn record_checks(path: &Path) -> Result<Vec<Json>> {
    let data = versioning::read_json(path)?;
    let checks = need(&data, "checks")?;
    if !crate::contract::same(need(&data, "schema_version")?, &Json::Int(1)) || !matches!(checks, Json::Arr(_)) {
        return Err(Error::value("Invalid evidence record"));
    }
    if checks.items().iter().any(|c| !matches!(at(c, "status").str(), Some("pass") | Some("fail") | Some("pending") | Some("unavailable"))) {
        return Err(Error::value("Invalid evidence state"));
    }
    Ok(checks.items().to_vec())
}

fn unavailable() -> Vec<Json> { vec![json::obj(vec![("status", "unavailable".into()), ("identity", "unavailable".into())])] }

fn local_checks(step: &Path) -> Vec<Json> {
    let (_, meta, record, fallback) = location(step);
    let mirrored = |meta: &Path| versioning::read_json(meta).ok().and_then(|d| d.get("intent_validation").and_then(|i| i.get("checks")).cloned());
    for (i, path) in [&record, &fallback].iter().enumerate() {
        if (i == 1 && fallback == record) || !path.exists() { continue; }
        if let Ok(checks) = record_checks(path) { return checks; }
        // The metadata mirrors the full list, and each identity has to be checked again.
        if let Some(meta) = &meta {
            if meta.is_file() {
                if let Some(Json::Arr(checks)) = mirrored(meta) {
                    if !checks.is_empty() && checks.iter().all(|c| c.is_obj() && at(c, "identity").truthy()) {
                        return checks.into_iter().map(|mut c| { c.set("status", "unavailable".into()); c.set("declaration_id", Json::Null); c }).collect();
                    }
                }
            }
        }
        return unavailable();
    }
    let meta = match meta { Some(m) => m, None => return Vec::new() };
    if !meta.is_file() { return Vec::new(); }
    let data = match versioning::read_json(&meta) { Ok(d) => d, Err(_) => return unavailable() };
    let mut checks = data.get("intent_validation").and_then(|i| i.get("checks")).map(|c| c.items().to_vec()).unwrap_or_default();
    for check in checks.iter_mut() {
        if at(check, "status").str() == Some("stale") {
            let checked = check.remove("checked_status").unwrap_or_else(|| "pending".into());
            check.set("status", checked);
            check.remove("stale_reasons");
        }
    }
    checks
}

fn retained_check(root: &Path, revision: &str, identity: &str) -> Result<Option<Json>> {
    let store = ChangeStore::new(root);
    let saved = store.read(revision)?;
    if !at(at(&saved, "request"), "check_policy").truthy() { return Ok(None); }
    let checked = store.read_checks(revision)?;
    let receipt = need(&checked, "receipt")?;
    let artifact = need(need(&saved, "candidate")?, "inputs")?.items().iter().find(|a| at(a, "role").str() == Some("geometry"))
        .ok_or_else(|| Error::value("no geometry"))?;
    let status = match at(receipt, "validation_state").str() { Some("valid") => "pass", Some("invalid") => "fail", Some("pending") => "pending", _ => "unavailable" };
    Ok(Some(json::obj(vec![
        ("identity", identity.into()), ("status", status.into()), ("artifact_sha256", at(artifact, "sha256").clone()),
        ("spec_sha256", at(at(&saved, "policy"), "content_sha256").clone()), ("spec_file", Json::Null), ("spec", at(&saved, "policy").clone()),
        ("evidence", json::obj(vec![("checks", at(receipt, "checks").clone())])),
    ])))
}

/// `_read_checks(step)`: every saved check of a STEP file.
pub fn read_checks(step: &Path) -> Vec<Json> {
    let mut checks = local_checks(step);
    let step = paths::resolve(step);
    let parents: Vec<PathBuf> = step.ancestors().skip(1).map(|p| p.to_path_buf()).collect();
    let name = |i: usize| parents[i].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if parents.len() > 5 && name(0).as_str() == "geometry" && name(2).as_str() == "attempts" && name(3).as_str() == "changes"
        && name(4).as_str() == ".agentcad" && parents[1].join("request.json").is_file()
    {
        let identity = format!("retained:{}", name(1));
        match retained_check(&parents[5], &name(1), &identity) {
            Ok(None) => {}
            found => {
                checks.retain(|c| at(c, "identity").str() != Some(identity.as_str()));
                checks.push(match found {
                    Ok(Some(c)) => c,
                    _ => json::obj(vec![("identity", identity.as_str().into()), ("status", "unavailable".into())]),
                });
            }
        }
    }
    checks
}

/// `project_intent(payload, step)`: adds the verdict of the saved checks.
pub fn project_intent(payload: &mut Json, step: &Path) -> Result<()> { project_checks(payload, step, &read_checks(step)) }

/// `project_intent(payload, step, checks=checks)`.
pub fn project_checks(payload: &mut Json, step: &Path, checks: &[Json]) -> Result<()> {
    if checks.is_empty() { return Ok(()); }
    let saved = if at(payload, "geometry_readiness").truthy() { at(payload, "geometry_readiness") } else { at(payload, "delivery_readiness") };
    let mut geometry = if saved.truthy() { saved.clone() } else {
        let digest = versioning::sha256_hex(&versioning::read_bytes(step)?);
        delivery_readiness(at(payload, "validation"), Some(&digest))
    };
    let actual = versioning::read_bytes(step).ok().map(|d| versioning::sha256_hex(&d));
    let digest: Json = actual.clone().into();
    if !crate::contract::same(&digest, at(&geometry, "artifact_sha256")) {
        geometry.set("ready", false.into());
        let mut reasons = at(&geometry, "blocking_reasons").items().to_vec();
        if !reasons.iter().any(|r| r.str() == Some("geometry_evidence_stale")) { reasons.push("geometry_evidence_stale".into()); }
        geometry.set("blocking_reasons", Json::Arr(reasons));
    }
    let intent = aggregate_checks(checks, actual.as_ref().map(|s| s.as_str()));
    payload.set("geometry_readiness", geometry.clone());
    payload.set("intent_validation", intent.clone());
    payload.set("delivery_readiness", combine_readiness(&geometry, &intent));
    if at(&intent, "status").str() == Some("pass") {
        payload.set("message", format!("{} {}", intent_message(&intent), readiness_message(&geometry)).into());
    } else {
        let mut message = intent_message(&intent);
        if at(payload, "command").str() == Some("check-spec") && at(payload, "passed").bool() == Some(true) {
            message = format!("This specification passed, but other declared checks block delivery. {}", message);
        }
        payload.set("message", message.into());
    }
    Ok(())
}

/// `spec_identity`: the specification's ID, else its resolved file name.
fn spec_identity(spec: &Json, spec_file: &str) -> String {
    if at(spec, "spec_id").truthy() { format!("spec:{}", versioning::py_str(at(spec, "spec_id"))) } else { spec_file.to_string() }
}

/// `make_check`: one result to save. For a declaration, `result` is an empty object.
pub fn make_check(artifact_sha256: &str, spec_sha256: &str, spec: &Json, spec_file: &Path, result: &Json, declaration_id: &str) -> Json {
    let status = match at(result, "passed").bool() { Some(true) => "pass", Some(false) => "fail", None => "pending" };
    let mut evidence = json::obj(vec![]);
    for key in ["passed", "matched_features", "missing_features", "structure_checks", "unsupported_requirements", "total_abs_count_error"] {
        if let Some(v) = result.get(key) { evidence.set(key, v.clone()); }
    }
    let file = paths::text(&paths::resolve(spec_file));
    json::obj(vec![
        ("status", status.into()), ("artifact_sha256", artifact_sha256.into()), ("spec_sha256", spec_sha256.into()),
        ("spec_file", file.as_str().into()), ("identity", spec_identity(spec, &file).into()), ("checked_at", base::clock::utc_iso().into()),
        ("spec", spec.clone()), ("evidence", evidence), ("declaration_id", declaration_id.into()),
    ])
}

/// `save_check`: replaces the check of the same policy, and mirrors the list in the version's metadata.
pub fn save_check(step: &Path, check: &Json, geometry: Option<&Json>, declaration: bool) -> Result<Vec<Json>> {
    let step = paths::resolve(step);
    let (root, meta, record, _) = location(&step);
    let path = root.join(".agentcad/intent-write.lock");
    versioning::make_parent(&path)?;
    let _lock = base::host::Lock::acquire(&path, true).map_err(|code| Error::os(std::io::Error::from_raw_os_error(code), &path))?;
    let mut checks = read_checks(&step);
    let owner = checks.iter().find(|c| at(c, "identity") == at(check, "identity")).map(|c| at(c, "declaration_id"));
    // Only the current declaration may settle its policy.
    if !declaration && owner != Some(at(check, "declaration_id")) { return Ok(checks); }
    checks.retain(|c| at(c, "identity") != at(check, "identity"));
    checks.push(check.clone());
    versioning::atomic_write_json(&record, &json::obj(vec![("schema_version", Json::Int(1)), ("checks", Json::Arr(checks.clone()))]))?;
    if let Some(meta) = meta.filter(|m| m.is_file()) {
        let mut metadata = versioning::read_json(&meta)?;
        if let Some(g) = geometry {
            metadata.set("geometry_readiness", g.clone());
            if metadata.get("delivery_readiness").is_none() { metadata.set("delivery_readiness", g.clone()); }
        }
        if metadata.get("delivery_readiness").is_some() {
            project_checks(&mut metadata, &step, &checks)?;
            versioning::atomic_write_json(&meta, &metadata)?;
        }
    }
    Ok(checks)
}
