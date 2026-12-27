//! core_build.py: validated metrics and delivery readiness.
use base::json::{self, Json};
use base::{paths, shlex};
use geom_base::{list, Shape};
use geom_validation as validation;
use std::path::Path;
use std::time::Instant;

fn text<'a>(row: &'a Json, key: &str) -> Option<&'a str> { row.get(key).and_then(|v| v.str()) }

/// `delivery_readiness`: every gating layer has to pass, whatever the profile.
pub fn delivery_readiness(report: &Json, artifact_sha256: Option<&str>) -> Json {
    let layers = report.get("layers");
    let layer = |name: &str| layers.and_then(|l| l.get(name));
    let mut required: Vec<&str> = validation::LAYERS.iter().filter(|l| l.1).map(|l| l.0).collect();
    if layer("structure").and_then(|s| s.get("gates")).map(|g| g.truthy()).unwrap_or(false) || text(report, "first_failure") == Some("structure") { required.push("structure"); }
    let mut reasons: Vec<String> = Vec::new();
    for name in required {
        let status = layer(name).and_then(|l| l.get("status")).and_then(|s| s.str()).unwrap_or("skipped");
        if status != "pass" {
            let suffix = match status { "skipped" => "not_checked", "fail" => "failed", other => other };
            reasons.push(format!("{}_{}", name, suffix));
        }
    }
    if reasons.is_empty() && report.get("is_valid").and_then(|v| v.bool()) != Some(true) { reasons.push("validation_not_passed".to_string()); }
    let mut result = json::obj(vec![("ready", reasons.is_empty().into()), ("profile", report.get("profile").cloned().unwrap_or(Json::Null)), ("blocking_reasons", json::arr(reasons))]);
    if let Some(sha) = artifact_sha256 { result.set("artifact_sha256", sha.into()); }
    result
}

/// `readiness_message`.
pub fn readiness_message(readiness: &Json) -> String {
    if readiness.get("ready").map(|r| r.truthy()).unwrap_or(false) {
        return "The STEP passed every required geometry check. Verify task requirements and review the model before delivery; geometry readiness is not task acceptance.".to_string();
    }
    let labels: Vec<String> = list(readiness, "blocking_reasons").iter().filter_map(|r| r.str()).map(|reason| {
        for suffix in ["not_checked", "failed", "timeout", "error", "blocked"] {
            if let Some(head) = reason.strip_suffix(suffix).and_then(|h| h.strip_suffix("_")) {
                return format!("{} ({})", head.replace("_", " "), suffix.replace("_", " "));
            }
        }
        reason.replace("_", " ")
    }).collect();
    format!("Intermediate artifact; not ready for delivery. Blocking geometry checks: {}. Complete deliverable validation before delivery. Intentional surfaces may remain intermediate; command success does not waive these checks.", labels.join(", "))
}

/// `file_sha256`. The error is `str(OSError)` as far as it matters.
pub fn file_sha256(path: &str) -> Result<String, String> { std::fs::read(path).map(|data| geom_base::sha256(&data)).map_err(|e| format!("{}: {}", path, e)) }

/// `file_delivery_readiness`: the report bound to the bytes that were checked.
pub fn file_delivery_readiness(report: &Json, path: &str) -> Result<Json, String> {
    let sha = file_sha256(path)?;
    Ok(delivery_readiness(report, Some(sha.as_str())))
}

/// `apply_validation`: `is_valid`, `validity_errors` and `reliable` from the report.
pub fn apply_validation(metrics: &mut Json, report: &Json) {
    let layers = report.get("layers");
    let layer = |name: &str| layers.and_then(|l| l.get(name));
    metrics.set("is_valid", report.get("is_valid").cloned().unwrap_or(Json::Null));
    match layer("brep_check").and_then(|l| l.get("errors")).filter(|e| e.truthy()) {
        Some(errors) => metrics.set("validity_errors", errors.clone()),
        None => { metrics.remove("validity_errors"); }
    }
    let solids = layer("structure").and_then(|l| l.get("solid_count")).and_then(|v| v.int()).unwrap_or(0);
    let open = layer("shell_closure").and_then(|l| text(l, "status")) == Some("fail");
    let fallback = metrics.get("volume_measurement").and_then(|m| text(m, "status")) == Some("fallback");
    metrics.set("reliable", (solids >= 1 && !open && !fallback).into());
}

/// `validated_metrics`: (metrics, validation report). With `source_path` the file is validated under the worker budget.
pub fn validated_metrics(shape: Shape, profile: &str, source_path: Option<&str>) -> Result<(Json, Json), String> {
    let mut metrics = geom_metrics::compute(shape, false)?;
    let report = match source_path {
        Some(path) => {
            let mut report = validation::bounded_validate_file(path, profile, None, validation::EVIDENCE_LIMIT, None)?;
            report.remove("timings");
            report
        }
        None => {
            let mut options = validation::Options::new(profile);
            options.shape_metrics = Some(metrics.clone());
            validation::validate_shape(shape, &options)?
        }
    };
    apply_validation(&mut metrics, &report);
    Ok((metrics, report))
}

/// `validate_delivered_step`: the verdict on the written STEP, with `reload_ms` and `delivered_validation_ms` in `timings`.
pub fn validate_delivered_step(step_path: &str, profile: &str, timings: Option<&mut Json>, on_wait: Option<fn(f64)>) -> Result<Json, String> {
    let started = Instant::now();
    let mut report = validation::bounded_validate_file(step_path, profile, None, validation::EVIDENCE_LIMIT, on_wait)?;
    let total = base::pyfmt::round(started.elapsed().as_secs_f64() * 1000.0, 0) as i64;
    let worker = report.remove("timings").unwrap_or(json::obj(vec![]));
    if let Some(timings) = timings {
        let reload = worker.get("reload_ms").cloned();
        if let Some(v) = &reload { timings.set("reload_ms", v.clone()); }
        let loaded = !matches!(text(&report, "first_failure"), Some("file_parse") | Some("kernel_load"));
        if let Some(v) = worker.get("delivered_validation_ms") { timings.set("delivered_validation_ms", v.clone()); }
        else if let (Some(v), true) = (&reload, loaded) { timings.set("delivered_validation_ms", (total - v.int().unwrap_or(0)).max(0).into()); }
        else if text(&report, "worker") == Some("subprocess") { timings.set("delivered_validation_ms", total.into()); }
    }
    Ok(report)
}

/// `annotate_input_provenance`: whether a failed result got its failure from a file that the script loaded.
pub fn annotate_input_provenance(mut report: Json, loaded_files: &[String], profile: &str, cwd: Option<&Path>) -> Result<Json, String> {
    if report.get("is_valid").and_then(|v| v.bool()) != Some(false) || loaded_files.is_empty() { return Ok(report); }
    let failing = text(&report, "first_failure").map(|s| s.to_string());
    let base = cwd.map(|c| c.to_path_buf()).unwrap_or_else(paths::cwd);
    let mut checked: Vec<Json> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in loaded_files {
        let resolved = paths::resolve(&base.join(raw));
        let shown = paths::text(&resolved);
        if seen.contains(&shown) { continue; }
        seen.push(shown.clone());
        if !resolved.is_file() { continue; }
        let input = validation::bounded_validate_file(&shown, profile, None, validation::EVIDENCE_LIMIT, None)?;
        checked.push(json::obj(vec![("path", raw.as_str().into()), ("is_valid", input.get("is_valid").cloned().unwrap_or(Json::Null)),
            ("first_failure", input.get("first_failure").cloned().unwrap_or(Json::Null))]));
    }
    if checked.is_empty() { return Ok(report); }
    let inherited = checked.iter().find(|c| failing.is_some() && text(c, "first_failure") == failing.as_ref().map(|s| s.as_str())).cloned();
    let layer_text = failing.clone().unwrap_or("validation".to_string()).replace("_", " ");
    report.set("inputs_checked", Json::Arr(checked.clone()));
    let message = text(&report, "message").unwrap_or("").to_string();
    match inherited {
        Some(input) => {
            let path = text(&input, "path").unwrap_or("").to_string();
            let argument = shlex::quote(&path);
            report.set("inherited_from_input", input.clone());
            report.set("message", format!("{} The loaded input {} already fails {}; this run did not introduce the failure.", message, path, layer_text).trim().into());
            report.set("suggestion", format!("Repair or replace the input file rather than the edit: run `agentcad inspect {} --ids` to see its defect. The deliverable gate will keep failing until the input itself passes.", argument).into());
            report.set("repairs", json::arr(vec![json::obj(vec![
                ("kind", "repair_or_replace_input".into()), ("changes_intent", false.into()),
                ("why", format!("The input file already fails {} before this script runs, so no change to the script's operations can make the result pass.", layer_text).into()),
                ("how", format!("Inspect the input (`agentcad inspect {} --ids`), repair it in its source tool or request a corrected export, then rerun the script against the repaired file.", argument).into()),
                ("precondition", "The failing layer and entities are the input's own, as inputs_checked shows.".into()),
                ("applicability", "diagnosed".into()),
                ("evidence", json::obj(vec![("layer", failing.into()), ("input", input)])),
            ])]));
        }
        None => {
            report.set("inherited_from_input", false.into());
            let passing: Vec<&str> = checked.iter().filter_map(|c| text(c, "path")).collect();
            report.set("message", format!("{} The loaded input ({}) passes {}; this run introduced the failure.", message, passing.join(", "), layer_text).trim().into());
        }
    }
    Ok(report)
}

/// `reliability_warning`.
pub fn reliability_warning(metrics: &Json) -> Option<&'static str> {
    if metrics.get("reliable").map(|r| r.truthy()).unwrap_or(true) { return None; }
    if metrics.get("volume_measurement").and_then(|m| text(m, "status")) == Some("fallback") {
        return Some("Occupied-volume measurement failed. volume and center_of_mass are estimates from the original members and may double-count overlapping material (reliable: false). surface_area remains the sum of the original members' surface areas. Geometry validity is reported separately in validation.");
    }
    Some("volume, surface_area, and center_of_mass are not physical quantities here: the shape has no closed solid (reliable: false).")
}

/// `validation_warning`: a line for a verdict that could not be reached.
pub fn validation_warning(report: &Json) -> Option<String> {
    if !report.get("is_valid").map(|v| v.is_null()).unwrap_or(true) { return None; }
    let layer = text(report, "undetermined_layer").filter(|l| !l.is_empty()).unwrap_or("a validation layer");
    let budget = report.get("budget_s").and_then(|b| b.num()).filter(|b| *b != 0.0).map(|b| format!(" within its {}s budget", base::pyfmt::general(b))).unwrap_or_default();
    Some(format!("Validation could not finish: {} did not complete{}, so is_valid is null. The version was saved; rerun with a larger AGENTCAD_VALIDATION_TIMEOUT_S (or AGENTCAD_MESH_VALIDATION_TIMEOUT_S for the mesh layer alone) or inspect the file to get a verdict.", layer.replace("_", " "), budget))
}

/// `invalid_geometry_payload`: the response for a shape that is definitely invalid.
pub fn invalid_geometry_payload(command: &str, metrics: &Json, report: Option<&Json>) -> Option<Json> {
    if metrics.get("is_valid").and_then(|v| v.bool()) != Some(false) { return None; }
    let (message, suggestion) = match report {
        Some(report) => (
            format!("The final CAD geometry is not deliverable and was not saved as a successful version. {}", text(report, "message").unwrap_or("")).trim().to_string(),
            text(report, "suggestion").filter(|s| !s.is_empty()).unwrap_or("Repair the source so it produces a closed, valid solid before retrying.").to_string(),
        ),
        None => {
            let errors: Vec<&str> = list(metrics, "validity_errors").iter().filter_map(|e| e.str()).collect();
            let detail = if errors.is_empty() { String::new() } else { format!(" Checks: {}.", errors.join(", ")) };
            (format!("The final CAD geometry is invalid and was not saved as a successful version.{}", detail),
                if errors.is_empty() { "Repair the source so it produces a closed, valid solid before retrying." } else { "Repair the reported validity errors in the source geometry before retrying." }.to_string())
        }
    };
    let mut payload = json::obj(vec![("command", command.into()), ("status", "invalid_geometry".into()), ("message", message.into()), ("suggestion", suggestion.into()),
        ("metrics", metrics.clone()), ("version_recorded", false.into()), ("current_advanced", false.into())]);
    if let Some(report) = report {
        payload.set("validation", report.clone());
        payload.set("first_failure", report.get("first_failure").cloned().unwrap_or(Json::Null));
        payload.set("validation_profile", report.get("profile").cloned().unwrap_or(Json::Null));
    }
    Some(payload)
}
