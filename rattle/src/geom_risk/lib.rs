//! edit_risk.py and geometry_notes.py.
use base::json::{self, Json};

pub const NO_SOLID_BODY_NOTE: &str = "No solid body was detected. volume, surface_area, and center_of_mass are not physical quantities for surface, shell, or wire geometry (reliable: false), and zero-thickness dimensions are expected. Solid-body operations such as fillet, chamfer, and boolean edits do not apply to this input; rebuild a solid from usable profiles or faces, for example by extruding or lofting sections, before editing.";

/// `classify_edit_risk`: `edit_risk`, `risk_reasons` and `recommended_workflow`, or None for a low risk.
pub fn classify(face_count: i64, edge_count: i64, is_valid: bool, free_edge_count: i64, validity_errors: &[String]) -> Option<Json> {
    let invalid = !is_valid;
    let large = face_count >= 1000 || edge_count >= 2000;
    let many_free = free_edge_count >= 100;
    let severe: Vec<&String> = validity_errors.iter().filter(|e| ["BRepCheck_SelfIntersectingWire", "BRepCheck_UnorientableShape", "BRepCheck_BadOrientation",
        "BRepCheck_BadOrientationOfSubshape", "BRepCheck_InvalidCurveOnSurface"].contains(&e.as_str())).collect();
    let mut reasons: Vec<String> = Vec::new();
    if invalid {
        if !severe.is_empty() { for e in &severe { reasons.push(format!("invalid topology: {}", e)); } }
        else if !validity_errors.is_empty() { reasons.push(format!("invalid topology: {}", validity_errors.join(", "))); }
        else { reasons.push("invalid topology".to_string()); }
    }
    if large { reasons.push(format!("large topology: {} faces / {} edges", face_count, edge_count)); }
    if many_free { reasons.push(format!("many free edges: {}", free_edge_count)); }
    if reasons.is_empty() { return None; }
    let high = invalid && (large || many_free || !severe.is_empty());
    let mut steps: Vec<&str> = Vec::new();
    if high {
        steps.push("Do not start with load_step() + boolean/fillet edits \u{2014} on invalid, high-complexity topology these commonly fail or time out. Treat in-place editing as a last resort, not the first path.");
        steps.push("Prefer additive/proxy strategies: rebuild only the geometry you need parametrically, or export the raw compound and add to it, rather than mutating the imported solid.");
        if large { steps.push("Skip whole-part `inspect --ids` and `measure --features` \u{2014} the per-feature payload is huge here. Use targeted `measure` queries for the specific dimension you need."); }
        if invalid { steps.push("Read validation.guidance and inspect the reported entities before editing in place. validation.repairs contains unverified options, not diagnosed fixes. Re-run `inspect` to confirm is_valid before any boolean op."); }
    } else if invalid && !large {
        steps.push("Topology is invalid but small \u{2014} read validation.guidance for next checks. validation.repairs contains unverified options; confirm the cause and each precondition before changing geometry. Then re-run `inspect` to confirm is_valid before boolean edits.");
        steps.push("Once deliverable geometry is restored, make the intended edits and re-run `inspect` after each step to catch regressions early.");
    } else {
        steps.push("Topology is valid but heavy \u{2014} edits work, but each boolean/fillet op is slow. Avoid whole-part `inspect --ids` / `measure --features` (large payloads); use targeted queries.");
        if many_free { steps.push("Many free edges suggest open shells \u{2014} confirm the feature you edit belongs to a closed solid before relying on boolean ops."); }
    }
    Some(json::obj(vec![("edit_risk", if high { "high" } else { "medium" }.into()), ("risk_reasons", json::arr(reasons)), ("recommended_workflow", json::arr(steps))]))
}
