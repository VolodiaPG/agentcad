//! `agentcad view` (commands/view.py).
use crate::{flags, refuse, selected_entities};
use base::json::{self, Json};
use base::paths;
use cli::Args;
use project::{Ctx, Fault, Outcome, Stop};
use std::path::{Path, PathBuf};
use crate::models;
use compare::Recorder;
use viewer::canonical::{self, Context, Recorded};
use viewer::live::{self, Home};
use viewer::render::{self, Page};
use viewer::{config, proc, util};

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let file = args.str("file").unwrap_or("").to_string();
    let file_b = args.str("file_b").map(|s| s.to_string());
    // Retained revisions and the change workflow are experimental and stay in Python.
    if args.flag("experimental_changes") || (file.starts_with("r_") && !Path::new(&file).exists()) { return Err(Stop::Defer); }
    if ctx.layout.configured() { ctx.layout.read_manifest(false)?; }
    let overlay = args.flag("overlay");
    let with_validation = args.flag("with_validation");
    let spec_file = args.str("spec_file").map(|s| s.to_string());
    let built = config::build(&flags(args));
    // A new project's manifest and agent guide are written by `init`, which is not this program's to do.
    let bootstrap = !ctx.layout.manifest_path().exists() && !ctx.layout.configured();
    if bootstrap && built.is_ok() && resolves(&file) && file_b.as_ref().map(|f| resolves(f)).unwrap_or(true) { return Err(Stop::Defer); }
    ctx.layout.preflight()?;
    let viewer_config = match built { Ok(c) => c, Err(e) => return Err(refuse(ctx, "view", e, vec![])) };
    if with_validation && file_b.is_some() { return Err(refuse(ctx, "view", "--validation accepts one STEP/BREP file; omit the second file.".to_string(), vec![])); }
    let review = match models::review(&file, args.flag("with_measure"), spec_file.as_deref(), with_validation) {
        Ok(r) => r,
        Err(e) => return Err(refuse(ctx, "view", e, vec![])),
    };
    let selected = selected_entities(&viewer_config);
    let home = Home::for_layout(&ctx.layout)?;
    match &file_b {
        None => {
            if overlay { return Err(refuse(ctx, "view", "--overlay requires two files".to_string(), vec![])); }
            canonical::validate_project_for_view(&ctx.layout)?;
            let glb = match models::resolve(&ctx.layout, &file, false, None)? {
                Ok(model) => model.glb,
                Err(e) => return Err(refuse(ctx, "view", e, vec![])),
            };
            single(ctx, args, &home, &file, glb, viewer_config, &selected, review)
        }
        Some(other) => {
            canonical::validate_project_for_view(&ctx.layout)?;
            diff(ctx, args, &home, &file, other, viewer_config, &selected, review)
        }
    }
}

fn resolves(file: &str) -> bool {
    let path = util::resolve(Path::new(file));
    path.exists() && [".glb", ".step", ".stp", ".brep"].iter().any(|s| *s == util::suffix(&path).to_lowercase().as_str())
}

/// An unexpected failure to write a page, which in Python is a traceback.
fn failed(ctx: &mut Ctx, message: String) -> Stop { refuse(ctx, "view", message, vec![]) }

fn single(ctx: &mut Ctx, args: &Args, home: &Home, file: &str, glb: PathBuf, viewer_config: Option<Json>, selected: &[String], review: Option<Json>) -> Outcome {
    let recorded = canonical::resolve_recorded_version_assets(&ctx.layout, file);
    let source = ctx.layout.response_path(Path::new(&util::pure(file)));
    let label = recorded.as_ref().map(|r| r.label.clone()).filter(|l| l.truthy()).unwrap_or_else(|| util::file_name(&glb).into());
    let shown = util::str_of(&label);
    let view_id = live::make_view_id();
    let version = recorded.as_ref().map(|r| r.version.clone()).unwrap_or(Json::Null);
    let context = canonical::build_viewer_context(home, &Context {
        root: Some(ctx.layout.build_root.clone()), label: Some(label.clone()), kind: if recorded.is_some() { "version" } else { "view" }.to_string(),
        version: Some(version.clone()).filter(|v| !v.is_null()), view_id: Some(view_id.clone()), source: Some(source.clone()), ensure_live_url: true,
        ..Context::default()
    });
    let context = match context { Ok(c) => c, Err(e) => return Err(failed(ctx, e)) };
    let html = render::derived_dir(&ctx.layout, "view", &[glb.clone()])?.join(format!("{}_viewer.html", util::stem(&glb)));
    let asset = |pick: fn(&Recorded) -> Option<PathBuf>| recorded.as_ref().and_then(|r| pick(r));
    let page = Page {
        glb_a: Some(glb.clone()), label_a: Some(shown.clone()),
        preview_png: asset(|r| r.preview_png.clone()), diff_side_png: asset(|r| r.diff_side_png.clone()),
        diff_overlay_png: asset(|r| r.diff_overlay_png.clone()), diff_volume_png: asset(|r| r.diff_volume_png.clone()),
        parts: recorded.as_ref().map(|r| r.parts.clone()).unwrap_or_default(), groups: recorded.as_ref().map(|r| r.groups.clone()).unwrap_or_default(),
        viewer_context: Some(context), viewer_config: viewer_config.clone(), review: review.clone(),
        default_mode: if review.is_some() { "spec".to_string() } else { String::new() }, ..Page::default()
    };
    if let Err(e) = render::render_unified(&html, &page) { return Err(failed(ctx, e)); }
    let mut metadata = json::obj(vec![("version", version.clone()), ("revision_id", Json::Null), ("source", source.as_str().into())]);
    if let Some(c) = &viewer_config { metadata.set("viewer_config", c.clone()); }
    let open = args.flag("open_browser");
    let project_viewer = live::handoff_view(home, &ctx.layout.build_root, &html, &shown, "view", Some(&view_id), &metadata, open, false);
    let snapshot_url = util::as_uri(&html);
    let canonical_url = project_viewer.get("url").filter(|u| u.truthy()).cloned();
    if open && canonical_url.is_none() { proc::open_browser(&snapshot_url); }
    let has = |test: fn(&Recorded) -> bool| recorded.as_ref().map(|r| test(r)).unwrap_or(false);
    let capabilities = canonical::viewer_capabilities(&project_viewer, false, has(|r| !r.parts.is_empty()), has(|r| r.preview_png.is_some()), review.is_some());
    let handoff = canonical::viewer_handoff_context(&ctx.layout, &version, None, &label, Some(source.as_str()), selected);
    let mut response = json::obj(vec![
        ("command", "view".into()), ("status", "success".into()), ("url", canonical_url.unwrap_or_else(|| snapshot_url.as_str().into())),
        ("snapshot_url", snapshot_url.into()), ("snapshot", paths::text(&html).into()), ("model", paths::text(&glb).into()),
        ("project_viewer", project_viewer), ("viewer_capabilities", capabilities), ("context", handoff),
    ]);
    if let Some(c) = viewer_config { response.set("viewer_config", c); }
    if let Some(review) = review {
        response.set("mode", if args.flag("with_validation") { "validation" } else { "spec" }.into());
        response.set("review", true.into());
        if args.flag("with_validation") {
            let report = review.get("validation").cloned().unwrap_or(Json::Null);
            let valid = report.get("is_valid").cloned().unwrap_or(Json::Null);
            response.set("validation", report);
            response.set("is_valid", valid);
        }
    }
    ctx.emit(response);
    Ok(())
}

fn diff(ctx: &mut Ctx, args: &Args, home: &Home, file: &str, file_b: &str, viewer_config: Option<Json>, selected: &[String], review: Option<Json>) -> Outcome {
    let mut recorder = Recorder::new();
    let loading = recorder.start("source_loading");
    let mut found = Vec::new();
    for name in [file, file_b] {
        match models::resolve(&ctx.layout, name, true, None)? {
            Ok(model) => found.push(model),
            Err(e) => return Err(refuse(ctx, "view", e, vec![])),
        }
    }
    recorder.finish(loading, "success", "");
    let (glb_a, glb_b) = (found[0].glb.clone(), found[1].glb.clone());
    let out_dir = if ctx.layout.configured() {
        render::derived_dir(&ctx.layout, "view", &[PathBuf::from(util::pure(file)), PathBuf::from(util::pure(file_b))])?
    } else { glb_a.parent().unwrap_or(Path::new("/")).to_path_buf() };
    let mut images = None;
    let mut comparison = None;
    let mut volume = None;
    if let (Some(a), Some(b)) = (found[0].shape, found[1].shape) {
        images = Some(match models::images(&mut recorder, a, b, &glb_a, &glb_b, &out_dir) { Ok(i) => i, Err(e) => return Err(failed(ctx, e)) });
        let compared = compare::compare_with_fallback(a, b, Some(&mut recorder));
        volume = models::volume_files(&mut recorder, Some(&compared), &glb_a, &glb_b, &out_dir);
        comparison = Some(compared);
    } else {
        for name in ["comparison_rendering", "projection_comparison", "exact_3d_comparison", "approximate_3d_comparison", "difference_artifact_export"] {
            recorder.skip(name, "Loaded inputs did not include B-rep shapes.");
        }
    }
    let recorded_a = canonical::resolve_recorded_version_assets(&ctx.layout, file);
    let recorded_b = canonical::resolve_recorded_version_assets(&ctx.layout, file_b);
    let (default_a, default_b) = render::diff_display_labels(&glb_a, &glb_b);
    let named = |recorded: &Option<Recorded>, default: String| {
        recorded.as_ref().map(|r| r.label.clone()).filter(|l| l.truthy()).unwrap_or(default.into())
    };
    let label_a = named(&recorded_a, default_a);
    let label_b = named(&recorded_b, default_b);
    let both = format!("{} vs {}", util::str_of(&label_a), util::str_of(&label_b));
    let source_a = ctx.layout.response_path(Path::new(&util::pure(file)));
    let source_b = ctx.layout.response_path(Path::new(&util::pure(file_b)));
    let view_id = live::make_view_id();
    let version_of = |r: &Option<Recorded>| r.as_ref().map(|r| r.version.clone()).unwrap_or(Json::Null);
    let model = |version: Json, label: &Json, source: &str| json::obj(vec![("version", version), ("label", label.clone()), ("source", source.into())]);
    let version_b = version_of(&recorded_b);
    let context = canonical::build_viewer_context(home, &Context {
        root: Some(ctx.layout.build_root.clone()), label: Some(both.as_str().into()), kind: "diff".to_string(),
        version: Some(version_b.clone()).filter(|v| !v.is_null()), view_id: Some(view_id.clone()),
        models: Some(json::obj(vec![("a", model(version_of(&recorded_a), &label_a, &source_a)), ("b", model(version_b.clone(), &label_b, &source_b))])),
        ensure_live_url: true, ..Context::default()
    });
    let context = match context { Ok(c) => c, Err(e) => return Err(failed(ctx, e)) };
    let generating = recorder.start("viewer_generation");
    let parts = |r: &Option<Recorded>| r.as_ref().map(|r| r.parts.clone()).unwrap_or_default();
    let page = Page {
        label_a: Some(util::str_of(&label_a)), label_b: Some(util::str_of(&label_b)),
        parts: parts(&recorded_b), groups: recorded_b.as_ref().map(|r| r.groups.clone()).unwrap_or_default(), previous_parts: parts(&recorded_a),
        diff_side_png: images.as_ref().map(|i| i.side.clone()), diff_overlay_png: images.as_ref().map(|i| i.overlay.clone()),
        diff_volume_png: volume.as_ref().map(|v| v.1.clone()), review: review.clone(),
        viewer_context: Some(context), viewer_config: viewer_config.clone(), ..Page::default()
    };
    let (html, mode) = match render::render_diff(&glb_a, &glb_b, args.flag("overlay"), Some(out_dir.as_path()), page) { Ok(v) => v, Err(e) => return Err(failed(ctx, e)) };
    recorder.finish(generating, "success", "");

    let mut metadata = json::obj(vec![("mode", mode.as_str().into()), ("source_a", source_a.as_str().into()), ("source_b", source_b.as_str().into())]);
    if let Some(c) = &viewer_config { metadata.set("viewer_config", c.clone()); }
    let open = args.flag("open_browser");
    let project_viewer = live::handoff_view(home, &ctx.layout.build_root, &html, &both, "diff", Some(&view_id), &metadata, open, false);
    let snapshot_url = util::as_uri(&html);
    let canonical_url = project_viewer.get("url").filter(|u| u.truthy()).cloned();
    if open && canonical_url.is_none() { proc::open_browser(&snapshot_url); }
    let capabilities = canonical::viewer_capabilities(&project_viewer, true, !parts(&recorded_b).is_empty() || !parts(&recorded_a).is_empty(),
        images.is_some() || volume.is_some(), review.is_some());
    let handoff = canonical::viewer_handoff_context(&ctx.layout, &version_b, None, &Json::from(both.as_str()), None, selected);
    let mut response = json::obj(vec![
        ("command", "view".into()), ("status", "success".into()), ("mode", mode.into()), ("url", canonical_url.unwrap_or_else(|| snapshot_url.as_str().into())),
        ("snapshot_url", snapshot_url.into()), ("snapshot", paths::text(&html).into()), ("model_a", paths::text(&glb_a).into()),
        ("model_b", paths::text(&glb_b).into()), ("project_viewer", project_viewer), ("viewer_capabilities", capabilities),
        ("context", handoff), ("comparison_phases", recorder.entries.clone()),
    ]);
    if let Some(c) = viewer_config { response.set("viewer_config", c); }
    if review.is_some() { response.set("review", true.into()); }
    if let Some(i) = images {
        response.set("png", paths::text(&i.side).into());
        response.set("overlay_png", paths::text(&i.overlay).into());
        response.set("projection_comparison", i.projection);
    }
    if let Some(c) = comparison { response.set("comparison_3d", c.data); }
    if let Some((glb, png)) = volume {
        response.set("volume_glb", paths::text(&glb).into());
        response.set("volume_png", paths::text(&png).into());
    }
    ctx.emit(response);
    Ok(())
}
