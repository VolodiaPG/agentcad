//! topo_ids.py: feature IDs are 1-based positions in OpenCascade's indexed maps.
use base::json::{self, Json};
use base::pyfmt;
use geom_base::{ask, list, num, point, round4, xyz4, Shape};

fn limit_field(limit: Option<i64>) -> Json { limit.into() }

fn axes(low_high: &[Json]) -> Json {
    let at = |i: usize| round4(low_high.get(i).and_then(|v| v.num()).unwrap_or(f64::NAN));
    json::obj(vec![("x", json::arr(vec![at(0), at(3)])), ("y", json::arr(vec![at(1), at(4)])), ("z", json::arr(vec![at(2), at(5)]))])
}

/// `solid_entries`: id, volume, bbox.
pub fn solid_entries(shape: Shape, limit: Option<i64>) -> Result<Vec<Json>, String> {
    let answer = ask("geom_solids", shape, vec![("limit", limit_field(limit))])?;
    Ok(list(&answer, "rows").iter().enumerate().map(|(i, r)| json::obj(vec![
        ("id", (i + 1).into()), ("volume", round4(num(r, "volume")).into()), ("bbox", axes(list(r, "box"))),
    ])).collect())
}

fn normal(value: Option<&Json>) -> Json { match value { Some(Json::Arr(_)) => xyz4(point(value)), _ => Json::Null } }

/// `face_entries`: id, area, centroid, normal, bbox. `legacy_normals` leaves out the face's placement.
pub fn face_entries(shape: Shape, limit: Option<i64>, legacy_normals: bool) -> Result<Vec<Json>, String> {
    let answer = ask("geom_faces", shape, vec![("limit", limit_field(limit)), ("placed", (!legacy_normals).into())])?;
    Ok(list(&answer, "rows").iter().enumerate().map(|(i, r)| json::obj(vec![
        ("id", (i + 1).into()), ("area", round4(num(r, "area")).into()), ("centroid", xyz4(point(r.get("centroid")))),
        ("normal", normal(r.get("normal"))), ("bbox", axes(list(r, "box"))),
    ])).collect())
}

/// `edge_entries`: id, length, endpoints.
pub fn edge_entries(shape: Shape, limit: Option<i64>) -> Result<Vec<Json>, String> {
    let answer = ask("geom_edges", shape, vec![("limit", limit_field(limit))])?;
    Ok(list(&answer, "rows").iter().enumerate().map(|(i, r)| json::obj(vec![
        ("id", (i + 1).into()), ("length", round4(num(r, "length")).into()),
        ("endpoints", json::arr(vec![xyz4(point(r.get("first"))), xyz4(point(r.get("last")))])),
    ])).collect())
}

/// `vertex_entries`: id, location.
pub fn vertex_entries(shape: Shape, limit: Option<i64>) -> Result<Vec<Json>, String> {
    let answer = ask("geom_vertices", shape, vec![("limit", limit_field(limit))])?;
    Ok(list(&answer, "rows").iter().enumerate().map(|(i, r)| json::obj(vec![("id", (i + 1).into()), ("location", xyz4(point(Some(r))))])).collect())
}

/// `topology_counts`: solids, faces, edges.
pub fn topology_counts(shape: Shape) -> Result<Json, String> { ask("geom_counts", shape, vec![]) }

/// `pick_face_topods`'s range check; the ID itself names the face in the kernel.
pub fn check_face_id(shape: Shape, id: i64) -> Result<(), String> { check_id(shape, id, "faces", "face") }
/// `pick_edge_topods`'s range check.
pub fn check_edge_id(shape: Shape, id: i64) -> Result<(), String> { check_id(shape, id, "edges", "edge") }
fn check_id(shape: Shape, id: i64, key: &str, kind: &str) -> Result<(), String> {
    let total = geom_base::int(&topology_counts(shape)?, key);
    if id >= 1 && id <= total { return Ok(()); }
    Err(format!("{} id {} out of range (shape has {} {}; IDs are 1-indexed). Run `agentcad inspect <file> --ids` to see current {} IDs.", kind, id, total, key, kind))
}

const SURFACES: [&str; 11] = ["Plane", "Cylinder", "Cone", "Sphere", "Torus", "BezierSurface", "BSplineSurface", "SurfaceOfRevolution", "SurfaceOfExtrusion", "OffsetSurface", "OtherSurface"];
const CURVES: [&str; 9] = ["Line", "Circle", "Ellipse", "Hyperbola", "Parabola", "BezierCurve", "BSplineCurve", "OffsetCurve", "OtherCurve"];

/// The coordinate axis within about 8 degrees of a direction, else `other`.
pub fn classify_axis(v: Option<[f64; 3]>) -> &'static str {
    let v = match v { Some(v) => v, None => return "other" };
    let axes: [(&str, [f64; 3]); 6] = [("+x", [1.0, 0.0, 0.0]), ("-x", [-1.0, 0.0, 0.0]), ("+y", [0.0, 1.0, 0.0]), ("-y", [0.0, -1.0, 0.0]), ("+z", [0.0, 0.0, 1.0]), ("-z", [0.0, 0.0, -1.0])];
    for (name, axis) in axes {
        // Python's `sum` starts from the integer 0, which turns a -0.0 product into 0.0.
        if 0.0 + v[0] * axis[0] + v[1] * axis[1] + v[2] * axis[2] > 0.99 { return name; }
    }
    "other"
}

struct Cluster { kind: &'static str, key: String, radius: Option<f64>, ids: Vec<i64>, values: Vec<f64> }

fn put(clusters: &mut Vec<Cluster>, kind: &'static str, key: &str, radius: Option<f64>, id: i64, value: Option<f64>) {
    let at = match clusters.iter().position(|c| c.kind == kind && c.key.as_str() == key && c.radius == radius) {
        Some(i) => i,
        None => { clusters.push(Cluster { kind, key: key.to_string(), radius, ids: Vec::new(), values: Vec::new() }); clusters.len() - 1 }
    };
    clusters[at].ids.push(id);
    if let Some(v) = value { clusters[at].values.push(v); }
}

fn mean(values: &[f64]) -> f64 { geom_base::sum(values) / values.len() as f64 }

fn finish(mut clusters: Vec<Cluster>, id_limit: Option<i64>, path: &str, fields: &mut Vec<Json>) -> (Vec<Json>, i64) {
    // Most members first; Python's sort keeps the order of equal ones.
    clusters.sort_by(|a, b| b.ids.len().cmp(&a.ids.len()));
    let mut total = 0;
    let mut truncated = 0i64;
    let mut omitted = 0i64;
    let rows = clusters.into_iter().map(|c| {
        let count = c.ids.len() as i64;
        total += count;
        let keep = match id_limit { Some(l) if count > l => Some(l), _ => None };
        let shown: Vec<i64> = match keep { Some(l) => c.ids[..l as usize].to_vec(), None => c.ids.clone() };
        let diameter: Json = c.radius.map(|r| round4(r * 2.0)).into();
        let mut row = match c.kind {
            "planar" | "line" => json::obj(vec![("kind", c.kind.into()), ("axis", c.key.as_str().into()), ("ids", json::arr(shown))]),
            "cylindrical" | "circle" => json::obj(vec![("kind", c.kind.into()), ("axis", c.key.as_str().into()), ("radius", c.radius.into()), ("diameter", diameter), ("ids", json::arr(shown))]),
            "surface" => json::obj(vec![("kind", "other".into()), ("surface_type", c.key.as_str().into()), ("ids", json::arr(shown))]),
            _ => json::obj(vec![("kind", "other".into()), ("curve_type", c.key.as_str().into()), ("ids", json::arr(shown))]),
        };
        row.set("count", count.into());
        if c.kind == "planar" {
            let mut low = c.values[0]; let mut high = c.values[0];
            for v in &c.values { if *v < low { low = *v; } if *v > high { high = *v; } }
            row.set("area_mean", round4(mean(&c.values)).into());
            row.set("area_min", round4(low).into());
            row.set("area_max", round4(high).into());
        }
        if c.kind == "line" { row.set("length_mean", round4(mean(&c.values)).into()); }
        if let Some(l) = keep {
            row.set("ids_total", count.into());
            row.set("ids_omitted", (count - l).into());
            row.set("ids_truncated", true.into());
            truncated += 1;
            omitted += count - l;
        }
        row
    }).collect();
    if truncated > 0 {
        fields.push(json::obj(vec![("path", path.into()), ("limit_per_cluster", id_limit.into()), ("truncated_clusters", truncated.into()), ("omitted_ids", omitted.into())]));
    }
    (rows, total)
}

/// `summary_entries`: faces and edges grouped by kind, axis and radius.
pub fn summary_entries(shape: Shape, id_limit: Option<i64>) -> Result<Json, String> {
    let answer = ask("geom_summary", shape, vec![])?;
    let mut faces: Vec<Cluster> = Vec::new();
    for (i, row) in list(&answer, "faces").iter().enumerate() {
        let id = i as i64 + 1;
        let kind = geom_base::int(row, "type") as usize;
        let area = num(row, "area");
        if kind == 0 {
            let shown = normal(row.get("normal"));
            let v = match &shown { Json::Obj(_) => Some([num(&shown, "x"), num(&shown, "y"), num(&shown, "z")]), _ => None };
            put(&mut faces, "planar", classify_axis(v), None, id, Some(area));
        } else if kind == 1 {
            let (axis, radius) = axis_radius(row);
            put(&mut faces, "cylindrical", axis, radius, id, None);
        } else {
            let name = SURFACES.get(kind).map(|s| s.to_string()).unwrap_or(format!("unknown_{}", kind));
            put(&mut faces, "surface", &name, None, id, None);
        }
    }
    let mut edges: Vec<Cluster> = Vec::new();
    for (i, row) in list(&answer, "edges").iter().enumerate() {
        let id = i as i64 + 1;
        let kind = geom_base::int(row, "type") as usize;
        if kind == 0 {
            let axis = if row.get("direction").is_some() { classify_axis(Some(point(row.get("direction")))) } else { "other" };
            put(&mut edges, "line", axis, None, id, Some(num(row, "length")));
        } else if kind == 1 {
            let (axis, radius) = axis_radius(row);
            put(&mut edges, "circle", axis, radius, id, None);
        } else {
            let name = CURVES.get(kind).map(|s| s.to_string()).unwrap_or(format!("unknown_{}", kind));
            put(&mut edges, "curve", &name, None, id, None);
        }
    }
    let mut fields = Vec::new();
    let (face_rows, face_count) = finish(faces, id_limit, "face_clusters", &mut fields);
    let (edge_rows, edge_count) = finish(edges, id_limit, "edge_clusters", &mut fields);
    let mut out = json::obj(vec![("face_count", face_count.into()), ("edge_count", edge_count.into()),
        ("face_clusters", Json::Arr(face_rows)), ("edge_clusters", Json::Arr(edge_rows))]);
    if !fields.is_empty() { out.set("id_truncation", json::obj(vec![("limited", true.into()), ("fields", Json::Arr(fields))])); }
    Ok(out)
}

fn axis_radius(row: &Json) -> (&'static str, Option<f64>) {
    if row.get("direction").is_none() { return ("other", None); }
    (classify_axis(Some(point(row.get("direction")))), Some(pyfmt::round(num(row, "radius"), 2)))
}
