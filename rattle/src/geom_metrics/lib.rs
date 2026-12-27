//! metrics.py, with the occupied-space volume of helpers.py.
use base::json::{self, Json};
use geom_base::{ask, int, list, num, point, round4, xyz4, Shape};

pub const SAFE_BOOLEAN_TOLERANCE_MM: f64 = 1e-7;

/// `_canonical_occupied_shape`: the shape with overlapping solids counted once. The error is Python's message.
pub fn occupied_shape(shape: Shape, label: &str) -> Result<Shape, String> {
    let answer = ask("geom_occupied", shape, vec![("tolerance", SAFE_BOOLEAN_TOLERANCE_MM.into())])?;
    let detail = answer.get("detail").and_then(|d| d.str()).unwrap_or("");
    let lines: Vec<&str> = detail.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let suffix = if lines.is_empty() { String::new() } else { format!(": {}", lines.join("; ")) };
    match answer.get("failure").and_then(|f| f.str()) {
        Some("kernel") => Err(format!("{} occupied-volume validation failed in the CAD kernel: {}", label, detail)),
        Some("validation") => Err(format!("{} occupied-volume validation failed{}", label, suffix)),
        Some("extraction") => Err(format!("{} occupied-volume extraction failed{}", label, suffix)),
        Some("invalid") => Err(format!("{} occupied-volume validation returned invalid geometry", label)),
        _ => Ok(Shape(int(&answer, "shape"))),
    }
}

/// `extract_validity_errors` on a fresh analyzer: whether the shape is valid, and the sorted error names.
pub fn kernel_check(shape: Shape) -> Result<(bool, Vec<Json>), String> {
    let answer = ask("geom_brep_check", shape, vec![("entities", false.into())])?;
    Ok((answer.get("valid").and_then(|v| v.bool()) == Some(true), list(&answer, "errors").to_vec()))
}

/// `compute_metrics`.
pub fn compute(shape: Shape, check_validity: bool) -> Result<Json, String> {
    let bbox = ask("geom_tight_box", shape, vec![])?;
    let at = |i: usize| list(&bbox, "box").get(i).and_then(|v| v.num()).unwrap_or(f64::NAN);
    let pair = |i: usize| json::arr(vec![round4(at(i)), round4(at(i + 3))]);
    let bb = json::obj(vec![("x", pair(0)), ("y", pair(1)), ("z", pair(2))]);
    let size = |i: usize| round4(at(i + 3) - at(i));
    let dims = json::obj(vec![("x", size(0).into()), ("y", size(1).into()), ("z", size(2).into())]);

    let mut volume_shape = shape;
    let mut measurement = None;
    let mut warnings: Vec<Json> = Vec::new();
    if int(&ask("geom_solid_count", shape, vec![])?, "solids") >= 2 {
        match occupied_shape(shape, "metrics") {
            Ok(s) => { volume_shape = s; measurement = Some(json::obj(vec![("status", "success".into()), ("basis", "occupied_space".into())])); }
            Err(why) => {
                measurement = Some(json::obj(vec![("status", "fallback".into()), ("basis", "sum_of_members".into()), ("reason", why.into())]));
                warnings.push("Occupied volume could not be measured. Volume and center_of_mass use the original members; overlapping material may be double-counted.".into());
            }
        }
    }
    let props = ask("geom_volume", volume_shape, vec![])?;
    let mut volume = round4(num(&props, "volume"));
    if volume == 0.0 { volume = 0.0; }
    let com = xyz4(point(props.get("center")));
    let mut area = round4(num(&ask("geom_area", shape, vec![])?, "area"));
    if area == 0.0 { area = 0.0; }
    let counts = ask("geom_counts", shape, vec![])?;
    let mut result = json::obj(vec![
        ("bounding_box", bb), ("dimensions", dims), ("volume", volume.into()), ("surface_area", area.into()), ("center_of_mass", com),
        ("face_count", int(&counts, "faces").into()), ("edge_count", int(&counts, "edges").into()),
    ]);
    if let Some(m) = measurement { result.set("volume_measurement", m); }
    if check_validity {
        let (valid, errors) = kernel_check(shape)?;
        result.set("is_valid", valid.into());
        if !valid && !errors.is_empty() { result.set("validity_errors", Json::Arr(errors)); }
    }
    if volume < 0.0 {
        warnings.push("Negative volume detected \u{2014} shape may have inverted normals. If you built a wire manually, check winding order (CCW in XY \u{2192} +Z normal). Try reversing the wire or using subtractive construction (cut from a blank).".into());
    }
    if !warnings.is_empty() { result.set("warnings", Json::Arr(warnings)); }
    Ok(result)
}
