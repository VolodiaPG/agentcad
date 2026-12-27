//! export.py and export_validation.py: mesh export and the reports about it.
pub mod written;
use base::json::{self, Json};
use base::paths;
use geom_base::{ask, list, Shape};
use std::path::Path;

pub const LINEAR_DEFLECTION: f64 = 0.1;
const PALETTE: [[f64; 3]; 10] = [[0.33, 0.55, 0.80], [0.90, 0.35, 0.30], [0.30, 0.69, 0.31], [0.95, 0.70, 0.20], [0.61, 0.35, 0.71],
    [0.00, 0.59, 0.53], [0.95, 0.50, 0.13], [0.85, 0.44, 0.57], [0.47, 0.33, 0.28], [0.35, 0.76, 0.83]];

fn named(name: &str) -> Option<[f64; 3]> {
    Some(match name {
        "red" => [1.0, 0.0, 0.0], "green" => [0.0, 0.50, 0.0], "blue" => [0.0, 0.0, 1.0], "yellow" => [1.0, 1.0, 0.0], "orange" => [1.0, 0.55, 0.0],
        "purple" => [0.50, 0.0, 0.50], "gray" | "grey" => [0.50, 0.50, 0.50], "white" => [1.0, 1.0, 1.0], "black" => [0.0, 0.0, 0.0],
        "brown" => [0.55, 0.27, 0.07], "pink" => [1.0, 0.41, 0.71], "teal" => [0.0, 0.50, 0.50], "gold" => [1.0, 0.84, 0.0], "silver" => [0.75, 0.75, 0.75],
        "cyan" => [0.0, 1.0, 1.0], "steelblue" => [0.27, 0.51, 0.71], "coral" => [1.0, 0.50, 0.31], "forestgreen" => [0.13, 0.55, 0.13],
        _ => return None,
    })
}

/// `_parse_color`: a name, `#rrggbb` or three numbers from 0 to 1.
pub fn parse_color(value: &Json) -> Option<[f64; 3]> {
    if let Some(raw) = value.str() {
        let raw = raw.trim().to_lowercase();
        if let Some(c) = named(&raw) { return Some(c); }
        if raw.starts_with('#') && raw.chars().count() == 7 {
            let mut out = [0.0; 3];
            for i in 0..3 {
                let pair = raw.get(1 + i * 2..3 + i * 2)?;
                out[i] = i64::from_str_radix(pair.trim(), 16).ok()? as f64 / 255.0;
            }
            return Some(out);
        }
    }
    let items = value.items();
    if items.len() != 3 { return None; }
    let mut out = [0.0; 3];
    for i in 0..3 {
        out[i] = match &items[i] { Json::Str(s) => s.trim().parse().ok()?, Json::Bool(b) => if *b { 1.0 } else { 0.0 }, other => other.num()? };
        if !(out[i] >= 0.0 && out[i] <= 1.0) { return None; }
    }
    Some(out)
}

/// One part of a GLB: its shape, the label (`id`, else `name`, else `part_N`) and the requested color.
pub struct Part { pub shape: Shape, pub name: String, pub color: Option<Json> }

fn rgb(c: [f64; 3]) -> Json { json::arr(c.to_vec()) }

fn written(answer: Json, kind: &str, path: &str) -> Result<(), String> {
    if answer.get("written").and_then(|w| w.bool()) == Some(false) { return Err(format!("OCCT {} write failed for {}", kind, path)); }
    Ok(())
}

/// `export_glb`: binary glTF, turned from Z-up to Y-up.
pub fn glb(shape: Shape, path: &str, deflection: f64, parts: &[Part]) -> Result<(), String> {
    let mut request = vec![("path", Json::from(path)), ("deflection", deflection.into()), ("palette", Json::Arr(PALETTE.iter().map(|c| rgb(*c)).collect()))];
    if !parts.is_empty() {
        request.push(("parts", Json::Arr(parts.iter().map(|p| {
            let mut row = json::obj(vec![("shape", Json::Int(p.shape.0)), ("name", p.name.as_str().into())]);
            if let Some(c) = p.color.as_ref().and_then(parse_color) { row.set("color", rgb(c)); }
            row
        }).collect())));
    }
    written(ask("geom_glb", shape, request)?, "GLB", path)
}

/// `export_stl`.
pub fn stl(shape: Shape, path: &str, deflection: f64) -> Result<(), String> {
    written(ask("geom_stl", shape, vec![("path", path.into()), ("deflection", deflection.into())])?, "STL", path)
}

/// `export_obj`.
pub fn obj(shape: Shape, path: &str, deflection: f64) -> Result<(), String> {
    let answer = ask("geom_obj", shape, vec![("path", path.into()), ("deflection", deflection.into())])?;
    match answer.get("errno").and_then(|e| e.int()) {
        Some(code) => Err(format!("[Errno {}] {}: {}", code, answer.get("why").and_then(|w| w.str()).unwrap_or(""), geom_base::py_repr(&Json::from(path)))),
        None => Ok(()),
    }
}

/// `mesh_warnings`: a line for each format whose written mesh didn't pass. `reports` maps format to report.
pub fn mesh_warnings(reports: &Json) -> Vec<String> {
    reports.entries().iter().filter(|(_, r)| r.get("is_valid").and_then(|v| v.bool()) != Some(true)).map(|(format, r)| {
        let failed = r.get("is_valid").and_then(|v| v.bool()) == Some(false);
        let detail = r.get("message").or_else(|| r.get("status")).map(|m| geom_base::py_str(m)).unwrap_or_default();
        format!("{} was written but its mesh validation {}: {}", format.to_uppercase(), if failed { "failed" } else { "is undetermined" }, detail)
    }).collect()
}

fn summary(report: &Json) -> Json {
    let layers = report.get("layers");
    let count = layers.and_then(|l| l.get("structure")).and_then(|s| s.get("solid_count")).cloned().unwrap_or(Json::Null);
    let states: Vec<(String, Json)> = layers.map(|l| l.entries().iter().filter(|(n, _)| n.as_str() != "file_parse" && n.as_str() != "kernel_load")
        .map(|(n, e)| (n.clone(), e.get("status").cloned().unwrap_or(Json::Null))).collect()).unwrap_or_default();
    json::obj(vec![("is_valid", report.get("is_valid").cloned().unwrap_or(Json::Null)), ("solid_count", count), ("layers", Json::Obj(states))])
}

/// `compare_step_reports`: layer outcomes and solid counts of the source and the reloaded STEP.
pub fn compare_step_reports(before: &Json, after: &Json) -> Json {
    let (a, b) = (summary(before), summary(after));
    let get = |s: &Json, k: &str| s.get(k).cloned().unwrap_or(Json::Null);
    let difference = |field: String, x: Json, y: Json| json::obj(vec![("field", field.into()), ("before", x), ("after", y)]);
    let mut differences = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut reason = Json::Null;
    let mut unknown = false;
    let (left_count, right_count) = (get(&a, "solid_count"), get(&b, "solid_count"));
    if left_count.is_null() || right_count.is_null() { unknown = true; }
    else if left_count.num() != right_count.num() { differences.push(difference("solid_count".to_string(), left_count, right_count)); }
    let (left, right) = (get(&a, "layers"), get(&b, "layers"));
    let mut names: Vec<String> = left.entries().iter().chain(right.entries().iter()).map(|(n, _)| n.clone()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let x = left.get(&name).and_then(|v| v.str());
        let y = right.get(&name).and_then(|v| v.str());
        if x == Some("skipped") || y == Some("skipped") {
            if reason.is_null() {
                let side = if x == Some("skipped") { before } else { after };
                reason = side.get("layers").and_then(|l| l.get(&name)).and_then(|e| e.get("message")).cloned().unwrap_or(Json::Null);
            }
            skipped.push(name);
        } else if matches!(x, None | Some("error") | Some("timeout")) || matches!(y, None | Some("error") | Some("timeout")) {
            unknown = true;
        } else if x != y {
            differences.push(difference(format!("layers.{}", name), x.into(), y.into()));
        }
    }
    let (x, y) = (get(&a, "is_valid"), get(&b, "is_valid"));
    if x.is_null() || y.is_null() { if skipped.is_empty() { unknown = true; } }
    else if x != y { differences.push(difference("is_valid".to_string(), x, y)); }
    let matches: Option<bool> = if !differences.is_empty() { Some(false) } else if unknown { None } else { Some(true) };
    let message = match matches {
        Some(true) => if skipped.is_empty() { "STEP layer outcomes and solid count match the source.".to_string() }
            else { format!("STEP layer outcomes and solid count match the source on the compared layers; {} not compared (not run on one side).", skipped.join(", ")) },
        Some(false) => "STEP round-trip changed layer outcomes or solid count; review differences. The reloaded STEP verdict still determines CAD validity.".to_string(),
        None => "STEP round-trip comparison is incomplete; no agreement claim is made.".to_string(),
    };
    json::obj(vec![("status", match matches { Some(true) => "pass", Some(false) => "fail", None => "error" }.into()), ("matches", matches.into()), ("before", a), ("after", b),
        ("differences", Json::Arr(differences)), ("skipped_layers", json::arr(skipped)), ("skipped_reason", reason), ("message", message.into())])
}

/// Exports one format to `path` as `agentcad export` does. The error is the writer's message.
pub fn export(shape: Shape, format: &str, path: &Path) -> Result<(), String> {
    let shown = paths::text(path);
    match format {
        "stl" => stl(shape, &shown, LINEAR_DEFLECTION)?,
        "glb" => glb(shape, &shown, LINEAR_DEFLECTION, &[])?,
        _ => obj(shape, &shown, LINEAR_DEFLECTION)?,
    }
    if !path.is_file() { return Err("Writer did not produce a file.".to_string()); }
    Ok(())
}
