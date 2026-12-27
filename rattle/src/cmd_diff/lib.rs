//! `agentcad diff` (commands/diff.py).
use base::json::{self, Json};
use base::{paths, pyfmt, shlex};
use cli::Args;
use cmd_viewer::models;
use compare::{Comparison, Recorder};
use geom_base::Shape;
use project::{Ctx, Outcome, Stop};
use std::path::{Path, PathBuf};
use viewer::canonical::{self, Context};
use viewer::live::{self, Home};
use viewer::{proc, render, util};

fn refuse(ctx: &mut Ctx, message: String) -> Stop {
    ctx.fail(json::obj(vec![("command", "diff".into()), ("status", "error".into()), ("message", message.into())]))
}

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }

/// Python's `==` on values that came from JSON: 1 equals 1.0 and True.
fn equal(a: &Json, b: &Json) -> bool {
    let number = |v: &Json| v.num().or_else(|| v.bool().map(|b| if b { 1.0 } else { 0.0 }));
    match (a, b) {
        (Json::Int(x), Json::Int(y)) => x == y,
        (Json::Str(x), Json::Str(y)) => x == y,
        (Json::Null, Json::Null) => true,
        (Json::Arr(x), Json::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y)),
        (Json::Obj(x), Json::Obj(y)) => x.len() == y.len() && x.iter().all(|(k, v)| b.get(k).map(|w| equal(v, w)).unwrap_or(false)),
        _ => matches!((number(a), number(b)), (Some(x), Some(y)) if x == y),
    }
}

/// `_scalar_diff`
fn changed(old: &Json, new: &Json) -> Json {
    if equal(old, new) { Json::Null } else { json::obj(vec![("from", old.clone()), ("to", new.clone())]) }
}

fn sorted(keys: Vec<String>) -> Vec<String> { let mut keys = keys; keys.sort(); keys.dedup(); keys }

fn keys_of(row: &Json) -> Vec<String> { row.entries().iter().map(|(k, _)| k.clone()).collect() }

/// `_compute_set_diff`
fn set_diff(old: &[String], new: &[String]) -> Json {
    let (old, new) = (sorted(old.to_vec()), sorted(new.to_vec()));
    let only = |a: &[String], b: &[String], within: bool| -> Vec<String> { a.iter().filter(|k| b.contains(k) == within).cloned().collect() };
    json::obj(vec![("added", json::arr(only(&new, &old, false))), ("removed", json::arr(only(&old, &new, false))),
        ("unchanged", json::arr(only(&old, &new, true)))])
}

/// The change of each key of two objects, in the order of the sorted keys.
fn each_change(a: &Json, b: &Json) -> Vec<(String, Json)> {
    let mut keys = keys_of(a);
    keys.extend(keys_of(b));
    sorted(keys).into_iter().map(|k| { let change = changed(&field(a, &k), &field(b, &k)); (k, change) }).collect()
}

/// `_resolve_version`
fn version<'a>(manifest: &'a Json, reference: &str) -> Option<&'a Json> {
    let versions = manifest.get("versions").map(|v| v.items()).unwrap_or(&[]);
    if let Ok(number) = reference.trim().parse::<i64>() {
        if let Some(found) = versions.iter().find(|v| v.get("version").and_then(|n| n.int()) == Some(number)) { return Some(found); }
    }
    versions.iter().find(|v| v.get("label").and_then(|l| l.str()) == Some(reference))
}

/// `_part_keys` and `dict(zip(...))`
fn keyed(parts: &[Json]) -> Vec<(String, Json)> {
    let name = |p: &Json| p.get("name").filter(|n| !n.is_null()).map(geom_base::py_str);
    let mut out: Vec<(String, Json)> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let id = part.get("id").filter(|v| !v.is_null()).map(geom_base::py_str);
        let key = match &id {
            Some(id) if part.get("id_source").is_some() => id.clone(),
            _ => match name(part) {
                Some(n) if parts.iter().filter(|p| name(p).as_ref() == Some(&n)).count() == 1 => n,
                _ => id.map(|id| format!("part_{}", id)).unwrap_or_else(|| i.to_string()),
            },
        };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = part.clone(),
            None => out.push((key, part.clone())),
        }
    }
    out
}

fn part_changes(old: &[Json], new: &[Json]) -> Option<Json> {
    let (a, b) = (keyed(old), keyed(new));
    if a.is_empty() && b.is_empty() { return None; }
    let names = |rows: &[(String, Json)]| -> Vec<String> { rows.iter().map(|r| r.0.clone()).collect() };
    let ids = set_diff(&names(&a), &names(&b));
    // `names` is the same as `ids`, for older callers.
    let mut out = json::obj(vec![("ids", ids.clone()), ("names", ids)]);
    for key in sorted(names(&a)) {
        let (before, after) = match (a.iter().find(|r| r.0 == key), b.iter().find(|r| r.0 == key)) {
            (Some(x), Some(y)) => (&x.1, &y.1),
            _ => continue,
        };
        let mut row = json::obj(vec![("name", changed(&field(before, "name"), &field(after, "name"))),
            ("color", changed(&field(before, "color"), &field(after, "color")))]);
        for (metric, change) in each_change(&field(before, "metrics"), &field(after, "metrics")) { row.set(&metric, change); }
        out.set(&key, row);
    }
    Some(out)
}

/// `_add_exact_recovery_suggestion`
fn suggest(data: &mut Json, a: &str, b: &str) {
    let command = format!("agentcad diff {} {}", shlex::quote(a), shlex::quote(b));
    let later = |row: &Json| pyfmt::general(f64::max(60.0, row.get("timeout_s").and_then(|t| t.num()).unwrap_or(0.0) * 2.0));
    let exact = if data.get("exact_attempt").is_some() { data.get_mut("exact_attempt") } else { Some(&mut *data) };
    if let Some(exact) = exact {
        let status = exact.get("status").and_then(|s| s.str()).unwrap_or("").to_string();
        if status.as_str() == "timeout" {
            let text = format!("Retry this saved-model comparison with `AGENTCAD_DIFF_TIMEOUT_S={} {}`; do not rerun the CAD build or import.", later(exact), command);
            exact.set("suggestion", text.into());
        } else if status.as_str() == "unavailable" && exact.get("kernel").map(|k| !k.is_null()).unwrap_or(false) {
            exact.set("suggestion", format!("Review comparison_3d.kernel, then run `{} --visual` to retain the independent projection comparison; an unavailable exact result does not mean the CAD build failed.", command).into());
        }
    }
    if let Some(approximate) = data.get_mut("approximate_attempt") {
        if approximate.get("status").and_then(|s| s.str()) == Some("timeout") {
            let text = format!("Retry this saved-model comparison with `AGENTCAD_APPROX_DIFF_TIMEOUT_S={} {}`; do not rerun the CAD build or import.", later(approximate), command);
            approximate.set("suggestion", text.into());
        }
    }
}

/// `os.path.expanduser` and `Path`'s own cleaning.
fn pathlike(reference: &str) -> PathBuf {
    let mut text = reference.to_string();
    if reference == "~" || reference.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") { text = format!("{}{}", home, &reference[1..]); }
    }
    PathBuf::from(util::pure(&text))
}

fn looks_like_file(reference: &str) -> bool {
    let suffix = util::suffix(&pathlike(reference)).to_lowercase();
    matches!(suffix.as_str(), ".step" | ".stp" | ".brep") || reference.contains('/') || reference.contains('\\')
}

/// `_relative_to_cwd`
fn shown(ctx: &Ctx, path: &Path) -> String {
    if ctx.layout.configured() { return paths::text(&paths::resolve(path)); }
    paths::relative_to(path, &paths::cwd()).unwrap_or_else(|| paths::text(path))
}

/// `_file_display_labels`
fn file_labels(a: &Path, b: &Path) -> (String, String) {
    let (name_a, name_b) = (util::file_name(a), util::file_name(b));
    if name_a != name_b { return (name_a, name_b); }
    let above = |p: &Path, name: &str| format!("{}/{}", p.parent().map(util::file_name).unwrap_or_default(), name);
    (above(a, &name_a), above(b, &name_b))
}

struct Compared { comparison: Option<Comparison> }

fn load(path: &Path) -> Result<(Shape, Json), String> {
    let shape = geom_step::load(&paths::text(path), None)?;
    let metrics = geom_metrics::compute(shape, true)?;
    Ok((shape, metrics))
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let ref1 = args.str("ref1").unwrap_or("").to_string();
    let ref2 = args.str("ref2").unwrap_or("").to_string();
    let visual = args.flag("visual");
    let overlay = args.flag("overlay");
    if args.flag("experimental_changes") { return Err(Stop::Defer); }
    if ctx.layout.configured() && (visual || ctx.layout.manifest_path().exists()) { ctx.layout.read_manifest(false)?; }

    let is_file = |r: &str| Some(pathlike(r)).filter(|p| p.is_file());
    let (file_a, file_b) = (is_file(&ref1), is_file(&ref2));
    let files = file_a.is_some() || file_b.is_some() || looks_like_file(&ref1) || looks_like_file(&ref2);
    // A new project's manifest and agent guide are written by `init`, which is not this program's to do.
    if visual && files && file_a.is_some() && file_b.is_some() && !ctx.layout.manifest_path().exists() && !ctx.layout.configured() {
        return Err(Stop::Defer);
    }
    if visual {
        ctx.layout.preflight()?;
        canonical::validate_project_for_view(&ctx.layout)?;
    }
    if files {
        let (file_a, file_b) = match (file_a, file_b) {
            (Some(a), Some(b)) => (a, b),
            (None, _) => return Err(refuse(ctx, format!("File '{}' not found.", ref1))),
            (_, None) => return Err(refuse(ctx, format!("File '{}' not found.", ref2))),
        };
        return compare_files(ctx, &ref1, &ref2, &file_a, &file_b, visual, overlay);
    }
    compare_versions(ctx, &ref1, &ref2, visual, overlay)
}

fn compare_files(ctx: &mut Ctx, ref1: &str, ref2: &str, file_a: &Path, file_b: &Path, visual: bool, overlay: bool) -> Outcome {
    let mut recorder = Recorder::new();
    let loading = recorder.start("source_loading");
    let loaded = load(file_a).and_then(|a| Ok((a, load(file_b)?)));
    let ((shape_a, metrics_a), (shape_b, metrics_b)) = match loaded {
        Ok(found) => found,
        Err(e) => return Err(refuse(ctx, e)),
    };
    recorder.finish(loading, "success", "");

    let mut found = compare::compare_with_fallback(shape_a, shape_b, Some(&mut recorder));
    suggest(&mut found.data, ref1, ref2);
    let (label_a, label_b) = file_labels(file_a, file_b);
    let changes: Vec<(String, Json)> = each_change(&metrics_a, &metrics_b);
    let mut response = json::obj(vec![
        ("command", "diff".into()), ("status", "success".into()),
        ("v1", json::obj(vec![("file", shown(ctx, file_a).into()), ("label", label_a.into())])),
        ("v2", json::obj(vec![("file", shown(ctx, file_b).into()), ("label", label_b.into())])),
        ("changes", json::obj(vec![("metrics", Json::Obj(changes))])),
        ("comparison_phases", Json::Null),
        ("comparison_3d", found.data.clone()),
    ]);
    if visual {
        let compared = Compared { comparison: Some(found) };
        add_visual(ctx, &mut response, (file_a, shape_a), (file_b, shape_b), overlay, compared, &mut recorder)?;
    } else {
        recorder.finalize_pending("Visual comparison not requested.");
    }
    response.set("comparison_phases", recorder.entries.clone());
    ctx.emit(response);
    Ok(())
}

/// `_find_step_path`
fn step_of(ctx: &Ctx, entry: &Json, meta: &Json) -> Result<Option<PathBuf>, Stop> {
    if let Some(step) = meta.get("outputs").and_then(|o| o.get("step")).and_then(|s| s.str()).filter(|s| !s.is_empty()) {
        let path = ctx.layout.artifact_path(step)?;
        if path.exists() { return Ok(Some(path)); }
    }
    let fallback = ctx.layout.version_dir(entry)?.join("output.step");
    Ok(Some(fallback).filter(|p| p.exists()))
}

fn compare_versions(ctx: &mut Ctx, ref1: &str, ref2: &str, visual: bool, overlay: bool) -> Outcome {
    let manifest = ctx.manifest()?;
    let mut entries = Vec::new();
    for reference in [ref1, ref2] {
        match version(&manifest, reference) {
            Some(entry) => entries.push(entry.clone()),
            None => return Err(refuse(ctx, format!("Version '{}' not found", reference))),
        }
    }
    let mut recorder = Recorder::new();
    let loading = recorder.start("source_loading");
    let mut metas = Vec::new();
    for entry in &entries {
        let path = ctx.layout.version_dir(entry)?.join("meta.json");
        match project::read_json(&path) {
            Ok(meta) => metas.push(meta),
            Err(e) => return Err(refuse(ctx, format!("Cannot read version metadata: {}", e))),
        }
    }
    recorder.finish(loading, "success", "");
    let (meta1, meta2) = (metas[0].clone(), metas[1].clone());

    let of = |meta: &Json, key: &str| meta.get(key).cloned().unwrap_or_else(|| json::obj(vec![]));
    let mut changes = json::obj(vec![
        ("label", changed(&field(&meta1, "label"), &field(&meta2, "label"))),
        ("status", changed(&field(&meta1, "status"), &field(&meta2, "status"))),
        ("outputs", set_diff(&keys_of(&of(&meta1, "outputs")), &keys_of(&of(&meta2, "outputs")))),
        ("renders", set_diff(&keys_of(&of(&meta1, "renders")), &keys_of(&of(&meta2, "renders")))),
    ]);
    for key in ["metrics", "params"] {
        let (a, b) = (of(&meta1, key), of(&meta2, key));
        if a.truthy() || b.truthy() { changes.set(key, Json::Obj(each_change(&a, &b))); }
    }
    let parts = |meta: &Json| meta.get("parts").map(|p| p.items().to_vec()).unwrap_or_default();
    if let Some(found) = part_changes(&parts(&meta1), &parts(&meta2)) { changes.set("parts", found); }

    let head = |meta: &Json| json::obj(vec![("version", field(meta, "version")), ("label", field(meta, "label"))]);
    let mut response = json::obj(vec![
        ("command", "diff".into()), ("status", "success".into()), ("v1", head(&meta1)), ("v2", head(&meta2)), ("changes", changes),
    ]);

    let step_a = step_of(ctx, &entries[0], &meta1)?;
    let step_b = step_of(ctx, &entries[1], &meta2)?;
    let mut shapes = None;
    let mut comparison = None;
    match (&step_a, &step_b) {
        (Some(a), Some(b)) => {
            let loading = recorder.start("source_loading");
            let load = |p: &Path| geom_step::load(&paths::text(p), None);
            match load(a).and_then(|x| Ok((x, load(b)?))) {
                Ok((x, y)) => {
                    recorder.finish(loading, "success", "");
                    let mut found = compare::compare_with_fallback(x, y, Some(&mut recorder));
                    suggest(&mut found.data, ref1, ref2);
                    response.set("comparison_3d", found.data.clone());
                    shapes = Some((x, y));
                    comparison = Some(found);
                }
                Err(e) => recorder.finish(loading, "failed", &format!("ValueError: {}", e)),
            }
        }
        _ => recorder.skip("exact_3d_comparison", "No STEP outputs were available for exact comparison."),
    }

    if visual {
        let (a, b) = match (&step_a, &step_b) {
            (Some(a), Some(b)) => (a.clone(), b.clone()),
            _ => return Err(refuse(ctx, "Could not find STEP outputs for one or both versions.".to_string())),
        };
        let (x, y) = match shapes {
            Some(found) => found,
            None => {
                let load = |p: &Path| geom_step::load(&paths::text(p), None);
                match load(&a).and_then(|x| Ok((x, load(&b)?))) { Ok(found) => found, Err(e) => return Err(refuse(ctx, e)) }
            }
        };
        add_visual(ctx, &mut response, (&a, x), (&b, y), overlay, Compared { comparison }, &mut recorder)?;
    } else {
        recorder.finalize_pending("Visual comparison not requested.");
    }
    response.set("comparison_phases", recorder.entries.clone());
    ctx.emit(response);
    Ok(())
}

/// `_add_visual_response`
fn add_visual(ctx: &mut Ctx, response: &mut Json, a: (&Path, Shape), b: (&Path, Shape), overlay: bool, compared: Compared,
    recorder: &mut Recorder) -> Outcome {
    let mut found = Vec::new();
    for (step, shape) in [a, b] {
        match models::resolve(&ctx.layout, &paths::text(step), true, Some(shape))? {
            Ok(model) => found.push(model),
            Err(e) => return Err(refuse(ctx, e)),
        }
    }
    let (glb_a, glb_b) = (found[0].glb.clone(), found[1].glb.clone());
    let (step_a, step_b) = (a.0, b.0);
    let out_dir = if ctx.layout.configured() {
        render::derived_dir(&ctx.layout, "diff", &[step_a.to_path_buf(), step_b.to_path_buf()])?
    } else { paths::resolve(&paths::cwd()) };

    let images = match models::images(recorder, a.1, b.1, &glb_a, &glb_b, &out_dir) { Ok(i) => i, Err(e) => return Err(refuse(ctx, e)) };
    let volume = models::volume_files(recorder, compared.comparison.as_ref(), &glb_a, &glb_b, &out_dir);

    let recorded_a = canonical::resolve_recorded_version_assets(&ctx.layout, &paths::text(step_a));
    let recorded_b = canonical::resolve_recorded_version_assets(&ctx.layout, &paths::text(step_b));
    let labelled = |r: &Option<canonical::Recorded>| r.as_ref().map(|r| r.label.clone()).filter(|l| l.truthy());
    let (label_a, label_b) = (labelled(&recorded_a), labelled(&recorded_b));
    let name = |label: &Option<Json>, glb: &Path| label.clone().unwrap_or_else(|| util::file_name(glb).into());
    let (name_a, name_b) = (name(&label_a, &glb_a), name(&label_b, &glb_b));
    let both = format!("{} vs {}", util::str_of(&name_a), util::str_of(&name_b));
    let view_id = live::make_view_id();
    let version_of = |r: &Option<canonical::Recorded>| r.as_ref().map(|r| r.version.clone()).unwrap_or(Json::Null);
    let model = |version: Json, label: Json, source: String| json::obj(vec![("version", version), ("label", label), ("source", source.into())]);
    let version_b = version_of(&recorded_b);
    let home = Home::for_layout(&ctx.layout)?;
    let context = canonical::build_viewer_context(&home, &Context {
        root: Some(ctx.layout.build_root.clone()), label: Some(both.as_str().into()), kind: "diff".to_string(),
        version: Some(version_b.clone()).filter(|v| !v.is_null()), view_id: Some(view_id.clone()),
        models: Some(json::obj(vec![("a", model(version_of(&recorded_a), name_a, ctx.layout.response_path(step_a))),
            ("b", model(version_b.clone(), name_b, ctx.layout.response_path(step_b)))])),
        ensure_live_url: true, ..Context::default()
    });
    let context = match context { Ok(c) => c, Err(e) => return Err(refuse(ctx, e)) };

    let generating = recorder.start("viewer_generation");
    let parts = |r: &Option<canonical::Recorded>| r.as_ref().map(|r| r.parts.clone()).unwrap_or_default();
    let page = render::Page {
        label_a: label_a.as_ref().map(util::str_of), label_b: label_b.as_ref().map(util::str_of),
        parts: parts(&recorded_b), groups: recorded_b.as_ref().map(|r| r.groups.clone()).unwrap_or_default(), previous_parts: parts(&recorded_a),
        diff_side_png: Some(images.side.clone()), diff_overlay_png: Some(images.overlay.clone()),
        diff_volume_png: volume.as_ref().map(|v| v.1.clone()), viewer_context: Some(context), ..render::Page::default()
    };
    let (html, mode) = match render::render_diff(&glb_a, &glb_b, overlay, Some(out_dir.as_path()), page) { Ok(v) => v, Err(e) => return Err(refuse(ctx, e)) };
    recorder.finish(generating, "success", "");

    let metadata = json::obj(vec![("mode", mode.as_str().into())]);
    let project_viewer = live::handoff_view(&home, &ctx.layout.build_root, &html, &both, "diff", Some(&view_id), &metadata, true, false);
    let snapshot_url = util::as_uri(&html);
    let canonical_url = project_viewer.get("url").filter(|u| u.truthy()).cloned();
    if canonical_url.is_none() { proc::open_browser(&snapshot_url); }
    let capabilities = canonical::viewer_capabilities(&project_viewer, true, !parts(&recorded_b).is_empty() || !parts(&recorded_a).is_empty(), true, false);
    let handoff = canonical::viewer_handoff_context(&ctx.layout, &version_b, None, &Json::from(both.as_str()), None, &[]);
    let mut visual = json::obj(vec![
        ("mode", mode.into()), ("html", shown(ctx, &html).into()), ("url", canonical_url.unwrap_or_else(|| snapshot_url.as_str().into())),
        ("snapshot_url", snapshot_url.into()), ("project_viewer", project_viewer), ("viewer_capabilities", capabilities), ("context", handoff),
        ("png", shown(ctx, &images.side).into()), ("overlay_png", shown(ctx, &images.overlay).into()), ("projection_comparison", images.projection),
    ]);
    if let Some((glb, png)) = volume {
        visual.set("volume_glb", shown(ctx, &glb).into());
        visual.set("volume_png", shown(ctx, &png).into());
    }
    response.set("visual", visual);
    Ok(())
}
