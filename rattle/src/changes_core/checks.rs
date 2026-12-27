//! Declared requirements (change_checks.py and the parts of feature_checks.py that need no geometry).
//! Measuring the written STEP is the caller's `store::Measure`.
use crate::contract;
use base::json::{self, Json};
use versioning::{need, Error, Result};

fn core_id(id: &str) -> bool { id == "execution" || id == "written_geometry" }

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn finite(value: &Json) -> Option<f64> {
    match value { Json::Int(v) => Some(*v as f64), Json::Float(v) => if v.is_finite() { Some(*v) } else { None }, _ => None }
}

fn number(value: &Json, name: &str, minimum: f64, shown: &str) -> Result<f64> {
    let v = match finite(value) { Some(v) => v, None => return Err(Error::value(&format!("{} must be a finite number.", name))) };
    if v < minimum { return Err(Error::value(&format!("{} must be a finite number >= {}.", name, shown))); }
    Ok(v)
}

fn positive(value: &Json, name: &str) -> Result<f64> { number(value, name, 1e-6, "1e-06") }

fn plain_number(value: &Json, name: &str) -> Result<f64> {
    finite(value).ok_or_else(|| Error::value(&format!("{} must be a finite number.", name)))
}

pub fn validate_positions(value: &Json, name: &str) -> Result<Json> {
    if !matches!(value, Json::Arr(_)) || !value.truthy() {
        return Err(Error::value(&format!("{} must be a non-empty array of [a, b] positions.", name)));
    }
    if value.items().len() > 200 { return Err(Error::value(&format!("{} may declare at most 200 positions.", name))); }
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (i, position) in value.items().iter().enumerate() {
        if !matches!(position, Json::Arr(_)) || position.items().len() != 2 {
            return Err(Error::value(&format!("{}[{}] must be [a, b] in the plane perpendicular to the axis.", name, i)));
        }
        out.push((plain_number(&position.items()[0], &format!("{}[{}][0]", name, i))?,
                  plain_number(&position.items()[1], &format!("{}[{}][1]", name, i))?));
    }
    if (0..out.len()).any(|i| out[..i].iter().any(|p| p.0 == out[i].0 && p.1 == out[i].1)) {
        return Err(Error::value(&format!("{} must not repeat a position; cylinders are matched one-to-one.", name)));
    }
    Ok(Json::Arr(out.into_iter().map(|(a, b)| Json::Arr(vec![Json::Float(a), Json::Float(b)])).collect()))
}

pub fn normalize_box(value: &Json) -> Result<Vec<f64>> {
    if !matches!(value, Json::Arr(_)) || value.items().len() != 6 {
        return Err(Error::value("box_mm must be [xmin, ymin, zmin, xmax, ymax, zmax]."));
    }
    let mut out = Vec::new();
    for (i, v) in value.items().iter().enumerate() { out.push(plain_number(v, &format!("box_mm[{}]", i))?); }
    if (0..3).any(|i| out[i + 3] <= out[i]) { return Err(Error::value("box_mm maximum values must be greater than minimums.")); }
    Ok(out)
}

fn id_ok(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) && id.len() <= 80
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_revision(value: &str) -> bool {
    value.len() == 34 && value.starts_with("r_") && contract::is_hex(&value[2..], 32)
}

fn known_fields(kind: &str) -> Option<&'static str> {
    match kind {
        "dimension" => Some("axis expected_mm tolerance_mm"),
        "cylinders" => Some("axis diameter_mm count tolerance_mm"),
        "preserve_cylinders" => Some("axis diameter_mm tolerance_mm baseline_revision_id"),
        "positioned_cylinders" => Some("axis diameter_mm positions_mm position_tolerance_mm tolerance_mm"),
        "keepout" => Some("box_mm max_volume_mm3"),
        "material" => Some("box_mm min_volume_mm3"),
        "external" => Some("validator"),
        _ => None,
    }
}

fn set_default(settings: &mut Json, key: &str, value: f64) {
    if settings.get(key).is_none() { settings.set(key, Json::Float(value)); }
}

/// `compile_policy`: readable declarations, inherited or explicitly versioned.
pub fn compile_policy(declaration: &Json, previous: Option<&Json>, core: bool, profile: &Json) -> Result<Option<Json>> {
    let previous = previous.filter(|p| !p.is_null());
    if declaration.is_null() {
        let previous = match previous { Some(p) => p, None => return Ok(None) };
        if core {
            let first = need(previous, "checks")?.items().first().ok_or_else(|| Error::value("list index out of range"))?;
            if !contract::same(at(need(first, "settings")?, "validation_profile"), profile) {
                return Err(Error::value("Changing the validation profile needs an explicit checks file with actor and rationale."));
            }
        }
        return Ok(Some(contract::validate(previous, Some("target_policy"))?));
    }
    if !declaration.is_obj() || declaration.entries().iter().any(|(k, _)| !matches!(k.as_str(), "schema_version" | "checks" | "actor" | "rationale")) {
        return Err(Error::value("Checks must be an object with schema_version, checks, and optional actor/rationale."));
    }
    if at(declaration, "schema_version").int() != Some(1) { return Err(Error::value("Unsupported requirements schema_version; use 1.")); }
    let rows = at(declaration, "checks");
    if !matches!(rows, Json::Arr(_)) || rows.items().len() > 100 { return Err(Error::value("checks must be an array of at most 100 declarations.")); }
    let mut specs: Vec<Json> = Vec::new();
    if core {
        for name in ["execution", "written_geometry"] {
            specs.push(json::obj(vec![
                ("check_id", name.into()), ("definition_version", Json::Int(1)),
                ("settings", json::obj(vec![("kind", name.into()), ("validation_profile", profile.clone())])),
                ("require_completion", true.into()), ("blocks_on_failure", true.into()),
            ]));
        }
    }
    for row in rows.items() {
        if !row.is_obj() { return Err(Error::value("Each check must be an object.")); }
        let id = at(row, "check_id").str().unwrap_or("");
        if !id_ok(id) || core_id(id) {
            return Err(Error::value("Use a unique check_id (letters, digits, hyphens, underscores); core IDs are reserved."));
        }
        let kind = match at(row, "kind").str() { Some(k) => k, None => return Err(Error::value("kind must be a string naming a supported check.")) };
        let allowed = known_fields(kind);
        let fine = allowed.map(|names| row.entries().iter().all(|(k, _)|
            matches!(k.as_str(), "check_id" | "kind" | "required") || names.split(' ').any(|n| n == k.as_str()))).unwrap_or(false);
        if !fine { return Err(Error::value("Unknown check kind or fields; use the documented requirements schema.")); }
        let required = match row.get("required") { None => true, Some(Json::Bool(b)) => *b, _ => return Err(Error::value("required must be a boolean.")) };
        let mut settings = row.clone();
        settings.remove("check_id");
        settings.remove("required");
        let cylinders = matches!(kind, "cylinders" | "preserve_cylinders" | "positioned_cylinders");
        if kind == "dimension" || cylinders {
            if !matches!(at(row, "axis").str(), Some("x") | Some("y") | Some("z")) {
                return Err(Error::value("axis must be x, y, or z in the assembly frame."));
            }
            set_default(&mut settings, "tolerance_mm", 0.1);
            positive(at(&settings, "tolerance_mm"), "tolerance_mm")?;
        }
        if kind == "dimension" { positive(at(row, "expected_mm"), "expected_mm")?; }
        else if cylinders { positive(at(row, "diameter_mm"), "diameter_mm")?; }
        if kind == "positioned_cylinders" {
            settings.set("positions_mm", validate_positions(at(row, "positions_mm"), "positions_mm")?);
            set_default(&mut settings, "position_tolerance_mm", 0.1);
            positive(at(&settings, "position_tolerance_mm"), "position_tolerance_mm")?;
        }
        if kind == "cylinders" && !at(row, "count").int().map(|c| c >= 0 && c <= 200).unwrap_or(false) {
            return Err(Error::value("count must be an integer between 0 and 200."));
        }
        if kind == "preserve_cylinders" && !is_revision(&versioning::py_str(at(row, "baseline_revision_id"))) {
            return Err(Error::value("baseline_revision_id must identify a retained geometry revision."));
        }
        if kind == "keepout" || kind == "material" {
            let limits = normalize_box(at(row, "box_mm"))?;
            settings.set("box_mm", json::arr(limits));
            if kind == "keepout" {
                set_default(&mut settings, "max_volume_mm3", 0.0);
                number(at(&settings, "max_volume_mm3"), "max_volume_mm3", 0.0, "0")?;
            } else {
                positive(at(row, "min_volume_mm3"), "min_volume_mm3")?;
            }
        }
        if kind == "external" && at(row, "validator").str().map(|s| s.trim().is_empty()).unwrap_or(true) {
            return Err(Error::value("external checks need a validator name; unavailable adapters never pass."));
        }
        specs.push(json::obj(vec![
            ("check_id", id.into()), ("definition_version", Json::Int(1)), ("settings", settings),
            ("require_completion", required.into()), ("blocks_on_failure", required.into()),
        ]));
    }
    let ids: Vec<&str> = specs.iter().filter_map(|s| at(s, "check_id").str()).collect();
    if (0..ids.len()).any(|i| ids[..i].contains(&ids[i])) { return Err(Error::value("check_id values must be unique.")); }
    let mut version = 1;
    let mut successor = None;
    if let Some(previous) = previous {
        if contract::same(&Json::Arr(specs.clone()), need(previous, "checks")?) {
            return Ok(Some(contract::validate(previous, Some("target_policy"))?));
        }
        if !at(declaration, "actor").truthy() || !at(declaration, "rationale").truthy() {
            return Err(Error::value("A policy change requires actor and rationale; requirements cannot silently disappear."));
        }
        version = need(previous, "version")?.int().and_then(|v| v.checked_add(1)).ok_or_else(|| Error::value("policy version must be an integer"))?;
        successor = Some((previous, at(declaration, "actor").clone(), at(declaration, "rationale").clone()));
    }
    Ok(Some(contract::make_policy("cad", "cad-requirements", version, specs, successor)?))
}

pub fn probe_boxes(policy: &Json) -> Vec<Json> {
    at(policy, "checks").items().iter().filter(|s| matches!(at(at(s, "settings"), "kind").str(), Some("keepout") | Some("material")))
        .map(|s| at(at(s, "settings"), "box_mm").clone()).collect()
}

fn floats(value: &Json) -> Result<Vec<f64>> {
    value.items().iter().map(|v| v.num().ok_or_else(|| Error::value("expected a number"))).collect()
}

fn selected(measured: &Json, settings: &Json, diameter: bool) -> Result<Vec<Json>> {
    let axis = match need(settings, "axis")?.str() { Some("x") => 0, Some("y") => 1, Some("z") => 2, _ => return Err(Error::value("substring not found")) };
    let mut out = Vec::new();
    for cylinder in need(measured, "cylinders")?.items() {
        let direction = floats(need(cylinder, "direction")?)?;
        if direction.len() <= axis { return Err(Error::value("list index out of range")); }
        if direction[axis].abs() < 1.0 - 1e-10 { continue; }
        if diameter {
            let d = plain_number(need(cylinder, "diameter_mm")?, "diameter_mm")?;
            let want = plain_number(need(settings, "diameter_mm")?, "diameter_mm")?;
            let tolerance = plain_number(need(settings, "tolerance_mm")?, "tolerance_mm")?;
            if (d - want).abs() > tolerance + 1e-9 { continue; }
        }
        out.push(cylinder.clone());
    }
    Ok(out)
}

fn distance(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).fold(0.0, |sum, (x, y)| sum + (x - y) * (x - y)).sqrt()
}

fn augment(costs: &[Vec<f64>], limit: f64, i: usize, seen: &mut Vec<bool>, assigned: &mut Vec<Option<usize>>) -> bool {
    for j in 0..costs[i].len() {
        if costs[i][j] > limit || seen[j] { continue; }
        seen[j] = true;
        let free = match assigned[j] { None => true, Some(other) => augment(costs, limit, other, seen, assigned) };
        if free { assigned[j] = Some(i); return true; }
    }
    false
}

fn matching(costs: &[Vec<f64>], limit: f64, columns: usize) -> Option<Vec<Option<usize>>> {
    let mut assigned = vec![None; columns];
    for i in 0..costs.len() {
        if !augment(costs, limit, i, &mut vec![false; columns], &mut assigned) { return None; }
    }
    Some(assigned)
}

/// One assignment that meets the center and diameter tolerances together.
fn displacement(before: &[Json], after: &[Json]) -> Result<(f64, f64)> {
    let mut distances = Vec::new();
    let mut diameters = Vec::new();
    for a in before {
        let center = floats(need(a, "center_mm")?)?;
        let size = plain_number(need(a, "diameter_mm")?, "diameter_mm")?;
        let mut d = Vec::new();
        let mut r = Vec::new();
        for b in after {
            d.push(distance(&center, &floats(need(b, "center_mm")?)?));
            r.push((size - plain_number(need(b, "diameter_mm")?, "diameter_mm")?).abs());
        }
        distances.push(d);
        diameters.push(r);
    }
    let costs: Vec<Vec<f64>> = distances.iter().zip(diameters.iter())
        .map(|(d, r)| d.iter().zip(r.iter()).map(|(x, y)| x.max(*y)).collect()).collect();
    let mut choices: Vec<f64> = Vec::new();
    for row in &costs { for v in row { if !choices.contains(v) { choices.push(*v); } } }
    choices.sort_by(|a, b| a.total_cmp(b));
    let (mut low, mut high) = (0, choices.len() - 1);
    while low < high {
        let middle = (low + high) / 2;
        if matching(&costs, choices[middle], after.len()).is_some() { high = middle; } else { low = middle + 1; }
    }
    let assigned = matching(&costs, choices[low], after.len()).ok_or_else(|| Error::value("no assignment"))?;
    let (mut most, mut widest) = (0.0f64, 0.0f64);
    for (j, i) in assigned.iter().enumerate() {
        if let Some(i) = i { most = most.max(distances[*i][j]); widest = widest.max(diameters[*i][j]); }
    }
    Ok((most, widest))
}

fn largest(values: &[f64]) -> Json {
    let mut out: Option<f64> = None;
    for v in values { if out.map(|o| *v > o).unwrap_or(true) { out = Some(*v); } }
    out.into()
}

fn face_indices(rows: &[Json]) -> Json {
    let mut out: Vec<i64> = Vec::new();
    for row in rows { for i in at(row, "face_indices").items() { if let Some(v) = i.int() { out.push(v); } } }
    out.sort();
    json::arr(out)
}

fn planar(axis: &str, center: &[f64]) -> Result<Vec<f64>> {
    if center.len() < 3 { return Err(Error::value("list index out of range")); }
    Ok(match axis { "x" => vec![center[1], center[2]], "y" => vec![center[0], center[2]], _ => vec![center[0], center[1]] })
}

fn assign_positions(costs: &[Vec<f64>], tolerance: f64, i: usize, seen: &mut Vec<bool>, assigned: &mut Vec<Option<usize>>) -> bool {
    for j in 0..costs[i].len() {
        if costs[i][j] > tolerance + 1e-9 || seen[j] { continue; }
        seen[j] = true;
        let free = match assigned[j] { None => true, Some(other) => assign_positions(costs, tolerance, other, seen, assigned) };
        if free { assigned[j] = Some(i); return true; }
    }
    false
}

fn positioned(cylinders: &Json, settings: &Json) -> Result<(bool, Json)> {
    let axis = need(settings, "axis")?.str().unwrap_or("");
    let index = match axis { "x" => 0, "y" => 1, "z" => 2, _ => return Err(Error::value("axis must be x, y, or z (optionally prefixed with '+').")) };
    let diameter = plain_number(need(settings, "diameter_mm")?, "diameter_mm")?;
    let diameter_tolerance = plain_number(need(settings, "tolerance_mm")?, "tolerance_mm")?;
    let positions = validate_positions(need(settings, "positions_mm")?, "positions_mm")?;
    let tolerance = plain_number(need(settings, "position_tolerance_mm")?, "position_tolerance_mm")?;
    let mut candidates: Vec<Json> = Vec::new();
    for cylinder in cylinders.items() {
        let direction = if at(cylinder, "direction").truthy() { floats(at(cylinder, "direction"))? } else { vec![0.0, 0.0, 0.0] };
        if direction.len() <= index { return Err(Error::value("list index out of range")); }
        if direction[index].abs() < 1.0 - 1e-10 { continue; }
        let size = plain_number(need(cylinder, "diameter_mm")?, "diameter_mm")?;
        if (size - diameter).abs() > diameter_tolerance + 1e-9 { continue; }
        candidates.push(json::obj(vec![
            ("diameter_mm", Json::Float(size)), ("position_mm", json::arr(planar(axis, &floats(need(cylinder, "center_mm")?)?)?)),
            ("face_indices", Json::Arr(at(cylinder, "face_indices").items().to_vec())),
        ]));
    }
    if candidates.len() > 200 {
        return Err(Error::value("Positioned-cylinder check matched more than 200 measured cylinders; narrow the diameter or axis."));
    }
    let mut costs = Vec::new();
    for position in positions.items() {
        let want = floats(position)?;
        let mut row = Vec::new();
        for c in &candidates { let have = floats(at(c, "position_mm"))?; row.push((want[0] - have[0]).hypot(want[1] - have[1])); }
        costs.push(row);
    }
    let mut assigned: Vec<Option<usize>> = vec![None; candidates.len()];
    for i in 0..costs.len() { assign_positions(&costs, tolerance, i, &mut vec![false; candidates.len()], &mut assigned); }
    let smallest = |row: &Vec<f64>| row.iter().copied().fold(None, |m: Option<f64>, v| Some(match m { Some(m) => if v < m { v } else { m }, None => v }));
    let (mut matches, mut missing) = (Vec::new(), Vec::new());
    let (mut matched, mut errors, mut nearest) = (Vec::new(), Vec::new(), Vec::new());
    for (i, position) in positions.items().iter().enumerate() {
        let near = smallest(&costs[i]);
        if let Some(n) = near { nearest.push(n); }
        match assigned.iter().position(|a| *a == Some(i)) {
            None => {
                missing.push(position.clone());
                if let Some(n) = near { errors.push(n); }
                matches.push(json::obj(vec![("expected_mm", position.clone()), ("measured_mm", Json::Null), ("error_mm", Json::Null), ("nearest_error_mm", near.into())]));
            }
            Some(j) => {
                let error = costs[i][j];
                matched.push(error);
                errors.push(error);
                matches.push(json::obj(vec![
                    ("expected_mm", position.clone()), ("measured_mm", at(&candidates[j], "position_mm").clone()), ("error_mm", error.into()),
                    ("nearest_error_mm", near.into()), ("diameter_mm", at(&candidates[j], "diameter_mm").clone()),
                    ("face_indices", at(&candidates[j], "face_indices").clone()),
                ]));
            }
        }
    }
    let extra: Vec<Json> = (0..candidates.len()).filter(|j| assigned[*j].is_none()).map(|j| candidates[j].clone()).collect();
    let passed = missing.is_empty() && extra.is_empty() && candidates.len() == positions.items().len()
        && !matched.is_empty() && matched.iter().all(|e| *e <= tolerance + 1e-9);
    let observed = json::obj(vec![
        ("expected_count", positions.items().len().into()), ("measured_count", candidates.len().into()), ("axis", axis.into()),
        ("positions_mm", positions.clone()), ("diameter_mm", diameter.into()), ("diameter_tolerance_mm", diameter_tolerance.into()),
        ("position_tolerance_mm", tolerance.into()), ("matches", Json::Arr(matches)), ("missing_positions_mm", Json::Arr(missing)),
        ("extra_cylinders", Json::Arr(extra)), ("max_position_error_mm", largest(&errors)),
        ("max_nearest_position_error_mm", largest(&nearest)), ("max_matched_position_error_mm", largest(&matched)),
        ("affected_face_indices", face_indices(&candidates)), ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
    ]);
    Ok((passed, observed))
}

fn probe(rows: &Json, kind: &str, box_mm: &Json, threshold: &Json) -> Result<(bool, Json)> {
    let limits = normalize_box(box_mm)?;
    let shown = json::arr(limits.clone()).dumps();
    let mut row = None;
    for r in rows.items() {
        let have = floats(need(r, "box_mm")?)?;
        if have == limits { row = Some(r); }
    }
    let row = match row { Some(r) => r, None => return Err(Error::value(&format!("Material probe evidence is unavailable for box {}.", shown))) };
    if row.get("error").is_some() {
        let detail = if at(row, "error").truthy() { versioning::py_str(at(row, "error")) } else { "unknown probe failure".to_string() };
        return Err(Error::value(&format!("Material probe failed for box {}: {}.", shown, detail)));
    }
    if row.get("volume_mm3").is_none() { return Err(Error::value(&format!("Material probe evidence is incomplete for box {}.", shown))); }
    let volume = match at(row, "volume_mm3").num() {
        Some(v) => if v.is_finite() { v } else { return Err(Error::value(&format!("Material probe measured a non-finite volume for box {}.", shown))) },
        None => return Err(Error::value("could not convert to float")),
    };
    let threshold = plain_number(threshold, "threshold")?;
    let passed = if kind == "keepout" { volume <= threshold + 1e-9 } else { volume >= threshold - 1e-9 };
    let mut observed = json::obj(vec![
        ("kind", kind.into()), ("box_mm", json::arr(limits)), ("volume_mm3", volume.into()),
        ("units", "mm3".into()), ("coordinate_frame", "assembly".into()),
    ]);
    observed.set(if kind == "keepout" { "max_volume_mm3" } else { "min_volume_mm3" }, threshold.into());
    Ok((passed, observed))
}

/// The observed values and the state of one declared check.
fn measure(spec: &Json, measurements: &Json, baselines: &[(String, Json)]) -> Result<(&'static str, Json)> {
    let settings = need(spec, "settings")?;
    let kind = need(settings, "kind")?.str().unwrap_or("");
    let tolerance = at(settings, "tolerance_mm");
    let slack = tolerance.num().unwrap_or(0.0);
    match kind {
        "dimension" => {
            let axis = need(settings, "axis")?.str().unwrap_or("");
            let value = need(need(measurements, "dimensions")?, axis)?;
            let measured = plain_number(value, "measured dimension")?;
            let expected = plain_number(need(settings, "expected_mm")?, "expected_mm")?;
            let observed = json::obj(vec![
                ("expected_mm", at(settings, "expected_mm").clone()), ("measured_mm", value.clone()), ("tolerance_mm", tolerance.clone()),
                ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
            ]);
            Ok((if (measured - expected).abs() <= slack + 1e-9 { "pass" } else { "fail" }, observed))
        }
        "cylinders" | "preserve_cylinders" => {
            let found = selected(measurements, settings, true)?;
            if found.len() > 200 { return Err(Error::value("Selected cylinder budget exceeded (200); narrow the requirement.")); }
            let mut observed = json::obj(vec![
                ("cylinders", Json::Arr(selected(measurements, settings, false)?)), ("matched_count", found.len().into()),
                ("tolerance_mm", tolerance.clone()), ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
                ("affected_face_indices", face_indices(&found)),
            ]);
            if kind == "cylinders" {
                observed.set("expected_diameter_mm", need(settings, "diameter_mm")?.clone());
                observed.set("expected_count", need(settings, "count")?.clone());
                Ok((if contract::same(&Json::from(found.len()), at(settings, "count")) { "pass" } else { "fail" }, observed))
            } else {
                let id = need(spec, "check_id")?.str().unwrap_or("");
                let baseline = match baselines.iter().find(|(k, _)| k.as_str() == id) {
                    Some((_, b)) => b,
                    None => return Err(Error::value("Pinned preservation baseline is unavailable.")),
                };
                let before = selected(baseline, settings, true)?;
                if before.is_empty() || before.len() > 200 { return Err(Error::value("Baseline must identify 1..200 cylinders; inspect the requirement.")); }
                let change = if before.len() == found.len() { Some(displacement(&before, &found)?) } else { None };
                observed.set("baseline_revision_id", need(settings, "baseline_revision_id")?.clone());
                observed.set("baseline_cylinders", Json::Arr(before));
                observed.set("expected_displacement_mm", Json::Int(0));
                observed.set("max_displacement_mm", change.map(|c| c.0).into());
                observed.set("max_diameter_change_mm", change.map(|c| c.1).into());
                let kept = change.map(|c| c.0.max(c.1) <= slack + 1e-9).unwrap_or(false);
                Ok((if kept { "pass" } else { "fail" }, observed))
            }
        }
        "positioned_cylinders" => {
            let (passed, mut observed) = positioned(need(measurements, "cylinders")?, settings)?;
            observed.set("tolerance_mm", tolerance.clone());
            Ok((if passed { "pass" } else { "fail" }, observed))
        }
        "keepout" | "material" => {
            let threshold = need(settings, if kind == "keepout" { "max_volume_mm3" } else { "min_volume_mm3" })?;
            let (passed, observed) = probe(at(measurements, "material_volumes"), kind, need(settings, "box_mm")?, threshold)?;
            Ok((if passed { "pass" } else { "fail" }, observed))
        }
        _ => Err(Error::value(&format!("Unsupported check kind '{}'.", kind))),
    }
}

/// `evaluate_checks`: every declared result. Missing evidence is never a measured failure.
pub fn evaluate(candidate: &Json, policy: &Json, measurements: Option<&Json>, baselines: &[(String, Json)], reason: Option<&str>) -> Result<Vec<Json>> {
    let mut results = Vec::new();
    for spec in need(policy, "checks")?.items() {
        let id = need(spec, "check_id")?.str().unwrap_or("");
        if core_id(id) { continue; }
        let settings = need(spec, "settings")?;
        let mut state = "unavailable";
        let mut observed = json::obj(vec![("reason", reason.unwrap_or("Measurement evidence unavailable.").into())]);
        let evidence: Vec<Json> = need(candidate, "inputs")?.items().iter().filter(|a| at(a, "role").str() != Some("source"))
            .map(|a| json::obj(vec![("artifact", at(a, "path").clone()), ("sha256", at(a, "sha256").clone())])).collect();
        if at(settings, "kind").str() == Some("external") {
            observed = json::obj(vec![
                ("reason", reason.unwrap_or("Validator adapter is not installed.").into()),
                ("validator", need(settings, "validator")?.clone()),
            ]);
        } else if let Some(measurements) = measurements {
            match measure(spec, measurements, baselines) {
                Ok((s, o)) => { state = s; observed = o; }
                Err(e) => observed = json::obj(vec![("reason", e.message.into())]),
            }
        }
        let action = json::obj(vec![
            ("action", (if state == "pass" { "inspect" } else if state == "fail" { "repair" } else { "supply_evidence" }).into()),
            ("check_id", id.into()), ("revision_id", need(candidate, "revision_id")?.clone()), ("more_at", "agentcad docs check-spec".into()),
        ]);
        results.push(contract::make_check_result(candidate, policy, id, state, observed, evidence, vec![action])?);
    }
    Ok(results)
}
