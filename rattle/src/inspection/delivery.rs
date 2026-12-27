//! inspection_delivery.py: default and caller-supplied budgets for complete inspection responses.
use crate::report::{compact_report, estimated_tokens};
use crate::snapshots::SnapshotStore;
use crate::{Delivery, Failure};
use base::json::{self, Json};
use base::{paths, shlex};
use project::Layout;
use std::path::Path;

pub const RESERVE: i64 = 32;

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// Match the JSON actually emitted, with its spaces and escapes.
pub fn estimate(payload: &Json) -> i64 { (payload.dumps().len() as i64 + 2) / 3 }

fn file_digest(path: &str) -> Result<String, Failure> {
    std::fs::read(path).map(|d| geom_base::sha256(&d)).map_err(|e| crate::util::io(e, Path::new(path)))
}

/// `policy_values`
pub fn policy_values(values: &Json) -> Result<Option<Json>, String> {
    let keys = ["context_window", "response_budget", "response_text_budget", "image_budget", "vision_profile"];
    if keys.iter().all(|k| values.some(k).is_none()) { return Ok(None); }
    for key in &keys[..4] {
        if let Some(value) = values.some(key) {
            let least = if *key == "image_budget" { 0 } else { 1 };
            if !matches!(value, Json::Int(v) if *v >= least) {
                return Err(format!("{} must be {} integer tokens.", key, if *key == "image_budget" { "nonnegative" } else { "positive" }));
            }
        }
    }
    let mut profile = field(values, "vision_profile");
    if let Json::Str(s) = &profile {
        profile = json::parse(s).map_err(|_| "vision_profile must be JSON with name and tokens_per_image.".to_string())?;
    }
    if !profile.is_null() {
        let name = profile.get("name").and_then(|n| n.str());
        let fits = profile.is_obj() && profile.entries().len() == 2
            && name.map(|n| !n.trim().is_empty() && n.chars().count() <= 80).unwrap_or(false)
            && matches!(profile.get("tokens_per_image"), Some(Json::Int(v)) if *v >= 1);
        if !fits { return Err("vision_profile needs only name (1..80 characters) and positive integer tokens_per_image for one 1024-square sheet.".to_string()); }
    }
    let mut out = json::obj(keys[..4].iter().map(|k| (*k, field(values, k))).collect());
    out.set("vision_profile", profile);
    Ok(Some(out))
}

/// `_report`: whether the report is under `inspection` (false), is the payload itself (true), or is absent.
fn report_of(payload: &Json) -> Option<bool> {
    if payload.get("inspection").map(|i| i.is_obj()).unwrap_or(false) { return Some(false); }
    if payload.get("media_summary").is_some() && payload.get("inventory").is_some() { return Some(true); }
    None
}
fn report<'a>(payload: &'a Json) -> Option<&'a Json> {
    match report_of(payload) { Some(true) => Some(payload), Some(false) => payload.get("inspection"), None => None }
}
fn report_mut<'a>(payload: &'a mut Json) -> Option<&'a mut Json> {
    match report_of(payload) { Some(true) => Some(payload), Some(false) => payload.get_mut("inspection"), None => None }
}

/// The `response_snapshot.retrieve` command.
fn retrieve(baseline: &str, id: &str, layout: &Layout) -> String {
    shlex::join(&["agentcad", "inspect", baseline, "--report", "--response-snapshot", id, "--build-dir", &paths::text(&layout.build_root)]
        .iter().map(|s| s.to_string()).collect::<Vec<String>>())
}

pub fn save_snapshot(payload: &Json, layout: &Layout, delivery: &Delivery) -> Result<Json, Failure> {
    let step = payload.get("outputs").and_then(|o| o.get("step")).and_then(|s| s.str()).filter(|s| !s.is_empty()).unwrap_or(&delivery.source);
    let baseline = crate::util::resolve(step);
    let sha: Json = if Path::new(&baseline).is_file() { file_digest(&baseline)?.into() } else { Json::Null };
    let body = json::obj(vec![("schema_version", Json::Int(1)), ("project_root", paths::text(&layout.project_root).into()),
        ("build_root", paths::text(&layout.build_root).into()), ("baseline", baseline.as_str().into()), ("baseline_sha256", sha.clone()),
        ("exit_code", Json::Int(delivery.exit_code as i64)), ("response_path_base", paths::text(&paths::cwd()).into()),
        ("source_argument", delivery.argument.as_str().into()), ("payload", payload.clone())]);
    let expected = payload.get("geometry_manifest").and_then(|g| g.get("baseline_sha256")).filter(|v| v.truthy())
        .or_else(|| report(payload).and_then(|r| r.some("baseline_sha256")));
    if let Some(expected) = expected {
        if expected != &sha { return Err(Failure::value("Baseline changed before response snapshot publication.".to_string())); }
    }
    let mut reference = SnapshotStore::new(layout)?.publish(body)?;
    let command = retrieve(&baseline, text(&reference, "id"), layout);
    reference.set("retrieve", command.into());
    Ok(reference)
}

/// `_canonical_action`: a known CAD command, made to run from any folder.
fn canonical_action(action: &str, layout: &Layout, baseline: &str, origin: &str, source_argument: &str) -> String {
    let words = match crate::words::split(action) { Some(w) => w, None => return action.to_string() };
    if words.len() < 3 || words[0].as_str() != "agentcad" || !["inspect", "measure", "view"].iter().any(|v| *v == words[1].as_str()) || words[2].is_empty() {
        return action.to_string();
    }
    let at = |operand: &str| crate::util::resolve(&crate::util::join(origin, operand));
    let target = at(&words[2]);
    if target != crate::util::resolve(baseline) && target != at(source_argument) { return action.to_string(); }
    let suffix = &action[after_words(action, 3)..];
    let suffix = suffix.trim_start();
    let has_build_root = words[3..].iter().take_while(|w| w.as_str() != "\u{2014}").any(|w| w.as_str() == "--build-dir" || w.starts_with("--build-dir="));
    let mut command = format!("agentcad {} {}", words[1], shlex::quote(&target));
    if !has_build_root { command.push_str(&format!(" --build-dir {}", shlex::quote(&paths::text(&layout.build_root)))); }
    if suffix.is_empty() { command } else { format!("{} {}", command, suffix) }
}

/// Where the first `count` shell words end.
fn after_words(line: &str, count: usize) -> usize {
    let (mut words, mut inside, mut escaped) = (0, false, false);
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        if escaped { escaped = false; continue; }
        match quote {
            Some(q) => { if c == q { quote = None; } else if c == '\\' && q == '"' { escaped = true; } }
            None => {
                if c.is_ascii_whitespace() {
                    if inside { words += 1; inside = false; if words == count { return i; } }
                    continue;
                }
                inside = true;
                if c == '"' || c == '\'' { quote = Some(c); } else if c == '\\' { escaped = true; }
            }
        }
    }
    line.len()
}

fn canonical(payload: Json, layout: &Layout, baseline: &str, origin: &str, source_argument: &str) -> Json {
    let mut elsewhere = layout.clone();
    elsewhere.source = "command".to_string();
    let mut result = crate::presentation::format_response(payload, &elsewhere);
    if let Some(r) = report_mut(&mut result) {
        for key in ["manifest", "report", "bundle", "image_root"] {
            let path = r.get("inventory").and_then(|i| i.get(key)).and_then(|p| p.str()).map(|p| crate::util::resolve(&crate::util::join(origin, p)));
            if let Some(path) = path { if let Some(inventory) = r.get_mut("inventory") { inventory.set(key, path.into()); } }
        }
    }
    let map = |container: &mut Json| {
        if let Some(Json::Arr(actions)) = container.get_mut("next_actions") {
            for action in actions.iter_mut() {
                if let Json::Str(s) = action { *s = canonical_action(s, layout, baseline, origin, source_argument); }
            }
        }
    };
    let nested = report_of(&result) == Some(false);
    map(&mut result);
    // A flat report is the payload itself, and Python maps it a second time.
    if nested { if let Some(r) = result.get_mut("inspection") { map(r); } }
    else if report_of(&result) == Some(true) { map(&mut result); }
    result
}

/// `read_snapshot`: (payload, exit status, the reference).
pub fn read_snapshot(snapshot_id: &str, file: &str, layout: &Layout) -> Result<(Json, i32, Json), Failure> {
    let (body, mut reference) = SnapshotStore::new(layout)?.read(snapshot_id)?;
    let need = |key: &str| body.get(key).cloned().ok_or_else(|| Failure::new("KeyError", format!("'{}'", key)));
    let baseline = need("baseline")?.str().unwrap_or("").to_string();
    if need("project_root")?.str() != Some(paths::text(&layout.project_root).as_str()) || need("build_root")?.str() != Some(paths::text(&layout.build_root).as_str())
        || baseline != crate::util::resolve(file) {
        return Err(Failure::value("Response snapshot belongs to another baseline or project/build root.".to_string()));
    }
    let sha = need("baseline_sha256")?;
    if !sha.is_null() && sha.str() != Some(file_digest(file)?.as_str()) {
        return Err(Failure::value("Baseline changed since this response snapshot; restore the original geometry.".to_string()));
    }
    reference.set("retrieve", retrieve(&baseline, snapshot_id, layout).into());
    let mut materialized = need("payload")?;
    let original = report(&materialized).and_then(|r| r.get("budget")).map(|b| geom_base::int(b, "text_tokens"));
    let set_budget = |payload: &mut Json, value: i64| {
        if let Some(budget) = report_mut(payload).and_then(|r| r.get_mut("budget")) { budget.set("text_tokens", value.into()); }
    };
    if original.is_some() { set_budget(&mut materialized, i64::MAX); }
    let mut payload = canonical(materialized, layout, &baseline, need("response_path_base")?.str().unwrap_or(""), need("source_argument")?.str().unwrap_or(""));
    if let Some(flat) = report_of(&payload) {
        let original = original.unwrap_or(0);
        if let Some(r) = report_mut(&mut payload) {
            let estimate = estimated_tokens(r);
            if let Some(budget) = r.get_mut("budget") {
                budget.set("original_text_tokens", original.into());
                budget.set("snapshot_retrieval", true.into());
                budget.set("text_tokens", original.max(estimate + 64).into());
            }
        }
        // The estimate above was made while the budget still held the placeholder, as in Python.
        let compact = compact_report(report(&payload).unwrap_or(&Json::Null))?;
        if flat { payload.update(compact); } else { payload.set("inspection", compact); }
    }
    payload.set("snapshot_command", field(&payload, "command"));
    payload.set("command", "inspect".into());
    payload.set("historical_response", true.into());
    if let Some(advanced) = payload.get("current_advanced").cloned() {
        payload.set("recorded_current_advanced", advanced);
        payload.set("current_advanced", false.into());
    }
    payload.set("response_snapshot", reference.clone());
    let exit = need("exit_code")?.int().unwrap_or(0) as i32;
    Ok((payload, exit, reference))
}

fn keep(data: &Json, keys: &[&str]) -> Json {
    Json::Obj(data.entries().iter().filter(|(k, _)| keys.iter().any(|w| *w == k.as_str())).cloned().collect())
}

fn keep_field(payload: &mut Json, key: &str, keys: &[&str]) {
    if let Some(value) = payload.get(key).filter(|v| v.is_obj()) { let kept = keep(value, keys); payload.set(key, kept); }
}

fn cut(text: &str, length: usize) -> String { text.chars().take(length).collect() }

/// `_summarize`: decisions and their evidence references ahead of optional detail.
fn summarize(payload: &mut Json) {
    let checks = payload.get("intent_validation").filter(|i| i.is_obj()).and_then(|i| i.get("checks")).and_then(|c| match c { Json::Arr(v) => Some(v.clone()), _ => None });
    if let Some(checks) = checks {
        let mut statuses: Vec<Json> = Vec::new();
        for c in &checks { let s = field(c, "status"); if !statuses.contains(&s) { statuses.push(s); } }
        statuses.sort_by_key(|s| geom_base::py_str(s));
        let counts = Json::Obj(statuses.iter().map(|s| (if s.is_null() { "null".to_string() } else { geom_base::py_str(s) },
            checks.iter().filter(|c| &field(c, "status") == s).count().into())).collect());
        let mut out = keep(&field(payload, "intent_validation"), &["status", "artifact_sha256"]);
        out.set("checks_total", checks.len().into());
        out.set("counts", counts);
        out.set("details_at", payload.get("response_snapshot").map(|s| field(s, "retrieve")).unwrap_or(Json::Null));
        payload.set("intent_validation", out);
    }
    if let Some(v) = payload.get("validation") { let kept = keep(v, &["profile", "is_valid", "first_failure", "undetermined_layer"]); payload.set("validation", kept); }
    if let Some(v) = payload.get("metrics") {
        let kept = keep(v, &["dimensions", "volume", "surface_area", "face_count", "edge_count", "is_valid", "reliable"]);
        payload.set("metrics", kept);
    }
    if let Some(v) = payload.get("outputs") {
        let kept = keep(v, &["step", "geometry_manifest", "inspection_report", "inspection_bundle", "inspection_image"]);
        payload.set("outputs", kept);
    }
    keep_field(payload, "geometry_manifest", &["manifest_id", "baseline_sha256", "version", "path", "counts", "sample_ids", "recognition"]);
    for key in ["accepted_version_before", "accepted_version_after"] { keep_field(payload, key, &["version", "label", "path", "status"]); }
    if let Some(change) = payload.get("change").filter(|c| c.is_obj()).cloned() {
        let mut kept = keep(&change, &["revision_id", "parent_revision_id", "status", "request", "receipt", "geometry", "validation_checks"]);
        if let Some(checks) = kept.get("validation_checks").filter(|c| c.is_obj()).cloned() {
            let mut short = keep(&checks, &["lifecycle", "validation_state", "promotion_ready", "counts"]);
            for (name, source) in [("checks_total", "checks"), ("blockers_total", "blockers"), ("warnings_total", "warnings")] {
                short.set(name, geom_base::list(&checks, source).len().into());
            }
            short.set("details_at", field(&change, "receipt"));
            kept.set("validation_checks", short);
        }
        payload.set("change", kept);
    }
    if let Some(job) = payload.get("inspection_job").filter(|j| j.truthy()).cloned() {
        let mut short = keep(&job, &["id", "version", "status", "worker_running", "cancel_requested", "manifest_id", "analysis_revision", "recognition", "request", "checkpoints", "stages", "actions", "message"]);
        if let Some(message) = job.get("message").and_then(|m| m.str()) {
            if message.chars().count() > 240 { short.set("message", cut(message, 240).into()); short.set("message_truncated", true.into()); }
        }
        let status = text(&job, "status");
        let selected = if status == "running" || status == "queued" { "wait" }
            else if ["failed", "stopped", "canceled", "resource_limit"].iter().any(|s| *s == status) { "resume" } else { "status" };
        short.set("actions", keep(&field(&job, "actions"), &[selected]));
        let stages: Vec<(String, Json)> = job.get("stages").map(|s| s.entries().iter().filter(|(_, row)| text(row, "status") != "complete").cloned().collect()).unwrap_or_default();
        short.set("stages", Json::Obj(stages));
        payload.set("inspection_job", short);
    }
    for key in ["artifacts", "viewer_context", "viewer_glb", "viewer", "project_viewer", "viewer_capabilities", "context", "preview", "diff", "comparison_phases", "created", "tool_version", "source", "scaffold", "hint", "inspection_image"] {
        payload.remove(key);
    }
    if let Some(r) = report_mut(payload) { r.remove("provenance"); }
    if let Some(Json::Arr(actions)) = payload.get_mut("next_actions") { actions.truncate(1); }
    if let Some(message) = payload.get("message").and_then(|m| m.str()).map(|m| m.to_string()) {
        if message.chars().count() > 240 { payload.set("message", cut(&message, 240).into()); payload.set("message_truncated", true.into()); }
    }
    if let Some(warnings) = payload.get("warnings").filter(|w| w.truthy()).map(|w| w.items().to_vec()) {
        if let Some(first) = warnings.first() {
            payload.set("warnings", json::arr(vec![cut(&geom_base::py_str(first), 240)]));
            payload.set("warnings_omitted", (warnings.len() - 1).into());
        }
    }
}

fn pop(value: Option<&mut Json>) -> bool { match value { Some(Json::Arr(v)) => v.pop().is_some(), _ => false } }

fn trim_report(payload: &mut Json) -> bool {
    let r = match report_mut(payload) { Some(r) => r, None => return false };
    let truncated = |r: &mut Json| { if let Some(b) = r.get_mut("budget") { b.set("truncated", true.into()); } };
    for group in ["features", "parts"] {
        if pop(r.get_mut("samples").and_then(|s| s.get_mut(group))) { truncated(r); return true; }
    }
    if pop(r.get_mut("parts")) { truncated(r); return true; }
    if let Some(model) = r.get_mut("model") { if model.remove("bbox").is_some() { return true; } }
    false
}

/// `_minimum`: condenses evidence references and keeps the acceptance and progress decisions.
fn minimum(payload: &mut Json) {
    for key in ["accepted_version_before", "accepted_version_after"] { keep_field(payload, key, &["version", "label", "status"]); }
    if let Some(promotion) = payload.get("promotion").filter(|p| p.is_obj()) {
        let mut short = keep(promotion, &["kind", "outcome", "lifecycle", "request_key", "target_id", "validation_state", "reason_codes", "promoted_revision_before", "promoted_revision_after"]);
        short.set("summarized", true.into());
        payload.set("promotion", short);
    }
    if let Some(change) = payload.get("change").filter(|c| c.is_obj()) {
        let mut keys = vec!["revision_id", "status", "receipt", "validation_checks"];
        if !payload.get("outputs").and_then(|o| o.get("step")).map(|s| s.truthy()).unwrap_or(false) { keys.push("geometry"); }
        let short = keep(change, &keys);
        payload.set("change", short);
    }
    if let Some(job) = payload.get("inspection_job").filter(|j| j.truthy()).cloned() {
        let mut short = keep(&job, &["id", "version", "manifest_id", "analysis_revision", "recognition", "status", "worker_running", "cancel_requested", "actions", "stages", "message", "message_truncated"]);
        let stages: Vec<(String, Json)> = job.get("stages").map(|s| s.entries().iter().map(|(n, row)| (n.clone(), keep(row, &["status", "completed_artifacts"]))).collect()).unwrap_or_default();
        short.set("stages", Json::Obj(stages));
        payload.set("inspection_job", short);
    }
    keep_field(payload, "idempotency", &["key", "request_id", "state", "replayed"]);
    keep_field(payload, "geometry_manifest", &["manifest_id", "baseline_sha256", "path", "counts", "recognition"]);
    keep_field(payload, "outputs", &["step"]);
    let snapshot = keep(&field(payload, "response_snapshot"), &["id", "path", "retrieve", "retention"]);
    payload.set("response_snapshot", snapshot);
    for key in ["next_actions", "original_filename", "sha256", "import_request", "promotion_request_key", "build_root_source", "metrics", "validation"] { payload.remove(key); }
    let found = match report(payload) { Some(r) => r.clone(), None => return };
    if payload.get("inspection_job").map(|j| j.truthy()).unwrap_or(false) {
        if let Some(job) = payload.get_mut("inspection_job") {
            for key in ["version", "manifest_id", "analysis_revision", "recognition"] {
                if field(job, key) == field(&found, key) { job.remove(key); }
            }
            if text(job, "status") == "complete" { job.set("actions", json::obj(vec![])); }
        }
    }
    if let Some(geometry) = payload.get_mut("geometry_manifest").filter(|g| g.is_obj()) {
        for key in ["counts", "recognition"] { if field(geometry, key) == field(&found, key) { geometry.remove(key); } }
    }
    if let Some(quality) = report_mut(payload).and_then(|r| r.get_mut("quality")) {
        if let Some(layers) = quality.get("layers").filter(|l| l.is_obj()).cloned() {
            let passed = layers.entries().iter().filter(|(_, v)| v.str() == Some("pass")).count() as i64;
            let before = geom_base::int(quality, "layers_omitted");
            quality.set("layers_omitted", (before + passed).into());
            quality.set("layers", Json::Obj(layers.entries().iter().filter(|(_, v)| v.str() != Some("pass")).cloned().collect()));
        }
    }
    let retrievable = payload.get("response_snapshot").and_then(|s| s.get("retrieve")).map(|r| r.truthy()).unwrap_or(false);
    if retrievable { if let Some(s) = payload.get_mut("response_snapshot") { s.remove("path"); } }
    let manifest = payload.get("geometry_manifest").map(|g| g.truthy()).unwrap_or(false);
    if let Some(r) = report_mut(payload) {
        let mut keys = vec!["report", "retrieve"];
        if !manifest { keys.push("manifest"); }
        if r.get("media").map(|m| m.truthy()).unwrap_or(false) { keys.push("image_root"); }
        let inventory = keep(&field(r, "inventory"), &keys);
        r.set("inventory", inventory);
        r.remove("next_actions");
        let budget = keep(&field(r, "budget"), &["scope", "text_tokens", "max_images", "transport_reserve_tokens", "truncated", "media_omitted_by_text"]);
        r.set("budget", budget);
    }
}

fn set_media(payload: &mut Json, original: &[Json], count: usize) -> Result<(), Failure> {
    let flat = match report_of(payload) { Some(f) => f, None => return Ok(()) };
    let compact = {
        let r = match report_mut(payload) { Some(r) => r, None => return Ok(()) };
        r.set("media", Json::Arr(original[..count.min(original.len())].to_vec()));
        let prepared = r.get("media_summary").map(|s| geom_base::int(s, "prepared")).unwrap_or(0);
        let prior_text = r.get("budget").map(|b| geom_base::int(b, "media_omitted_by_text")).unwrap_or(0);
        let prior_other = r.get("media_summary").map(|s| geom_base::int(s, "omitted")).unwrap_or(0) - prior_text;
        if let Some(s) = r.get_mut("media_summary") {
            s.set("returned", count.into());
            s.set("omitted", (prior_other + prepared - count as i64).into());
        }
        if let Some(b) = r.get_mut("budget") { b.set("media_omitted_by_text", (prepared - count as i64).into()); }
        // The report's own accounting and required references apply here too.
        compact_report(r)?
    };
    if flat { payload.update(compact); } else { payload.set("inspection", compact); }
    Ok(())
}

fn set_audit(result: &mut Json, key: &str, value: Json) { if let Some(a) = result.get_mut("delivery") { a.set(key, value); } }
fn audit_int(result: &Json, key: &str) -> Option<i64> { result.get("delivery").and_then(|a| a.get(key)).and_then(|v| v.int()) }

/// `constrain`: the final projection. It is safe to repeat after a transport adds fields.
pub fn constrain(payload: &Json, requested: &Json, reference: &Json, delivered: bool) -> Result<Json, Failure> {
    let mut result = payload.clone();
    let previous = result.remove("delivery").unwrap_or_else(|| json::obj(vec![]));
    if report_of(&result) == Some(true) {
        // The flat report owns its own estimate, so the new audit stays outside it.
        let mut outer = Vec::new();
        for key in ["_exit_code", "via", "project_root", "build_root", "build_root_source", "response_snapshot",
            "historical_response", "snapshot_command", "current_advanced", "recorded_current_advanced", "experimental_inspect"] {
            if let Some(v) = result.remove(key) { outer.push((key.to_string(), v)); }
        }
        let mut wrapped = json::obj(vec![("command", field(&result, "command")), ("status", field(&result, "status"))]);
        wrapped.set("inspection", result);
        wrapped.update(Json::Obj(outer));
        result = wrapped;
    }
    let found = report(&result);
    let original: Vec<Json> = found.map(|r| geom_base::list(r, "media").to_vec()).unwrap_or_default();
    let prepared = found.and_then(|r| r.get("media_summary")).map(|s| geom_base::int(s, "prepared")).unwrap_or(0);
    let already: Vec<Json> = previous.get("media").map(|m| geom_base::list(m, "omitted_ids").to_vec()).unwrap_or_default();
    let number = |key: &str| requested.some(key).and_then(|v| v.int());
    let profile: Option<i64> = requested.some("vision_profile").map(|p| geom_base::int(p, "tokens_per_image"));
    let combined = number("response_budget").or_else(|| number("context_window").map(|w| w / 20));
    let default_text = combined.unwrap_or(2000);
    let mut text_limit = number("response_text_budget").filter(|v| *v != 0).unwrap_or(default_text);
    if let Some(c) = combined { text_limit = text_limit.min(c); }
    let image_limit = number("image_budget");
    let unknown = profile.is_none() && (combined.is_some() || image_limit.is_some());
    let mut count = if delivered && !unknown { original.len() } else { 0 };
    let mut reason = if unknown { "vision_profile_required" } else if !delivered { "image_delivery_failed" } else { "token_budget" };
    if image_limit == Some(0) && delivered { reason = "image_budget_zero"; }
    if let (Some(tokens), Some(limit)) = (profile, image_limit) { count = count.min((limit / tokens) as usize); }
    result.set("response_snapshot", reference.clone());
    result.set("delivery", json::obj(vec![("scope", "complete_response".into()), ("requested", requested.clone()),
        ("limits", json::obj(vec![("text_tokens", text_limit.into()), ("image_tokens", image_limit.into()), ("combined_tokens", combined.into())])),
        ("target_source", if number("response_budget").is_some() { "explicit_response_budget" } else if combined.is_some() { "context_window_5_percent" } else { "text_fallback" }.into()),
        ("text_estimation", "ceil(emitted JSON UTF-8 bytes / 3)".into()), ("transport_reserve_tokens", RESERVE.into()),
        ("vision_estimation", if profile.is_some() { "caller_supplied_fixed_1024_square" } else { "unknown" }.into()),
        ("estimated_text_tokens", Json::Int(0)), ("estimated_image_tokens", Json::Null), ("estimated_combined_tokens", Json::Null),
        ("budget_satisfied", true.into()), ("status", "complete".into()),
        ("truncated", previous.get("truncated").map(|t| t.truthy()).unwrap_or(false).into()),
        ("media", json::obj(vec![("eligible", (original.len() + already.len()).into()), ("prepared", prepared.into()), ("returned", count.into()),
            ("omitted_ids", Json::Arr(Vec::new())), ("omission_reason", Json::Null)]))]));
    let (mut summarized, mut minimized) = (false, false);
    loop {
        set_media(&mut result, &original, count)?;
        count = report(&result).map(|r| geom_base::list(r, "media").len()).unwrap_or(0);
        let mut omitted = already.clone();
        for m in original.iter().skip(count) { let id = field(m, "id"); if !omitted.contains(&id) { omitted.push(id); } }
        let images: Option<i64> = match profile { Some(t) => Some(count as i64 * t), None => if count == 0 { Some(0) } else { None } };
        let any = !omitted.is_empty();
        if let Some(media) = result.get_mut("delivery").and_then(|a| a.get_mut("media")) {
            media.set("returned", count.into());
            media.set("omitted_ids", Json::Arr(omitted));
            media.set("omission_reason", if any { reason.into() } else { Json::Null });
        }
        set_audit(&mut result, "estimated_image_tokens", images.into());
        let truncated = result.get("delivery").and_then(|a| a.get("truncated")).map(|t| t.truthy()).unwrap_or(false);
        set_audit(&mut result, "truncated", (truncated || any).into());
        for _ in 0..4 {
            let text_tokens = estimate(&result);
            set_audit(&mut result, "estimated_text_tokens", text_tokens.into());
            set_audit(&mut result, "estimated_combined_tokens", images.map(|i| text_tokens + i).into());
        }
        if audit_int(&result, "estimated_text_tokens").unwrap_or(0) + RESERVE > text_limit {
            set_audit(&mut result, "truncated", true.into());
            if !summarized { summarize(&mut result); summarized = true; continue; }
            if !minimized { minimum(&mut result); minimized = true; continue; }
            if trim_report(&mut result) { continue; }
            if count > 0 { count -= 1; continue; }
            if let Some(inventory) = report_mut(&mut result).and_then(|r| r.get_mut("inventory")) {
                if inventory.remove("image_root").is_some() { continue; }
            }
            // Required identity, status and evidence can't fit. Say so rather than claim the cap was met.
            set_audit(&mut result, "status", "budget_unavailable".into());
            set_audit(&mut result, "budget_satisfied", false.into());
            for _ in 0..4 {
                let text_tokens = estimate(&result);
                set_audit(&mut result, "estimated_text_tokens", text_tokens.into());
                set_audit(&mut result, "estimated_combined_tokens", if images == Some(0) { text_tokens.into() } else { Json::Null });
            }
            return Ok(result);
        }
        if let Some(c) = combined {
            if audit_int(&result, "estimated_combined_tokens").unwrap_or(0) + RESERVE > c {
                // Python's index goes negative here, which drops from the end of the list.
                count = count.saturating_sub(1);
                set_audit(&mut result, "truncated", true.into());
                continue;
            }
        }
        return Ok(result);
    }
}

/// `apply_delivery`. `previous` is the snapshot that this response was read from.
pub fn apply(payload: Json, layout: &Layout, delivery: &Delivery, previous: Option<&Json>) -> Json {
    let requested = delivery.policy.clone();
    let attempt = || -> Result<Json, Failure> {
        let reuse = payload.get("delivery").and_then(|d| d.get("scope")).and_then(|s| s.str()) == Some("complete_response")
            && payload.get("response_snapshot").is_some();
        let reference = if reuse { field(&payload, "response_snapshot") } else {
            match previous { Some(r) => r.clone(), None => save_snapshot(&payload, layout, delivery)? }
        };
        constrain(&payload, &requested, &reference, true)
    };
    match attempt() {
        Ok(result) => result,
        Err(e) => {
            let status = if e.kind.as_str() == "SnapshotResourceLimit" { "resource_limit" } else { "snapshot_unavailable" };
            let ids: Vec<Json> = report(&payload).map(|r| geom_base::list(r, "media").iter().map(|m| field(m, "id")).collect()).unwrap_or_default();
            let mut result = payload.clone();
            result.set("delivery", json::obj(vec![("scope", "complete_response".into()), ("requested", requested.clone()), ("status", status.into()),
                ("budget_satisfied", false.into()), ("message", e.message.as_str().into()), ("estimated_text_tokens", Json::Int(0)),
                ("estimated_image_tokens", Json::Int(0)),
                ("media", json::obj(vec![("eligible", ids.len().into()), ("returned", Json::Int(0)), ("omitted_ids", Json::Arr(ids)), ("omission_reason", status.into())]))]));
            for _ in 0..4 {
                let tokens = estimate(&result);
                set_audit(&mut result, "estimated_text_tokens", tokens.into());
            }
            result
        }
    }
}
