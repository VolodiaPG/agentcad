//! solid_compare.py, comparison_phases.py and the two comparison workers.
mod exact;
mod voxels;
mod worker;

use base::json::{self, Json};
use geom_base::Shape;
use std::path::Path;

/// `COMPARISON_PHASES`
pub const PHASES: [&str; 7] = ["source_loading", "comparison_rendering", "projection_comparison", "exact_3d_comparison",
    "approximate_3d_comparison", "difference_artifact_export", "viewer_generation"];

/// What a `Recorder` tells its owner, who may persist the entries at each event. `Finished` carries the phase's name
/// and all the entries, not only that phase's: `entries.get(name)` is the phase's own.
pub enum Event<'a> { Started(&'a str), Finished(&'a str, &'a Json) }

/// A phase that is being timed.
pub struct Phase { name: String, previous: Json, started: std::time::Instant }

/// `ComparisonPhaseRecorder`: status and elapsed time of each phase, in `entries`.
pub struct Recorder<'a> { pub entries: Json, notify: Box<dyn FnMut(Event) + 'a> }

impl<'a> Recorder<'a> {
    pub fn new() -> Recorder<'a> { Recorder::over(Json::Obj(Vec::new()), Box::new(|_| {})) }
    /// Takes over `entries`, such as those of a `meta.json`, and adds the missing phases as pending.
    pub fn over(mut entries: Json, notify: Box<dyn FnMut(Event) + 'a>) -> Recorder<'a> {
        for name in PHASES { if entries.get(name).is_none() { entries.set(name, pending()); } }
        Recorder { entries, notify }
    }

    fn entry(&self, name: &str) -> Json { self.entries.get(name).cloned().unwrap_or(Json::Null) }
    fn status(&self, name: &str) -> String { self.entry(name).get("status").and_then(|s| s.str()).unwrap_or("").to_string() }

    pub fn start(&mut self, name: &str) -> Phase {
        let previous = self.entry(name);
        self.entries.set(name, pending());
        (self.notify)(Event::Started(name));
        Phase { name: name.to_string(), previous, started: std::time::Instant::now() }
    }

    /// `message` is left out when empty.
    pub fn finish(&mut self, phase: Phase, status: &str, message: &str) {
        let mut duration = (phase.started.elapsed().as_secs_f64() * 1000.0).round_ties_even() as i64;
        if phase.previous.get("status").and_then(|s| s.str()) == Some("success") {
            duration += phase.previous.get("duration_ms").and_then(|d| d.int()).unwrap_or(0);
        }
        let mut entry = json::obj(vec![("status", status.into()), ("duration_ms", Json::Int(duration))]);
        if !message.is_empty() { entry.set("message", message.into()); }
        self.entries.set(&phase.name, entry);
        (self.notify)(Event::Finished(&phase.name, &self.entries));
    }

    pub fn skip(&mut self, name: &str, message: &str) {
        self.entries.set(name, json::obj(vec![("status", "skipped".into()), ("message", message.into())]));
        (self.notify)(Event::Finished(name, &self.entries));
    }

    pub fn finalize_pending(&mut self, message: &str) {
        for name in PHASES { if self.status(name) == "pending" { self.skip(name, message); } }
    }
}

fn pending() -> Json { json::obj(vec![("status", "pending".into())]) }

/// `SolidComparison`
pub struct Comparison { pub data: Json, pub shared: Option<Shape>, pub reference_only: Option<Shape>, pub candidate_only: Option<Shape> }

impl Comparison {
    pub fn available(&self) -> bool { self.data.get("status").and_then(|s| s.str()) == Some("success") }
}

fn phased(recorder: &mut Option<&mut Recorder>, name: &str, run: impl FnOnce() -> Comparison) -> Comparison {
    let phase = recorder.as_mut().map(|r| r.start(name));
    let found = run();
    if let (Some(r), Some(phase)) = (recorder.as_mut(), phase) {
        let status = found.data.get("status").and_then(|s| s.str()).unwrap_or("success").to_string();
        let message = found.data.get("reason").and_then(|r| r.get("message")).and_then(|m| m.str()).unwrap_or("").to_string();
        r.finish(phase, &status, &message);
    }
    found
}

/// `compare_solid_volumes_with_fallback`
pub fn compare_with_fallback(reference: Shape, candidate: Shape, mut recorder: Option<&mut Recorder>) -> Comparison {
    let mut exact = phased(&mut recorder, "exact_3d_comparison", || worker::exact(reference, candidate));
    if exact.available() {
        if let Some(r) = recorder { r.skip("approximate_3d_comparison", "Exact 3D comparison succeeded; approximation was not needed."); }
        return exact;
    }
    let mut approximate = phased(&mut recorder, "approximate_3d_comparison", || worker::approximate(reference, candidate));
    if approximate.available() {
        approximate.data.set("exact_attempt", exact.data);
        return approximate;
    }
    exact.data.set("approximate_attempt", approximate.data);
    exact
}

const COLORS: [&str; 3] = ["#d2d6dc", "#0072b2", "#e69f00"];

/// `colored_parts`: the id, color and shape of each region that holds volume.
fn colored(comparison: &Comparison) -> Vec<(String, &'static str, Shape)> {
    if !comparison.available() { return Vec::new(); }
    let prefix = if comparison.data.get("accuracy").and_then(|a| a.str()) == Some("approximate") { "approximate_" } else { "" };
    let regions = [("shared", comparison.shared), ("reference_only", comparison.reference_only), ("candidate_only", comparison.candidate_only)];
    let mut parts = Vec::new();
    for ((key, shape), color) in regions.into_iter().zip(COLORS) {
        let volume = comparison.data.get("volumes").and_then(|v| v.get(key)).and_then(|v| v.num()).unwrap_or(0.0);
        if let Some(shape) = shape { if volume > 0.0 { parts.push((format!("{}{}_volume", prefix, key), color, shape)); } }
    }
    parts
}

/// `write_solid_comparison_artifacts`: Ok(false) for a comparison with nothing to show.
pub fn write_artifacts(comparison: &Comparison, glb: &Path, png: &Path) -> Result<bool, String> {
    let parts = colored(comparison);
    if parts.is_empty() { return Ok(false); }
    let shapes: Vec<Json> = parts.iter().map(|p| Json::Int(p.2.0)).collect();
    let compound = geom_base::int(&kernel::call("compare_compound", &json::obj(vec![("shapes", Json::Arr(shapes))]))?, "shape");
    let exported: Vec<geom_export::Part> = parts.iter()
        .map(|(id, color, shape)| geom_export::Part { shape: *shape, name: id.clone(), color: Some(Json::from(*color)) }).collect();
    geom_export::glb(Shape(compound), &base::paths::text(glb), geom_export::LINEAR_DEFLECTION, &exported)?;
    let shown: Vec<render::Part> = parts.iter()
        .map(|(_, color, shape)| render::Part { shape: Some(shape.0), color: Json::from(*color), material: Some("matte".to_string()) }).collect();
    render::compose::render_solid_comparison(compound, &shown, png, 512, &comparison.data)?;
    Ok(true)
}

/// What the automatic comparison of `run` and `import` works on.
pub struct Automatic<'a> {
    /// None when the prior version's STEP couldn't be loaded.
    pub previous: Option<Shape>,
    pub current: Shape,
    pub previous_parts: &'a [render::Part],
    pub current_parts: &'a [render::Part],
    pub previous_label: &'a str,
    pub label: &'a str,
    pub version_dir: &'a Path,
    pub dir_name: &'a str,
    /// The warnings of `import` add "core STEP remains successful".
    pub imported: bool,
}

/// `Heartbeat` is a progress line of `run`; `Warning` belongs to the response's warnings.
pub enum Note<'a> { Heartbeat(&'a str), Warning(String) }

/// The comparison with the prior version, after its source was loaded: the images, the volumes and their files.
/// It ends every pending phase. The result is `meta["diff"]`, and Null without a prior shape.
pub fn automatic(input: &Automatic, recorder: &mut Recorder, note: &mut dyn FnMut(Note)) -> Json {
    let mut diff = Json::Null;
    if let Some(previous) = input.previous {
        diff = json::obj(vec![("against", input.previous_label.into())]);
        compare_with_prior(input, previous, recorder, note, &mut diff);
    }
    recorder.finalize_pending("Skipped because an earlier comparison phase was unavailable.");
    diff
}

fn compare_with_prior(input: &Automatic, previous: Shape, recorder: &mut Recorder, note: &mut dyn FnMut(Note), diff: &mut Json) {
    use render::compose;
    let core = if input.imported { "; core STEP remains successful" } else { "" };
    let warning = |what: &str, why: &str| Note::Warning(format!("{}{}: RuntimeError: {}", what, core, why));
    let named = |file: &str| Json::from(format!("{}/{}", input.dir_name, file));
    let (a, b) = (previous.0, input.current.0);
    let mut views = None;
    let mut made = false;

    note(Note::Heartbeat("rendering side-by-side comparison\u{2026}"));
    let phase = recorder.start("comparison_rendering");
    let drawn = compose::render_comparison_source_views(a, b, 512, input.previous_parts, input.current_parts).and_then(|source| {
        made = true;
        compose::render_diff_side_by_side(a, b, input.previous_label, input.label, &input.version_dir.join("diff_side.png"), 512, 512,
            input.previous_parts, input.current_parts, Some(source))
    });
    match drawn {
        Ok(source) => { views = Some(source); recorder.finish(phase, "success", ""); diff.set("side_by_side", named("diff_side.png")); }
        Err(why) => {
            recorder.finish(phase, "failed", &format!("RuntimeError: {}", why));
            note(warning("Could not render the side-by-side comparison", &why));
        }
    }

    note(Note::Heartbeat("computing 2D projection comparison\u{2026}"));
    if !made {
        note(warning("Could not compute the 2D projection comparison", "Comparison source views were unavailable."));
    } else {
        let phase = recorder.start("projection_comparison");
        match compose::render_diff_overlay(a, b, input.previous_label, input.label, &input.version_dir.join("diff_overlay.png"), 1024, 1024,
            input.previous_parts, input.current_parts, views.as_ref()) {
            Ok(found) => {
                recorder.finish(phase, "success", "");
                diff.set("overlay", named("diff_overlay.png"));
                diff.set("projection_comparison", found);
            }
            Err(why) => {
                recorder.finish(phase, "failed", &format!("RuntimeError: {}", why));
                note(warning("Could not compute the 2D projection comparison", &why));
            }
        }
    }

    note(Note::Heartbeat("computing exact 3D comparison\u{2026}"));
    let found = compare_with_fallback(previous, input.current, Some(&mut *recorder));
    diff.set("comparison_3d", found.data.clone());
    if !found.available() {
        recorder.skip("difference_artifact_export", "Exact 3D comparison produced no exportable geometry.");
        return;
    }
    note(Note::Heartbeat("exporting 3D difference artifacts\u{2026}"));
    let phase = recorder.start("difference_artifact_export");
    match write_artifacts(&found, &input.version_dir.join("diff_volume.glb"), &input.version_dir.join("diff_volume.png")) {
        Ok(true) => {
            recorder.finish(phase, "success", "");
            diff.set("volume_glb", named("diff_volume.glb"));
            diff.set("volume_png", named("diff_volume.png"));
        }
        Ok(false) => recorder.finish(phase, "unavailable", "3D difference artifacts were not available."),
        Err(why) => {
            recorder.finish(phase, "failed", &format!("RuntimeError: {}", why));
            note(warning("Could not write 3D volume comparison artifacts", &why));
        }
    }
}

/// `useful_diff`: whether `automatic` produced anything to keep.
pub fn useful(diff: &Json) -> bool {
    ["side_by_side", "overlay", "projection_comparison", "comparison_3d"].iter().any(|key| diff.get(key).is_some())
}
