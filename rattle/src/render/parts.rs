//! part_rendering.py `saved_render_parts`: which sub-shape of a reloaded STEP each saved part is.
use crate::scene::Part;
use crate::{ask, handle};
use base::json::{self, Json};

struct Member { shape: i64, faces: Vec<i64>, metrics: Json }

/// Python's `math.isclose` with the tolerances of `_matches`, for a saved value that has to be a finite number.
fn close(saved: Option<&Json>, measured: f64, relative: f64) -> bool {
    match saved.and_then(|v| v.num()) {
        Some(a) if a.is_finite() => a == measured || ((a - measured).abs() <= (relative * a.abs().max(measured.abs())).max(2e-4)),
        _ => false,
    }
}

/// `==` between a saved value and a count.
fn counts(saved: Option<&Json>, measured: Option<i64>) -> bool {
    let value = match saved { Some(Json::Bool(b)) => Some(*b as i64 as f64), Some(v) => v.num(), None => None };
    value.is_some() && value == measured.map(|m| m as f64)
}

fn matches(saved: &Json, measured: &Json) -> bool {
    let number = |key: &str, i: usize| measured.get(key).and_then(|v| v.items().get(i)).and_then(|n| n.num()).unwrap_or(f64::NAN);
    let one = |key: &str| measured.get(key).and_then(|v| v.num()).unwrap_or(f64::NAN);
    let count = |key: &str| measured.get(key).and_then(|v| v.int());
    if !counts(saved.get("face_count"), count("face_count")) || !counts(saved.get("edge_count"), count("edge_count")) { return false; }
    for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
        let side = saved.get("bounding_box").and_then(|b| b.get(axis));
        for (k, key) in ["low", "high"].into_iter().enumerate() {
            if !close(side.and_then(|s| s.items().get(k)), number(key, i), 1e-9) { return false; }
        }
        if !close(saved.get("center_of_mass").and_then(|c| c.get(axis)), number("center", i), 1e-9) { return false; }
    }
    close(saved.get("volume"), one("volume"), 1e-6) && close(saved.get("surface_area"), one("surface_area"), 1e-6)
}

/// A complete, unambiguous mapping of the saved `parts` to shapes, or None. Each result has the part's own fields
/// for the renderer; the entries are in the order of `parts`.
pub fn saved_render_parts(shape: i64, parts: &Json) -> Result<Option<Vec<Part>>, String> {
    let list = parts.items();
    if list.is_empty() || !list.iter().all(|p| p.is_obj()) { return Ok(None); }
    let answer = ask("view_members", vec![("shape", shape.into())])?;
    let faces = handle(&answer, "faces")?;
    if faces == 0 { return Ok(None); }
    let mut members = Vec::new();
    for m in answer.get("members").map(|v| v.items()).unwrap_or(&[]) {
        members.push(Member { shape: handle(m, "shape")?, faces: m.get("faces").map(|f| f.items().iter().filter_map(|v| v.int()).collect()).unwrap_or_default(),
            metrics: m.get("metrics").cloned().unwrap_or(Json::Null) });
    }
    let mut used = vec![false; faces as usize + 1];
    let mut result = Vec::new();
    for part in list {
        let metrics = match part.get("metrics") { Some(m) if m.is_obj() => m, _ => return Ok(None) };
        let found: Vec<&Member> = members.iter().filter(|m| matches(metrics, &m.metrics)).collect();
        if found.len() != 1 { return Ok(None); }
        for i in &found[0].faces {
            if used[*i as usize] { return Ok(None); }
            used[*i as usize] = true;
        }
        result.push(Part { shape: Some(found[0].shape), color: part.get("color").cloned().unwrap_or(Json::Null),
            material: part.get("material").and_then(|v| v.str()).map(|s| s.to_string()) });
    }
    if !used.iter().skip(1).all(|u| *u) { return Ok(None); }
    let shapes: Vec<i64> = result.iter().filter_map(|p| p.shape).collect();
    let covered = ask("view_covers", vec![("shape", shape.into()), ("parts", json::arr(shapes))])?.get("covered").and_then(|v| v.bool()).unwrap_or(false);
    Ok(if covered { Some(result) } else { None })
}
