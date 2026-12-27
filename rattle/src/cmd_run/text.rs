//! The fixed texts of commands/run.py.

pub const OUTPUT_DEPRECATION: &str = "--output is deprecated because it names a version, not a destination; use --label LABEL instead. The generated STEP path is returned in outputs.step.";
pub const NO_FORMATS: &str = "No export formats specified. Supported: stl, glb, obj";
pub const PORT_TO_BUILD123D: &str = "Without the extra, port the script to build123d: `agentcad docs runtimes` shows the same shape written both ways.";

/// `_PHASE_ARTIFACTS`
pub fn phase_artifact(phase: &str) -> Option<&'static str> {
    Some(match phase {
        "geometry_manifest" => "geometry_manifest",
        "export_mesh" => "mesh_exports",
        "render_views" => "renders",
        "region_maps" => "regions",
        "preview" => "preview",
        "parts_preview" => "parts_preview",
        "export_viewer_glb" => "viewer_glb",
        "source_loading" | "comparison_rendering" | "projection_comparison" | "exact_3d_comparison" | "approximate_3d_comparison"
            | "difference_artifact_export" | "diff" => "diff",
        "viewer_generation" | "viewer" => "viewer",
        _ => return None,
    })
}

/// `_timeout_suggestion`
pub fn timeout_suggestion(phase: &str, completed: &[String]) -> String {
    let fixed = match phase {
        "validation" => "Static validation or runtime detection timed out; check for very large source files or slow imports during runtime selection.",
        "script_exec" => "The script timed out before producing exportable geometry; simplify the algorithm, avoid expensive search loops, or avoid slow STEP import inside the script.",
        "metrics" => "The script executed but geometry metrics timed out; inspect whether the resulting shape is extremely complex or invalid.",
        "export_step" => "The script executed but STEP export timed out; avoid wrapping a large or invalid imported STEP as a high-level part, or export a simpler compound/assembly.",
        "export_mesh" => "Mesh export timed out; try skipping optional mesh exports or reducing geometry complexity.",
        "geometry_manifest" => "The STEP and script are already saved, but typed-ID inventory timed out. Use inspect --ids for legacy topology or import the saved STEP as a new baseline.",
        "render_views" => "Requested view rendering timed out; rerun without --render while iterating on geometry.",
        "region_maps" => "Region map rendering timed out; show fewer regions per show_regions() call or split the sketch into several maps.",
        "preview" => "Preview rendering timed out; rerun with --no-preview if metrics and STEP output are enough for this iteration.",
        "parts_preview" => "Per-part preview rendering timed out; rerun with --no-preview or reduce the number/complexity of shown parts.",
        "export_viewer_glb" => "Viewer GLB export timed out; inspect shape validity and consider simplifying the model before generating viewer assets.",
        "source_loading" => "Loading the prior comparison source timed out; the current STEP is already saved and can be compared explicitly later.",
        "comparison_rendering" => "Comparison rendering timed out; the current STEP is already saved.",
        "projection_comparison" => "The 2D projection comparison timed out; the current STEP is already saved.",
        "exact_3d_comparison" => "Exact 3D comparison timed out; the current STEP is already saved.",
        "approximate_3d_comparison" => "Approximate 3D comparison timed out; the current STEP is already saved.",
        "difference_artifact_export" => "Difference artifact export timed out; numeric results produced earlier remain available.",
        "viewer_generation" | "viewer" => "The geometry exported, but viewer generation timed out; use the STEP and metrics artifacts directly for this iteration.",
        "diff" => "Diff work timed out; continue from the saved STEP and compare it explicitly later.",
        _ => "",
    };
    if !fixed.is_empty() { return fixed.to_string(); }
    match completed.last() {
        Some(last) => format!("Timeout happened after {}; inspect the next artifact phase or rerun with optional previews/renders disabled.", last),
        None => "Timeout phase is unknown; rerun with --no-preview and fewer optional exports.".to_string(),
    }
}
