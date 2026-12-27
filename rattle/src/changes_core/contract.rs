//! The versioned records of change_contract.py. Every record that leaves here has sorted keys, as Python's
//! `json.loads(_json(record))` returns it.
use base::json::{self, Json};
use versioning::{Error, Result};

const SCOPE: [&str; 3] = ["candidate", "target_id", "policy"];
const STATES: [&str; 4] = ["pass", "fail", "pending", "unavailable"];

fn fields(kind: &str) -> Option<(bool, &'static str)> {
    match kind {
        "candidate" => Some((false, "revision_id parent_revision_id inputs model target_policies deliverables promotion_mode model_fingerprint requested_change metadata")),
        "target_policy" => Some((false, "target_id policy_id version checks required_reviews change")),
        "check_result" => Some((true, "check_id definition_version definition_sha256 state settings observed evidence actions")),
        "change_receipt" => Some((true, "checks validation_state review_states promotion_ready blockers warnings candidate_retained promoted_revision_id artifacts")),
        "promotion_request" => Some((true, "project_id request_key selection_generation promotion_mode expected_promoted_revision_id")),
        "promotion_receipt" => Some((true, "project_id request_key request_sha256 promotion_mode lifecycle outcome validation_state promoted_revision_before promoted_revision_after candidate_retained blockers warnings reason_codes operation_diagnostics check_receipt_sha256 review_states verified_artifacts")),
        "operation_status" => Some((true, "project_id request_key request_sha256 promotion_mode lifecycle outcome jobs")),
        _ => None,
    }
}

/// Python's `==` between two JSON values.
pub fn same(a: &Json, b: &Json) -> bool {
    let number = |v: &Json| match v { Json::Int(n) => Some(*n as f64), Json::Float(n) => Some(*n), Json::Bool(x) => Some(if *x { 1.0 } else { 0.0 }), _ => None };
    match (a, b) {
        (Json::Null, Json::Null) => true,
        (Json::Str(x), Json::Str(y)) => x == y,
        (Json::Int(x), Json::Int(y)) => x == y,
        (Json::Arr(x), Json::Arr(y)) => x.len() == y.len() && (0..x.len()).all(|i| same(&x[i], &y[i])),
        (Json::Obj(x), Json::Obj(y)) => x.len() == y.len() && x.iter().all(|(k, v)| b.get(k).map(|w| same(v, w)).unwrap_or(false)),
        _ => match (number(a), number(b)) { (Some(x), Some(y)) => x == y, _ => false },
    }
}

/// `value.get(name) == other.get(name)`.
pub fn same_at(a: &Json, b: &Json, name: &str) -> bool {
    same(a.get(name).unwrap_or(&Json::Null), b.get(name).unwrap_or(&Json::Null))
}

pub fn sorted(value: &Json) -> Json {
    match value {
        Json::Obj(items) => {
            let mut out: Vec<(String, Json)> = items.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            Json::Obj(out)
        }
        Json::Arr(items) => Json::Arr(items.iter().map(|v| sorted(v)).collect()),
        other => other.clone(),
    }
}

fn quote_utf8(text: &str, out: &mut String) {
    out.push('"');
    // Runs without an escape are copied whole.
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 32 || b == b'"' || b == b'\\' {
            out.push_str(&text[start..i]);
            match b {
                b'"' => out.push_str("\\\""),
                b'\\' => out.push_str("\\\\"),
                b'\n' => out.push_str("\\n"),
                b'\r' => out.push_str("\\r"),
                b'\t' => out.push_str("\\t"),
                8 => out.push_str("\\b"),
                12 => out.push_str("\\f"),
                _ => out.push_str(&format!("\\u{:04x}", b)),
            }
            start = i + 1;
        }
        i += 1;
    }
    out.push_str(&text[start..]);
    out.push('"');
}

fn write(value: &Json, out: &mut String, without: &str) -> Result<()> {
    match value {
        Json::Str(s) => quote_utf8(s, out),
        Json::Float(v) => {
            if !v.is_finite() { return Err(Error::value("JSON numbers must be finite.")); }
            out.push_str(&base::pyfmt::float_repr(*v));
        }
        Json::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() { if i > 0 { out.push(','); } write(item, out, "")?; }
            out.push(']');
        }
        Json::Obj(items) => {
            let mut order: Vec<usize> = (0..items.len()).filter(|i| items[*i].0.as_str() != without).collect();
            order.sort_by(|a, b| items[*a].0.as_bytes().cmp(items[*b].0.as_bytes()));
            out.push('{');
            for (i, at) in order.iter().enumerate() {
                if i > 0 { out.push(','); }
                quote_utf8(&items[*at].0, out);
                out.push(':');
                write(&items[*at].1, out, "")?;
            }
            out.push('}');
        }
        other => out.push_str(&other.dumps()),
    }
    Ok(())
}

/// The SHA-256 of the sorted, compact UTF-8 JSON (`ensure_ascii=False`).
pub fn digest(value: &Json) -> Result<String> {
    let mut out = String::new();
    write(value, &mut out, "")?;
    Ok(versioning::sha256_hex(out.as_bytes()))
}

/// The digest of a record without its own `content_sha256`.
pub fn body_digest(record: &Json) -> Result<String> {
    let mut out = String::new();
    write(record, &mut out, "content_sha256")?;
    Ok(versioning::sha256_hex(out.as_bytes()))
}

fn require(condition: bool, message: &str) -> Result<()> {
    if condition { Ok(()) } else { Err(Error::value(message)) }
}

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn text(value: &Json, field: &str) -> Result<()> {
    require(value.str().map(|s| !s.trim().is_empty()).unwrap_or(false), &format!("{} must be a non-empty string.", field))
}

fn integer(value: &Json, field: &str, minimum: i64) -> Result<()> {
    require(value.int().map(|v| v >= minimum).unwrap_or(false), &format!("{} must be an integer >= {}.", field, minimum))
}

pub fn is_hex(value: &str, size: usize) -> bool {
    value.len() == size && value.bytes().all(|b| b.is_ascii_digit() || (b >= b'a' && b <= b'f'))
}

fn hash(value: &Json, field: &str) -> Result<()> {
    require(value.str().map(|s| is_hex(s, 64)).unwrap_or(false), &format!("{} must be a lowercase SHA-256 digest.", field))
}

fn keys_are(value: &Json, names: &str) -> bool {
    value.is_obj() && value.entries().len() == names.split(' ').count() && names.split(' ').all(|n| value.get(n).is_some())
}

fn policy_reference(value: &Json) -> Result<()> {
    require(keys_are(value, "policy_id version sha256"), "Invalid pinned policy reference.")?;
    text(at(value, "policy_id"), "policy_id")?;
    integer(at(value, "version"), "policy version", 1)?;
    hash(at(value, "sha256"), "policy.sha256")
}

fn candidate_reference(value: &Json) -> Result<()> {
    require(keys_are(value, "revision_id model_fingerprint content_sha256"), "Invalid pinned candidate reference.")?;
    text(at(value, "revision_id"), "candidate.revision_id")?;
    hash(at(value, "model_fingerprint"), "candidate.model_fingerprint")?;
    hash(at(value, "content_sha256"), "candidate.content_sha256")
}

fn operation_snapshot(value: &Json, observed: bool) -> Result<()> {
    require(keys_are(value, "candidate policy selection_generation promoted_revision_id"),
        "Operation context needs candidate, policy, selection generation, and accepted revision.")?;
    if !at(value, "candidate").is_null() || !observed { candidate_reference(at(value, "candidate"))?; }
    if !at(value, "policy").is_null() || !observed { policy_reference(at(value, "policy"))?; }
    integer(at(value, "selection_generation"), "operation selection_generation", 0)?;
    if !at(value, "promoted_revision_id").is_null() { text(at(value, "promoted_revision_id"), "operation promoted_revision_id")?; }
    Ok(())
}

fn copy(from: &Json, names: &[&str]) -> Vec<(String, Json)> {
    names.iter().map(|n| (n.to_string(), at(from, n).clone())).collect()
}

fn operation_diagnostic(value: &Json, receipt: &Json) -> Result<()> {
    require(keys_are(value, "reason requested observed actions"), "Operation diagnostics need a reason, requested/observed snapshots, and actions.")?;
    text(at(value, "reason"), "operation diagnostic reason")?;
    operation_snapshot(at(value, "requested"), false)?;
    operation_snapshot(at(value, "observed"), true)?;
    let actions = at(value, "actions");
    require(matches!(actions, Json::Arr(_)) && actions.truthy(), "Operation diagnostics need reconciliation actions.")?;
    for action in actions.items() {
        require(action.is_obj(), "Operation actions must be objects.")?;
        text(at(action, "action"), "operation action")?;
    }
    let requested = at(value, "requested");
    require(same_at(requested, receipt, "candidate") && same_at(requested, receipt, "policy"),
        "Operation diagnostic identifies a different promotion request.")?;
    let mut body = Json::Obj(copy(receipt, &["candidate", "policy", "target_id", "project_id", "request_key", "promotion_mode"]));
    body.set("schema_version", Json::Int(1));
    body.set("kind", "promotion_request".into());
    body.set("selection_generation", at(requested, "selection_generation").clone());
    body.set("expected_promoted_revision_id", at(requested, "promoted_revision_id").clone());
    require(digest(&body)?.as_str() == at(receipt, "request_sha256").str().unwrap_or(""),
        "Requested conflict context does not match the original promotion request.")
}

fn artifact(item: &Json) -> Result<()> {
    require(item.is_obj(), "Each input artifact must be an object.")?;
    for field in ["name", "role", "path"] { text(at(item, field), &format!("artifact.{}", field))?; }
    require(matches!(at(item, "role").str().unwrap_or(""), "source" | "geometry" | "collision_geometry" | "input"), "Unknown input artifact role.")?;
    let path = at(item, "path").str().unwrap_or("");
    let drive = path.chars().nth(1) == Some(':');
    require(!path.starts_with('/') && !drive && !path.contains('\\') && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
        "Artifact paths must be relative snapshot paths without traversal.")?;
    hash(at(item, "sha256"), "artifact.sha256")?;
    integer(at(item, "size_bytes"), "artifact.size_bytes", 0)
}

fn model_fingerprint(model: &Json, inputs: &[Json]) -> Result<String> {
    let mut identities: Vec<Json> = inputs.iter().map(|a| Json::Obj(copy(a, &["name", "role", "sha256", "size_bytes"]))).collect();
    let order = |a: &Json| (at(a, "role").str().unwrap_or("").to_string(), at(a, "name").str().unwrap_or("").to_string());
    identities.sort_by(|a, b| order(a).cmp(&order(b)));
    digest(&json::obj(vec![("schema_version", Json::Int(1)), ("model", model.clone()), ("inputs", Json::Arr(identities))]))
}

fn list(value: &Json) -> bool { matches!(value, Json::Arr(_)) }

fn unique(items: &[String]) -> bool {
    (0..items.len()).all(|i| !items[..i].contains(&items[i]))
}

fn mode(value: &Json) -> bool { matches!(value.str(), Some("automatic") | Some("staged")) }

fn validation_state(value: &Json) -> bool { matches!(value.str(), Some("valid") | Some("invalid") | Some("pending") | Some("unknown")) }

/// `validate_document`: schema and integrity. Returns a detached copy.
pub fn validate(record: &Json, expected: Option<&str>) -> Result<Json> {
    check(record, expected)?;
    Ok(sorted(record))
}

/// The checks of `validate` alone.
pub fn check(record: &Json, expected: Option<&str>) -> Result<()> {
    require(record.is_obj(), "A change record must be a JSON object.")?;
    require(at(record, "schema_version").int() == Some(1), "Unsupported change-record schema version.")?;
    let kind = at(record, "kind").str().unwrap_or("").to_string();
    let (scoped, names) = match fields(&kind) { Some(f) => f, None => return Err(Error::value("Unknown change-record kind.")) };
    if let Some(expected) = expected { require(kind.as_str() == expected, &format!("Expected a {} record.", expected))?; }
    let mut all: Vec<&str> = names.split(' ').collect();
    if scoped { for n in SCOPE { all.push(n); } }
    for n in ["schema_version", "kind", "content_sha256"] { all.push(n); }
    require(record.entries().len() == all.len() && all.iter().all(|n| record.get(n).is_some()),
        "Record fields do not match its schema; use the documented fields and schema version.")?;
    require(at(record, "content_sha256").str() == Some(body_digest(record)?.as_str()), "Record integrity check failed; use the original snapshot.")?;
    if kind.as_str() != "candidate" && kind.as_str() != "target_policy" {
        text(at(record, "target_id"), "target_id")?;
        candidate_reference(at(record, "candidate"))?;
        policy_reference(at(record, "policy"))?;
    }
    if record.get("promotion_mode").is_some() { require(mode(at(record, "promotion_mode")), "promotion_mode must be automatic or staged.")?; }
    for field in ["project_id", "request_key"] { if record.get(field).is_some() { text(at(record, field), field)?; } }
    for field in ["request_sha256", "check_receipt_sha256"] { if record.get(field).is_some() { hash(at(record, field), field)?; } }
    for field in ["blockers", "warnings", "reason_codes", "verified_artifacts"] {
        if record.get(field).is_some() { require(list(at(record, field)), &format!("{} must be a list.", field))?; }
    }
    if record.get("validation_state").is_some() { require(validation_state(at(record, "validation_state")), "Unknown validation state.")?; }
    if record.get("review_states").is_some() { require(at(record, "review_states").is_obj(), "review_states must be an object.")?; }
    for field in ["promoted_revision_id", "expected_promoted_revision_id", "promoted_revision_before", "promoted_revision_after"] {
        if record.get(field).is_some() && !at(record, field).is_null() { text(at(record, field), field)?; }
    }
    match kind.as_str() {
        "candidate" => {
            text(at(record, "revision_id"), "revision_id")?;
            let parent = at(record, "parent_revision_id");
            if !parent.is_null() {
                text(parent, "parent_revision_id")?;
                require(!same(parent, at(record, "revision_id")), "A revision cannot be its own parent.")?;
            }
            require(mode(at(record, "promotion_mode")), "promotion_mode must be automatic or staged.")?;
            require(at(record, "model").is_obj(), "model must be a JSON object.")?;
            require(at(record, "metadata").is_obj(), "metadata must be a JSON object.")?;
            require(at(record, "requested_change").str().is_some(), "requested_change must be a string.")?;
            let policies = at(record, "target_policies");
            require(policies.is_obj() && policies.truthy(), "Candidate must pin named target policies.")?;
            for (target, reference) in policies.entries() {
                text(&Json::from(target.as_str()), "target_id")?;
                policy_reference(reference)?;
            }
            require(list(at(record, "inputs")), "inputs must be a list of pinned artifacts.")?;
            let inputs = at(record, "inputs").items();
            for (i, item) in inputs.iter().enumerate() {
                artifact(item)?;
                for other in &inputs[..i] {
                    if same_at(other, item, "path") && !(same_at(other, item, "sha256") && same_at(other, item, "size_bytes")) {
                        return Err(Error::value(&format!("Snapshot path {} declares conflicting content hashes or sizes.",
                            versioning::py_repr(at(item, "path")))));
                    }
                }
            }
            let deliverables = at(record, "deliverables");
            require(deliverables.is_obj() && deliverables.entries().len() == policies.entries().len()
                && policies.entries().iter().all(|(k, _)| deliverables.get(k).is_some()), "Declare deliverables for each pinned target.")?;
            for (_, artifacts) in deliverables.entries() {
                require(list(artifacts), "Target deliverables must be lists of pinned artifacts.")?;
                for item in artifacts.items() {
                    artifact(item)?;
                    require(inputs.iter().any(|a| same(a, item)), "Deliverables must reference exact artifacts available in the snapshot.")?;
                }
            }
            let names: Vec<String> = inputs.iter().map(|a| format!("{}\n{}", versioning::py_repr(at(a, "role")), versioning::py_repr(at(a, "name")))).collect();
            require(unique(&names), "Input role/name pairs must be unique.")?;
            require(at(record, "model_fingerprint").str() == Some(model_fingerprint(at(record, "model"), inputs)?.as_str()),
                "Model fingerprint does not match its pinned inputs.")?;
        }
        "target_policy" => {
            text(at(record, "target_id"), "target_id")?;
            text(at(record, "policy_id"), "policy_id")?;
            integer(at(record, "version"), "policy version", 1)?;
            require(list(at(record, "checks")) && at(record, "checks").truthy(), "A policy needs explicit check definitions.")?;
            let mut ids = Vec::new();
            for spec in at(record, "checks").items() {
                require(spec.is_obj(), "Each check definition must be an object.")?;
                text(at(spec, "check_id"), "check_id")?;
                ids.push(at(spec, "check_id").str().unwrap_or("").to_string());
                integer(at(spec, "definition_version"), "definition_version", 1)?;
                require(at(spec, "settings").is_obj(), "Check settings must be an object.")?;
                for flag in ["require_completion", "blocks_on_failure"] {
                    require(at(spec, flag).bool().is_some(), &format!("{} must be a boolean.", flag))?;
                }
                require(!at(spec, "blocks_on_failure").truthy() || at(spec, "require_completion").truthy(), "Blocking checks must require completion.")?;
            }
            require(unique(&ids), "Policy check IDs must be unique.")?;
            require(list(at(record, "required_reviews")), "required_reviews must be a list.")?;
            let mut reviews = Vec::new();
            for id in at(record, "required_reviews").items() {
                text(id, "review ID")?;
                reviews.push(id.str().unwrap_or("").to_string());
            }
            require(unique(&reviews), "Required review IDs must be unique.")?;
            let change = at(record, "change");
            if at(record, "version").int() == Some(1) {
                require(change.is_null(), "An initial policy has no predecessor.")?;
            } else {
                require(keys_are(change, "previous_policy actor rationale requirements_diff"),
                    "A successor policy needs its predecessor, actor, rationale, and requirement diff.")?;
                let previous = at(change, "previous_policy");
                policy_reference(previous)?;
                require(same_at(previous, record, "policy_id")
                    && at(previous, "version").int().and_then(|v| v.checked_add(1)) == at(record, "version").int(),
                    "A successor must follow the preceding version of the same policy.")?;
                text(at(change, "actor"), "policy change actor")?;
                text(at(change, "rationale"), "policy change rationale")?;
                let diff = at(change, "requirements_diff");
                require(keys_are(diff, "checks required_reviews"), "Invalid requirement diff.")?;
                for key in ["checks", "required_reviews"] {
                    let part = at(diff, key);
                    require(keys_are(part, "before after") && list(at(part, "before")) && same(at(part, "after"), at(record, key)),
                        "Requirement diff must identify the actual before/after requirements.")?;
                }
            }
        }
        "check_result" => {
            require(STATES.iter().any(|s| at(record, "state").str() == Some(*s)), "Unknown check state.")?;
            text(at(record, "check_id"), "check_id")?;
            integer(at(record, "definition_version"), "definition_version", 1)?;
            hash(at(record, "definition_sha256"), "definition_sha256")?;
            require(at(record, "settings").is_obj(), "Check settings must be an object.")?;
            require(list(at(record, "evidence")) && list(at(record, "actions")), "Check evidence and actions must be lists.")?;
            require(at(record, "evidence").items().iter().chain(at(record, "actions").items().iter()).all(|v| v.is_obj()),
                "Evidence and action references must be objects.")?;
        }
        "change_receipt" => {
            require(validation_state(at(record, "validation_state")), "Unknown validation state.")?;
            require(at(record, "promotion_ready").bool().is_some(), "promotion_ready must be a boolean.")?;
            require(list(at(record, "blockers")) && list(at(record, "warnings")), "Blockers and warnings must be lists.")?;
            let ready = at(record, "promotion_ready").truthy();
            require(ready == !at(record, "blockers").truthy(), "Promotion readiness disagrees with its blockers.")?;
            require(!ready || at(record, "validation_state").str() == Some("valid"), "An unsatisfied model cannot be ready for promotion.")?;
            require(list(at(record, "checks")) && at(record, "review_states").is_obj(), "Invalid check or review evidence.")?;
            for checked in at(record, "checks").items() {
                check(checked, Some("check_result"))?;
                require(SCOPE.iter().all(|k| same_at(record, checked, k)), "Nested check evidence has a different scope.")?;
            }
            require(at(record, "candidate_retained").bool() == Some(true), "Attempts remain retained regardless of validation.")?;
            require(list(at(record, "artifacts")), "artifacts must be a list.")?;
            for item in at(record, "artifacts").items() { artifact(item)?; }
        }
        "promotion_request" => {
            for field in ["project_id", "request_key", "target_id"] { text(at(record, field), field)?; }
            integer(at(record, "selection_generation"), "selection_generation", 0)?;
        }
        "operation_status" => {
            require(matches!(at(record, "lifecycle").str(), Some("pending") | Some("running")), "In-progress lifecycle must be pending or running.")?;
            require(at(record, "outcome").is_null(), "An in-progress operation has no terminal outcome.")?;
            require(list(at(record, "jobs")), "jobs must be a list.")?;
        }
        _ => {
            require(list(at(record, "operation_diagnostics")), "operation_diagnostics must be a list.")?;
            for diagnostic in at(record, "operation_diagnostics").items() { operation_diagnostic(diagnostic, record)?; }
            for reason in at(record, "reason_codes").items() { text(reason, "operation reason code")?; }
            require(matches!(at(record, "outcome").str(), Some("promoted") | Some("not_promoted")), "Unknown terminal promotion outcome.")?;
            require(at(record, "lifecycle").str() == Some("completed"), "A terminal receipt must have completed lifecycle.")?;
            require(at(record, "candidate_retained").bool() == Some(true), "Promotion must retain the candidate.")?;
            for item in at(record, "verified_artifacts").items() { artifact(item)?; }
            if at(record, "outcome").str() == Some("promoted") {
                require(!at(record, "operation_diagnostics").truthy(), "A successful promotion cannot contain operation failure diagnostics.")?;
                require(at(record, "verified_artifacts").truthy(), "A promoted target must identify its deliverable artifacts.")?;
                require(at(record, "validation_state").str() == Some("valid") && !at(record, "blockers").truthy(),
                    "A promoted receipt cannot contain unsatisfied requirements.")?;
                require(same(at(record, "promoted_revision_after"), at(at(record, "candidate"), "revision_id")),
                    "Promotion must identify its exact candidate.")?;
            } else {
                require(same_at(record, record, "promoted_revision_after") && same(at(record, "promoted_revision_after"), at(record, "promoted_revision_before")),
                    "A refused attempt cannot advance the accepted target.")?;
                require(at(record, "blockers").truthy() || at(record, "reason_codes").truthy(), "A refusal must explain its blockers or reason.")?;
            }
        }
    }
    Ok(())
}

fn seal(kind: &str, mut fields: Json) -> Result<Json> {
    fields.set("schema_version", Json::Int(1));
    fields.set("kind", kind.into());
    let digest = digest(&fields)?;
    fields.set("content_sha256", digest.into());
    validate(&fields, Some(kind))
}

fn policy_ref(policy: &Json) -> Json {
    json::obj(vec![("policy_id", at(policy, "policy_id").clone()), ("version", at(policy, "version").clone()), ("sha256", at(policy, "content_sha256").clone())])
}

fn scope(candidate: &Json, policy: &Json) -> Result<Json> {
    check(candidate, Some("candidate"))?;
    check(policy, Some("target_policy"))?;
    let reference = policy_ref(policy);
    let target = at(policy, "target_id").str().unwrap_or("");
    require(same(at(at(candidate, "target_policies"), target), &reference), "Candidate does not pin this target's exact policy; create a successor.")?;
    Ok(json::obj(vec![
        ("candidate", Json::Obj(copy(candidate, &["revision_id", "model_fingerprint", "content_sha256"]))),
        ("target_id", target.into()), ("policy", reference),
    ]))
}

/// `previous` carries the predecessor with the actor and rationale of the change.
pub fn make_policy(target: &str, policy_id: &str, version: i64, checks: Vec<Json>, previous: Option<(&Json, Json, Json)>) -> Result<Json> {
    let change = match previous {
        Some((old, actor, rationale)) => {
            let old = validate(old, Some("target_policy"))?;
            require(at(&old, "target_id").str() == Some(target), "A successor policy cannot switch deliverable targets.")?;
            json::obj(vec![
                ("previous_policy", policy_ref(&old)), ("actor", actor), ("rationale", rationale),
                ("requirements_diff", json::obj(vec![
                    ("checks", json::obj(vec![("before", at(&old, "checks").clone()), ("after", Json::Arr(checks.clone()))])),
                    ("required_reviews", json::obj(vec![("before", at(&old, "required_reviews").clone()), ("after", Json::Arr(Vec::new()))])),
                ])),
            ])
        }
        None => Json::Null,
    };
    seal("target_policy", json::obj(vec![
        ("target_id", target.into()), ("policy_id", policy_id.into()), ("version", Json::Int(version)),
        ("checks", Json::Arr(checks)), ("required_reviews", Json::Arr(Vec::new())), ("change", change),
    ]))
}

/// A candidate for one policy, whose deliverables are its geometry inputs.
#[allow(clippy::too_many_arguments)]
pub fn make_candidate(revision: &str, parent: Json, inputs: Vec<Json>, model: &Json, policy: &Json, requested: Json, mode: Json, metadata: Json) -> Result<Json> {
    for item in &inputs { artifact(item)?; }
    validate(policy, Some("target_policy"))?;
    let target = at(policy, "target_id").str().unwrap_or("").to_string();
    let geometry: Vec<Json> = inputs.iter().filter(|a| at(a, "role").str() == Some("geometry")).cloned().collect();
    let fingerprint = model_fingerprint(model, &inputs)?;
    seal("candidate", json::obj(vec![
        ("revision_id", revision.into()), ("parent_revision_id", parent), ("inputs", Json::Arr(inputs)), ("model", model.clone()),
        ("target_policies", Json::Obj(vec![(target.clone(), policy_ref(policy))])),
        ("deliverables", Json::Obj(vec![(target, Json::Arr(geometry))])),
        ("promotion_mode", mode), ("model_fingerprint", fingerprint.into()), ("requested_change", requested), ("metadata", metadata),
    ]))
}

fn spec<'a>(policy: &'a Json, check_id: &str) -> Result<&'a Json> {
    at(policy, "checks").items().iter().find(|s| at(s, "check_id").str() == Some(check_id))
        .ok_or_else(|| Error::value(&format!("Check {} is not defined by the pinned policy.", versioning::quoted(check_id))))
}

pub fn make_check_result(candidate: &Json, policy: &Json, check_id: &str, state: &str, observed: Json, evidence: Vec<Json>, actions: Vec<Json>) -> Result<Json> {
    let mut record = scope(candidate, policy)?;
    let spec = spec(policy, check_id)?;
    record.set("check_id", check_id.into());
    record.set("definition_version", at(spec, "definition_version").clone());
    record.set("definition_sha256", digest(spec)?.into());
    record.set("state", state.into());
    record.set("settings", at(spec, "settings").clone());
    record.set("observed", observed);
    record.set("evidence", Json::Arr(evidence));
    record.set("actions", Json::Arr(actions));
    seal("check_result", record)
}

fn blocker(result: &Json, reason: &str) -> Json {
    let mut out = result.clone();
    out.remove("schema_version");
    out.remove("kind");
    out.remove("content_sha256");
    out.set("check_result_sha256", at(result, "content_sha256").clone());
    out.set("reason", reason.into());
    out
}

pub fn make_change_receipt(candidate: &Json, policy: &Json, checks: &[Json], promoted: Json) -> Result<Json> {
    let mut record = scope(candidate, policy)?;
    let mut found: Vec<(String, Json)> = Vec::new();
    for result in checks {
        check(result, Some("check_result"))?;
        require(SCOPE.iter().all(|k| same_at(result, &record, k)), "Check evidence belongs to another candidate, target, or policy.")?;
        let id = at(result, "check_id").str().unwrap_or("").to_string();
        require(!found.iter().any(|(k, _)| *k == id), "One receipt cannot silently choose between duplicate check results.")?;
        let spec = spec(policy, &id)?;
        require(at(result, "definition_sha256").str() == Some(digest(spec)?.as_str())
            && same_at(result, spec, "definition_version") && same_at(result, spec, "settings"),
            "Check definition/settings changed; rerun for the pinned policy.")?;
        found.push((id, result.clone()));
    }
    let (mut blockers, mut warnings, mut complete) = (Vec::new(), Vec::new(), Vec::new());
    let (mut invalid, mut pending, mut unknown) = (false, false, false);
    for spec in at(policy, "checks").items() {
        let id = at(spec, "check_id").str().unwrap_or("");
        let result = match found.iter().find(|(k, _)| k.as_str() == id) {
            Some((_, r)) => r.clone(),
            None => make_check_result(candidate, policy, id, "unavailable", Json::Null, Vec::new(), Vec::new())?,
        };
        complete.push(result.clone());
        let state = at(&result, "state").str().unwrap_or("");
        if at(spec, "blocks_on_failure").truthy() && state == "fail" {
            invalid = true;
            blockers.push(blocker(&result, "required_check_failed"));
        } else if at(spec, "require_completion").truthy() && (state == "pending" || state == "unavailable") {
            if state == "pending" { pending = true; } else { unknown = true; }
            blockers.push(blocker(&result, if state == "pending" { "required_check_pending" } else { "required_evidence_unavailable" }));
        } else if !at(spec, "blocks_on_failure").truthy() && state != "pass" {
            warnings.push(result.clone());
        }
    }
    let target = at(policy, "target_id").str().unwrap_or("");
    let artifacts = at(at(candidate, "deliverables"), target).clone();
    if !artifacts.truthy() {
        unknown = true;
        blockers.push(json::obj(vec![("reason", "required_artifacts_missing".into()), ("target_id", target.into())]));
    }
    let verdict = if invalid { "invalid" } else if pending { "pending" } else if unknown { "unknown" } else { "valid" };
    for id in at(policy, "required_reviews").items() {
        blockers.push(json::obj(vec![("review_id", id.clone()), ("state", "missing".into()), ("reason", "required_review_missing".into())]));
    }
    record.set("checks", Json::Arr(complete));
    record.set("validation_state", verdict.into());
    record.set("review_states", Json::Obj(Vec::new()));
    record.set("promotion_ready", blockers.is_empty().into());
    record.set("blockers", Json::Arr(blockers));
    record.set("warnings", Json::Arr(warnings));
    record.set("candidate_retained", true.into());
    record.set("promoted_revision_id", promoted);
    record.set("artifacts", artifacts);
    seal("change_receipt", record)
}

pub fn make_promotion_request(candidate: &Json, policy: &Json, project_id: &str, request_key: &str, generation: Json, expected: Json) -> Result<Json> {
    let mut record = scope(candidate, policy)?;
    record.set("project_id", project_id.into());
    record.set("request_key", request_key.into());
    record.set("selection_generation", generation);
    record.set("promotion_mode", at(candidate, "promotion_mode").clone());
    record.set("expected_promoted_revision_id", expected);
    seal("promotion_request", record)
}

pub fn validate_replay(original: &Json, retry: &Json) -> Result<()> {
    check(original, Some("promotion_request"))?;
    check(retry, Some("promotion_request"))?;
    require(["project_id", "target_id", "request_key"].iter().all(|k| same_at(original, retry, k)), "Requests do not share a project, target, and request key.")?;
    require(same(original, retry), "Request key already binds different inputs; use a new key for a new attempt.")
}

const BOUND: [&str; 6] = ["request_key", "project_id", "candidate", "target_id", "policy", "promotion_mode"];

pub fn make_operation_status(request: &Json, lifecycle: &str, jobs: Vec<Json>) -> Result<Json> {
    let request = validate(request, Some("promotion_request"))?;
    let mut record = Json::Obj(copy(&request, &BOUND));
    record.set("request_sha256", at(&request, "content_sha256").clone());
    record.set("lifecycle", lifecycle.into());
    record.set("outcome", Json::Null);
    record.set("jobs", Json::Arr(jobs));
    seal("operation_status", record)
}

/// Each diagnostic has `reason`, `observed` and `actions`.
pub fn make_promotion_receipt(request: &Json, checked: &Json, outcome: &str, after: Json, diagnostics: Vec<Json>) -> Result<Json> {
    let request = validate(request, Some("promotion_request"))?;
    let checked = validate(checked, Some("change_receipt"))?;
    let mut complete = Vec::new();
    let mut codes: Vec<String> = Vec::new();
    for mut diagnostic in diagnostics {
        require(keys_are(&diagnostic, "reason observed actions"),
            "Provide an operation reason, observed snapshot, and actions; requested context comes from the request.")?;
        text(at(&diagnostic, "reason"), "operation diagnostic reason")?;
        let reason = at(&diagnostic, "reason").str().unwrap_or("").to_string();
        if !codes.contains(&reason) { codes.push(reason); }
        diagnostic.set("requested", json::obj(vec![
            ("candidate", at(&request, "candidate").clone()), ("policy", at(&request, "policy").clone()),
            ("selection_generation", at(&request, "selection_generation").clone()),
            ("promoted_revision_id", at(&request, "expected_promoted_revision_id").clone()),
        ]));
        complete.push(diagnostic);
    }
    require(SCOPE.iter().all(|k| same_at(&request, &checked, k)), "Promotion request and checked evidence identify different inputs.")?;
    let before = at(&checked, "promoted_revision_id").clone();
    if outcome == "promoted" {
        require(at(&checked, "artifacts").truthy(), "No deliverable artifacts are available for this target.")?;
        require(at(&checked, "promotion_ready").truthy(), "Required evidence or reviews are unsatisfied.")?;
        require(same(at(&request, "expected_promoted_revision_id"), &before), "Accepted target changed; reconcile before another promotion.")?;
        require(same(&after, at(at(&request, "candidate"), "revision_id")), "Promotion must name the exact requested candidate.")?;
    } else {
        require(same(&after, &before), "A refused attempt cannot advance the accepted target.")?;
        require(at(&checked, "blockers").truthy() || !codes.is_empty(), "A refusal must explain its blockers or reason.")?;
    }
    let mut record = Json::Obj(copy(&request, &BOUND));
    record.set("request_sha256", at(&request, "content_sha256").clone());
    record.set("lifecycle", "completed".into());
    record.set("outcome", outcome.into());
    record.set("validation_state", at(&checked, "validation_state").clone());
    record.set("promoted_revision_before", before);
    record.set("promoted_revision_after", after);
    record.set("candidate_retained", true.into());
    record.set("blockers", at(&checked, "blockers").clone());
    record.set("warnings", at(&checked, "warnings").clone());
    record.set("reason_codes", json::arr(codes));
    record.set("operation_diagnostics", Json::Arr(complete));
    record.set("check_receipt_sha256", at(&checked, "content_sha256").clone());
    record.set("review_states", at(&checked, "review_states").clone());
    record.set("verified_artifacts", if outcome == "promoted" { at(&checked, "artifacts").clone() } else { Json::Arr(Vec::new()) });
    seal("promotion_receipt", record)
}
