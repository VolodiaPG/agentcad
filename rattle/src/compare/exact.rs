//! `compare_solid_volumes`: the exact occupied volumes of two shapes at their stored positions.
use crate::Comparison;
use base::json::{self, Json};
use base::pyfmt;
use geom_base::{ask, int, list, num, Shape};

const TOLERANCE: f64 = 1e-7;

pub(crate) fn round4(v: f64) -> f64 { let r = pyfmt::round(v, 4); if r == 0.0 { 0.0 } else { r } }

fn base_response() -> Json {
    json::obj(vec![
        ("method", "source_frame_boolean_volume".into()),
        ("alignment", json::obj(vec![("mode", "source_frame".into()), ("transform_applied", false.into())])),
        ("units", json::obj(vec![("length", "mm".into()), ("volume", "mm^3".into())])),
        ("tolerance", json::obj(vec![("linear", TOLERANCE.into()), ("unit", "mm".into())])),
    ])
}

fn suggestion(code: &str) -> &'static str {
    if code == "exact_comparison_timeout" {
        return "Retry the same saved-model `agentcad diff` with a larger AGENTCAD_DIFF_TIMEOUT_S; do not rerun the CAD build or import.";
    }
    if code.ends_with("_has_no_closed_solid") || code.ends_with("_is_invalid") {
        return "Repair or re-export the named input as valid closed solid geometry, then retry `agentcad diff`.";
    }
    if code.ends_with("_has_no_positive_volume") {
        return "Inspect the named input and re-export it as a positive-volume closed solid before retrying `agentcad diff`.";
    }
    "Review the exact failure reason and comparison_3d.kernel when present. Run an explicit `agentcad diff --visual` for the same saved models to retain the independent projection comparison; an unavailable exact result does not mean the CAD build failed."
}

fn kernel_summary(operations: Vec<Json>, partitions: i64) -> Json {
    json::obj(vec![("engine", "OpenCascade".into()), ("non_destructive", true.into()), ("exact_partition_runs", Json::Int(partitions)),
        ("operations", Json::Arr(operations))])
}

/// `_unavailable`
pub(crate) fn unavailable(code: &str, message: &str, kernel: Option<Json>, partitions: Option<i64>) -> Comparison {
    let mut data = base_response();
    data.set("status", "unavailable".into());
    data.set("reason", json::obj(vec![("code", code.into()), ("message", message.into())]));
    data.set("suggestion", suggestion(code).into());
    if kernel.is_some() || partitions.is_some() {
        data.set("kernel", kernel_summary(kernel.into_iter().collect(), partitions.unwrap_or(0)));
    }
    Comparison { data, shared: None, reference_only: None, candidate_only: None }
}

struct Failure { code: String, message: String, kernel: Option<Json> }
impl Failure {
    fn plain(code: &str, message: String) -> Failure { Failure { code: code.to_string(), message, kernel: None } }
}

fn text(answer: &Json, key: &str) -> Option<String> { answer.get(key).and_then(|v| v.str()).map(|s| s.to_string()) }
fn failed(answer: &Json) -> bool { answer.get("failed").and_then(|f| f.bool()) == Some(true) }

/// `_kernel_message_text`
fn messages(answer: &Json) -> String {
    let report = answer.get("report").cloned().unwrap_or(Json::Null);
    let lines: Vec<String> = list(&report, "errors").iter()
        .map(|m| format!("{} (x{})", text(m, "message").unwrap_or_default(), int(m, "count"))).collect();
    if lines.is_empty() { "unknown kernel error".to_string() } else { lines.join("; ") }
}

fn solids(shape: Shape) -> Result<Vec<Json>, String> { Ok(list(&ask("compare_solids", shape, vec![])?, "solids").to_vec()) }
fn valid(shape: Shape) -> Result<bool, String> { Ok(ask("compare_valid", shape, vec![])?.get("valid").and_then(|v| v.bool()) == Some(true)) }
fn volume(shape: Shape) -> Result<f64, String> { Ok(num(&ask("compare_volume", shape, vec![])?, "volume")) }

/// `_perform_cells_partition`
fn partition(arguments: Vec<Json>, label: &str, code: &str) -> Result<Json, Failure> {
    let request = json::obj(vec![("arguments", Json::Arr(arguments)), ("tolerance", TOLERANCE.into()), ("label", label.into())]);
    let answer = kernel::call("compare_partition", &request).map_err(|e| Failure::plain(code, format!("OpenCascade could not complete {}: {}", label, e)))?;
    let why = match text(&answer, "exception") {
        Some(exception) => Some(exception),
        None if failed(&answer) => Some(messages(&answer)),
        None => None,
    };
    match why {
        Some(why) => Err(Failure { code: code.to_string(), message: format!("OpenCascade could not complete {}: {}", label, why), kernel: answer.get("report").cloned() }),
        None => Ok(answer.get("operation").cloned().unwrap_or(Json::Null)),
    }
}

/// Takes the cells of `take` that aren't in `avoid`, or all of them: the new shape, or why not and the report.
fn region(operation: &Json, label: &str, sides: Option<(Shape, Shape)>, both: bool) -> Result<Shape, (String, Option<Json>)> {
    let mut request = json::obj(vec![("operation", operation.clone()), ("label", label.into())]);
    if let Some((a, b)) = sides {
        let (take, avoid) = if both { (vec![a.0, b.0], Vec::new()) } else { (vec![a.0], vec![b.0]) };
        request.set("take", json::arr(take));
        request.set("avoid", json::arr(avoid));
    }
    let answer = kernel::call("compare_region", &request).map_err(|e| (e, None))?;
    let report = answer.get("report").cloned();
    if let Some(exception) = text(&answer, "exception") { return Err((exception, report)); }
    if failed(&answer) { return Err((messages(&answer), report)); }
    Ok(Shape(int(&answer, "shape")))
}

fn report(operation: &Json, label: &str) -> Result<Json, String> {
    kernel::call("compare_report", &json::obj(vec![("operation", operation.clone()), ("label", label.into())]))
}

/// `_canonicalize_occupied_volume`: overlapping members of a multi-solid input become cells that don't overlap.
fn canonical(shape: Shape, role: &str) -> Result<(Shape, Option<Json>), Failure> {
    let members = solids(shape).map_err(|e| Failure::plain("boolean_operation_failed", e))?;
    if members.len() <= 1 { return Ok((shape, None)); }
    let label = format!("{} occupied-volume canonicalization", role);
    let code = format!("{}_canonicalization_failed", role);
    let operation = partition(members, &label, &code)?;
    let result = region(&operation, &label, None, false).map_err(|(why, kernel)| Failure {
        code: code.clone(), message: format!("OpenCascade could not extract {}: {}", label, why), kernel,
    })?;
    let diagnostics = report(&operation, &label).map_err(|e| Failure::plain(&code, e))?;
    if !valid(result).map_err(|e| Failure::plain(&code, e))? {
        return Err(Failure { code: format!("{}_canonicalization_invalid", role),
            message: format!("The {} occupied-volume partition is not a valid B-rep.", role), kernel: Some(diagnostics) });
    }
    Ok((result, Some(diagnostics)))
}

/// `_validated_region_volumes`
fn region_volumes(reference: f64, candidate: f64, raw: [f64; 3]) -> Result<[f64; 3], Failure> {
    if ![reference, candidate, raw[0], raw[1], raw[2]].iter().all(|v| v.is_finite()) {
        return Err(Failure::plain("non_finite_boolean_volume", "OpenCascade returned a non-finite exact comparison volume.".to_string()));
    }
    let tolerance = f64::max(1e-4, f64::max(reference, candidate) * 1e-6);
    let fail = |code: &str, message: &str| Err(Failure::plain(code, message.to_string()));
    if raw.iter().any(|v| *v < -tolerance) { return fail("negative_boolean_volume", "OpenCascade returned a negative exact comparison region volume."); }
    if raw[0] > f64::min(reference, candidate) + tolerance { return fail("shared_volume_exceeds_input", "The shared region exceeds one of the input solid volumes."); }
    if raw[1] > reference + tolerance { return fail("subtraction_increased_volume", "The reference-only subtraction is larger than the reference input."); }
    if raw[2] > candidate + tolerance { return fail("subtraction_increased_volume", "The candidate-only subtraction is larger than the candidate input."); }
    let errors = f64::max((reference - (raw[0] + raw[1])).abs(), (candidate - (raw[0] + raw[2])).abs());
    if errors > tolerance { return fail("volume_conservation_failed", "Boolean results did not conserve the input solid volumes."); }
    let positive = |v: f64| if v > 0.0 { v } else { 0.0 };
    Ok([f64::min(f64::min(positive(raw[0]), reference), candidate), positive(raw[1]), positive(raw[2])])
}

/// What the worker does. It runs in a process of its own, so nothing here needs releasing.
pub fn compare(reference: Shape, candidate: Shape) -> Comparison {
    match attempt(reference, candidate) {
        Ok(found) => found,
        Err(why) => unavailable("boolean_operation_failed", &format!("OpenCascade could not complete the solid comparison: {}", why), None, Some(1)),
    }
}

fn attempt(mut reference: Shape, mut candidate: Shape) -> Result<Comparison, String> {
    for (role, shape) in [("reference", reference), ("candidate", candidate)] {
        if solids(shape)?.is_empty() {
            return Ok(unavailable(&format!("{}_has_no_closed_solid", role), &format!("The {} contains no closed solid volume.", role), None, None));
        }
        if !valid(shape)? {
            return Ok(unavailable(&format!("{}_is_invalid", role), &format!("The {} is not a valid B-rep solid.", role), None, None));
        }
    }
    let copy = |shape: Shape| -> Result<Shape, String> { Ok(Shape(int(&ask("compare_copy", shape, vec![])?, "shape"))) };
    match copy(reference).and_then(|r| Ok((r, copy(candidate)?))) {
        Ok((r, c)) => { reference = r; candidate = c; }
        Err(e) => return Ok(unavailable("input_copy_failed", &format!("Could not create independent exact-comparison inputs: {}", e), None, None)),
    }
    let mut operations = Vec::new();
    let (reference, reference_report, candidate, candidate_report) =
        match canonical(reference, "reference").and_then(|r| Ok((r, canonical(candidate, "candidate")?))) {
            Ok(((r, a), (c, b))) => (r, a, c, b),
            Err(f) => return Ok(unavailable(&f.code, &f.message, f.kernel, Some(0))),
        };
    let merged = reference_report.is_some() || candidate_report.is_some();
    operations.extend(reference_report);
    operations.extend(candidate_report);

    let (reference_volume, candidate_volume) = (volume(reference)?, volume(candidate)?);
    for (role, v) in [("reference", reference_volume), ("candidate", candidate_volume)] {
        if !v.is_finite() || v <= 0.0 {
            return Ok(unavailable(&format!("{}_has_no_positive_volume", role), &format!("The {} has no finite positive solid volume.", role), None, None));
        }
    }

    let label = "exact 3D partition";
    let operation = match partition(vec![Json::Int(reference.0), Json::Int(candidate.0)], label, "boolean_operation_failed") {
        Ok(o) => o,
        Err(f) => return Ok(unavailable(&f.code, &f.message, f.kernel, Some(1))),
    };
    let mut regions = Vec::new();
    for (name, sides, both) in [("shared", (reference, candidate), true), ("reference-only", (reference, candidate), false),
        ("candidate-only", (candidate, reference), false)] {
        match region(&operation, label, Some(sides), both) {
            Ok(shape) => regions.push((name, shape)),
            Err((why, kernel)) => return Ok(unavailable("boolean_operation_failed",
                &format!("OpenCascade could not extract the {} region: {}", name, why), kernel, Some(1))),
        }
    }
    let diagnostics = report(&operation, label)?;
    operations.push(diagnostics.clone());
    for (name, shape) in &regions {
        if !valid(*shape)? {
            return Ok(unavailable("boolean_result_invalid", &format!("The {} Boolean result is not a valid B-rep.", name), Some(diagnostics), Some(1)));
        }
    }
    let raw = [volume(regions[0].1)?, volume(regions[1].1)?, volume(regions[2].1)?];
    let [shared, reference_only, candidate_only] = match region_volumes(reference_volume, candidate_volume, raw) {
        Ok(v) => v,
        Err(f) => return Ok(unavailable(&f.code, &f.message, Some(diagnostics), Some(1))),
    };
    let union = reference_volume + candidate_volume - shared;
    let near = f64::max(1e-6, f64::max(reference_volume, candidate_volume) * 1e-12);
    let classification = if shared <= near { "no_shared_volume" }
        else if reference_only <= near && candidate_only <= near { "same_occupied_volume" }
        else { "partial_shared_volume" };
    let mut semantics = json::obj(vec![("measurement", "physical_occupied_volume".into())]);
    if merged {
        semantics.set("compound_members",
            "Overlapping members are counted once here; aggregate model metrics elsewhere may sum members and double-count their overlap.".into());
    }
    let number = |v: f64| Json::from(round4(v));
    let mut data = base_response();
    data.update(json::obj(vec![
        ("status", "success".into()), ("classification", classification.into()), ("kernel", kernel_summary(operations, 1)),
        ("volume_semantics", semantics),
        ("volumes", json::obj(vec![("reference", number(reference_volume)), ("candidate", number(candidate_volume)), ("shared", number(shared)),
            ("reference_only", number(reference_only)), ("candidate_only", number(candidate_only)), ("union", number(union))])),
        ("ratios", json::obj(vec![("volume_iou", number(shared / union)), ("reference_coverage", number(shared / reference_volume)),
            ("candidate_coverage", number(shared / candidate_volume))])),
        ("meaning", json::obj(vec![("shared", "Physical volume occupied by both models.".into()),
            ("reference_only", "Physical volume occupied only by the reference.".into()),
            ("candidate_only", "Physical volume occupied only by the candidate.".into())])),
        ("limitations", json::arr(vec!["Models were compared at the positions stored in their files.",
            "No translation, rotation, scaling, or automatic matching was applied."])),
    ]));
    Ok(Comparison { data, shared: Some(regions[0].1), reference_only: Some(regions[1].1), candidate_only: Some(regions[2].1) })
}
