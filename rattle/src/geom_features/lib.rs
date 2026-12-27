//! feature_checks.py: probes and positioned cylinders, on plain numbers.
use base::json::{self, Json};
use geom_base::{ask, list, num, point, Shape};

pub const MAX_POSITIONED_CYLINDERS: usize = 200;
pub const MIN_PROBE_EXTENT_MM: f64 = 1e-6;

/// `_number`: a finite number, not a bool.
fn number(value: &Json, name: &str) -> Result<f64, String> {
    match value.num() { Some(v) if v.is_finite() => Ok(v), _ => Err(format!("{} must be a finite number.", name)) }
}

/// `validate_positions`: 2D positions perpendicular to a cylinder axis.
pub fn validate_positions(value: Option<&Json>, name: &str) -> Result<Vec<[f64; 2]>, String> {
    let items = match value { Some(Json::Arr(v)) if !v.is_empty() => v, _ => return Err(format!("{} must be a non-empty array of [a, b] positions.", name)) };
    if items.len() > MAX_POSITIONED_CYLINDERS { return Err(format!("{} may declare at most {} positions.", name, MAX_POSITIONED_CYLINDERS)); }
    let mut out: Vec<[f64; 2]> = Vec::new();
    for (i, position) in items.iter().enumerate() {
        let pair = match position { Json::Arr(v) if v.len() == 2 => v, _ => return Err(format!("{}[{}] must be [a, b] in the plane perpendicular to the axis.", name, i)) };
        out.push([number(&pair[0], &format!("{}[{}][0]", name, i))?, number(&pair[1], &format!("{}[{}][1]", name, i))?]);
    }
    for i in 0..out.len() {
        for j in 0..i { if out[i][0] == out[j][0] && out[i][1] == out[j][1] { return Err(format!("{} must not repeat a position; cylinders are matched one-to-one.", name)); } }
    }
    Ok(out)
}

/// `normalize_box`: [xmin, ymin, zmin, xmax, ymax, zmax].
pub fn normalize_box(value: Option<&Json>, name: &str) -> Result<[f64; 6], String> {
    let items = match value { Some(Json::Arr(v)) if v.len() == 6 => v, _ => return Err(format!("{} must be [xmin, ymin, zmin, xmax, ymax, zmax].", name)) };
    let mut out = [0.0; 6];
    for i in 0..6 { out[i] = number(&items[i], &format!("{}[{}]", name, i))?; }
    if (0..3).any(|i| out[i + 3] <= out[i]) { return Err(format!("{} maximum values must be greater than minimums.", name)); }
    Ok(out)
}

fn floats(values: &[f64]) -> Json { json::arr(values.to_vec()) }

/// `extract_cylinders`: one row per cylinder axis and diameter, with its face IDs.
pub fn extract_cylinders(shape: Shape) -> Result<Vec<Json>, String> {
    let answer = ask("geom_cylinders", shape, vec![])?;
    let mut keys: Vec<Vec<f64>> = Vec::new();
    let mut rows: Vec<(f64, [f64; 3], [f64; 3], Vec<Json>)> = Vec::new();
    for face in list(&answer, "rows") {
        let mut direction = point(face.get("direction"));
        if direction.iter().copied().find(|v| v.abs() > 1e-12).unwrap_or(1.0) < 0.0 { direction = [-direction[0], -direction[1], -direction[2]]; }
        let at = point(face.get("location"));
        let projection = geom_base::sum(&[at[0] * direction[0], at[1] * direction[1], at[2] * direction[2]]);
        let center = [at[0] - projection * direction[0], at[1] - projection * direction[1], at[2] - projection * direction[2]];
        let diameter = num(face, "radius") * 2.0;
        let key: Vec<f64> = [diameter, direction[0], direction[1], direction[2], center[0], center[1], center[2]].iter().map(|&v| base::pyfmt::round(v, 9)).collect();
        let found = match keys.iter().position(|k| *k == key) {
            Some(i) => i,
            None => { keys.push(key); rows.push((diameter, direction, center, Vec::new())); rows.len() - 1 }
        };
        rows[found].3.push(face.get("index").cloned().unwrap_or(Json::Null));
    }
    Ok(rows.into_iter().map(|(d, direction, center, faces)| json::obj(vec![
        ("diameter_mm", d.into()), ("direction", floats(&direction)), ("center_mm", floats(&center)), ("face_indices", Json::Arr(faces)),
    ])).collect())
}

/// `validate_solid_occupancy`: every solid has a positive volume.
pub fn validate_solid_occupancy(shape: Shape) -> Result<Vec<f64>, String> {
    let answer = ask("geom_solid_volumes", shape, vec![])?;
    let volumes: Vec<f64> = list(&answer, "volumes").iter().map(|v| v.num().unwrap_or(f64::NAN)).collect();
    if volumes.is_empty() { return Err("Material probes require at least one solid; this shape contains none.".to_string()); }
    let bad: Vec<String> = volumes.iter().enumerate().filter(|(_, v)| !v.is_finite() || **v <= 0.0)
        .map(|(i, v)| format!("solid {} has signed volume {} mm^3", i + 1, base::pyfmt::float_repr(*v).to_lowercase())).collect();
    if !bad.is_empty() {
        return Err(format!("Material probes are unavailable because every solid must have a positive finite signed volume (reversed or mixed orientations are unsupported): {}.", bad.join("; ")));
    }
    Ok(volumes)
}

/// `material_volumes`: the material inside each distinct box, or why it couldn't be measured.
pub fn material_volumes(shape: Shape, boxes: &[Json]) -> Result<Vec<Json>, String> {
    let mut wanted: Vec<[f64; 6]> = Vec::new();
    for raw in boxes {
        let b = normalize_box(Some(raw), "box_mm")?;
        if !wanted.iter().any(|w| *w == b) { wanted.push(b); }
    }
    if wanted.is_empty() { return Ok(Vec::new()); }
    let probe = validate_solid_occupancy(shape).and_then(|_| geom_metrics::occupied_shape(shape, "material probe"));
    Ok(wanted.iter().map(|b| {
        let row = |key: &str, value: Json| json::obj(vec![("box_mm", floats(b)), (key, value)]);
        let probe = match &probe { Ok(s) => *s, Err(why) => return row("error", why.as_str().into()) };
        let small: Vec<&str> = ["x", "y", "z"].iter().enumerate().filter(|(i, _)| b[*i + 3] - b[*i] < MIN_PROBE_EXTENT_MM).map(|(_, a)| *a).collect();
        if !small.is_empty() {
            return row("error", format!("probe extent on {} is below the {} mm minimum required by OCCT", small.join(", "), base::pyfmt::general(MIN_PROBE_EXTENT_MM)).into());
        }
        let answer = match ask("geom_box_volume", probe, vec![("low", floats(&b[..3])), ("high", floats(&b[3..]))]) { Ok(a) => a, Err(why) => return row("error", why.into()) };
        if let Some(why) = answer.get("failure").and_then(|f| f.str()) { return row("error", why.into()); }
        let mut volume = num(&answer, "volume");
        if !volume.is_finite() { return row("error", format!("ValueError: measured a non-finite volume ({})", base::pyfmt::float_repr(volume).to_lowercase()).into()); }
        if volume.abs() < 1e-12 { volume = 0.0; }
        row("volume_mm3", volume.into())
    }).collect())
}

/// `axis_index`.
pub fn axis_index(axis: &str) -> Result<usize, String> {
    match axis { "x" | "+x" => Ok(0), "y" | "+y" => Ok(1), "z" | "+z" => Ok(2), _ => Err("axis must be x, y, or z (optionally prefixed with '+').".to_string()) }
}

/// `planar_position`: the two coordinates across the axis.
pub fn planar_position(axis: &str, center: [f64; 3]) -> Result<[f64; 2], String> {
    Ok(match axis_index(axis)? { 0 => [center[1], center[2]], 1 => [center[0], center[2]], _ => [center[0], center[1]] })
}

struct Candidate { diameter: f64, position: [f64; 2], faces: Vec<Json> }

impl Candidate {
    fn row(&self) -> Json {
        json::obj(vec![("diameter_mm", self.diameter.into()), ("position_mm", floats(&self.position)), ("face_indices", Json::Arr(self.faces.clone()))])
    }
}

fn assign(costs: &[Vec<f64>], tolerance: f64, expected: usize, seen: &mut Vec<bool>, assigned: &mut Vec<Option<usize>>) -> bool {
    for (candidate, distance) in costs[expected].iter().enumerate() {
        if *distance > tolerance + 1e-9 || seen[candidate] { continue; }
        seen[candidate] = true;
        let free = match assigned[candidate] { None => true, Some(previous) => assign(costs, tolerance, previous, seen, assigned) };
        if free { assigned[candidate] = Some(expected); return true; }
    }
    false
}

fn largest(values: &[f64]) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &v in values { if best.map(|b| v > b).unwrap_or(true) { best = Some(v); } }
    best
}

/// `check_positioned_cylinders`: (passed, observed).
pub fn check_positioned_cylinders(cylinders: &[Json], axis: &str, diameter_mm: f64, diameter_tolerance_mm: f64, positions: &[[f64; 2]], tolerance: f64) -> Result<(bool, Json), String> {
    let index = axis_index(axis)?;
    let mut candidates = Vec::new();
    for c in cylinders {
        let direction = point(c.get("direction"));
        if direction[index].abs() < 1.0 - 1e-10 { continue; }
        if (num(c, "diameter_mm") - diameter_mm).abs() > diameter_tolerance_mm + 1e-9 { continue; }
        candidates.push(Candidate { diameter: num(c, "diameter_mm"), position: planar_position(axis, point(c.get("center_mm")))?, faces: list(c, "face_indices").to_vec() });
    }
    if candidates.len() > MAX_POSITIONED_CYLINDERS {
        return Err(format!("Positioned-cylinder check matched more than {} measured cylinders; narrow the diameter or axis.", MAX_POSITIONED_CYLINDERS));
    }
    let costs: Vec<Vec<f64>> = positions.iter().map(|p| candidates.iter().map(|c| geom_base::dist(p, &c.position)).collect()).collect();
    let mut assigned: Vec<Option<usize>> = vec![None; candidates.len()];
    for expected in 0..costs.len() { let mut seen = vec![false; candidates.len()]; assign(&costs, tolerance, expected, &mut seen, &mut assigned); }
    let nearest: Vec<Option<f64>> = costs.iter().map(|row| {
        let mut best: Option<f64> = None;
        for &v in row { if best.map(|b| v < b).unwrap_or(true) { best = Some(v); } }
        best
    }).collect();
    let mut matches = Vec::new();
    let mut missing = Vec::new();
    let mut matched: Vec<f64> = Vec::new();
    let mut errors: Vec<f64> = Vec::new();
    for (i, position) in positions.iter().enumerate() {
        match assigned.iter().position(|a| *a == Some(i)) {
            None => {
                missing.push(floats(position));
                matches.push(json::obj(vec![("expected_mm", floats(position)), ("measured_mm", Json::Null), ("error_mm", Json::Null), ("nearest_error_mm", nearest[i].into())]));
                if let Some(e) = nearest[i] { errors.push(e); }
            }
            Some(c) => {
                let error = costs[i][c];
                matched.push(error);
                errors.push(error);
                matches.push(json::obj(vec![("expected_mm", floats(position)), ("measured_mm", floats(&candidates[c].position)), ("error_mm", error.into()),
                    ("nearest_error_mm", nearest[i].into()), ("diameter_mm", candidates[c].diameter.into()), ("face_indices", Json::Arr(candidates[c].faces.clone()))]));
            }
        }
    }
    let extra: Vec<Json> = candidates.iter().enumerate().filter(|(i, _)| assigned[*i].is_none()).map(|(_, c)| c.row()).collect();
    let max_matched = largest(&matched);
    let near: Vec<f64> = nearest.iter().filter_map(|v| *v).collect();
    let passed = missing.is_empty() && extra.is_empty() && candidates.len() == positions.len() && max_matched.map(|m| m <= tolerance + 1e-9).unwrap_or(false);
    let mut affected: Vec<i64> = candidates.iter().flat_map(|c| c.faces.iter().filter_map(|f| f.int()).collect::<Vec<i64>>()).collect();
    affected.sort();
    let observed = json::obj(vec![
        ("expected_count", positions.len().into()), ("measured_count", candidates.len().into()), ("axis", axis.into()),
        ("positions_mm", Json::Arr(positions.iter().map(|p| floats(p)).collect())), ("diameter_mm", diameter_mm.into()),
        ("diameter_tolerance_mm", diameter_tolerance_mm.into()), ("position_tolerance_mm", tolerance.into()), ("matches", Json::Arr(matches)),
        ("missing_positions_mm", Json::Arr(missing)), ("extra_cylinders", Json::Arr(extra)), ("max_position_error_mm", largest(&errors).into()),
        ("max_nearest_position_error_mm", largest(&near).into()), ("max_matched_position_error_mm", max_matched.into()),
        ("affected_face_indices", json::arr(affected)), ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
    ]);
    Ok((passed, observed))
}

/// `check_probe`: a keepout or material limit against the measured rows: (passed, observed).
pub fn check_probe(rows: &[Json], kind: &str, box_mm: Option<&Json>, threshold: f64) -> Result<(bool, Json), String> {
    if kind != "keepout" && kind != "material" { return Err("kind must be keepout or material.".to_string()); }
    let b = normalize_box(box_mm, "box_mm")?;
    let shown = geom_base::py_list(floats(&b).items());
    let same = |row: &&Json| { let v: Vec<f64> = list(row, "box_mm").iter().filter_map(|x| x.num()).collect(); v.len() == 6 && (0..6).all(|i| v[i] == b[i]) };
    let row = match rows.iter().rev().find(same) { Some(r) => r, None => return Err(format!("Material probe evidence is unavailable for box {}.", shown)) };
    if let Some(error) = row.get("error") {
        let detail = if error.truthy() { geom_base::py_str(error) } else { "unknown probe failure".to_string() };
        return Err(format!("Material probe failed for box {}: {}.", shown, detail));
    }
    let volume = match row.get("volume_mm3").and_then(|v| v.num()) { Some(v) => v, None => return Err(format!("Material probe evidence is incomplete for box {}.", shown)) };
    if !volume.is_finite() { return Err(format!("Material probe measured a non-finite volume for box {}.", shown)); }
    let passed = if kind == "keepout" { volume <= threshold + 1e-9 } else { volume >= threshold - 1e-9 };
    let mut observed = json::obj(vec![("kind", kind.into()), ("box_mm", floats(&b)), ("volume_mm3", volume.into()), ("units", "mm3".into()), ("coordinate_frame", "assembly".into())]);
    observed.set(if kind == "keepout" { "max_volume_mm3" } else { "min_volume_mm3" }, threshold.into());
    Ok((passed, observed))
}
