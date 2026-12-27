//! `agentcad check-spec` (commands/check_spec.py).
use base::json::{self, Json};
use changes_core::intent;
use changes_core::experimental;
use changes_core::promotion::PromotionStore;
use changes_core::store::ChangeStore;
use versioning::Kind;
use base::{paths, pyfmt, shlex};
use geom_base::{list, num};
use geom_features::{check_positioned_cylinders, check_probe, normalize_box, validate_positions};
use geom_validation::guidance::{structure_checks, with_structure_checks};
use project::{Ctx, Outcome, Stop};
use std::io::Read;
use std::path::Path;

fn text<'a>(row: &'a Json, key: &str) -> Option<&'a str> { row.get(key).and_then(|v| v.str()) }
fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn at<'a>(row: &'a Json, key: &str) -> &'a Json { row.get(key).unwrap_or(&Json::Null) }

/// `_is_number`: finite, and not a bool.
fn is_number(value: Option<&Json>) -> bool { value.and_then(|v| v.num()).map(|v| v.is_finite()).unwrap_or(false) }
fn number(value: Option<&Json>) -> f64 { value.and_then(|v| v.num()).unwrap_or(f64::NAN) }
fn count(value: Option<&Json>) -> Option<i64> { value.and_then(|v| v.int()) }
/// A number that must be present and at least zero.
fn not_negative(value: Option<&Json>) -> bool { is_number(value) && number(value) >= 0.0 }

fn spec_id_ok(value: &Json) -> bool {
    match value.str() {
        Some(s) => {
            let bytes = s.as_bytes();
            !bytes.is_empty() && bytes.len() <= 128 && bytes[0].is_ascii_alphanumeric() && bytes.iter().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(b))
        }
        None => false,
    }
}

/// `_validate_spec`.
pub fn validate_spec(data: &Json) -> Vec<String> {
    let mut errors = Vec::new();
    if !data.is_obj() { return vec!["spec must be a JSON object".to_string()]; }
    if let Some(id) = data.get("spec_id") {
        if !spec_id_ok(id) { errors.push("spec_id must be 1-128 letters, digits, '.', '_', ':' or '-', starting with a letter or digit".to_string()); }
    }
    for key in ["expect_solids", "expect_shells"] {
        if let Some(v) = data.get(key) { if !v.int().map(|n| n >= 0).unwrap_or(false) { errors.push(format!("{} must be a non-negative integer", key)); } }
    }
    for key in ["diameter_tolerance_mm", "position_tolerance_mm", "keepout_max_volume_mm3"] {
        if data.get(key).is_some() && !not_negative(data.get(key)) { errors.push(format!("{} must be a non-negative number", key)); }
    }
    let structured = data.get("expect_solids").is_some() || data.get("expect_shells").is_some();
    let none = Json::Arr(Vec::new());
    let features = match data.get("features").or(if structured { Some(&none) } else { None }) {
        Some(Json::Arr(f)) => f,
        _ => { errors.push("features must be an array".to_string()); return errors; }
    };
    if features.is_empty() && !structured { errors.push("features must contain at least one feature".to_string()); return errors; }
    for (i, feature) in features.iter().enumerate() {
        let prefix = format!("features[{}]", i);
        if !feature.is_obj() { errors.push(format!("{} must be an object", prefix)); continue; }
        if !text(feature, "name").map(|n| !n.trim().is_empty()).unwrap_or(false) { errors.push(format!("{}.name must be a non-empty string", prefix)); }
        let kind = text(feature, "type").unwrap_or("");
        if !["cylinder", "positioned_cylinders", "keepout", "material"].contains(&kind) {
            errors.push(format!("{}.type must be one of cylinder, positioned_cylinders, keepout, material", prefix));
            continue;
        }
        // The feature's own value, else the file's, else the default.
        let inherited = |key: &str, shared: &str, default: Json| feature.get(key).or_else(|| data.get(shared)).cloned().unwrap_or(default);
        let diameter_tolerance = inherited("diameter_tolerance_mm", "diameter_tolerance_mm", 0.1.into());
        let positive = || is_number(feature.get("diameter_mm")) && number(feature.get("diameter_mm")) > 0.0;
        if kind == "cylinder" {
            if !positive() { errors.push(format!("{}.diameter_mm must be a positive number", prefix)); }
            if !count(feature.get("count")).map(|n| n >= 0).unwrap_or(false) { errors.push(format!("{}.count must be a non-negative integer", prefix)); }
            if let Some(axis) = feature.some("axis") {
                if !axis.str().map(|a| ["+x", "+y", "+z", "other"].contains(&a)).unwrap_or(false) { errors.push(format!("{}.axis must be one of +x, +y, +z, other", prefix)); }
            }
            if !not_negative(Some(&diameter_tolerance)) { errors.push(format!("{}.diameter_tolerance_mm must be a non-negative number", prefix)); }
            if !inherited("count_tolerance", "count_tolerance", Json::Int(0)).int().map(|n| n >= 0).unwrap_or(false) {
                errors.push(format!("{}.count_tolerance must be a non-negative integer", prefix));
            }
        } else if kind == "positioned_cylinders" {
            if !text(feature, "axis").map(|a| ["x", "y", "z", "+x", "+y", "+z"].contains(&a)).unwrap_or(false) { errors.push(format!("{}.axis must be one of x, y, z", prefix)); }
            if !positive() { errors.push(format!("{}.diameter_mm must be a positive number", prefix)); }
            if let Err(why) = validate_positions(feature.get("positions_mm"), &format!("{}.positions_mm", prefix)) { errors.push(why); }
            if !not_negative(Some(&diameter_tolerance)) { errors.push(format!("{}.diameter_tolerance_mm must be a non-negative number", prefix)); }
            if !not_negative(Some(&inherited("position_tolerance_mm", "position_tolerance_mm", 0.1.into()))) {
                errors.push(format!("{}.position_tolerance_mm must be a non-negative number", prefix));
            }
        } else {
            if let Err(why) = normalize_box(feature.get("box_mm"), "box_mm") { errors.push(format!("{}.box_mm is invalid: {}", prefix, why)); }
            if kind == "keepout" {
                if !not_negative(Some(&inherited("max_volume_mm3", "keepout_max_volume_mm3", 0.0.into()))) { errors.push(format!("{}.max_volume_mm3 must be a non-negative number", prefix)); }
            } else if !(is_number(feature.get("min_volume_mm3")) && number(feature.get("min_volume_mm3")) > 0.0) {
                errors.push(format!("{}.min_volume_mm3 must be a positive number", prefix));
            }
        }
    }
    errors
}

/// `_unchecked_requirements`: keys of the spec that nothing checks.
pub fn unchecked_requirements(spec: &Json) -> Vec<Json> {
    let top = ["spec_id", "features", "expect_solids", "expect_shells", "diameter_tolerance_mm", "count_tolerance", "position_tolerance_mm", "keepout_max_volume_mm3"];
    let mut result: Vec<Json> = spec.entries().iter().filter(|(k, _)| !top.contains(&k.as_str()))
        .map(|(k, _)| json::obj(vec![("path", k.as_str().into()), ("reason", "Unsupported requirement was not checked".into())])).collect();
    for (i, feature) in list(spec, "features").iter().enumerate() {
        let known: &[&str] = match text(feature, "type") {
            Some("cylinder") => &["name", "type", "diameter_mm", "count", "axis", "diameter_tolerance_mm", "count_tolerance"],
            Some("positioned_cylinders") => &["name", "type", "axis", "diameter_mm", "positions_mm", "diameter_tolerance_mm", "position_tolerance_mm"],
            Some("keepout") => &["name", "type", "box_mm", "max_volume_mm3"],
            Some("material") => &["name", "type", "box_mm", "min_volume_mm3"],
            _ => &[],
        };
        for (key, _) in feature.entries() {
            if !known.contains(&key.as_str()) { result.push(json::obj(vec![("path", format!("features[{}].{}", i, key).into()), ("reason", "Unsupported constraint was not checked".into())])); }
        }
    }
    result
}

fn round6(v: f64) -> f64 { pyfmt::round(v, 6) }

/// `check_measurement_against_spec`. Structure expectations also change the measurement's verdict.
pub fn check_measurement(measurement: &mut Json, spec: &Json) -> Json {
    let mut report = measurement.get("validation").filter(|v| v.truthy()).cloned();
    let empty = json::obj(vec![]);
    let structure = report.as_ref().and_then(|r| r.get("layers")).and_then(|l| l.get("structure")).unwrap_or(&empty);
    let checks = structure_checks(structure, spec, None);
    if !checks.is_empty() {
        if let Some(before) = &report {
            let changed = with_structure_checks(before, &checks);
            measurement.set("validation", changed.clone());
            if let Some(metrics) = measurement.get_mut("metrics") { geom_build::apply_validation(metrics, &changed); }
            report = Some(changed);
        }
    }
    let cylinders = list(measurement, "cylindrical_features").to_vec();
    let mut matched: Vec<Json> = Vec::new();
    let mut missing: Vec<Json> = Vec::new();
    let mut total_error = 0i64;
    for feature in list(spec, "features") {
        let kind = text(feature, "type").unwrap_or("");
        let name = field(feature, "name");
        let absent = |target: Json, reason: &str| json::obj(vec![("name", name.clone()), ("type", field(feature, "type")), ("target", target), ("measured", Json::Null), ("reason", reason.into())]);
        let shared = |key: &str, default: f64| number(Some(&feature.get(key).or_else(|| spec.get(key)).cloned().unwrap_or(default.into())));
        match kind {
            "cylinder" => {
                let diameter = number(feature.get("diameter_mm"));
                let wanted = count(feature.get("count")).unwrap_or(0);
                let axis = field(feature, "axis");
                let tolerance = shared("diameter_tolerance_mm", 0.1);
                let count_tolerance = feature.get("count_tolerance").or_else(|| spec.get("count_tolerance")).and_then(|v| v.int()).unwrap_or(0);
                let target = json::obj(vec![("name", name.clone()), ("diameter_mm", diameter.into()), ("count", wanted.into()), ("axis", axis.clone()),
                    ("diameter_tolerance_mm", tolerance.into()), ("count_tolerance", count_tolerance.into())]);
                // The closest diameter wins, then the closest count.
                let mut best: Option<(f64, i64, &Json)> = None;
                for c in &cylinders {
                    let error = (num(c, "diameter_mm") - diameter).abs();
                    if error > tolerance { continue; }
                    if !axis.is_null() && field(c, "axis") != axis { continue; }
                    let count_error = (geom_base::int(c, "count") - wanted).abs();
                    if best.map(|(d, n, _)| error < d || (error == d && count_error < n)).unwrap_or(true) { best = Some((error, count_error, c)); }
                }
                let found = match best {
                    Some((_, _, c)) => c,
                    None => { missing.push(absent(target, "no_matching_cylinder_bucket")); total_error += wanted; continue; }
                };
                let count_error = geom_base::int(found, "count") - wanted;
                matched.push(json::obj(vec![("name", name.clone()), ("type", "cylinder".into()), ("target", target),
                    ("measured", json::obj(vec![("diameter_mm", field(found, "diameter_mm")), ("count", field(found, "count")), ("axis", field(found, "axis"))])),
                    ("diameter_error_mm", round6(num(found, "diameter_mm") - diameter).into()), ("count_error", count_error.into()), ("passed", (count_error.abs() <= count_tolerance).into())]));
                total_error += count_error.abs();
            }
            "positioned_cylinders" => {
                let axis = text(feature, "axis").unwrap_or("").to_string();
                let diameter = number(feature.get("diameter_mm"));
                let positions = validate_positions(feature.get("positions_mm"), "positions_mm").unwrap_or_default();
                let tolerance = shared("diameter_tolerance_mm", 0.1);
                let position_tolerance = shared("position_tolerance_mm", 0.1);
                let target = json::obj(vec![("name", name.clone()), ("axis", axis.as_str().into()), ("diameter_mm", diameter.into()),
                    ("positions_mm", Json::Arr(positions.iter().map(|p| json::arr(p.to_vec())).collect())), ("diameter_tolerance_mm", tolerance.into()), ("position_tolerance_mm", position_tolerance.into())]);
                let precise = match measurement.some("precise_cylinders") {
                    Some(c) => c,
                    None => { missing.push(absent(target, "precise_cylinder_evidence_missing")); total_error += positions.len() as i64; continue; }
                };
                let (passed, observed) = match check_positioned_cylinders(precise.items(), &axis, diameter, tolerance, &positions, position_tolerance) {
                    Ok(x) => x,
                    Err(why) => { missing.push(absent(target, &why)); total_error += positions.len() as i64; continue; }
                };
                let count_error = geom_base::int(&observed, "measured_count") - geom_base::int(&observed, "expected_count");
                total_error += count_error.abs();
                let worst = field(&observed, "max_position_error_mm");
                matched.push(json::obj(vec![("name", name.clone()), ("type", "positioned_cylinders".into()), ("target", target), ("measured", observed),
                    ("count_error", count_error.into()), ("max_position_error_mm", worst), ("passed", passed.into())]));
            }
            "keepout" | "material" => {
                let box_mm = normalize_box(feature.get("box_mm"), "box_mm").map(|b| json::arr(b.to_vec())).unwrap_or(Json::Null);
                let keepout = kind == "keepout";
                let threshold = if keepout { number(Some(&feature.get("max_volume_mm3").or_else(|| spec.get("keepout_max_volume_mm3")).cloned().unwrap_or(0.0.into()))) }
                    else { number(feature.get("min_volume_mm3")) };
                let mut target = json::obj(vec![("name", name.clone()), ("kind", kind.into()), ("box_mm", box_mm.clone())]);
                target.set(if keepout { "max_volume_mm3" } else { "min_volume_mm3" }, threshold.into());
                let rows = match measurement.some("material_volumes") {
                    Some(r) => r,
                    None => { missing.push(absent(target, "material_probe_evidence_missing")); continue; }
                };
                let (passed, observed) = match check_probe(rows.items(), kind, Some(&box_mm), threshold) { Ok(x) => x, Err(why) => { missing.push(absent(target, &why)); continue; } };
                let volume = num(&observed, "volume_mm3");
                matched.push(json::obj(vec![("name", name.clone()), ("type", kind.into()), ("target", target), ("measured", observed),
                    ("volume_margin_mm3", round6(if keepout { threshold - volume } else { volume - threshold }).into()), ("passed", passed.into())]));
            }
            _ => missing.push(absent(Json::Null, "unsupported_feature_type")),
        }
    }
    let passed = missing.is_empty() && matched.iter().all(|m| m.get("passed").map(|p| p.truthy()).unwrap_or(false))
        && checks.iter().all(|c| c.get("passed").and_then(|p| p.bool()) == Some(true));
    let mut result = json::obj(vec![("passed", passed.into())]);
    if !checks.is_empty() { result.set("structure_checks", Json::Arr(checks)); }
    if let Some(report) = report {
        let valid = field(&report, "is_valid");
        result.set("validation", report);
        result.set("is_valid", valid);
    }
    result.set("matched_features", Json::Arr(matched));
    result.set("missing_features", Json::Arr(missing));
    result.set("total_abs_count_error", total_error.into());
    result
}

fn error(ctx: &mut Ctx, status: &str, message: String, suggestion: &str) -> Stop {
    fail(ctx, json::obj(vec![("command", "check-spec".into()), ("status", status.into()), ("message", message.into()), ("suggestion", suggestion.into())]))
}

/// `_load_spec`: the parsed spec and its bytes, or the error response.
fn load_spec(ctx: &mut Ctx, shown: &str) -> Result<(Json, Vec<u8>), Stop> {
    let path = Path::new(shown);
    let hint = "Pass a JSON file with a top-level features array.";
    if !path.exists() { return Err(error(ctx, "error", format!("Spec file '{}' not found.", shown), hint)); }
    if !path.is_file() { return Err(error(ctx, "error", format!("Spec path '{}' is not a regular file.", shown), hint)); }
    // Python also reads UTF-16 and UTF-32, and words its own errors for files it can't read.
    let raw = std::fs::read(path).map_err(|_| Stop::Defer)?;
    let body = raw.strip_prefix(&[0xefu8, 0xbb, 0xbf][..]).unwrap_or(&raw[..]);
    if body.contains(&0) { return Err(Stop::Defer); }
    let source = std::str::from_utf8(body).map_err(|_| Stop::Defer)?;
    let data = match json::parse(source) {
        Ok(d) => d,
        Err(why) => {
            let message = why.rfind(": line ").map(|at| why[..at].to_string()).unwrap_or(why);
            return Err(error(ctx, "invalid_spec", format!("Spec file '{}' is not valid JSON: {}.", shown, message), "Fix the JSON syntax and retry."));
        }
    };
    let errors = validate_spec(&data);
    if !errors.is_empty() {
        return Err(fail(ctx, json::obj(vec![("command", "check-spec".into()), ("status", "invalid_spec".into()), ("message", "Spec file does not match the supported check-spec schema.".into()),
            ("errors", json::arr(errors)),
            ("suggestion", "Use features like {\"name\":\"bolt_holes\",\"type\":\"cylinder\",\"diameter_mm\":12,\"count\":6}, {\"name\":\"mounts\",\"type\":\"positioned_cylinders\",\"axis\":\"z\",\"diameter_mm\":3,\"positions_mm\":[[3,3],[25.17,3]]}, or {\"name\":\"usb_keepout\",\"type\":\"keepout\",\"box_mm\":[10.275,-2.3,0,17.895,-0.3,4.65]}.".into())])));
    }
    Ok((data, raw))
}

/// `uuid.uuid4().hex`.
fn uuid4_hex() -> Result<String, String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let mut out = String::new();
    for byte in b { out.push_str(&format!("{:02x}", byte)); }
    Ok(out)
}

/// `ctx.fail`, for a call that may have opted in to the experimental changes.
fn fail(ctx: &mut Ctx, payload: Json) -> Stop {
    let on = ctx.argv.iter().any(|a| a.as_str() == experimental::FLAG);
    experimental::emit(ctx, payload, on);
    Stop::Exit(1)
}

fn usage_error() -> Json {
    json::obj(vec![("command", "check-spec".into()), ("status", "error".into()),
        ("message", "Use FILE SPEC_FILE, or a retained REVISION_ID with optional --complete.".into())])
}

/// The receipt of a retained revision, completed first with `--complete`.
fn revision(ctx: &mut Ctx, file: &str, has_spec: bool, complete: bool) -> Outcome {
    let refuse = |ctx: &mut Ctx, payload: Json| { experimental::emit(ctx, payload, true); Err(Stop::Exit(1)) };
    if has_spec {
        return refuse(ctx, json::obj(vec![("command", "check-spec".into()), ("status", "error".into()),
            ("message", "A retained revision uses its pinned requirements; create a successor to change them.".into())]));
    }
    match receipt(ctx, file, complete) {
        Ok(out) => { experimental::emit(ctx, out, true); Ok(()) }
        Err(e) if e.kind == Kind::Unported => Err(Stop::Defer),
        Err(e) => refuse(ctx, json::obj(vec![("command", "check-spec".into()), ("status", "error".into()), ("message", e.message.into()),
            ("revision_id", file.into()),
            ("suggestion", "Use a returned revision ID and its selected build directory. Retry --complete to recover checks or an interrupted automatic acceptance; it never executes CAD again.".into())])),
    }
}

fn receipt(ctx: &mut Ctx, file: &str, complete: bool) -> versioning::Result<Json> {
    let mut store = ChangeStore::new(&ctx.layout.build_root);
    store.measure = Some(change_geometry::measure);
    let started_ns = base::clock::now_ns();
    // Read the operation first: a committed acceptance then has completed evidence.
    let automatic = if complete { Json::Null } else { PromotionStore::new(&store.root).automatic_fields(file, false)? };
    let checked = if complete { store.complete_checks(file)? } else {
        let mut read = store.read_checks(file)?;
        read.update(automatic);
        read
    };
    let saved = store.read(file)?;
    let receipt = at(&checked, "receipt").clone();
    let geometry = at(at(&saved, "candidate"), "inputs").items().iter().find(|a| at(a, "role").str() == Some("geometry"))
        .map(|a| paths::text(&store.root.join(at(a, "path").str().unwrap_or(""))));
    let mut readiness: Vec<(String, Json)> = Vec::new();
    if let Some(geometry) = &geometry {
        let core_path = Path::new(geometry).parent().and_then(|p| p.parent()).map(|p| p.join("core.json")).unwrap_or_default();
        let mut core = versioning::need(&versioning::read_json(&core_path)?, "response")?.clone();
        intent::project_intent(&mut core, Path::new(geometry))?;
        for key in ["geometry_readiness", "intent_validation", "delivery_readiness", "message"] {
            if let Some(value) = core.get(key) { readiness.push((key.to_string(), value.clone())); }
        }
    }
    let mut warnings: Vec<String> = Vec::new();
    let home = viewer::live::Home::for_layout(&ctx.layout).map_err(|f| versioning::Error::from(f))?;
    if complete {
        if let Err(e) = change_geometry::prepare(&home, &store.root, file, false) {
            warnings.push(format!("Checks saved, but candidate view could not update: {}", e));
        }
    }
    let advanced = at(&checked, "current_advanced").truthy();
    if advanced {
        let accepted = at(&checked, "accepted_version_after");
        let label = format!("v{} \u{b7} {}", versioning::py_str(at(accepted, "version")), versioning::py_str(at(accepted, "label")));
        if let Err(e) = viewer::live::record_failure(&home, &store.root, &label, "accepted_without_viewer", started_ns) {
            warnings.push(format!("Accepted, but live viewer status could not update: {}", e));
        }
    }
    let root_option = if ctx.layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&store.root))) } else { String::new() };
    let mut notes = vec!["Check results and the promotion decision are separate: passing checks accept only a still-active normal-run intent. Staged or superseded work stays unaccepted. Reads never change current."];
    let mut actions: Vec<String> = Vec::new();
    if advanced {
        let step = versioning::need_str(versioning::need(&checked, "outputs")?, "step")?;
        actions.push(format!("agentcad view {}{} \u{2014} inspect the accepted model", shlex::quote(&ctx.layout.response_path(&store.root.join(step))), root_option));
    } else if at(at(&checked, "promotion"), "outcome").str() == Some("not_promoted") {
        notes.push("The final promotion receipt preserves evidence at refusal time, which may differ from the latest check receipt. Repeating --complete cannot reopen that decision; reconcile the selected revisions before a new attempt.");
        actions.push(format!("agentcad context{} \u{2014} inspect the working and accepted revisions before a new attempt", root_option));
    }
    let mut out = json::obj(vec![("command", "check-spec".into()), ("status", "success".into())]);
    out.update(checked);
    for (key, value) in readiness { out.set(&key, value); }
    let state = if receipt.truthy() { versioning::need(&receipt, "validation_state")?.clone() } else { "pending".into() };
    let passed = if receipt.truthy() { versioning::need(&receipt, "promotion_ready")?.clone() } else { false.into() };
    out.set("validation_state", state);
    out.set("passed", passed);
    out.set("current_advanced", advanced.into());
    out.set("geometry", geometry.into());
    out.set("notes", json::arr(notes));
    if !warnings.is_empty() { out.set("warnings", json::arr(warnings)); }
    if !actions.is_empty() { out.set("next_actions", json::arr(actions)); }
    out.set("more_at", "agentcad docs check-spec".into());
    Ok(out)
}

pub fn run(ctx: &mut Ctx, args: &cli::Args) -> Outcome {
    let file = args.str("file").unwrap_or("").to_string();
    let on = args.flag("experimental_changes");
    let complete = args.flag("complete");
    let retained = file.starts_with("r_") && !Path::new(&file).exists();
    if complete || retained {
        if !on { return Err(experimental::stop(ctx, experimental::required(experimental::DEFAULT_REQUIRED), false)); }
        if complete { if let Err(f) = ctx.layout.preflight() { return Err(experimental::fault(ctx, f, on)); } }
    }
    // Python leaves no session log line for a read of a retained revision.
    if retained && !complete { ctx.quiet = true; }
    if retained { return revision(ctx, &file, args.str("spec_file").is_some(), complete); }
    if complete { return Err(fail(ctx, usage_error())); }
    let spec_file = match args.str("spec_file") {
        Some(s) => s.to_string(),
        None => return Err(fail(ctx, usage_error())),
    };
    let spec_path = geom_step::posix(&spec_file);
    let (spec, spec_bytes) = load_spec(ctx, &spec_path)?;

    let detection = geom_step::detect::detect(&file);
    let category = detection.get("category").and_then(|c| c.str()).unwrap_or("").to_string();
    let size = field(&detection, "size_bytes");
    let simple = |ctx: &mut Ctx, status: &str, format: Json, rest: Vec<(&str, Json)>| {
        let mut items = vec![("command", Json::from("check-spec")), ("status", status.into()), ("format_detected", format)];
        for item in rest { items.push(item); }
        Err(fail(ctx, json::obj(items)))
    };
    match category.as_str() {
        "missing" => return simple(ctx, "error", Json::Null, vec![("message", format!("File '{}' not found.", file).into()), ("suggestion", "Check the path and pass a STEP/STP/BREP file.".into())]),
        "not_a_file" => {
            let reason = text(&detection, "reason").unwrap_or("not_a_regular_file").to_string();
            return simple(ctx, "error", Json::Null, vec![("message", format!("Path '{}' is not a regular file ({}).", file, reason).into()), ("suggestion", "Pass a path to a STEP/STP/BREP file.".into())]);
        }
        "empty" => return simple(ctx, "empty", field(&detection, "format"), vec![("extension", field(&detection, "extension")), ("size_bytes", Json::Int(0)),
            ("message", format!("File '{}' is empty.", file).into()), ("suggestion", "Re-export from your CAD tool; the file may be a failed write.".into())]),
        "malformed" => return Err(fail(ctx, cmd_measure::malformed("check-spec", &detection))),
        "tier0_brep" => {}
        _ => return simple(ctx, "unsupported_format", field(&detection, "format"), vec![("extension", field(&detection, "extension")), ("size_bytes", size),
            ("message", "check-spec currently supports STEP/STP/BREP source geometry only.".into()), ("suggestion", "Convert to STEP/STP/BREP first, then run `agentcad check-spec`.".into())]),
    }

    let file_path = geom_step::posix(&file);
    let spec_sha = base::sha256::hex(&spec_bytes);
    let resolved = paths::text(&paths::resolve(Path::new(&file_path)));
    let resolved_spec = paths::text(&paths::resolve(Path::new(&spec_path)));
    // The declaration goes out first, so that a check that dies can't leave the file looking checked.
    let declaration = uuid4_hex().and_then(|id| {
        let sha = geom_build::file_sha256(&file_path)?;
        let pending = intent::make_check(&sha, &spec_sha, &spec, Path::new(&spec_path), &json::obj(vec![]), &id);
        intent::save_check(Path::new(&file_path), &pending, None, true).map_err(|e| e.message)?;
        Ok(id)
    });
    let declaration = match declaration { Ok(id) => id, Err(why) => return Err(error(ctx, "error", why, "Make the folder of the file writable and retry.")) };

    let mut options = cmd_measure::Options::new();
    options.precise_cylinders = list(&spec, "features").iter().any(|f| text(f, "type") == Some("positioned_cylinders"));
    options.probe_boxes = list(&spec, "features").iter().filter(|f| matches!(text(f, "type"), Some("keepout") | Some("material"))).map(|f| field(f, "box_mm")).collect();
    let measurement = match cmd_measure::payload(&resolved, &detection, &options) {
        Ok(m) => m,
        Err(why) => return Err(fail(ctx, cmd_measure::unparsed("check-spec", &detection, &why))),
    };

    // Intent expectations must not overwrite the structural geometry verdict, so the check works on a copy.
    let mut copy = measurement.clone();
    let mut result = check_measurement(&mut copy, &spec);
    let unsupported = unchecked_requirements(&spec);
    if !unsupported.is_empty() {
        let passed = field(&result, "passed");
        result.set("supported_passed", passed.clone());
        result.set("passed", if passed.bool() == Some(false) { false.into() } else { Json::Null });
        result.set("unsupported_requirements", Json::Arr(unsupported));
    }
    let geometry = measurement.get("geometry_readiness").filter(|g| g.truthy()).cloned().unwrap_or(field(&measurement, "delivery_readiness"));
    let checked = intent::make_check(text(&geometry, "artifact_sha256").unwrap_or(""), &spec_sha, &spec, Path::new(&spec_path), &result, &declaration);
    let checks = match intent::save_check(Path::new(&file_path), &checked, Some(&geometry), false) {
        Ok(c) => c,
        Err(why) => return Err(error(ctx, "error", why.message, "Make the folder of the file writable and retry.")),
    };
    let metrics = field(&measurement, "metrics");
    let report = field(&measurement, "validation");
    let passed = field(&result, "passed").truthy();
    let next: Vec<String> = if passed {
        vec!["record this check-spec result with the completed model".to_string(), format!("agentcad measure {} \u{2014} inspect the measured inventory if you need details", file_path)]
    } else {
        vec!["revise the CAD so each missing or failed feature matches the spec".to_string(), format!("agentcad check-spec {} {} \u{2014} rerun after revision", file_path, spec_path)]
    };
    result.update(json::obj(vec![
        ("command", "check-spec".into()), ("status", "success".into()), ("file", resolved.as_str().into()), ("spec_file", resolved_spec.into()),
        ("format_detected", field(&detection, "format")), ("extension", field(&detection, "extension")), ("size_bytes", field(&detection, "size_bytes")),
        ("validity", cmd_measure::validity_from_metrics(&metrics, Some(&report))), ("metrics", metrics), ("validation", report.clone()),
        ("is_valid", field(&report, "is_valid")), ("delivery_readiness", geometry.clone()), ("next_actions", json::arr(next)), ("more_at", "agentcad docs check-spec".into()),
    ]));
    if let Err(why) = intent::project_checks(&mut result, Path::new(&file_path), &checks) { return Err(error(ctx, "error", why.message, "Restore the file and retry.")); }
    let current = checks.iter().find(|c| c.get("identity") == checked.get("identity"));
    if current.map(|c| c.get("declaration_id") != checked.get("declaration_id")).unwrap_or(true) {
        result.set("superseded", true.into());
        let owned = current.and_then(|c| c.get("declaration_id")).map(|d| d.truthy()).unwrap_or(false);
        let lead = if owned { "This check was superseded by a newer declaration of the same policy. " }
            else { "Saved declaration ownership is unavailable; this check cannot settle the policy. " };
        let message = format!("{}{}", lead, intent::intent_message(&field(&result, "intent_validation")));
        result.set("message", message.into());
    }
    if !result.get("delivery_readiness").and_then(|d| d.get("ready")).map(|r| r.truthy()).unwrap_or(false) {
        let intent = field(&result, "intent_validation");
        let blockers: Vec<&Json> = list(&intent, "checks").iter().filter(|c| text(c, "status") != Some("pass")).collect();
        let actions = if blockers.is_empty() {
            vec![format!("agentcad measure {} --no-daemon \u{2014} inspect the geometry delivery blockers", shlex::quote(&file_path))]
        } else {
            let target = blockers.iter().filter_map(|c| text(c, "spec_file")).find(|s| !s.is_empty());
            vec!["resolve the current declared specification blockers before delivery".to_string(), match target {
                Some(t) => format!("agentcad check-spec {} {} --no-daemon \u{2014} recheck the current specification after repair", shlex::quote(&file_path), shlex::quote(t)),
                None => "agentcad docs check-spec \u{2014} restore the saved evidence and recheck affected specifications".to_string(),
            }]
        };
        result.set("next_actions", json::arr(actions));
    }
    experimental::emit(ctx, result, on);
    Ok(())
}
