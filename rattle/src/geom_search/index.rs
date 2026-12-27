//! geometry_search_index.py: exact predicates on verified baseline geometry.
use crate::query::{in_range, invalid, referenced_ids};
use base::json::{self, Json};
use base::pyfmt;
use geom_base::Shape;
use geom_manifest::{record, Baseline};
use inspection::Failure;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

pub const INDEX_REVISION: &str = "geometry-search-index-v1";
const XYZ: [&str; 3] = ["x", "y", "z"];

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }
fn float(value: &Json) -> f64 { value.num().unwrap_or(f64::NAN) }
fn numbers(value: Option<&Json>) -> Vec<f64> { value.map(|v| v.items().iter().map(float).collect()).unwrap_or_default() }
fn strings(value: Option<&Json>) -> Vec<String> { value.map(|v| v.items().iter().filter_map(|s| s.str().map(|s| s.to_string())).collect()).unwrap_or_default() }

fn parallel(a: &[f64], b: &[f64], degrees: f64, either: bool) -> bool {
    let dot: f64 = geom_base::sum(&a.iter().zip(b.iter()).map(|(x, y)| x * y).collect::<Vec<f64>>());
    let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let length = geom_base::dist(&cross, &[0.0, 0.0, 0.0]);
    length.atan2(if either { dot.abs() } else { dot }).to_degrees() <= degrees + 1e-12
}

fn coaxial(left: Option<&Json>, right: Option<&Json>, tolerance: f64, angle: f64) -> bool {
    let (left, right) = match (left, right) { (Some(l), Some(r)) if !l.is_null() && !r.is_null() => (l, r), _ => return false };
    let d = numbers(right.get("direction"));
    if !parallel(&numbers(left.get("direction")), &d, angle, true) { return false; }
    let delta: Vec<f64> = numbers(left.get("origin")).iter().zip(numbers(right.get("origin")).iter()).map(|(a, b)| a - b).collect();
    let along = geom_base::sum(&delta.iter().zip(d.iter()).map(|(a, b)| a * b).collect::<Vec<f64>>());
    let off: Vec<f64> = delta.iter().zip(d.iter()).map(|(a, b)| a - along * b).collect();
    geom_base::dist(&off, &[0.0, 0.0, 0.0]) <= tolerance
}

pub struct ExactIndex {
    step: String,
    saved: Json,
    pub context: Option<Baseline>,
    shapes: HashMap<String, Shape>,
    descriptors: HashMap<String, Json>,
    analytics: HashMap<String, Json>,
}

impl ExactIndex {
    fn entity(&self, id: &str) -> Result<&Json, Failure> {
        self.saved.get("entities").and_then(|e| e.get(id)).ok_or_else(|| Failure::new("KeyError", format!("'{}'", id)))
    }

    fn shape(&mut self, object_id: &str) -> Result<Shape, Failure> {
        if let Some(shape) = self.shapes.get(object_id) { return Ok(*shape); }
        if self.context.is_none() {
            let context = Baseline::load(Path::new(&self.step)).map_err(Failure::value)?;
            let same = self.saved.get("manifest_id").and_then(|m| m.str()) == Some(context.manifest_id());
            self.context = Some(context);
            if !same { return Err(Failure::value("Baseline changed before search; retry with its original bytes.".to_string())); }
        }
        let context = self.context.as_ref().ok_or_else(|| Failure::value("no baseline".to_string()))?;
        let shape = context.image_shape(object_id).map_err(Failure::value)?;
        self.shapes.insert(object_id.to_string(), shape);
        Ok(shape)
    }

    fn analytic(&mut self, object_id: &str) -> Result<Json, Failure> {
        if let Some(found) = self.analytics.get(object_id) { return Ok(found.clone()); }
        let kind = text(self.entity(object_id)?, "kind").to_string();
        let mut result = json::obj(vec![("axis", Json::Null), ("orientation", Json::Null), ("radius", Json::Null), ("diameter", Json::Null)]);
        if kind == "face" || kind == "edge" {
            let shape = self.shape(object_id)?;
            let found = geom_base::ask("insp_analytic", shape, vec![("kind", kind.as_str().into())]).map_err(Failure::value)?;
            result.set(if kind == "face" { "surface_type" } else { "curve_type" }, field(&found, "type"));
            for key in ["axis", "orientation", "radius"] { if let Some(v) = found.get(key) { result.set(key, v.clone()); } }
        }
        let diameter: Json = result.some("radius").map(|r| Json::Float(2.0 * float(r))).unwrap_or(Json::Null);
        result.set("diameter", diameter);
        self.analytics.insert(object_id.to_string(), result.clone());
        Ok(result)
    }

    pub fn describe(&mut self, object_id: &str) -> Result<Json, Failure> {
        if let Some(found) = self.descriptors.get(object_id) { return Ok(found.clone()); }
        let entry = self.entity(object_id)?.clone();
        let kind = text(&entry, "kind").to_string();
        // Parts search their single placements; definitions are grouped after filtering.
        let bbox = match entry.get("bbox").filter(|b| b.truthy()) {
            Some(b) => b.clone(),
            None => { let shape = self.shape(object_id)?; field(&render::sheet::bounds(shape.0).map_err(Failure::value)?, "bbox") }
        };
        let occurrences: Vec<String> = if kind == "occurrence" { vec![object_id.to_string()] } else {
            let mut out = Vec::new();
            for id in strings(entry.get("occurrence_ids")) {
                if text(self.entity(&id)?, "mapping_status") != "assembly" { out.push(id); }
            }
            out
        };
        let mut parts = BTreeSet::new();
        for id in &occurrences { parts.insert(text(self.entity(id)?, "part_id").to_string()); }
        let parts: Vec<String> = parts.into_iter().collect();
        let only = |list: &[String]| -> Json { if list.len() == 1 { list[0].as_str().into() } else { Json::Null } };
        let limits = |a: &str| { let v = numbers(bbox.get(a)); (v.first().copied().unwrap_or(f64::NAN), v.get(1).copied().unwrap_or(f64::NAN)) };
        let dimensions = json::obj(XYZ.iter().map(|a| { let (low, high) = limits(a); (*a, Json::Float(pyfmt::round(high - low, 6))) }).collect());
        let location = json::arr(XYZ.iter().map(|a| { let (low, high) = limits(a); pyfmt::round((low + high) / 2.0, 6) }).collect());
        let mut result = json::obj(vec![("id", object_id.into()), ("kind", kind.as_str().into()), ("part_ids", json::arr(parts.clone())),
            ("part_id", only(&parts)), ("occurrence_ids", json::arr(occurrences.clone())), ("occurrence_id", only(&occurrences)),
            ("coordinate_frame", "assembly".into()), ("units", "mm".into()), ("bbox", bbox.clone()), ("dimensions", dimensions), ("location", location)]);
        for name in ["area", "length", "volume", "placement", "name", "members"] {
            if let Some(v) = entry.get(name) { result.set(name, v.clone()); }
        }
        if kind == "occurrence" {
            let definition = self.entity(text(&entry, "part_id"))?;
            result.set("volume", field(definition, "volume"));
            result.set("placement", field(&entry, "placement"));
        }
        let pickable = kind == "face" || kind == "edge";
        if pickable { let analytic = self.analytic(object_id)?; result.update(analytic); }
        let selector: Json = if pickable && occurrences.len() <= 1 { format!("geometry.pick_{}('{}')", kind, object_id).into() } else { Json::Null };
        let status = if selector.truthy() { "available" } else { "native_selection_required" };
        result.set("selector", selector);
        result.set("selector_status", status.into());
        self.descriptors.insert(object_id.to_string(), result.clone());
        Ok(result)
    }

    fn matches(&mut self, object_id: &str, conditions: &Json) -> Result<bool, Failure> {
        for (name, spec) in conditions.entries() {
            let found = match name.as_str() {
                "all" => { let mut all = true; for node in spec.items() { if !self.matches(object_id, node)? { all = false; break; } } all }
                "any" => { let mut any = false; for node in spec.items() { if self.matches(object_id, node)? { any = true; break; } } any }
                "not" => !self.matches(object_id, spec)?,
                "id" | "part_id" | "occurrence_id" => {
                    let entry = self.entity(object_id)?.clone();
                    let ids: Vec<String> = if name.as_str() == "id" { vec![object_id.to_string()] } else {
                        // A selected assembly occurrence includes its descendants.
                        let own = if text(&entry, "kind") == "occurrence" { vec![text(&entry, "id").to_string()] } else { strings(entry.get("occurrence_ids")) };
                        let all = self.ancestors(&own)?;
                        if name.as_str() == "occurrence_id" { all } else {
                            let mut parts = Vec::new();
                            for id in &all { parts.push(text(self.entity(id)?, "part_id").to_string()); }
                            parts
                        }
                    };
                    let wanted: HashSet<String> = strings(Some(spec)).into_iter().collect();
                    ids.iter().any(|i| wanted.contains(i))
                }
                "relation" => self.relation(object_id, spec)?,
                "plane" => self.plane(object_id, spec)?,
                other => {
                    let data = self.describe(object_id)?;
                    let number = |key: &str| data.some(key).map(float);
                    let slack = float(spec.get("tolerance").unwrap_or(&Json::Null));
                    match other {
                        "area" | "length" | "volume" | "radius" | "diameter" => in_range(number(other), spec),
                        "dimensions" => spec.entries().iter().all(|(a, v)| in_range(data.get("dimensions").and_then(|d| d.get(a)).map(float), v)),
                        "surface_type" | "curve_type" => data.get(other).and_then(|v| v.str()).map(|v| strings(Some(spec)).iter().any(|s| s.as_str() == v)).unwrap_or(false),
                        "orientation" => data.some("orientation").map(|o| parallel(&numbers(Some(o)), &numbers(spec.get("direction")),
                            float(spec.get("angle_tolerance_deg").unwrap_or(&Json::Null)), text(spec, "sense") == "either")).unwrap_or(false),
                        "axis" => coaxial(data.get("axis"), Some(spec), slack, float(spec.get("angle_tolerance_deg").unwrap_or(&Json::Null))),
                        "bounds" => {
                            let contained = text(spec, "relation") == "contained";
                            let (low, high) = (numbers(spec.get("min")), numbers(spec.get("max")));
                            XYZ.iter().enumerate().all(|(i, a)| {
                                let b = numbers(data.get("bbox").and_then(|v| v.get(a)));
                                if contained { b[0] >= low[i] - slack && b[1] <= high[i] + slack } else { b[1] >= low[i] - slack && b[0] <= high[i] + slack }
                            })
                        }
                        "location" => geom_base::dist(&numbers(data.get("location")), &numbers(spec.get("origin"))) <= slack,
                        "placement" => match data.some("placement") {
                            Some(matrix) => {
                                let rows: Vec<Vec<f64>> = matrix.items().iter().map(|r| numbers(Some(r))).collect();
                                let at: Vec<f64> = rows.iter().map(|r| r[3]).collect();
                                geom_base::dist(&at, &numbers(spec.get("origin"))) <= slack && spec.get("rotation").map(|wanted| {
                                    (0..3).all(|i| (0..3).all(|j| (rows[i][j] - numbers(wanted.items().get(i))[j]).abs() <= 1e-9))
                                }).unwrap_or(true)
                            }
                            None => false,
                        },
                        _ => return Err(Failure::value(format!("Unsupported filter {}.", other))),
                    }
                }
            };
            if !found { return Ok(false); }
        }
        Ok(true)
    }

    fn ancestors(&self, ids: &[String]) -> Result<Vec<String>, Failure> {
        let mut result: BTreeSet<String> = ids.iter().cloned().collect();
        for id in ids {
            let mut parent = self.entity(id)?.get("parent_id").and_then(|p| p.str()).map(|s| s.to_string());
            let mut visited: HashSet<String> = [id.clone()].into_iter().collect();
            while let Some(current) = parent {
                if !visited.insert(current.clone()) { return Err(Failure::value("Occurrence hierarchy contains a cycle.".to_string())); }
                result.insert(current.clone());
                parent = self.entity(&current)?.get("parent_id").and_then(|p| p.str()).map(|s| s.to_string());
            }
        }
        Ok(result.into_iter().collect())
    }

    fn relation(&mut self, object_id: &str, spec: &Json) -> Result<bool, Failure> {
        let target = text(spec, "to").to_string();
        let kind = text(spec, "type").to_string();
        if kind == "shared_axis" || kind == "coaxial" {
            let left = self.analytic(object_id)?;
            let right = self.analytic(&target)?;
            return Ok(coaxial(left.get("axis"), right.get("axis"), float(&field(spec, "tolerance")), float(&field(spec, "angle_tolerance_deg"))));
        }
        if kind == "distance" {
            let (a, b) = (self.shape(object_id)?, self.shape(&target)?);
            let answer = kernel::call("insp_distance", &json::obj(vec![("a", Json::Int(a.0)), ("b", Json::Int(b.0))])).map_err(Failure::value)?;
            if let Some(why) = answer.get("failure").and_then(|f| f.str()) { return Err(Failure::value(why.to_string())); }
            return Ok(in_range(answer.get("value").map(float), &field(spec, "distance")));
        }
        if object_id == target.as_str() { return Ok(false); }
        let level = |kind: &str| if kind == "edge" { 1 } else if kind == "face" { 2 } else { 3 };
        let own = level(text(self.entity(object_id)?, "kind"));
        let dimension = own.min(level(text(self.entity(&target)?, "kind")));
        let (a, b) = (self.shape(object_id)?, self.shape(&target)?);
        let answer = kernel::call("insp_shares", &json::obj(vec![("a", Json::Int(a.0)), ("b", Json::Int(b.0)), ("dimension", Json::Int(dimension))])).map_err(Failure::value)?;
        Ok(answer.get("shared").and_then(|s| s.bool()) == Some(true))
    }

    fn plane(&mut self, object_id: &str, spec: &Json) -> Result<bool, Failure> {
        let shape = self.shape(object_id)?;
        let answer = geom_base::ask("insp_plane", shape, vec![("origin", field(spec, "origin")), ("normal", field(spec, "normal")),
            ("coplanar", (text(spec, "relation") == "coplanar").into()), ("tolerance", field(spec, "tolerance"))]).map_err(Failure::value)?;
        if let Some(why) = answer.get("failure").and_then(|f| f.str()) { return Err(Failure::value(why.to_string())); }
        Ok(answer.get("matches").and_then(|m| m.bool()) == Some(true))
    }
}

/// `evaluate`: (results, coverage, failures, index).
pub fn evaluate(step: &str, saved: &Json, query: &Json) -> Result<(Vec<Json>, Json, Vec<Json>, ExactIndex), Failure> {
    let conditions = field(query, "where");
    let mut referenced = Vec::new();
    referenced_ids(&conditions, &mut referenced);
    for id in referenced { record(saved, &id).map_err(|why| invalid(&why))?; }
    let kind = text(query, "kind").to_string();
    // A part is an independently placed leaf part, named by its occurrence.
    let mut eligible: Vec<String> = geom_manifest::entities(saved).iter().map(|e| &e.1)
        .filter(|e| if kind == "part" { text(e, "kind") == "occurrence" && text(e, "mapping_status") != "assembly" } else { text(e, "kind") == kind })
        .map(|e| text(e, "id").to_string()).collect();
    eligible.sort();
    let mut index = ExactIndex { step: step.to_string(), saved: saved.clone(), context: None,
        shapes: HashMap::new(), descriptors: HashMap::new(), analytics: HashMap::new() };
    let mut results = Vec::new();
    let mut failures = Vec::new();
    for id in &eligible {
        let outcome = index.matches(id, &conditions).and_then(|hit| if hit { index.describe(id).map(Some) } else { Ok(None) });
        match outcome {
            Ok(Some(found)) => results.push(found),
            Ok(None) => {}
            Err(e) => failures.push(json::obj(vec![("id", id.as_str().into()), ("message", format!("{}: {}", e.kind, e.message).into())])),
        }
    }
    let matched_occurrences: Json = if kind == "part" || kind == "occurrence" { results.len().into() } else { Json::Null };
    if text(query, "result_mode") == "definitions" { results = group(saved, &results)?; }
    let coverage = json::obj(vec![("status", if failures.is_empty() { "complete" } else { "partial" }.into()), ("eligible", eligible.len().into()),
        ("evaluated", (eligible.len() - failures.len()).into()), ("failed", failures.len().into()), ("pending", Json::Int(0)),
        ("matched", results.len().into()), ("matched_occurrences", matched_occurrences)]);
    Ok((results, coverage, failures, index))
}

fn group(saved: &Json, results: &[Json]) -> Result<Vec<Json>, Failure> {
    let entity = |id: &str| saved.get("entities").and_then(|e| e.get(id)).ok_or_else(|| Failure::new("KeyError", format!("'{}'", id)));
    let mut grouped: Vec<(String, Json, Vec<String>)> = Vec::new();
    for entry in results {
        let part_id = text(entry, "part_id").to_string();
        let at = match grouped.iter().position(|g| g.0 == part_id) {
            Some(i) => i,
            None => {
                let definition = entity(&part_id)?;
                let bbox = field(definition, "bbox");
                let limits = |a: &str| { let v = numbers(bbox.get(a)); (v.first().copied().unwrap_or(f64::NAN), v.get(1).copied().unwrap_or(f64::NAN)) };
                let dimensions = json::obj(XYZ.iter().map(|a| { let (low, high) = limits(a); (*a, Json::Float(pyfmt::round(high - low, 6))) }).collect());
                let location = json::arr(XYZ.iter().map(|a| { let (low, high) = limits(a); pyfmt::round((low + high) / 2.0, 6) }).collect());
                let row = json::obj(vec![("id", part_id.as_str().into()), ("kind", "part".into()), ("part_id", part_id.as_str().into()),
                    ("part_ids", json::arr(vec![part_id.as_str()])), ("occurrence_ids", Json::Arr(Vec::new())), ("occurrence_id", Json::Null),
                    ("coordinate_frame", "definition_local".into()), ("units", "mm".into()), ("bbox", bbox.clone()), ("dimensions", dimensions),
                    ("location", location), ("volume", field(definition, "volume")), ("selector", Json::Null), ("selector_status", "native_selection_required".into())]);
                grouped.push((part_id.clone(), row, Vec::new()));
                grouped.len() - 1
            }
        };
        grouped[at].2.push(text(entry, "id").to_string());
    }
    grouped.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (_, mut row, occurrences) in grouped {
        row.set("occurrence_ids", json::arr(occurrences.clone()));
        row.set("distinct_occurrence_count", occurrences.len().into());
        let mut members: [BTreeSet<String>; 3] = [Default::default(), Default::default(), Default::default()];
        let mut pending = occurrences;
        let mut visited: HashSet<String> = HashSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id.clone()) { continue; }
            let occurrence = entity(&id)?;
            pending.extend(strings(occurrence.get("children")));
            for (at, name) in ["solid", "face", "edge"].iter().enumerate() {
                members[at].extend(strings(occurrence.get("members").and_then(|m| m.get(name))));
            }
        }
        let [solids, faces, edges] = members;
        let list = |set: BTreeSet<String>| json::arr(set.into_iter().collect::<Vec<String>>());
        row.set("members", json::obj(vec![("solid", list(solids)), ("face", list(faces)), ("edge", list(edges))]));
        out.push(row);
    }
    Ok(out)
}
