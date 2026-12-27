//! validation.py: named layers, one runner, one report. `validation_worker.py` and `mesh_validation_worker.py`
//! run in a forked copy of the program (worker.rs).
pub mod worker;
pub mod mesh;
pub mod guidance;
use base::json::{self, Json};
use base::{paths, pyfmt};
use geom_base::{ask, int, list, num, point, round4, xyz4, Shape};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const EVIDENCE_LIMIT: usize = 20;
const MESH_INPROCESS_FACE_LIMIT: i64 = 500;
pub const ROUND_TRIP_FULL_FACE_LIMIT: i64 = 500;
pub const ROUND_TRIP_SKIP_REASON: &str = "Not run on the in-memory source above 500 faces; the reloaded STEP runs this layer and its verdict gates.";
pub const VALIDATION_WORKER_MIN_BYTES: u64 = 1_000_000;
/// `LAYERS`: name, and whether it gates.
pub const LAYERS: [(&str, bool); 7] = [("file_parse", true), ("kernel_load", true), ("brep_check", true), ("shell_closure", true),
    ("mesh_manifold", true), ("structure", false), ("advisory", false)];

/// The keyword arguments of `validate_shape`.
#[derive(Clone)]
pub struct Options {
    pub profile: String,
    pub in_process: bool,
    pub mesh_parallel: Option<bool>,
    pub mesh_timeout_s: Option<f64>,
    pub evidence_limit: usize,
    pub skip_layers: Vec<String>,
    pub skip_reason: Option<String>,
    pub shape_metrics: Option<Json>,
    /// A file that gets a line for every finished layer, in place of `on_layer`.
    pub stream: Option<PathBuf>,
}

impl Options {
    pub fn new(profile: &str) -> Options {
        Options { profile: profile.to_string(), in_process: false, mesh_parallel: None, mesh_timeout_s: None, evidence_limit: EVIDENCE_LIMIT,
            skip_layers: Vec::new(), skip_reason: None, shape_metrics: None, stream: None }
    }
}

fn elapsed_ms(started: Instant) -> i64 { pyfmt::round(started.elapsed().as_secs_f64() * 1000.0, 0) as i64 }

fn skipped(message: String) -> Json { json::obj(vec![("status", "skipped".into()), ("message", message.into())]) }
fn passed() -> Json { json::obj(vec![("status", "pass".into()), ("duration_ms", Json::Int(0))]) }
fn status(entry: &Json) -> &str { entry.get("status").and_then(|s| s.str()).unwrap_or("") }

fn append_line(path: &Path, line: &Json) {
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = file.write_all(format!("{}\n", line.dumps()).as_bytes());
    }
}

/// `validate_shape`: runs every layer of the profile and returns the report. The error is Python's `ValueError`.
pub fn validate_shape(shape: Shape, options: &Options) -> Result<Json, String> {
    let profile = options.profile.as_str();
    if profile != "deliverable" && profile != "kernel" { return Err(format!("Unknown validation profile: {}", profile)); }
    let mut unknown: Vec<&str> = options.skip_layers.iter().map(|s| s.as_str()).filter(|s| !LAYERS.iter().any(|l| l.0 == *s)).collect();
    unknown.sort();
    if !unknown.is_empty() { return Err(format!("Unknown validation layers: {}", geom_base::py_list(json::arr(unknown).items()))); }
    let parallel = options.mesh_parallel.unwrap_or(std::env::var("_AGENTCAD_DAEMON_CHILD").map(|v| v.as_str() != "1").unwrap_or(true));

    let mut layers = json::obj(vec![("file_parse", passed()), ("kernel_load", passed())]);
    let mut blocked: Option<&str> = None;
    let mut undetermined: Option<&str> = None;
    let mut skipped_gating: Option<&str> = None;
    for (name, gates) in LAYERS.iter().skip(2).copied() {
        if profile == "kernel" && (name == "shell_closure" || name == "mesh_manifold") {
            layers.set(name, skipped("Not run under the kernel profile.".to_string()));
            continue;
        }
        if options.skip_layers.iter().any(|s| s.as_str() == name) {
            layers.set(name, skipped(options.skip_reason.clone().filter(|r| !r.is_empty()).unwrap_or("Not run on this shape at the caller's request.".to_string())));
            if gates && skipped_gating.is_none() { skipped_gating = Some(name); }
            continue;
        }
        if gates {
            if let Some(reason) = blocked.or(undetermined) {
                layers.set(name, skipped(format!("Not run after {} did not pass.", reason)));
                continue;
            }
        }
        let started = Instant::now();
        let limit = options.evidence_limit;
        let result = match name {
            "brep_check" => brep_check(shape, limit),
            "shell_closure" => shell_closure(shape, limit),
            "mesh_manifold" => mesh_layer(shape, options, parallel),
            "structure" => structure(shape, limit, options.shape_metrics.as_ref()),
            _ => advisory(shape),
        };
        // A layer must never take the report down.
        let mut entry = match result { Ok(e) => e, Err(why) => json::obj(vec![("status", "error".into()), ("message", why.into())]) };
        if entry.get("duration_ms").is_none() { entry.set("duration_ms", elapsed_ms(started).into()); }
        if let Some(path) = &options.stream { append_line(path, &json::obj(vec![("layer", name.into()), ("entry", entry.clone())])); }
        if gates {
            if status(&entry) == "fail" && blocked.is_none() { blocked = Some(name); }
            else if (status(&entry) == "timeout" || status(&entry) == "error") && undetermined.is_none() { undetermined = Some(name); }
        }
        layers.set(name, entry);
    }
    if blocked.is_none() && undetermined.is_none() { undetermined = skipped_gating; }
    Ok(assemble(profile, layers, blocked, undetermined))
}

/// `round_trip_skip_layers`: what `run` leaves out on a large in-memory source.
pub fn round_trip_skip_layers(shape: Shape) -> Result<Vec<String>, String> {
    Ok(if face_count(shape)? <= ROUND_TRIP_FULL_FACE_LIMIT { Vec::new() } else { vec!["brep_check".to_string(), "mesh_manifold".to_string()] })
}

/// `load_failure_report`: the report for a file that never became a shape.
pub fn load_failure_report(layer_name: &str, message: &str, profile: &str) -> Json {
    let mut layers = json::obj(vec![]);
    for (name, _) in LAYERS {
        let entry = if name == layer_name { json::obj(vec![("status", "fail".into()), ("duration_ms", Json::Int(0)), ("message", message.into())]) }
            else if (name == "file_parse" || name == "kernel_load") && name < layer_name { passed() }
            else { skipped(format!("Not run after {} failed.", layer_name)) };
        layers.set(name, entry);
    }
    if layer_name == "kernel_load" { layers.set("file_parse", passed()); }
    assemble(profile, layers, Some(layer_name), None)
}

/// `_assemble`: the verdict, the explanation, the guidance and the repairs.
pub fn assemble(profile: &str, layers: Json, first_failure: Option<&str>, undetermined: Option<&str>) -> Json {
    let is_valid: Json = if first_failure.is_some() { false.into() } else if undetermined.is_some() { Json::Null } else { true.into() };
    let mut report = json::obj(vec![("profile", profile.into()), ("is_valid", is_valid), ("first_failure", first_failure.into()),
        ("undetermined_layer", undetermined.into()), ("layers", layers)]);
    let (message, suggestion) = explain(&report);
    report.set("message", message.into());
    if let Some(s) = suggestion { report.set("suggestion", s.into()); }
    if let Some(guidance) = guidance::diagnostic_guidance(&report) {
        let checks: Vec<&str> = list(&guidance, "next_checks").iter().filter_map(|c| c.str()).collect();
        let joined = checks.join(" ");
        report.set("guidance", guidance.clone());
        report.set("suggestion", joined.into());
    }
    let repairs = guidance::repair_guidance(&report);
    report.set("repairs", repairs);
    report
}

fn face_count(shape: Shape) -> Result<i64, String> { Ok(int(&ask("geom_face_count", shape, vec![])?, "faces")) }

fn pick(items: &[Json], limit: usize) -> Json { Json::Arr(items.iter().take(limit).cloned().collect()) }

fn brep_check(shape: Shape, limit: usize) -> Result<Json, String> {
    let answer = ask("geom_brep_check", shape, vec![])?;
    let ok = answer.get("valid").and_then(|v| v.bool()) == Some(true);
    let entities = list(&answer, "entities");
    Ok(json::obj(vec![("status", if ok { "pass" } else { "fail" }.into()), ("errors", Json::Arr(list(&answer, "errors").to_vec())),
        ("entities", pick(entities, limit)), ("entity_count", entities.len().into()), ("evidence_truncated", (entities.len() > limit).into())]))
}

fn shell_closure(shape: Shape, limit: usize) -> Result<Json, String> {
    let answer = ask("geom_shells", shape, vec![])?;
    let loose = list(&answer, "loose");
    let mut free: Vec<Json> = list(&answer, "free_edges").iter().map(|e| json::obj(vec![
        ("id", int(e, "id").into()), ("length", round4(num(e, "length")).into()),
        ("endpoints", json::arr(vec![xyz4(point(e.get("first"))), xyz4(point(e.get("last")))])), ("face_ids", Json::Arr(list(e, "face_ids").to_vec())),
    ])).collect();
    free.sort_by_key(|e| int(e, "id"));
    let ids: Vec<Json> = free.iter().take(limit).map(|e| Json::Int(int(e, "id"))).collect();
    let open = int(&answer, "open");
    Ok(json::obj(vec![
        ("status", if open == 0 && loose.is_empty() { "pass" } else { "fail" }.into()), ("closed_shell_count", int(&answer, "closed").into()),
        ("open_shell_count", open.into()), ("loose_face_count", loose.len().into()), ("loose_face_ids", pick(loose, limit)),
        ("free_edge_count", free.len().into()), ("free_edge_ids", Json::Arr(ids)), ("free_edges", pick(&free, limit)),
        ("evidence_truncated", (free.len() > limit || loose.len() > limit).into()),
    ]))
}

fn mesh_layer(shape: Shape, options: &Options, parallel: bool) -> Result<Json, String> {
    let deflection = deflection_for_shape(shape)?;
    if options.in_process || face_count(shape)? <= MESH_INPROCESS_FACE_LIMIT {
        let mut entry = mesh::report(shape, deflection, options.evidence_limit, parallel)?;
        entry.set("worker", "in_process".into());
        return Ok(entry);
    }
    bounded_mesh_manifold(shape, deflection, options.mesh_timeout_s, options.evidence_limit)
}

fn structure(shape: Shape, limit: usize, shape_metrics: Option<&Json>) -> Result<Json, String> {
    let counts = ask("geom_structure", shape, vec![])?;
    let solid_count = int(&counts, "solids");
    let covers = counts.get("covers").and_then(|c| c.bool()) == Some(true);
    let cached = shape_metrics.and_then(|m| Some((m.get("volume")?.clone(), m.get("bounding_box")?.clone())));
    // The only faces, edges and vertices are in this one solid, so the shape's own box and volume are the solid's.
    let solids = match (covers, cached) {
        (true, Some((volume, bbox))) => vec![json::obj(vec![("id", Json::Int(1)), ("volume", volume), ("bbox", bbox)])],
        _ => geom_topo::solid_entries(shape, Some(limit as i64))?,
    };
    Ok(json::obj(vec![("status", "pass".into()), ("solid_count", solid_count.into()), ("shell_count", int(&counts, "shells").into()),
        ("face_count", int(&counts, "faces").into()), ("edge_count", int(&counts, "edges").into()), ("faces_outside_solids", int(&counts, "loose").into()),
        ("solids", Json::Arr(solids)), ("evidence_truncated", (solid_count > limit as i64).into())]))
}

fn advisory(shape: Shape) -> Result<Json, String> {
    let answer = ask("geom_advisory", shape, vec![])?;
    let area = answer.get("min_area").and_then(|v| v.num()).unwrap_or(0.0);
    let tolerance = num(&answer, "max_tolerance");
    let mut flags: Vec<&str> = Vec::new();
    if area < 0.001 { flags.push("sliver_face"); }
    if tolerance > 0.1 { flags.push("loose_tolerance"); }
    Ok(json::obj(vec![("status", "pass".into()), ("min_face_area_mm2", round4(area).into()), ("max_tolerance_mm", pyfmt::round(tolerance, 6).into()), ("flags", json::arr(flags))]))
}

/// `deflection_for_shape`: a thousandth of the loose box's diagonal, within 0.005 to 0.5 mm.
pub fn deflection_for_shape(shape: Shape) -> Result<f64, String> {
    let answer = ask("geom_loose_box", shape, vec![])?;
    if answer.get("low").is_none() { return Ok(0.005); }
    let diagonal = geom_base::dist(&point(answer.get("low")), &point(answer.get("high")));
    Ok(0.001f64.mul_add(diagonal, 0.0).max(0.005).min(0.5))
}

/// A time limit from a variable: None for no limit, the default for an unusable value.
fn timeout_seconds(explicit: Option<f64>, variable: &str, default: f64) -> Option<f64> {
    if let Some(v) = explicit { return if v <= 0.0 { None } else { Some(v) }; }
    let raw = match std::env::var(variable) { Ok(r) => r, Err(_) => return Some(default) };
    match raw.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => if v == 0.0 { None } else { Some(v) },
        _ => Some(default),
    }
}

/// `bounded_mesh_manifold`: the mesh layer in a forked copy under a time limit.
pub fn bounded_mesh_manifold(shape: Shape, deflection: f64, timeout_s: Option<f64>, evidence_limit: usize) -> Result<Json, String> {
    let budget = timeout_seconds(timeout_s, "AGENTCAD_MESH_VALIDATION_TIMEOUT_S", 60.0);
    let temp = worker::scratch("agentcad-mesh-").map_err(|e| format!("OSError: {}", e))?;
    let entry = mesh_in_worker(shape, deflection, budget, evidence_limit, &temp);
    let _ = std::fs::remove_dir_all(&temp);
    entry
}

fn worker_error(message: String) -> Json { json::obj(vec![("status", "error".into()), ("worker", "subprocess".into()), ("message", message.into())]) }

fn mesh_in_worker(shape: Shape, deflection: f64, budget: Option<f64>, evidence_limit: usize, temp: &Path) -> Result<Json, String> {
    let brep = temp.join("shape.brep");
    let result = temp.join("result.json");
    let failed = temp.join("error.txt");
    let written = ask("geom_write_brep", shape, vec![("path", paths::text(&brep).into())])?;
    if written.get("written").and_then(|w| w.bool()) != Some(true) { return Ok(worker_error("Could not serialize the shape for the mesh worker.".to_string())); }
    let started = Instant::now();
    let child = worker::split();
    if child < 0 { return Ok(worker_error("Could not start the mesh worker: fork failed".to_string())); }
    if child == 0 {
        let outcome = geom_step::load(&paths::text(&brep), None).map_err(|e| format!("ValueError: {}", e))
            .and_then(|loaded| mesh::report(loaded, deflection, evidence_limit, true))
            .and_then(|entry| std::fs::write(&result, entry.dumps()).map_err(|e| format!("OSError: {}", e)));
        let code = match outcome { Ok(()) => 0, Err(why) => { let _ = std::fs::write(&failed, why); 1 } };
        worker::leave(code);
    }
    let code = match worker::wait(child, budget, None) {
        Some(c) => c,
        None => {
            let shown = pyfmt::general(budget.unwrap_or(0.0));
            return Ok(json::obj(vec![("status", "timeout".into()), ("worker", "subprocess".into()), ("budget_s", budget.into()),
                ("deflection_mm", pyfmt::round(deflection, 6).into()), ("duration_ms", elapsed_ms(started).into()),
                ("message", format!("Mesh validation exceeded its {}s budget.", shown).into())]));
        }
    };
    if code != 0 || !result.exists() {
        let detail = tail(&std::fs::read_to_string(&failed).unwrap_or_default());
        return Ok(worker_error(format!("Mesh worker failed: {}", if detail.is_empty() { code.to_string() } else { detail })));
    }
    let text = std::fs::read_to_string(&result).unwrap_or_default();
    Ok(match json::parse(&text) {
        Ok(mut entry) => { entry.set("worker", "subprocess".into()); entry.set("budget_s", budget.into()); entry }
        Err(why) => worker_error(format!("Mesh worker returned an invalid result: {}", why)),
    })
}

/// The last 400 characters, trimmed.
fn tail(text: &str) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let from = if chars.len() > 400 { chars.len() - 400 } else { 0 };
    chars[from..].iter().collect()
}

/// `validate_file`: loads and validates in this process. A file that can't be read gives a report too.
pub fn validate_file(path: &str, profile: &str, evidence_limit: usize) -> Result<Json, String> {
    let started = Instant::now();
    let shape = match geom_step::load(path, None) {
        Ok(s) => s,
        Err(why) => {
            let mut report = load_failure_report("file_parse", &format!("ValueError: {}", why), profile);
            report.set("timings", json::obj(vec![("reload_ms", elapsed_ms(started).into())]));
            return Ok(report);
        }
    };
    let reload = elapsed_ms(started);
    let started = Instant::now();
    let mut options = Options::new(profile);
    options.evidence_limit = evidence_limit;
    let mut report = validate_shape(shape, &options)?;
    report.set("timings", json::obj(vec![("reload_ms", reload.into()), ("delivered_validation_ms", elapsed_ms(started).into())]));
    Ok(report)
}

/// `validation_worker.main`: streams each finished layer, then the report.
fn file_worker(source: &str, result: &Path, profile: &str, evidence_limit: usize) -> Result<(), String> {
    let started = Instant::now();
    let shape = match geom_step::load(source, None) {
        Ok(s) => s,
        Err(why) => {
            let mut report = load_failure_report("file_parse", &format!("ValueError: {}", why), profile);
            report.set("timings", json::obj(vec![("reload_ms", elapsed_ms(started).into())]));
            append_line(result, &json::obj(vec![("report", report)]));
            return Ok(());
        }
    };
    let reload = elapsed_ms(started);
    for name in ["file_parse", "kernel_load"] { append_line(result, &json::obj(vec![("layer", name.into()), ("entry", passed())])); }
    let started = Instant::now();
    let mut options = Options::new(profile);
    options.in_process = true;
    options.evidence_limit = evidence_limit;
    options.stream = Some(result.to_path_buf());
    let mut report = validate_shape(shape, &options)?;
    report.set("timings", json::obj(vec![("reload_ms", reload.into()), ("delivered_validation_ms", elapsed_ms(started).into())]));
    append_line(result, &json::obj(vec![("report", report)]));
    Ok(())
}

/// `bounded_validate_file`: a large file is validated in a forked copy, so that a stalled kernel check ends in
/// `is_valid: null` with every finished layer kept.
pub fn bounded_validate_file(path: &str, profile: &str, timeout_s: Option<f64>, evidence_limit: usize, on_wait: Option<fn(f64)>) -> Result<Json, String> {
    let budget = timeout_seconds(timeout_s, "AGENTCAD_VALIDATION_TIMEOUT_S", 120.0);
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let budget = match budget {
        Some(b) if size >= VALIDATION_WORKER_MIN_BYTES => b,
        _ => {
            let mut report = validate_file(path, profile, evidence_limit)?;
            report.set("worker", "in_process".into());
            return Ok(report);
        }
    };
    let temp = match worker::scratch("agentcad-validate-") { Ok(t) => t, Err(e) => return Ok(worker_failure(profile, &format!("Could not start the validation worker: {}", e))) };
    let result = temp.join("layers.jsonl");
    let failed = temp.join("error.txt");
    let started = Instant::now();
    let child = worker::split();
    if child < 0 { let _ = std::fs::remove_dir_all(&temp); return Ok(worker_failure(profile, "Could not start the validation worker: fork failed")); }
    if child == 0 {
        let code = match file_worker(path, &result, profile, evidence_limit) { Ok(()) => 0, Err(why) => { let _ = std::fs::write(&failed, format!("ValueError: {}", why)); 1 } };
        worker::leave(code);
    }
    let code = worker::wait(child, Some(budget), on_wait);
    let elapsed = elapsed_ms(started);
    let text = std::fs::read_to_string(&result).unwrap_or_default();
    let detail = tail(&std::fs::read_to_string(&failed).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&temp);
    let lines: Vec<Json> = text.lines().filter_map(|l| json::parse(l).ok()).collect();
    if let (Some(_), Some(report)) = (code, lines.iter().filter_map(|l| l.get("report")).next()) {
        let mut report = report.clone();
        report.set("worker", "subprocess".into());
        report.set("budget_s", budget.into());
        return Ok(report);
    }
    let mut partial = json::obj(vec![]);
    for line in &lines {
        if let (Some(name), Some(entry)) = (line.get("layer").and_then(|l| l.str()), line.get("entry")) { partial.set(name, entry.clone()); }
    }
    let why = code.map(|c| format!("Validation worker failed: {}", if detail.is_empty() { format!("exit status {}", c) } else { detail.clone() }));
    Ok(assemble_partial(profile, &partial, budget, elapsed, why.as_deref()))
}

fn worker_failure(profile: &str, message: &str) -> Json {
    let mut layers = json::obj(vec![]);
    for (name, _) in LAYERS {
        layers.set(name, if name == "kernel_load" { json::obj(vec![("status", "error".into()), ("message", message.into())]) }
            else { skipped("Not run after the validation worker failed.".to_string()) });
    }
    layers.set("file_parse", passed());
    let mut report = assemble(profile, layers, None, Some("kernel_load"));
    report.set("worker", "subprocess".into());
    report
}

/// The report from the layers a worker finished. `error` is None for a timeout.
fn assemble_partial(profile: &str, partial: &Json, budget: f64, elapsed: i64, error: Option<&str>) -> Json {
    let mut layers = json::obj(vec![]);
    let mut stalled: Option<&str> = None;
    let mut first: Option<&str> = None;
    for (name, gates) in LAYERS {
        if let Some(entry) = partial.get(name) {
            if gates && first.is_none() && status(entry) == "fail" { first = Some(name); }
            layers.set(name, entry.clone());
            continue;
        }
        if profile == "kernel" && (name == "shell_closure" || name == "mesh_manifold") {
            layers.set(name, skipped("Not run under the kernel profile.".to_string()));
            continue;
        }
        if let Some(f) = first { if gates { layers.set(name, skipped(format!("Not run after {} did not pass.", f))); continue; } }
        match stalled {
            None => {
                stalled = Some(name);
                layers.set(name, match error {
                    None => json::obj(vec![("status", "timeout".into()), ("budget_s", budget.into()), ("duration_ms", elapsed.into()),
                        ("message", format!("Validation exceeded its {}s budget during {}.", pyfmt::general(budget), name).into())]),
                    Some(why) => json::obj(vec![("status", "error".into()), ("message", why.into())]),
                });
            }
            Some(s) => layers.set(name, skipped(format!("Not reached after {} did not complete.", s))),
        }
    }
    let mut report = assemble(profile, layers, first, if first.is_some() { None } else { stalled });
    report.set("worker", "subprocess".into());
    report.set("budget_s", budget.into());
    if error.is_none() { report.set("timed_out_layer", stalled.into()); }
    report
}

fn explain(report: &Json) -> (String, Option<String>) {
    let empty = json::obj(vec![]);
    let layer = |name: &str| report.get("layers").and_then(|l| l.get(name)).unwrap_or(&empty);
    let word = |key: &str| report.get(key).and_then(|v| v.str());
    let some = |a: &str, b: &str| (a.to_string(), Some(b.to_string()));
    let first = match word("first_failure") {
        Some(f) => f,
        None => {
            if let Some(name) = word("undetermined_layer") {
                let entry = layer(name);
                let detail = entry.get("message").filter(|m| m.truthy()).map(|m| geom_base::py_str(m)).unwrap_or(status(entry).to_string());
                return (format!("Validation could not finish: {} ended with {} ({}). The shape was not classified as invalid.", name.replace("_", " "), status(entry), detail),
                    Some("Rerun with a larger budget, or inspect the earlier layers, which did pass.".to_string()));
            }
            if word("profile") == Some("kernel") {
                return ("The shape passed the kernel consistency check; shell closure and mesh checks were not run under the kernel profile.".to_string(), None);
            }
            return ("The shape passed every deliverable validation layer.".to_string(), None);
        }
    };
    let entry = layer(first);
    let field = |key: &str| entry.get(key).filter(|v| v.truthy());
    let shown = |key: &str| entry.get(key).map(|v| geom_base::py_str(v)).unwrap_or_default();
    match first {
        "structure" => {
            let detail: Vec<String> = list(entry, "expectations").iter().filter(|c| c.get("passed").and_then(|p| p.bool()) == Some(false)).map(|c| {
                let part = c.get("part_id").map(|id| format!("part {}: ", geom_base::py_str(id))).unwrap_or_default();
                let get = |k: &str| c.get(k).map(|v| geom_base::py_str(v)).unwrap_or_default();
                format!("{}{} expected {}, got {}", part, get("expectation"), get("expected"), get("actual"))
            }).collect();
            (format!("Structure expectation failed: {}.", detail.join("; ")), Some("Inspect the per-solid volumes and bounds, then restore the intended body count.".to_string()))
        }
        "file_parse" => (format!("The file could not be read as CAD: {}", shown("message")).trim().to_string(),
            Some("Re-export from the source tool. Do not repair CAD by editing the file text.".to_string())),
        "kernel_load" => (format!("The kernel produced no usable shape: {}", shown("message")).trim().to_string(),
            Some("Re-export the model; the file parsed but contains no geometry.".to_string())),
        "brep_check" => {
            let errors: Vec<&str> = list(entry, "errors").iter().filter_map(|e| e.str()).collect();
            let joined = errors.join(", ");
            (format!("The kernel consistency check failed: {}.", if joined.is_empty() { "unspecified kernel error".to_string() } else { joined }),
                Some("Repair the reported entities in the source geometry before retrying.".to_string()))
        }
        "shell_closure" => {
            let mut parts = Vec::new();
            if field("open_shell_count").is_some() { parts.push(format!("{} open shell(s)", shown("open_shell_count"))); }
            if field("loose_face_count").is_some() { parts.push(format!("{} loose face(s)", shown("loose_face_count"))); }
            let ids = list(entry, "free_edge_ids");
            let edges = if ids.is_empty() { String::new() } else { format!("; free edges {}", geom_base::py_list(ids)) };
            (format!("The shape is not watertight: {} with {} free edge(s){}.", parts.join(" and "), int(entry, "free_edge_count"), edges),
                Some("Close the profile before extruding, add the missing face, or remove the loose face. The listed free edges include their endpoints so you can see where the gap is.".to_string()))
        }
        "mesh_manifold" => {
            let defect = entry.get("defect").filter(|d| d.truthy()).unwrap_or(&empty);
            let kind = defect.get("kind").and_then(|k| k.str()).unwrap_or("mesh defect");
            let get = |key: &str| defect.get(key).map(|v| geom_base::py_str(v)).unwrap_or("None".to_string());
            let location = defect.get("location").filter(|l| l.truthy())
                .map(|l| { let at = |k: &str| l.get(k).map(|v| geom_base::py_str(v)).unwrap_or_default(); format!(" near ({}, {}, {})", at("x"), at("y"), at("z")) }).unwrap_or_default();
            let faces = list(defect, "face_ids");
            let face_text = if faces.is_empty() { String::new() } else { format!(" on faces {}", geom_base::py_list(faces)) };
            match kind {
                "non_manifold_edge" => (format!("The tessellated surface has an edge shared by {} triangles{}{}; a printer or grader cannot tell inside from outside there.", get("triangle_count"), location, face_text),
                    Some("Overlap the bodies by at least 0.01 mm before fusing, keep them as separate bodies with show_assembly([a, b]), or rebuild the profile without the self-crossing.".to_string())),
                "open_edge" => (format!("The tessellated surface has {} open edge(s){}{} although the B-rep shells report closed.", get("count"), location, face_text),
                    Some("Check the faces listed for gaps or tolerance mismatches at their shared edges; re-export or sew the shell.".to_string())),
                "pinch_vertex" => (format!("Two surface sheets meet at a single point{}{}.", location, face_text), Some("Separate the bodies at that vertex or overlap them before fusing.".to_string())),
                "triangle_ceiling" => (format!("The tessellation needs more than {} triangles at the gate deflection.", get("ceiling")),
                    Some("Simplify the model or its tiny features; downstream meshers apply the same ceiling.".to_string())),
                "empty_mesh" => some("The tessellation produced no surface triangles.", "The shape has no area to mesh; check that it contains real faces."),
                "missing_triangulation" => (format!("{} face(s) could not be tessellated: {}.", get("count"), get("face_ids")),
                    Some("Rebuild or simplify the listed faces; a downstream mesher will fail on them too.".to_string())),
                _ => (format!("The tessellated surface failed the manifold check ({}){}.", kind, location), None),
            }
        }
        _ => (format!("Validation failed at {}.", first), None),
    }
}
