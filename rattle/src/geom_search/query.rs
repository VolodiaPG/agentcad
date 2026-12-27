//! geometry_query.py: strict validation and normalization of exact queries.
use base::json::{self, Json};
use inspection::Failure;

pub fn invalid(message: &str) -> Failure { Failure::of("InvalidQuery", message.to_string(), "invalid_geometry_query") }

/// What Python's `ValueError` or `TypeError` inside `parse_query` turns into.
fn wrapped(why: &str) -> Failure { invalid(&format!("Invalid query JSON: {}", why)) }

const KINDS: [&str; 5] = ["edge", "face", "occurrence", "part", "solid"];
const SURFACES: [&str; 11] = ["bezier", "bspline", "cone", "cylinder", "extrusion", "offset", "other", "plane", "revolution", "sphere", "torus"];
const CURVES: [&str; 10] = ["bezier", "bspline", "circle", "degenerate", "ellipse", "hyperbola", "line", "offset", "other", "parabola"];
const COMMON: [&str; 7] = ["id", "part_id", "occurrence_id", "dimensions", "bounds", "location", "plane"];

fn allowed(kind: &str) -> Vec<&'static str> {
    let mut out = COMMON.to_vec();
    out.push("relation");
    out.extend_from_slice(match kind {
        "face" => &["surface_type", "area", "radius", "diameter", "orientation", "axis"],
        "edge" => &["curve_type", "length", "radius", "diameter", "orientation", "axis"],
        "solid" => &["volume"],
        _ => &["volume", "placement"],
    });
    out
}

/// A test of membership in a set, which an unhashable value fails with a `TypeError`.
fn one_of(value: &Json, choices: &[&str]) -> Result<bool, Failure> {
    match value {
        Json::Arr(_) => Err(wrapped("unhashable type: 'list'")),
        Json::Obj(_) => Err(wrapped("unhashable type: 'dict'")),
        Json::Str(s) => Ok(choices.iter().any(|c| *c == s.as_str())),
        _ => Ok(false),
    }
}

fn object(value: &Json, allowed: &[&str], required: &[&str]) -> Result<(), Failure> {
    let fits = value.is_obj() && value.entries().iter().all(|(k, _)| allowed.iter().any(|a| *a == k.as_str())) && required.iter().all(|r| value.get(r).is_some());
    if fits { return Ok(()); }
    let list = |items: &[&str]| { let mut out = items.to_vec(); out.sort(); out.join(", ") };
    Err(invalid(&format!("Expected an object with {}; required: {}.", list(allowed), if required.is_empty() { "none".to_string() } else { list(required) })))
}

const NUMERIC: &str = "Use finite numeric values with nonnegative tolerances and measurements.";

fn number(value: &Json, nonnegative: bool) -> Result<Json, Failure> {
    match value {
        Json::Int(v) if !nonnegative || *v >= 0 => Ok(value.clone()),
        Json::Float(v) if v.is_finite() && (!nonnegative || *v >= 0.0) => Ok(value.clone()),
        _ => Err(invalid(NUMERIC)),
    }
}

fn float(value: &Json) -> f64 { value.num().unwrap_or(0.0) }

fn vector(value: &Json, direction: bool) -> Result<Vec<Json>, Failure> {
    let items = match value { Json::Arr(v) if v.len() == 3 => v, _ => return Err(invalid("Use a three-number [x, y, z] vector.")) };
    let mut out = Vec::new();
    for item in items { out.push(number(item, false)?); }
    if direction {
        let magnitude = out.iter().map(|v| float(v).abs()).fold(0.0, f64::max);
        if magnitude == 0.0 { return Err(invalid("A direction or plane normal must be nonzero.")); }
        let reduced: Vec<f64> = out.iter().map(|v| float(v) / magnitude).collect();
        let norm = geom_base::dist(&reduced, &[0.0, 0.0, 0.0]);
        out = reduced.iter().map(|v| Json::Float(v / norm)).collect();
    }
    Ok(out)
}

/// The factor of a unit: millimetres per unit, which stays an integer where Python's does.
fn scale(units: &Json, power: u32) -> Result<Json, Failure> {
    let suffix = if power == 1 { String::new() } else { power.to_string() };
    let factors: [(&str, Json); 4] = [("mm", Json::Int(1)), ("cm", Json::Int(10)), ("m", Json::Int(1000)), ("in", Json::Float(25.4))];
    for (name, factor) in &factors {
        if units.str() == Some(format!("{}{}", name, suffix).as_str()) {
            return Ok(match factor { Json::Int(v) => Json::Int(v.pow(power)), other => Json::Float(float(other).powi(power as i32)) });
        }
    }
    let names: Vec<String> = factors.iter().map(|f| format!("{}{}", f.0, suffix)).collect();
    Err(invalid(&format!("Use explicit units: {}.", names.join(", "))))
}

fn times(value: &Json, factor: &Json) -> Result<Json, Failure> {
    let product = match (value, factor) {
        (Json::Int(a), Json::Int(b)) => match a.checked_mul(*b) { Some(v) => Json::Int(v), None => Json::Float(*a as f64 * *b as f64) },
        _ => Json::Float(float(value) * float(factor)),
    };
    number(&product, false)
}

fn measurement(value: &Json, power: u32) -> Result<Json, Failure> {
    object(value, &["min", "max", "value", "tolerance", "units"], &["units"])?;
    let has = |k: &str| value.get(k).is_some();
    if !(has("min") || has("max") || has("value")) || (has("value") && (has("min") || has("max"))) {
        return Err(invalid("A measurement needs min/max or value, with explicit units and optional tolerance."));
    }
    let factor = scale(value.get("units").unwrap_or(&Json::Null), power)?;
    let mut result = json::obj(vec![]);
    for (key, item) in value.entries() {
        if key.as_str() == "units" { continue; }
        let scaled = times(&number(item, true)?, &factor)?;
        result.set(key, number(&scaled, true)?);
    }
    if result.get("tolerance").is_none() { result.set("tolerance", Json::Int(0)); }
    let low = result.get("min").map(float).unwrap_or(0.0);
    let high = result.get("max").map(float).unwrap_or(f64::INFINITY);
    if low > high { return Err(invalid("Measurement min must be <= max.")); }
    result.set("units", if power == 1 { "mm".to_string() } else { format!("mm{}", power) }.into());
    Ok(result)
}

/// `(part|occurrence|solid|face|edge)_v[1-9][0-9]*_[1-9][0-9]*`: its kind.
fn id_kind(value: &Json) -> Option<&str> { value.str().and_then(geom_manifest::parse_id).map(|p| p.0) }

fn identifiers(value: &Json, kind: Option<&str>) -> Result<Json, Failure> {
    let values: Vec<Json> = match value { Json::Arr(v) => v.clone(), other => vec![other.clone()] };
    if values.is_empty() || values.len() > 1000 { return Err(invalid("ID filters need 1..1000 typed IDs.")); }
    let mut out = Vec::new();
    for item in &values {
        match id_kind(item) {
            Some(found) if kind.map(|k| k == found).unwrap_or(true) => out.push(item.str().unwrap_or("").to_string()),
            _ => return Err(invalid(&format!("Use typed {} IDs returned by this baseline.", kind.unwrap_or("geometry")))),
        }
    }
    out.sort();
    out.dedup();
    Ok(json::arr(out))
}

fn angle(value: &Json) -> Result<Json, Failure> {
    let angle = match value.get("angle_tolerance_deg") { Some(v) => number(v, true)?, None => Json::Float(1e-6) };
    if float(&angle) > 90.0 { return Err(invalid("angle_tolerance_deg must be <=90.")); }
    Ok(angle)
}

fn scaled_vector(value: &Json, factor: &Json) -> Result<Json, Failure> {
    let mut out = Vec::new();
    for v in vector(value, false)? { out.push(times(&v, factor)?); }
    Ok(Json::Arr(out))
}

fn tolerance(value: &Json, factor: &Json) -> Result<Json, Failure> { times(&number(value, true)?, factor) }

fn at<'a>(value: &'a Json, key: &str) -> &'a Json { value.get(key).unwrap_or(&Json::Null) }

fn direction(value: &Json, axis: bool) -> Result<Json, Failure> {
    let mut fields = vec!["direction", "angle_tolerance_deg"];
    let mut required = vec!["direction"];
    if axis { fields.extend_from_slice(&["origin", "units", "tolerance"]); required.extend_from_slice(&["origin", "units", "tolerance"]); }
    else { fields.push("sense"); }
    object(value, &fields, &required)?;
    let toward = vector(at(value, "direction"), true)?;
    let mut result = json::obj(vec![("direction", Json::Arr(toward)), ("angle_tolerance_deg", angle(value)?)]);
    if axis {
        let factor = scale(at(value, "units"), 1)?;
        result.set("origin", scaled_vector(at(value, "origin"), &factor)?);
        result.set("units", "mm".into());
        result.set("tolerance", tolerance(at(value, "tolerance"), &factor)?);
    } else {
        let sense = value.get("sense").cloned().unwrap_or(Json::from("either"));
        if !one_of(&sense, &["same", "either"])? { return Err(invalid("orientation.sense must be same or either.")); }
        result.set("sense", sense);
    }
    Ok(result)
}

fn spatial(value: &Json, field: &str) -> Result<Json, Failure> {
    if field == "bounds" {
        object(value, &["min", "max", "relation", "units", "tolerance"], &["min", "max", "relation", "units"])?;
        if !one_of(at(value, "relation"), &["contained", "intersects"])? { return Err(invalid("bounds.relation must be contained or intersects (bounding boxes).")); }
        let factor = scale(at(value, "units"), 1)?;
        let (low, high) = (vector(at(value, "min"), false)?, vector(at(value, "max"), false)?);
        if low.iter().zip(high.iter()).any(|(a, b)| float(a) > float(b)) { return Err(invalid("bounds.min must be <= bounds.max on every axis.")); }
        let scaled = |items: &[Json]| -> Result<Json, Failure> { let mut out = Vec::new(); for v in items { out.push(times(v, &factor)?); } Ok(Json::Arr(out)) };
        let slack = value.get("tolerance").cloned().unwrap_or(Json::Int(0));
        return Ok(json::obj(vec![("min", scaled(&low)?), ("max", scaled(&high)?), ("relation", at(value, "relation").clone()), ("units", "mm".into()),
            ("tolerance", tolerance(&slack, &factor)?)]));
    }
    if field == "location" || field == "placement" {
        object(value, &["origin", "units", "tolerance", "rotation"], &["origin", "units", "tolerance"])?;
        if field == "location" && value.get("rotation").is_some() { return Err(invalid("rotation is supported only on placement.")); }
        let factor = scale(at(value, "units"), 1)?;
        let origin = scaled_vector(at(value, "origin"), &factor)?;
        let mut result = json::obj(vec![("origin", origin), ("units", "mm".into()), ("tolerance", tolerance(at(value, "tolerance"), &factor)?)]);
        if let Some(matrix) = value.get("rotation") {
            if !matches!(matrix, Json::Arr(v) if v.len() == 3) { return Err(invalid("placement.rotation needs a 3x3 matrix.")); }
            let mut rows = Vec::new();
            for row in matrix.items() { rows.push(Json::Arr(vector(row, false)?)); }
            result.set("rotation", Json::Arr(rows));
        }
        return Ok(result);
    }
    object(value, &["origin", "normal", "units", "tolerance", "relation"], &["origin", "normal", "units", "tolerance", "relation"])?;
    if !one_of(at(value, "relation"), &["coplanar", "intersecting"])? { return Err(invalid("plane.relation must explicitly be coplanar or intersecting.")); }
    let factor = scale(at(value, "units"), 1)?;
    let origin = scaled_vector(at(value, "origin"), &factor)?;
    let normal = vector(at(value, "normal"), true)?;
    Ok(json::obj(vec![("origin", origin), ("normal", Json::Arr(normal)), ("units", "mm".into()), ("tolerance", tolerance(at(value, "tolerance"), &factor)?),
        ("relation", at(value, "relation").clone())]))
}

fn filters(value: &Json, kind: &str, depth: usize, counter: &mut usize) -> Result<Json, Failure> {
    *counter += 1;
    if depth > 12 || *counter > 100 { return Err(invalid("Query exceeds 12 nesting levels or 100 filter nodes.")); }
    let mut fields = allowed(kind);
    fields.extend_from_slice(&["all", "any", "not"]);
    object(value, &fields, &[])?;
    let mut result = json::obj(vec![]);
    for (field, item) in value.entries() {
        let name = field.as_str();
        let out = match name {
            "all" | "any" => {
                if !matches!(item, Json::Arr(v) if !v.is_empty()) { return Err(invalid(&format!("{} needs a nonempty list of filter objects.", name))); }
                let mut nodes = Vec::new();
                for node in item.items() { nodes.push(filters(node, kind, depth + 1, counter)?); }
                Json::Arr(nodes)
            }
            "not" => filters(item, kind, depth + 1, counter)?,
            "id" => identifiers(item, None)?,
            "part_id" => identifiers(item, Some("part"))?,
            "occurrence_id" => identifiers(item, Some("occurrence"))?,
            "area" => measurement(item, 2)?,
            "volume" => measurement(item, 3)?,
            "length" | "radius" | "diameter" => measurement(item, 1)?,
            "dimensions" => {
                object(item, &["x", "y", "z"], &[])?;
                if item.entries().is_empty() { return Err(invalid("dimensions needs at least one x/y/z measurement.")); }
                let mut out = json::obj(vec![]);
                for (axis, v) in item.entries() { out.set(axis, measurement(v, 1)?); }
                out
            }
            "surface_type" | "curve_type" => {
                let choices: &[&str] = if name == "surface_type" { &SURFACES } else { &CURVES };
                let values: Vec<Json> = match item { Json::Arr(v) => v.clone(), other => vec![other.clone()] };
                if values.is_empty() || values.iter().any(|v| !v.str().map(|s| choices.iter().any(|c| *c == s)).unwrap_or(false)) {
                    return Err(invalid(&format!("{} supports: {}.", name, choices.join(", "))));
                }
                let mut names: Vec<String> = values.iter().filter_map(|v| v.str().map(|s| s.to_string())).collect();
                names.sort();
                names.dedup();
                json::arr(names)
            }
            "orientation" => direction(item, false)?,
            "axis" => direction(item, true)?,
            "relation" => relation(item)?,
            _ => spatial(item, name)?,
        };
        result.set(name, out);
    }
    Ok(result)
}

fn relation(item: &Json) -> Result<Json, Failure> {
    object(item, &["type", "to", "distance", "tolerance", "units", "angle_tolerance_deg"], &["type", "to"])?;
    if !one_of(at(item, "type"), &["adjacent", "shared_axis", "coaxial", "distance"])? { return Err(invalid("relation.type must be adjacent, shared_axis, coaxial or distance.")); }
    identifiers(at(item, "to"), None)?;
    if at(item, "to").str().is_none() { return Err(invalid("relation.to needs one typed ID.")); }
    let kind = at(item, "type").str().unwrap_or("");
    let axial = kind == "shared_axis" || kind == "coaxial";
    let required: &[&str] = if kind == "distance" { &["distance"] } else if axial { &["units", "tolerance"] } else { &[] };
    let mut permitted = vec!["type", "to"];
    permitted.extend_from_slice(required);
    if axial { permitted.push("angle_tolerance_deg"); }
    let mut needed = vec!["type", "to"];
    needed.extend_from_slice(required);
    object(item, &permitted, &needed)?;
    let mut out = json::obj(vec![("type", kind.into()), ("to", at(item, "to").clone())]);
    if let Some(distance) = item.get("distance") { out.set("distance", measurement(distance, 1)?); }
    if axial {
        let factor = scale(at(item, "units"), 1)?;
        out.set("units", "mm".into());
        out.set("tolerance", tolerance(at(item, "tolerance"), &factor)?);
        out.set("angle_tolerance_deg", angle(item)?);
    }
    Ok(out)
}

/// The first key that an object of this valid JSON text holds twice, as `object_pairs_hook` meets them.
fn duplicate(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut stack: Vec<(std::collections::HashSet<String>, Option<String>)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => stack.push((Default::default(), None)),
            b'}' => { if let Some((_, Some(key))) = stack.pop() { return Some(key); } }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' { if bytes[i] == b'\\' { i += 1; } i += 1; }
                let mut after = i + 1;
                while after < bytes.len() && bytes[after].is_ascii_whitespace() { after += 1; }
                if bytes.get(after) == Some(&b':') {
                    let key = text.get(start..i + 1).and_then(|s| json::parse(s).ok()).and_then(|j| j.str().map(|s| s.to_string())).unwrap_or_default();
                    if let Some((seen, found)) = stack.last_mut() {
                        if !seen.insert(key.clone()) && found.is_none() { *found = Some(key); }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// `parse_query` of the command line's text.
pub fn parse(text: &str) -> Result<Json, Failure> {
    if text.len() > 65536 { return Err(invalid("Query JSON must be <=64 KiB.")); }
    let query = json::parse(text).map_err(|why| wrapped(&why))?;
    if let Some(key) = duplicate(text) { return Err(invalid(&format!("Duplicate query field: {}.", key))); }
    object(&query, &["kind", "where", "result_mode"], &["kind"])?;
    let kind = match query.get("kind").and_then(|k| k.str()) {
        Some(k) if KINDS.iter().any(|c| *c == k) => k.to_string(),
        _ => return Err(invalid(&format!("kind must be one of: {}.", KINDS.join(", ")))),
    };
    let mode = query.get("result_mode").cloned().unwrap_or(Json::from("occurrences"));
    let known = one_of(&mode, &["occurrences", "definitions"])?;
    if !known || (mode.str() == Some("definitions") && kind != "part" && kind != "occurrence") {
        return Err(invalid("result_mode is occurrences (default); definitions grouping is supported for part/occurrence queries."));
    }
    let empty = json::obj(vec![]);
    let mut counter = 0;
    let conditions = filters(query.get("where").unwrap_or(&empty), &kind, 0, &mut counter)?;
    Ok(json::obj(vec![("kind", kind.into()), ("where", conditions), ("result_mode", mode)]))
}

/// `referenced_ids`
pub fn referenced_ids(conditions: &Json, out: &mut Vec<String>) {
    for (field, value) in conditions.entries() {
        match field.as_str() {
            "id" | "part_id" | "occurrence_id" => out.extend(value.items().iter().filter_map(|v| v.str().map(|s| s.to_string()))),
            "relation" => out.extend(value.get("to").and_then(|v| v.str()).map(|s| s.to_string())),
            "all" | "any" => for node in value.items() { referenced_ids(node, out); },
            "not" => referenced_ids(value, out),
            _ => {}
        }
    }
}

/// `in_range`
pub fn in_range(value: Option<f64>, spec: &Json) -> bool {
    let value = match value { Some(v) => v, None => return false };
    let slack = float(at(spec, "tolerance"));
    if let Some(wanted) = spec.get("value") { return (value - float(wanted)).abs() <= slack; }
    let low = spec.get("min").map(float).unwrap_or(f64::NEG_INFINITY);
    let high = spec.get("max").map(float).unwrap_or(f64::INFINITY);
    value >= low - slack && value <= high + slack
}
