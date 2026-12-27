//! validation_guidance.py `validation_markers`.
use base::json::{self, Json};
use geom_base::{ask, int, list, Shape};
use std::collections::BTreeSet;

/// A point as the renderer takes it: [x, y, z].
fn triple(point: &Json) -> Json {
    match point {
        Json::Obj(_) => Json::Arr(["x", "y", "z"].iter().map(|a| point.get(a).cloned().unwrap_or(Json::Null)).collect()),
        other => other.clone(),
    }
}

fn ids(row: &Json, key: &str) -> Vec<i64> { list(row, key).iter().filter_map(|v| v.int()).collect() }

/// The points and polylines, in model coordinates, that show a report's defects.
pub fn validation_markers(shape: Shape, report: &Json) -> Result<Vec<Json>, String> {
    let empty = json::obj(vec![]);
    let layers = report.get("layers").unwrap_or(&empty);
    let closure = layers.get("shell_closure").unwrap_or(&empty);
    let mut edges: BTreeSet<i64> = ids(closure, "free_edge_ids").into_iter().collect();
    let mesh = layers.get("mesh_manifold").unwrap_or(&empty);
    let defects: Vec<Json> = match mesh.get("defects") {
        Some(d) => d.items().to_vec(),
        None => mesh.some("defect").filter(|d| d.truthy()).map(|d| vec![d.clone()]).unwrap_or_default(),
    };
    let mut faces: BTreeSet<i64> = ids(closure, "loose_face_ids").into_iter().collect();
    let mut vertices: BTreeSet<i64> = BTreeSet::new();
    for entity in list(layers.get("brep_check").unwrap_or(&empty), "entities") {
        let id = int(entity, "id");
        match entity.get("kind").and_then(|k| k.str()) {
            Some("face") => { faces.insert(id); }
            Some("edge") => { edges.insert(id); }
            Some("vertex") => { vertices.insert(id); }
            _ => {}
        }
    }
    let mut out = Vec::new();
    if !vertices.is_empty() {
        for vertex in geom_topo::vertex_entries(shape, None)? {
            let id = int(&vertex, "id");
            if !vertices.contains(&id) { continue; }
            let at = triple(vertex.get("location").unwrap_or(&Json::Null));
            out.push(json::obj(vec![("kind", "point".into()), ("points", Json::Arr(vec![at])), ("vertex_ids", json::arr(vec![id]))]));
        }
    }
    let filled = |d: &Json, key: &str| d.get(key).map(|v| v.truthy()).unwrap_or(false);
    for defect in &defects {
        edges.extend(ids(defect, "edge_ids"));
        if !filled(defect, "location") && !filled(defect, "endpoints") { faces.extend(ids(defect, "face_ids")); }
    }
    for face in faces {
        geom_topo::check_face_id(shape, face)?;
        edges.extend(ids(&ask("geom_face_edges", shape, vec![("face", face.into())])?, "edges"));
    }
    for edge in edges {
        geom_topo::check_edge_id(shape, edge)?;
        let answer = ask("geom_edge_points", shape, vec![("edge", edge.into()), ("segments", Json::Int(64))])?;
        let points: Vec<Json> = list(&answer, "points").iter().map(|p| Json::Arr(p.items().iter().map(|v| geom_base::round4(v.num().unwrap_or(f64::NAN)).into()).collect())).collect();
        out.push(json::obj(vec![("kind", "edge".into()), ("edge_id", edge.into()), ("points", Json::Arr(points))]));
    }
    for defect in &defects {
        let faces = defect.get("face_ids").cloned().unwrap_or_else(|| Json::Arr(Vec::new()));
        if filled(defect, "endpoints") {
            let points = list(defect, "endpoints").iter().map(triple).collect();
            out.push(json::obj(vec![("kind", "mesh_edge".into()), ("points", Json::Arr(points)), ("face_ids", faces)]));
        } else if filled(defect, "location") {
            let at = triple(defect.get("location").unwrap_or(&Json::Null));
            out.push(json::obj(vec![("kind", "point".into()), ("points", Json::Arr(vec![at])),
                ("vertex_ids", defect.get("vertex_ids").cloned().unwrap_or_else(|| Json::Arr(Vec::new()))), ("face_ids", faces)]));
        }
    }
    Ok(out)
}
