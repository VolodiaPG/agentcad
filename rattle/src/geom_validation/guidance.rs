//! validation_guidance.py: structure expectations, guidance, repairs, part connections and highlight markers.
use base::json::{self, Json};
use base::pyfmt;
use geom_base::{ask, list, Shape};

fn text<'a>(row: &'a Json, key: &str) -> Option<&'a str> { row.get(key).and_then(|v| v.str()) }
fn layer<'a>(report: &'a Json, name: &str) -> Option<&'a Json> { report.get("layers").and_then(|l| l.get(name)) }

/// `structure_options`: the author's `expect_solids`, `expect_shells` and `floating`, checked.
pub fn structure_options(options: &Json) -> Result<Json, String> {
    let mut result = json::obj(vec![]);
    for key in ["expect_solids", "expect_shells"] {
        if let Some(value) = options.get(key) {
            match value.int() { Some(v) if v >= 0 => result.set(key, v.into()), _ => return Err(format!("{} must be a non-negative integer", key)) }
        }
    }
    if let Some(value) = options.get("floating") {
        match value.bool() { Some(b) => result.set("floating", b.into()), None => return Err("floating must be a boolean".to_string()) }
    }
    Ok(result)
}

/// `structure_checks`.
pub fn structure_checks(entry: &Json, expectations: &Json, part_id: Option<&Json>) -> Vec<Json> {
    let mut checks = Vec::new();
    for (key, field) in [("expect_solids", "solid_count"), ("expect_shells", "shell_count")] {
        let expected = match expectations.get(key) { Some(v) => v, None => continue };
        let actual = entry.get(field).cloned().unwrap_or(Json::Null);
        let passed = if actual.is_null() { Json::Null } else { (actual.num() == expected.num()).into() };
        let mut check = json::obj(vec![("expectation", key.into()), ("expected", expected.clone()), ("actual", actual), ("passed", passed)]);
        if let Some(id) = part_id { check.set("part_id", id.clone()); }
        checks.push(check);
    }
    checks
}

/// `with_structure_checks`: the report with the author's expectations gating it.
pub fn with_structure_checks(report: &Json, checks: &[Json]) -> Json {
    if checks.is_empty() { return report.clone(); }
    let mut layers = report.get("layers").cloned().unwrap_or(json::obj(vec![]));
    let failed = checks.iter().any(|c| c.get("passed").and_then(|p| p.bool()) == Some(false));
    let unknown = checks.iter().any(|c| c.get("passed").map(|p| p.is_null()).unwrap_or(true));
    if let Some(entry) = layers.get_mut("structure") {
        entry.set("expectations", Json::Arr(checks.to_vec()));
        entry.set("gates", true.into());
        entry.set("status", if failed { "fail" } else if unknown { "error" } else { "pass" }.into());
    }
    let first = text(report, "first_failure").map(|s| s.to_string()).or_else(|| if failed { Some("structure".to_string()) } else { None });
    let undetermined = text(report, "undetermined_layer").map(|s| s.to_string()).or_else(|| if unknown { Some("structure".to_string()) } else { None });
    crate::assemble(text(report, "profile").unwrap_or("deliverable"), layers, first.as_deref(), undetermined.as_deref())
}

/// `diagnostic_guidance`: what was observed, apart from causes that need a look.
pub fn diagnostic_guidance(report: &Json) -> Option<Json> {
    let first = text(report, "first_failure")?;
    let unknown: &str;
    let checks: Vec<&str>;
    match first {
        "shell_closure" => {
            unknown = "We have not determined whether intended faces are missing, existing faces are disconnected, or loose faces are unwanted. Closure alone does not establish which repair applies.";
            checks = vec![
                "Inspect the listed free edges and loose faces with inspect FILE --ids or view FILE --validation; compare them with the intended surfaces in the source model.",
                "Check whether each intended face exists. If faces exist on both sides of a gap, check that their boundaries coincide before considering sewing. Sewing cannot replace a missing face.",
            ];
        }
        "mesh_manifold" => {
            let kind = layer(report, first).and_then(|e| e.get("defect")).and_then(|d| text(d, "kind"));
            if kind == Some("triangle_ceiling") {
                unknown = "The triangle budget was exceeded; this does not establish defective faces.";
                checks = vec!["Inspect model complexity and tiny features against the reported triangle budget before deciding whether simplification is acceptable."];
            } else if kind == Some("non_manifold_edge") || kind == Some("pinch_vertex") {
                unknown = "The local surface connection failed, but we have not determined whether the design calls for separate bodies, a joined body, or a different profile.";
                checks = vec![
                    "Inspect the reported edge or vertex and adjacent faces with inspect FILE --ids or view FILE --validation; trace them to the source operation.",
                    "Confirm whether these regions should be separate closed bodies or one connected body, and check for self-crossing profiles before choosing a repair.",
                ];
            } else {
                unknown = "The mesh check failed; the underlying modeling or tessellation cause is unverified.";
                checks = vec!["Inspect the reported mesh defect and any listed faces in the source model. Check shared boundaries, face orientation, and tessellation settings before changing geometry."];
            }
        }
        "structure" => {
            unknown = "Counts alone do not tell us which bodies are unwanted or should be joined.";
            checks = vec!["Compare the expected and actual counts, per-solid volumes and bounds, and any part IDs with the intended assembly. Confirm which bodies should exist before fusing, deleting, or changing an expectation."];
        }
        "brep_check" => {
            unknown = "The kernel identified inconsistent entities, but the source operation responsible is unverified.";
            checks = vec!["Inspect the reported error classes and entity IDs. Trace those entities to the source operations and validate intermediate results to locate the first failing operation."];
        }
        _ => return None,
    }
    Some(json::obj(vec![("finding", report.get("message").cloned().unwrap_or(Json::Null)), ("unknown", unknown.into()), ("next_checks", json::arr(checks))]))
}

/// `repair_guidance`: possible repairs, not diagnoses.
pub fn repair_guidance(report: &Json) -> Json {
    let first = match text(report, "first_failure") { Some(f) => f, None => return Json::Arr(Vec::new()) };
    let empty = json::obj(vec![]);
    let entry = layer(report, first).unwrap_or(&empty);
    let mut repairs: Vec<Json> = Vec::new();
    let mut add = |kind: &str, changes_intent: bool, why: &str, how: &str, precondition: &str| {
        repairs.push(json::obj(vec![
            ("kind", kind.into()), ("changes_intent", changes_intent.into()), ("why", why.into()), ("how", how.into()), ("precondition", precondition.into()),
            ("applicability", "unverified".into()),
            ("evidence", json::obj(vec![("layer", first.into()), ("message", report.get("message").cloned().unwrap_or(Json::Null))])),
        ]));
    };
    if first == "shell_closure" {
        add("rebuild_closed_profile", true, "A missing intended face or incomplete profile is one possible cause of an open boundary.",
            "Close the intended profile before extruding, or construct the missing face with Face(closed_wire) and rebuild the shell. Validate the exported STEP again.",
            "Inspection confirms an intended face is missing or its source profile is incomplete.");
        add("sew_coincident_faces", false, "Coincident face boundaries may have separate topology.",
            "Use Shell(existing_faces) to sew existing faces, then Solid(shell) only if closed. Revalidate; do not increase tolerance or move faces to force closure.",
            "Only when all intended faces already exist and their boundaries coincide; sewing must not add a face or change the occupied geometry.");
        if entry.get("loose_face_count").map(|v| v.truthy()).unwrap_or(false) {
            add("remove_loose_faces", true, "Faces outside any shell may be unwanted export leftovers.",
                "Keep only intended bodies in the exported Compound; revalidate the exported STEP.",
                "The listed loose faces are confirmed unwanted, not intended surfaces that need rebuilding.");
        }
    } else if first == "mesh_manifold" {
        let kind = entry.get("defect").and_then(|d| text(d, "kind"));
        if kind == Some("non_manifold_edge") || kind == Some("pinch_vertex") {
            add("separate_body_topology", false, "Independent bodies may share an edge or point in one non-manifold shell.",
                "Rebuild the original closed bodies separately and use show_assembly([a, b]). Check the exported STEP's verdict.",
                "The intended result is separate closed bodies with unchanged occupied geometry; this does not repair a self-crossing profile or satisfy expect_solids: 1.");
            add("overlap_and_fuse", true, "A single body needs a connection with positive volume.",
                "Extend the intended connection to overlap the other body, then fuse using a.fuse(b). Recheck dimensions and expect_solids; do not choose an overlap blindly.",
                "The design requires a single connected body, and the connection dimensions permit adding material. The reported defect is at that intended connection.");
        } else if kind != Some("triangle_ceiling") {
            add("rebuild_failed_faces", true, &format!("The exported surface has a {} defect.", kind.filter(|k| !k.is_empty()).unwrap_or("mesh")),
                "Rebuild the listed faces from the intended closed profiles. Re-export and validate the STEP before exporting a mesh.",
                "Inspection identifies a defective source face or profile responsible for the mesh failure.");
        }
    } else if first == "structure" {
        add("restore_expected_structure", true, "The declared body or shell count does not match the output.",
            "Inspect the per-solid volumes and bounds. Fuse intended overlapping bodies with a.fuse(b), or remove unintended bodies. Change the expectation only if the design intentionally requires a different count.",
            "The intended body arrangement and the specific source of the count mismatch are confirmed.");
    } else if first == "brep_check" {
        add("rebuild_invalid_geometry", true, "The kernel reports inconsistent geometry.",
            "Rebuild the failing operation from a closed, non-self-crossing profile; validate after each Boolean or fillet.",
            "Intermediate validation identifies the source operation responsible for the reported entities.");
    }
    Json::Arr(repairs)
}

/// One part for `part_connections`.
pub struct Part { pub shape: Shape, pub name: Option<String>, pub explicit_id: bool, pub floating: bool }

/// What `part_overlap.bounded_overlaps` answers for the given pairs, in their order: `status`, then `volume_mm3` and
/// `volume_tolerance_mm3`, or `reason`. The caller supplies it.
pub type Overlaps = fn(&[Shape], &[(usize, usize)]) -> Vec<Json>;

/// `part_connections`: sets `connection` on each public part and returns the warnings.
pub fn part_connections(raw: &[Part], public: &mut [Json], tolerance_mm: f64, overlaps: Overlaps) -> Result<Vec<String>, String> {
    let shapes: Vec<Shape> = raw.iter().map(|p| p.shape).collect();
    let ids: Vec<Json> = shapes.iter().map(|s| Json::Int(s.0)).collect();
    let gaps = kernel::call("geom_box_gaps", &json::obj(vec![("shapes", Json::Arr(ids))]))?;
    let gaps: Vec<Vec<f64>> = list(&gaps, "gaps").iter().map(|row| row.items().iter().map(|v| v.num().unwrap_or(0.0)).collect()).collect();
    let diagnosed = |i: usize| raw[i].name.as_ref().map(|n| !n.is_empty()).unwrap_or(false) || raw[i].explicit_id;
    let mut pairs = Vec::new();
    for i in 0..raw.len() {
        for j in i + 1..raw.len() { if (diagnosed(i) || diagnosed(j)) && gaps[i][j] == 0.0 { pairs.push((i, j)); } }
    }
    let found_overlaps = overlaps(&shapes, &pairs);
    let public_id: Vec<Json> = public.iter().map(|p| p.get("id").cloned().unwrap_or(Json::Null)).collect();
    let mut distances: std::collections::HashMap<(usize, usize), Option<f64>> = std::collections::HashMap::new();
    let mut warnings = Vec::new();
    for i in 0..raw.len() {
        if !diagnosed(i) { continue; }
        let floating = raw[i].floating;
        let mut nearest: Option<(f64, usize)> = None;
        let mut unavailable = false;
        let mut candidates: Vec<(f64, usize)> = (0..raw.len()).filter(|&j| j != i).map(|j| (gaps[i][j], j)).collect();
        candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        for &(bound, j) in &candidates {
            if let Some((d, n)) = nearest { if bound > d || (bound == d && j >= n) { break; } }
            let key = if i < j { (i, j) } else { (j, i) };
            if !distances.contains_key(&key) {
                let answer = kernel::call("geom_distance", &json::obj(vec![("a", Json::Int(raw[key.0].shape.0)), ("b", Json::Int(raw[key.1].shape.0))]));
                distances.insert(key, answer.ok().and_then(|a| a.get("distance").and_then(|v| v.num())));
            }
            match distances.get(&key).copied().flatten() {
                None => unavailable = true,
                Some(d) => if nearest.map(|(best, n)| d < best || (d == best && j < n)).unwrap_or(true) { nearest = Some((d, j)); }
            }
        }
        let mut disconnected = false;
        let mut distance = 0.0;
        let mut neighbor = Json::Null;
        let mut connection = match nearest {
            Some((d, j)) if !unavailable => {
                distance = d;
                neighbor = public_id[j].clone();
                disconnected = d > tolerance_mm;
                json::obj(vec![("status", if floating { "floating" } else if disconnected { "disconnected" } else { "touching" }.into()), ("floating", floating.into()),
                    ("nearest_part_id", neighbor.clone()), ("distance_mm", pyfmt::round(d, 9).into()), ("tolerance_mm", tolerance_mm.into())])
            }
            _ => json::obj(vec![("status", if unavailable { "unavailable" } else { "not_applicable" }.into()), ("floating", floating.into()), ("tolerance_mm", tolerance_mm.into())]),
        };
        let relevant: Vec<(usize, &Json)> = pairs.iter().enumerate().filter(|(_, p)| p.0 == i || p.1 == i)
            .map(|(at, p)| (if p.0 == i { p.1 } else { p.0 }, &found_overlaps[at])).collect();
        let complete_row = |r: &Json| text(r, "status") == Some("complete");
        let complete = relevant.iter().all(|(_, r)| complete_row(r));
        let found: Vec<Json> = relevant.iter().filter(|(_, r)| complete_row(r) && geom_base::num(r, "volume_mm3") > geom_base::num(r, "volume_tolerance_mm3"))
            .map(|(other, r)| json::obj(vec![("part_id", public_id[*other].clone()), ("volume_mm3", pyfmt::round(geom_base::num(r, "volume_mm3"), 9).into()),
                ("volume_tolerance_mm3", r.get("volume_tolerance_mm3").cloned().unwrap_or(Json::Null))])).collect();
        let checked = relevant.iter().filter(|(_, r)| complete_row(r)).count();
        let failed: Vec<Json> = relevant.iter().filter(|(_, r)| !complete_row(r)).take(10)
            .map(|(other, r)| json::obj(vec![("part_id", public_id[*other].clone()), ("reason", r.get("reason").cloned().unwrap_or("unavailable".into()))])).collect();
        connection.set("overlap_check", json::obj(vec![
            ("status", if complete { "complete" } else if checked > 0 { "partial" } else { "unavailable" }.into()),
            ("candidate_pairs", relevant.len().into()), ("checked_pairs", checked.into()), ("overlaps", Json::Arr(found.clone())),
            ("unavailable", Json::Arr(failed)), ("unavailable_pairs", (relevant.len() - checked).into()),
        ]));
        let me = geom_base::py_repr(&public_id[i]);
        if !found.is_empty() {
            connection.set("status", "overlapping".into());
            let others: Vec<String> = found.iter().map(|r| geom_base::py_repr(r.get("part_id").unwrap_or(&Json::Null))).collect();
            warnings.push(format!("Part {} overlaps material in {}. Review whether this interference is intended; contact distance alone cannot certify assembly fit.", me, others.join(", ")));
        } else if !complete {
            connection.set("status", "unavailable".into());
        } else if nearest.is_some() && !unavailable && !disconnected && !floating && distance > 1e-7 {
            connection.set("status", "near".into());
        }
        if !complete { warnings.push(format!("Part {} has incomplete overlap checks; do not infer an interference-free assembly.", me)); }
        if disconnected && !floating && found.is_empty() && complete {
            warnings.push(format!("Part {} touches no other part: nearest part {} is {} mm away. If intentional, set options={{'floating': True}} on its show_object call.",
                me, geom_base::py_repr(&neighbor), pyfmt::general_digits(distance, 4)));
        }
        public[i].set("connection", connection);
    }
    Ok(warnings)
}

/// `validation_markers`: polylines and points in CAD coordinates for the views.
pub fn validation_markers(shape: Shape, report: &Json) -> Result<Vec<Json>, String> {
    let empty = json::obj(vec![]);
    let closure = layer(report, "shell_closure").unwrap_or(&empty);
    let mesh = layer(report, "mesh_manifold").unwrap_or(&empty);
    let defects: Vec<Json> = match mesh.get("defects") {
        Some(d) => d.items().to_vec(),
        None => mesh.get("defect").filter(|d| d.truthy()).map(|d| vec![d.clone()]).unwrap_or_default(),
    };
    let ints = |row: &Json, key: &str| -> Vec<i64> { list(row, key).iter().filter_map(|v| v.int()).collect() };
    let mut edge_ids = ints(closure, "free_edge_ids");
    let mut face_ids = ints(closure, "loose_face_ids");
    let mut vertex_ids: Vec<i64> = Vec::new();
    for entity in list(layer(report, "brep_check").unwrap_or(&empty), "entities") {
        let id = geom_base::int(entity, "id");
        match text(entity, "kind") { Some("face") => face_ids.push(id), Some("edge") => edge_ids.push(id), Some("vertex") => vertex_ids.push(id), _ => {} }
    }
    let mut markers = Vec::new();
    if !vertex_ids.is_empty() {
        for vertex in geom_topo::vertex_entries(shape, None)? {
            let id = geom_base::int(&vertex, "id");
            if vertex_ids.contains(&id) {
                markers.push(json::obj(vec![("kind", "point".into()), ("points", json::arr(vec![vertex.get("location").cloned().unwrap_or(Json::Null)])), ("vertex_ids", json::arr(vec![id]))]));
            }
        }
    }
    for defect in &defects {
        edge_ids.extend(ints(defect, "edge_ids"));
        if !defect.get("location").map(|v| v.truthy()).unwrap_or(false) && !defect.get("endpoints").map(|v| v.truthy()).unwrap_or(false) { face_ids.extend(ints(defect, "face_ids")); }
    }
    face_ids.sort();
    face_ids.dedup();
    for face in face_ids {
        geom_topo::check_face_id(shape, face)?;
        edge_ids.extend(ints(&ask("geom_face_edges", shape, vec![("face", face.into())])?, "edges"));
    }
    edge_ids.sort();
    edge_ids.dedup();
    for edge in edge_ids {
        geom_topo::check_edge_id(shape, edge)?;
        let answer = ask("geom_edge_points", shape, vec![("edge", edge.into()), ("segments", Json::Int(64))])?;
        let points: Vec<Json> = list(&answer, "points").iter().map(|p| geom_base::xyz4(geom_base::point(Some(p)))).collect();
        markers.push(json::obj(vec![("kind", "edge".into()), ("edge_id", edge.into()), ("points", Json::Arr(points))]));
    }
    for defect in &defects {
        let field = |key: &str| defect.get(key).cloned().unwrap_or(Json::Arr(Vec::new()));
        if defect.get("endpoints").map(|v| v.truthy()).unwrap_or(false) {
            markers.push(json::obj(vec![("kind", "mesh_edge".into()), ("points", field("endpoints")), ("face_ids", field("face_ids"))]));
        } else if defect.get("location").map(|v| v.truthy()).unwrap_or(false) {
            markers.push(json::obj(vec![("kind", "point".into()), ("points", json::arr(vec![field("location")])), ("vertex_ids", field("vertex_ids")), ("face_ids", field("face_ids"))]));
        }
    }
    Ok(markers)
}
