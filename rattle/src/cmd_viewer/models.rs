//! commands/view.py: GLB files for STEP and BREP inputs, the comparison images and the review data. `diff` uses them too.
use base::json::{self, Json};
use base::paths;
use compare::{Comparison, Recorder};
use geom_base::Shape;
use project::{Fault, Layout};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use viewer::canonical;
use viewer::{render, util};

/// A GLB to show, and the geometry behind it for a STEP or BREP input.
pub struct Model { pub glb: PathBuf, pub shape: Option<Shape> }

fn newer(glb: &Path, step: &Path) -> bool {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
    let filled = std::fs::metadata(glb).map(|m| m.len() > 0).unwrap_or(false);
    filled && matches!((time(glb), time(step)), (Some(a), Some(b)) if a >= b - 1e-3)
}

/// Writes the GLB, with the recorded parts naming its nodes when they cover the shape.
fn export(shape: Shape, glb: &Path, parts: Option<&[Json]>) -> Result<(), String> {
    let mut named = Vec::new();
    if let Some(parts) = parts {
        if let Some(mapped) = ::render::parts::saved_render_parts(shape.0, &Json::Arr(parts.to_vec()))? {
            for (i, (part, saved)) in mapped.iter().zip(parts).enumerate() {
                let name = ["id", "name"].iter().filter_map(|k| saved.get(k)).find(|v| v.truthy()).map(geom_base::py_str)
                    .unwrap_or_else(|| format!("part_{}", i));
                if let Some(s) = part.shape {
                    named.push(geom_export::Part { shape: Shape(s), name, color: saved.get("color").cloned() });
                }
            }
        }
    }
    geom_export::glb(shape, &paths::text(glb), geom_export::LINEAR_DEFLECTION, &named)
}

/// `_resolve_to_glb_and_shape`. The inner Err is the command's error message. `loaded` is the file's shape, when
/// the caller read it already.
pub fn resolve(layout: &Layout, file: &str, need_shape: bool, loaded: Option<Shape>) -> Result<Result<Model, String>, Fault> {
    let path = util::resolve(Path::new(file));
    if !path.exists() { return Ok(Err(format!("File '{}' not found", file))); }
    let suffix = util::suffix(&path).to_lowercase();
    if ![".glb", ".step", ".stp", ".brep"].iter().any(|s| *s == suffix.as_str()) {
        return Ok(Err(format!("Unsupported format '{}'. Use .glb, .step, or .brep", suffix)));
    }
    if suffix.as_str() == ".glb" { return Ok(Ok(Model { glb: path, shape: None })); }
    let load = || match loaded { Some(s) => Ok(s), None => geom_step::load(&paths::text(&path), None) };
    let recorded = canonical::resolve_recorded_version_assets(layout, &paths::text(&path));
    let own = recorded.as_ref().map(|r| path == util::resolve(&r.version_dir.join("output.step"))).unwrap_or(false);
    if own {
        if let Some(glb) = recorded.as_ref().and_then(|r| r.glb.clone()).filter(|g| newer(g, &path)) {
            if !need_shape { return Ok(Ok(Model { glb, shape: None })); }
            return Ok(load().map(|shape| Model { glb, shape: Some(shape) }));
        }
    }
    let shape = match load() { Ok(s) => s, Err(e) => return Ok(Err(e)) };
    let mut glb = render::derived_dir(layout, "view", &[path.clone()])?.join(format!("{}.glb", util::stem(&path)));
    if layout.configured() { glb = layout.artifact_path(&paths::text(&glb))?; }
    let parts = recorded.as_ref().filter(|r| own && !r.parts.is_empty()).map(|r| r.parts.as_slice());
    Ok(export(shape, &glb, parts).map(|_| Model { glb, shape: Some(shape) }))
}

/// Runs a phase whose failure ends the command.
fn observed<T>(recorder: &mut Recorder, name: &str, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let phase = recorder.start(name);
    let result = run();
    match &result {
        Ok(_) => recorder.finish(phase, "success", ""),
        Err(e) => recorder.finish(phase, "failed", &format!("RuntimeError: {}", e)),
    }
    result
}

pub struct Images { pub side: PathBuf, pub overlay: PathBuf, pub projection: Json }

/// `_render_diff_png` and `_render_diff_overlay_png`.
pub fn images(recorder: &mut Recorder, a: Shape, b: Shape, glb_a: &Path, glb_b: &Path, out_dir: &Path) -> Result<Images, String> {
    let (name_a, name_b) = render::diff_name_parts(glb_a, glb_b);
    let (label_a, label_b) = render::diff_display_labels(glb_a, glb_b);
    let side = out_dir.join(format!("diff_{}_{}.png", name_a, name_b));
    let overlay = out_dir.join(format!("diff_{}_{}_overlay.png", name_a, name_b));
    let views = observed(recorder, "comparison_rendering",
        || ::render::compose::render_diff_side_by_side(a.0, b.0, &label_a, &label_b, &side, 512, 512, &[], &[], None))?;
    let projection = observed(recorder, "projection_comparison",
        || ::render::compose::render_diff_overlay(a.0, b.0, &label_a, &label_b, &overlay, 1024, 1024, &[], &[], Some(&views)))?;
    Ok(Images { side, overlay, projection })
}

/// The difference artifacts of an available comparison: (GLB, PNG). It ends the export phase either way.
pub fn volume_files(recorder: &mut Recorder, comparison: Option<&Comparison>, glb_a: &Path, glb_b: &Path, out_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let comparison = match comparison {
        Some(c) if c.available() => c,
        _ => {
            recorder.skip("difference_artifact_export", "3D comparison produced no exportable geometry.");
            return None;
        }
    };
    let (name_a, name_b) = render::diff_name_parts(glb_a, glb_b);
    let base = out_dir.join(format!("diff_{}_{}_volume", name_a, name_b));
    // `Path.with_suffix` replaces what follows the last dot of the whole name.
    let (glb, png) = (base.with_extension("glb"), base.with_extension("png"));
    let phase = recorder.start("difference_artifact_export");
    // The numbers stay authoritative when the files can't be written.
    match compare::write_artifacts(comparison, &glb, &png) {
        Ok(true) => { recorder.finish(phase, "success", ""); Some((glb, png)) }
        _ => { recorder.finish(phase, "unavailable", "3D difference artifacts were not available."); None }
    }
}

fn review_error(message: String) -> String {
    format!("{} Review mode requires a STEP/STP source model (or BREP) so agentcad can measure B-rep geometry.", message)
}

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }

/// `_load_spec_json`
fn spec_of(spec_file: &str) -> Result<Json, String> {
    let raw = match std::fs::read_to_string(spec_file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("Spec file '{}' not found", spec_file)),
        Err(e) => return Err(format!("Spec file '{}' could not be read: {}", spec_file, e)),
    };
    let data = json::parse(&raw).map_err(|why| {
        let message = why.rfind(": line ").map(|at| why[..at].to_string()).unwrap_or(why.clone());
        format!("Spec file '{}' is not valid JSON: {}", spec_file, message)
    })?;
    let errors = cmd_check_spec::validate_spec(&data);
    if !errors.is_empty() { return Err(format!("Spec file does not match check-spec schema: {}", errors.join("; "))); }
    Ok(data)
}

/// `_build_review_payload`, for a command that asked for review data.
pub fn review(file: &str, include_measure: bool, spec_file: Option<&str>, include_validation: bool) -> Result<Option<Json>, String> {
    if !include_measure && spec_file.is_none() && !include_validation { return Ok(None); }
    let path = util::resolve(Path::new(file));
    let shown = paths::text(&path);
    if !path.exists() { return Err(format!("File '{}' not found", file)); }
    if ![".step", ".stp", ".brep"].iter().any(|s| *s == util::suffix(&path).to_lowercase().as_str()) {
        return Err(review_error(format!("Unsupported review input '{}'.", util::suffix(&path))));
    }
    let detection = geom_step::detect::detect(&shown);
    if detection.get("category").and_then(|c| c.str()) != Some("tier0_brep") {
        return Err(review_error(format!("Could not measure '{}' for viewer review.", file)));
    }
    let spec = match spec_file { Some(s) => Some(spec_of(s)?), None => None };
    let mut options = cmd_measure::Options::new();
    if let Some(spec) = &spec {
        let features: &[Json] = spec.get("features").map(|f| f.items()).unwrap_or(&[]);
        let kind = |f: &Json| f.get("type").and_then(|t| t.str()).unwrap_or("").to_string();
        options.precise_cylinders = features.iter().any(|f| kind(f).as_str() == "positioned_cylinders");
        options.probe_boxes = features.iter().filter(|f| matches!(kind(f).as_str(), "keepout" | "material")).map(|f| field(f, "box_mm")).collect();
    }
    let unmeasured = |why: String| format!("Could not measure '{}' for viewer review: {}", file, why);
    let mut measurement = cmd_measure::payload(&shown, &detection, &options).map_err(unmeasured)?;
    let mut check = spec.as_ref().map(|s| cmd_check_spec::check_measurement(&mut measurement, s));
    let mut review = json::obj(vec![("measure", measurement.clone())]);
    if include_validation {
        let report = field(&measurement, "validation");
        let shape = geom_step::load(&shown, None)?;
        let markers = geom_validation::guidance::validation_markers(shape, &report)?;
        review.set("validation", report);
        review.set("validation_markers", Json::Arr(markers));
    }
    if let (Some(check), Some(spec_file)) = (check.as_mut(), spec_file) {
        let metrics = field(&measurement, "metrics");
        let spec_path = paths::text(&util::resolve(Path::new(spec_file)));
        let passed = check.get("passed").map(|p| p.truthy()).unwrap_or(false);
        let next = if passed {
            vec!["record this check-spec result with the completed model".to_string(), format!("agentcad measure {}", shown)]
        } else {
            vec!["revise the CAD so each missing or failed feature matches the spec".to_string(), format!("agentcad check-spec {} {}", shown, spec_path)]
        };
        check.update(json::obj(vec![
            ("command", "check-spec".into()), ("status", "success".into()), ("file", shown.as_str().into()), ("spec_file", spec_path.into()),
            ("validity", cmd_measure::validity_from_metrics(&metrics, None)), ("metrics", metrics), ("next_actions", json::arr(next)),
        ]));
        review.set("check_spec", check.clone());
    }
    Ok(Some(review))
}
