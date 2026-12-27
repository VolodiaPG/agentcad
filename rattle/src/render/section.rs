//! section.py: cutaways with OpenCascade's Boolean, and the cavity evidence measured from the saved geometry.
use crate::scene::Part;
use crate::{ask, handle, point};
use base::json::{self, Json};
use base::pyfmt::{general, round};

type Pair = [f64; 2];
/// {x: [min, max], y, z}
type Box3 = [Pair; 3];
const AXES: [&str; 3] = ["x", "y", "z"];
pub const CUT_FAILED: &str = "OCCT BRepAlgoAPI_Cut failed to build section cutaway.";

/// `_shape_bbox`
pub fn shape_box(shape: i64) -> Result<Box3, String> {
    let answer = ask("bounds", vec![("shape", shape.into()), ("optimal", true.into())])?;
    let of = |key: &str, i: usize| answer.get(key).and_then(|v| v.items().get(i)).and_then(|n| n.num())
        .ok_or_else(|| "Shape has an empty bounding box and cannot be sectioned.".to_string());
    let mut out = [[0.0; 2]; 3];
    for i in 0..3 { out[i] = [round(of("low", i)?, 6), round(of("high", i)?, 6)]; }
    Ok(out)
}

fn pair(p: Pair) -> Json { json::arr(vec![p[0], p[1]]) }
fn pairs(list: &[Pair]) -> Json { Json::Arr(list.iter().map(|p| pair(*p)).collect()) }
fn box_json(b: &Box3) -> Json { json::obj(vec![("x", pair(b[0])), ("y", pair(b[1])), ("z", pair(b[2]))]) }

fn property(shape: i64, key: &str) -> Result<f64, String> {
    ask("properties", vec![("shape", shape.into())])?.get(key).and_then(|v| v.num()).ok_or_else(|| format!("no {}", key))
}

/// (faces, wires)
fn counts(shape: i64) -> Result<(i64, i64), String> {
    let answer = ask("view_counts", vec![("shape", shape.into())])?;
    Ok((handle(&answer, "faces")?, handle(&answer, "wires")?))
}

fn boolean(kind: &str, a: i64, b: i64) -> Result<Option<i64>, String> {
    Ok(ask("view_boolean", vec![("kind", kind.into()), ("a", a.into()), ("b", b.into())])?.get("shape").and_then(|s| s.int()))
}

fn cut_one(shape: i64, tool: i64) -> Result<i64, String> { boolean("cut", shape, tool)?.ok_or_else(|| CUT_FAILED.to_string()) }

/// `_make_half_space_box`: the side that is removed.
fn half_space(b: &Box3, axis: usize, offset: f64, flip: bool) -> Result<i64, String> {
    let span = |i: usize| b[i][1] - b[i][0];
    let pad = (span(0).max(span(1)).max(span(2)) * 2.0).max(50.0);
    let mut low = [b[0][0] - pad, b[1][0] - pad, b[2][0] - pad];
    let mut high = [b[0][1] + pad, b[1][1] + pad, b[2][1] + pad];
    if flip {
        high[axis] = offset;
        if low[axis] >= high[axis] - 1.0 { low[axis] = offset - pad; }
    } else {
        low[axis] = offset;
        if high[axis] <= low[axis] + 1.0 { high[axis] = offset + pad; }
    }
    handle(&ask("view_box", vec![("low", point(low[0], low[1], low[2])), ("high", point(high[0], high[1], high[2]))])?, "shape")
}

/// `_extract_section_cap_faces`
fn cap_faces(shape: i64, b: &Box3, axis: usize, offset: f64) -> Result<Option<i64>, String> {
    let mut origin = [(b[0][0] + b[0][1]) / 2.0, (b[1][0] + b[1][1]) / 2.0, (b[2][0] + b[2][1]) / 2.0];
    origin[axis] = offset;
    let mut normal = [0.0; 3];
    normal[axis] = 1.0;
    let span = (b[0][1] - b[0][0]).max(b[1][1] - b[1][0]).max(b[2][1] - b[2][0]).max(10.0);
    let plane = handle(&ask("view_plane", vec![("origin", point(origin[0], origin[1], origin[2])),
        ("normal", point(normal[0], normal[1], normal[2])), ("half", (span * 2.0).into())])?, "shape")?;
    match boolean("common", shape, plane)? {
        Some(cap) => Ok(if counts(cap)?.0 == 0 { None } else { Some(cap) }),
        None => Ok(None),
    }
}

pub struct Cut { pub shape: i64, pub cap_shape: Option<i64>, pub parts: Option<Vec<Part>>, pub metadata: Json }

/// `cut_shape_by_section`. `axis` is 'x', 'y' or 'z'.
pub fn cut_shape_by_section(shape: i64, axis: char, offset_mm: Option<f64>, flip: bool, parts: Option<Vec<Part>>) -> Result<Cut, String> {
    let at = match axis.to_ascii_lowercase() { 'x' => 0, 'y' => 1, 'z' => 2, _ => return Err(format!("Invalid section axis '{}'. Expected 'x', 'y', or 'z'.", axis)) };
    let name = AXES[at];
    let upper = name.to_uppercase();
    let bbox = shape_box(shape)?;
    let (lo, hi) = (bbox[at][0], bbox[at][1]);
    let offset = match offset_mm { Some(v) => v, None => round((lo + hi) / 2.0, 6) };
    if !offset.is_finite() { return Err("Section offset_mm must be a finite number.".to_string()); }
    let intersects = (lo + 1e-6) < offset && offset < (hi - 1e-6);
    let kept_side = format!("{} {} {} mm", upper, if flip { ">=" } else { "<=" }, general(offset));
    let metadata = |intersects: bool, faces: i64, wires: i64, area: f64, empty: bool| json::obj(vec![
        ("axis", name.into()), ("offset_mm", round(offset, 6).into()), ("flip", flip.into()), ("kept_side", kept_side.as_str().into()),
        ("intersects_bbox", intersects.into()), ("cut_face_count", faces.into()), ("cut_wire_count", wires.into()),
        ("cut_area_mm2", area.into()), ("empty_result", empty.into()), ("original_bbox_mm", box_json(&bbox)),
    ]);
    if (!flip && offset >= hi) || (flip && offset <= lo) {
        let mut meta = metadata(false, 0, 0, 0.0, false);
        meta.set("note", "Section plane lies outside the model on the kept side; full model remains visible.".into());
        return Ok(Cut { shape, cap_shape: None, parts, metadata: meta });
    }
    if (!flip && offset <= lo) || (flip && offset >= hi) {
        return Err(format!("Section plane {} removes the entire model (model {} spans [{}, {}] mm). Choose an offset strictly between {} and {} mm, or flip the section side.",
            kept_side, upper, general(lo), general(hi), general(lo), general(hi)));
    }
    let tool = half_space(&bbox, at, offset, flip)?;
    let cut = cut_one(shape, tool)?;
    let cap = cap_faces(shape, &bbox, at, offset)?;
    let cut_parts = match &parts {
        Some(list) if !list.is_empty() => {
            let mut out = Vec::new();
            for part in list {
                let part_shape = match part.shape { Some(s) => s, None => continue };
                if let Ok(piece) = cut_one(part_shape, tool) {
                    if counts(piece)?.0 > 0 { out.push(Part { shape: Some(piece), ..part.clone() }); }
                }
            }
            Some(out)
        }
        _ => None,
    };
    let (faces, wires, area) = match cap {
        Some(c) => { let (f, w) = counts(c)?; (f, w, round(property(c, "area")?, 4)) }
        None => (0, 0, 0.0),
    };
    let meta = metadata(intersects, faces, wires, area, counts(cut)?.0 == 0);
    Ok(Cut { shape: cut, cap_shape: cap, parts: cut_parts, metadata: meta })
}

fn solids_of(shape: i64) -> Result<Vec<i64>, String> {
    Ok(ask("view_solids", vec![("shape", shape.into())])?.get("solids").map(|s| s.items().iter().filter_map(|v| v.int()).collect()).unwrap_or_default())
}

/// `_solid_shells_info`: the number of shells, and the sealed voids.
fn shells_of(solid: i64) -> Result<(i64, Vec<Json>), String> {
    let answer = ask("view_shells", vec![("shape", solid.into())])?;
    let has_outer = answer.get("outer").and_then(|v| v.bool()).unwrap_or(false);
    let shells: Vec<(i64, bool)> = answer.get("shells").map(|s| s.items().iter()
        .filter_map(|v| Some((v.get("shape")?.int()?, v.get("outer")?.bool()?))).collect()).unwrap_or_default();
    let mut inner: Vec<i64> = shells.iter().filter(|s| !(has_outer && s.1)).map(|s| s.0).collect();
    if !has_outer && shells.len() > 1 {
        let mut sized = Vec::new();
        for (id, _) in &shells {
            let b = shape_box(*id)?;
            sized.push(((b[0][1] - b[0][0]) * (b[1][1] - b[1][0]) * (b[2][1] - b[2][0]), *id));
        }
        sized.sort_by(|a, b| b.0.total_cmp(&a.0));
        inner = sized.iter().skip(1).map(|s| s.1).collect();
    }
    let mut voids = Vec::new();
    for shell in inner {
        let closed = ask("view_closed", vec![("shape", shell.into())])?.get("closed").and_then(|v| v.bool()).unwrap_or(false);
        let b = shape_box(shell)?;
        let size = |i: usize| Json::Float(round(b[i][1] - b[i][0], 4));
        voids.push(json::obj(vec![("closed", closed.into()), ("bbox_mm", box_json(&b)),
            ("dimensions_mm", json::obj(vec![("x", size(0)), ("y", size(1)), ("z", size(2))]))]));
    }
    Ok((shells.len() as i64, voids))
}

struct Solids { ids: Vec<i64> }
impl Solids {
    /// `_point_in_any_solid`
    fn hold(&self, at: [f64; 3]) -> Result<bool, String> {
        let ids = json::arr(self.ids.clone());
        Ok(ask("view_classify", vec![("solids", ids), ("point", point(at[0], at[1], at[2]))])?.get("inside").and_then(|v| v.bool()).unwrap_or(false))
    }
}

struct Probe { hits: usize, solid: Vec<Pair>, air: Vec<Pair> }

/// `_probe_ray_intervals`
fn probe(shape: i64, solids: &Solids, origin: [f64; 3], direction: [f64; 3], least: f64, most: f64) -> Result<Probe, String> {
    let pad = ((most - least) * 0.2).max(2.0);
    let answer = ask("view_ray", vec![("shape", shape.into()), ("origin", point(origin[0], origin[1], origin[2])),
        ("direction", point(direction[0], direction[1], direction[2])), ("from", (least - pad).into()), ("to", (most + pad).into())])?;
    let mut raw: Vec<f64> = Vec::new();
    for w in answer.get("at").map(|a| a.items()).unwrap_or(&[]) {
        let w = w.num().unwrap_or(f64::NAN);
        if least - 1e-3 <= w && w <= most + 1e-3 { raw.push(least.max(most.min(w))); }
    }
    raw.sort_by(|a, b| a.total_cmp(b));
    let mut unique: Vec<f64> = Vec::new();
    for w in raw { if unique.last().map(|l| (w - l).abs() > 1e-3).unwrap_or(true) { unique.push(w); } }
    let mut points = vec![least];
    for w in &unique { if w - points[points.len() - 1] > 1e-3 { points.push(*w); } }
    if most - points[points.len() - 1] > 1e-3 { points.push(most); }
    let mut out = Probe { hits: unique.len(), solid: Vec::new(), air: Vec::new() };
    for i in 1..points.len() {
        let (a, b) = (points[i - 1], points[i]);
        if b - a <= 1e-3 { continue; }
        let mid = (a + b) / 2.0;
        let at = [origin[0] + mid * direction[0], origin[1] + mid * direction[1], origin[2] + mid * direction[2]];
        let target = if solids.hold(at)? { &mut out.solid } else { &mut out.air };
        let joins = target.last().map(|t| (a - t[1]).abs() <= 2e-3).unwrap_or(false);
        if joins { let last = target.len() - 1; target[last][1] = round(b, 4); }
        else { target.push([round(a, 4), round(b, 4)]); }
    }
    Ok(out)
}

/// `analyze_cavity_evidence`
pub fn analyze_cavity_evidence(shape: i64) -> Result<Json, String> {
    let solids = Solids { ids: solids_of(shape)? };
    let bbox = shape_box(shape)?;
    let dims = [round(bbox[0][1] - bbox[0][0], 4), round(bbox[1][1] - bbox[1][0], 4), round(bbox[2][1] - bbox[2][0], 4)];
    let dims_json = json::obj(vec![("x", dims[0].into()), ("y", dims[1].into()), ("z", dims[2].into())]);
    let (cx, cy, cz) = ((bbox[0][0] + bbox[0][1]) / 2.0, (bbox[1][0] + bbox[1][1]) / 2.0, (bbox[2][0] + bbox[2][1]) / 2.0);
    if solids.ids.is_empty() {
        return Ok(json::obj(vec![
            ("provenance", "saved_brep_geometry".into()), ("classification", "open_surface_not_solid".into()),
            ("summary", "Saved geometry contains 0 closed solids (surface or open shell only).".into()),
            ("solid_count", 0i64.into()), ("internal_void_shell_count", 0i64.into()), ("underside_closure", "unknown_non_solid".into()),
            ("measured_facts", json::obj(vec![("bbox_mm", box_json(&bbox)), ("dimensions_mm", dims_json)])),
            ("unverified_notes", json::arr(vec!["No closed solid is present, so solid wall thickness and closed-bottom checks cannot be established."])),
            ("next_inspection_steps", json::arr(vec![
                "Inspect shell closure and free edges with `agentcad inspect <file> --summary`.",
                "Render underside and section views with `agentcad render <file> --view bottom,lower_iso`."])),
        ]));
    }
    let (mut shell_count, mut void_count, mut voids) = (0i64, 0i64, Vec::new());
    for solid in &solids.ids {
        let (shells, found) = shells_of(*solid)?;
        shell_count += shells;
        void_count += found.len() as i64;
        voids.extend(found);
    }
    let total_volume = round(property(shape, "volume")?, 4);
    let bbox_volume = round(dims[0] * dims[1] * dims[2], 4);
    let fill: Json = if bbox_volume > 1e-9 { round(total_volume / bbox_volume, 4).into() } else { Json::Null };
    let (xmin, xmax, ymin, ymax, zmin, zmax) = (bbox[0][0], bbox[0][1], bbox[1][0], bbox[1][1], bbox[2][0], bbox[2][1]);
    let up = [0.0, 0.0, 1.0];
    let center = probe(shape, &solids, [cx, cy, 0.0], up, zmin, zmax)?;
    let z = center.solid.clone();

    let (rx, ry) = (dims[0] * 0.22, dims[1] * 0.22);
    let (mut ring, mut ring_open, mut ring_closed, mut ring_gap) = (Vec::new(), 0, 0, 0);
    for (px, py) in [(cx + rx, cy), (cx - rx, cy), (cx, cy + ry), (cx, cy - ry)] {
        let found = probe(shape, &solids, [px, py, 0.0], up, zmin, zmax)?;
        let at_bottom = !found.solid.is_empty() && (found.solid[0][0] - zmin).abs() <= 0.05;
        let open_under = !found.solid.is_empty() && found.solid[0][0] > zmin + 0.05;
        let gap = found.solid.len() >= 2;
        if open_under { ring_open += 1; }
        if at_bottom { ring_closed += 1; }
        if gap { ring_gap += 1; }
        ring.push(json::obj(vec![("xy_mm", json::arr(vec![round(px, 3), round(py, 3)])), ("solid_intervals_z_mm", pairs(&found.solid)),
            ("air_intervals_z_mm", pairs(&found.air)), ("starts_at_bottom", at_bottom.into()), ("open_underside", open_under.into()),
            ("has_internal_gap", gap.into())]));
    }

    let at_bottom = !z.is_empty() && (z[0][0] - zmin).abs() <= 0.05;
    let open_under = !z.is_empty() && z[0][0] > zmin + 0.05;
    let gap = z.len() >= 2;
    let mut measured = json::obj(vec![
        ("bbox_mm", box_json(&bbox)), ("dimensions_mm", dims_json), ("total_volume_mm3", total_volume.into()),
        ("bbox_volume_mm3", bbox_volume.into()), ("bbox_fill_ratio", fill),
        ("center_z_probe_xy_mm", json::arr(vec![round(cx, 4), round(cy, 4)])),
        ("center_z_solid_intervals_mm", pairs(&z)), ("center_z_air_intervals_mm", pairs(&center.air)),
    ]);
    let reaches_top = !z.is_empty() && (z[z.len() - 1][1] - zmax).abs() <= 0.05;
    let top_recess = at_bottom && z.len() == 1 && !reaches_top;
    let mut cavity_z = cz;
    let (mut headroom, mut top_wall, mut bottom_wall) = (None, None, None);
    if open_under {
        let room = round(z[0][0] - zmin, 4);
        let top = round(z[0][1] - z[0][0], 4);
        measured.set("underside_cavity_headroom_mm", room.into());
        measured.set("top_wall_thickness_at_center_mm", top.into());
        measured.set("bottom_wall_thickness_at_center_mm", 0.0.into());
        cavity_z = zmin + room * 0.5;
        headroom = Some(room);
        top_wall = Some(top);
    } else if gap {
        let bottom = round(z[0][1] - z[0][0], 4);
        let (gap_lo, gap_hi) = (z[0][1], z[1][0]);
        measured.set("bottom_wall_thickness_at_center_mm", bottom.into());
        measured.set("internal_cavity_headroom_mm", round(gap_hi - gap_lo, 4).into());
        let top = round(z[z.len() - 1][1] - z[z.len() - 1][0], 4);
        measured.set("top_wall_thickness_at_center_mm", top.into());
        cavity_z = (gap_lo + gap_hi) / 2.0;
        top_wall = Some(top);
        bottom_wall = Some(bottom);
    } else if top_recess {
        let top = z[0][1];
        let tall = round(top - z[0][0], 4);
        measured.set("center_solid_height_mm", tall.into());
        measured.set("bottom_wall_thickness_at_center_mm", tall.into());
        cavity_z = (top + zmax) / 2.0;
        bottom_wall = Some(tall);
    } else if at_bottom && z.len() == 1 {
        measured.set("center_solid_height_mm", round(z[0][1] - z[0][0], 4).into());
    }

    let across_x = probe(shape, &solids, [0.0, cy, cavity_z], [1.0, 0.0, 0.0], xmin, xmax)?;
    let across_y = probe(shape, &solids, [cx, 0.0, cavity_z], [0.0, 1.0, 0.0], ymin, ymax)?;
    let _ = (across_x.hits, across_y.hits);
    let (sx, sy) = (across_x.solid, across_y.solid);
    measured.set("horizontal_probe_z_mm", round(cavity_z, 4).into());
    measured.set("horizontal_x_solid_intervals_mm", pairs(&sx));
    measured.set("horizontal_y_solid_intervals_mm", pairs(&sy));

    let in_air = !solids.hold([cx, cy, cavity_z])?;
    let x_neg = sx.iter().any(|v| v[1] <= cx + 1e-3);
    let x_pos = sx.iter().any(|v| v[0] >= cx - 1e-3);
    let y_neg = sy.iter().any(|v| v[1] <= cy + 1e-3);
    let y_pos = sy.iter().any(|v| v[0] >= cy - 1e-3);
    let enclosed = (in_air && x_neg && x_pos) || (in_air && y_neg && y_pos);
    let mut open_sides: Vec<&str> = Vec::new();
    if in_air {
        if !x_neg { open_sides.push("-x"); }
        if !x_pos { open_sides.push("+x"); }
        if !y_neg { open_sides.push("-y"); }
        if !y_pos { open_sides.push("+y"); }
    }

    let mut walls: Vec<f64> = Vec::new();
    for (name, spans) in [("x", &sx), ("y", &sy)] {
        if spans.len() < 2 { continue; }
        let (first, last) = (spans[0], spans[spans.len() - 1]);
        let (neg, pos) = (first[1] - first[0], last[1] - last[0]);
        measured.set(&format!("side_wall_thickness_{}_mm", name), json::arr(vec![round(neg, 4), round(pos, 4)]));
        measured.set(&format!("interior_span_{}_mm", name), round(last[0] - first[1], 4).into());
        walls.push(neg);
        walls.push(pos);
    }
    if !walls.is_empty() {
        let least = walls.iter().fold(walls[0], |a, b| if *b < a { *b } else { a });
        let most = walls.iter().fold(walls[0], |a, b| if *b > a { *b } else { a });
        measured.set("min_measured_side_wall_mm", round(least, 4).into());
        measured.set("max_measured_side_wall_mm", round(most, 4).into());
    }

    let mixed = |closed: bool| if closed { "closed_by_face" } else { "mixed_or_partial" };
    let mut opening: Option<String> = None;
    let mut notes: Vec<String> = Vec::new();
    let (classification, closure, summary) = if void_count > 0 {
        ("sealed_internal_void", mixed(at_bottom), format!(
            "Sealed internal void detected: {} closed inner shell(s) inside {} solid(s). A bottom face closes the underside at Z={} mm.",
            void_count, solids.ids.len(), general(zmin)))
    } else if open_under || (ring_open >= 2 && !at_bottom) {
        opening = Some("-z".to_string());
        let room = headroom.map(|h| format!(" Measured center headroom is {} mm from seating plane Z={} mm", general(h), general(zmin))).unwrap_or_default();
        let wall = top_wall.map(|w| format!(" with {} mm top wall thickness.", general(w))).unwrap_or_else(|| ".".to_string());
        ("open_cavity", if !at_bottom { "open" } else { "mixed_or_partial" }, format!(
            "Open underside cavity confirmed in saved geometry (no closing bottom face at Z={} mm).{}{}", general(zmin), room, wall))
    } else if top_recess && enclosed {
        opening = Some("+z".to_string());
        let depth = round(zmax - z[0][1], 4);
        measured.set("top_cavity_depth_mm", depth.into());
        ("open_cavity", "closed_by_face", format!(
            "Open top cavity confirmed in saved geometry (opens at +Z; bottom face closes Z={} mm). Measured center cavity depth is {} mm with {} mm bottom floor thickness.",
            general(zmin), general(depth), general(bottom_wall.unwrap_or(0.0))))
    } else if (gap || ring_gap >= 2) && !open_sides.is_empty() && (enclosed || x_neg || x_pos || y_neg || y_pos) {
        opening = Some(open_sides[0].to_string());
        measured.set("side_open_directions", json::arr(open_sides.clone()));
        let sides = open_sides.iter().map(|d| d.to_uppercase()).collect::<Vec<String>>().join(", ");
        ("open_cavity", mixed(at_bottom), format!(
            "Side-opening cavity confirmed in saved geometry (opens toward {}; bottom face closes Z={} mm, 0 sealed internal void shells).",
            sides, general(zmin)))
    } else if gap || ring_gap >= 2 {
        ("enclosed_or_bridged_cavity", mixed(at_bottom), format!(
            "Internal air gap detected above a closing lower wall at Z={} mm (internal_void_shell_count={}).", general(zmin), void_count))
    } else if at_bottom && reaches_top && z.len() == 1 && ring_open == 0 && ring_gap == 0 && sx.len() <= 1 && sy.len() <= 1 {
        ("solid_filled", "closed_by_face", format!(
            "Solid filled body across center and offset probes from Z={} mm to Z={} mm (bottom face closes Z={} mm; 0 internal void shells).",
            general(zmin), general(zmax), general(zmin)))
    } else {
        notes.push("Center and quarter-offset axial probes did not unanimously match a simple single-cavity or fully-solid profile.".to_string());
        ("indeterminate", if at_bottom && ring_open == 0 { "closed_by_face" } else if !at_bottom && ring_closed == 0 { "open" } else { "mixed_or_partial" },
            "Axis-aligned probes found mixed solid/open regions; slice with an explicit section plane to visually confirm the interior.".to_string())
    };
    if solids.ids.len() > 1 {
        notes.push(format!("Model contains {} separate solids; axial probes test the combined assembly footprint.", solids.ids.len()));
    }
    notes.push("Wall thickness and headroom values are measured along axis-aligned center probes of the saved B-rep (horizontal X/Y wall values are chord spans at horizontal_probe_z_mm and may exceed surface-normal thickness on curved domes); confirm local wall geometry with a cutaway section.".to_string());

    let mid_x = general(round(cx, 3));
    let mut out = json::obj(vec![
        ("provenance", "saved_brep_geometry".into()), ("method", "occt_brep_shell_topology_and_axial_ray_probes".into()),
        ("classification", classification.into()), ("summary", summary.into()), ("solid_count", solids.ids.len().into()),
        ("shell_count", shell_count.into()), ("internal_void_shell_count", void_count.into()), ("internal_voids", Json::Arr(voids)),
        ("underside_closure", closure.into()),
    ]);
    if let Some(direction) = opening { out.set("opening_direction", direction.into()); }
    out.set("measured_facts", measured);
    out.set("ring_probes", Json::Arr(ring));
    out.set("unverified_notes", json::arr(notes));
    out.set("next_inspection_steps", json::arr(vec![
        format!("agentcad render <file> --view iso,bottom,lower_iso --section x={} — render B-rep cutaway and underside PNG evidence", mid_x),
        format!("agentcad viewer configure --section x={} --camera lower_iso — slice the live canonical 3D viewer interactively", mid_x),
    ]));
    Ok(out)
}
