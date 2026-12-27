//! `agentcad render` (commands/render.py and commands/_input_recovery.py).
use base::json::{self, Json};
use base::{paths, pyfmt, sha256, shlex};
use cli::Args;
use project::{Ctx, Fault, Outcome, Stop};
use render::scene::{Camera, Scene, Settings, View};
use render::{section, spec};
use std::path::{Path, PathBuf};

mod markers;
use geom_base::Shape;

const MAX_DIMENSION: i64 = 8192;
const MAX_PIXELS: i64 = 32_000_000;
const MAX_ANTIALIASED_PIXELS: i64 = 9_000_000;

/// `_parse_size`. Click words the refusals, so those lines go to Python.
fn parse_size(value: &str) -> Option<(i64, i64)> {
    let (w, h) = value.split_once(|c| c == 'x' || c == 'X')?;
    let ok = |t: &str| !t.is_empty() && t.len() <= 5 && t.bytes().all(|b| b.is_ascii_digit());
    if !ok(w) || !ok(h) { return None; }
    let (w, h) = (w.parse::<i64>().ok()?, h.parse::<i64>().ok()?);
    if w < 1 || h < 1 || w > MAX_DIMENSION || h > MAX_DIMENSION || w * h > MAX_PIXELS { return None; }
    Some((w, h))
}

fn parse_focus(text: &str) -> Result<[f64; 3], String> {
    let bad = || format!("Invalid --focus '{}'. Expected 'x,y,z' (3 numeric values).", text);
    let parts: Vec<&str> = text.split(',').collect();
    if parts.len() != 3 { return Err(bad()); }
    let mut out = [0.0; 3];
    for i in 0..3 { out[i] = spec::float(parts[i]).filter(|v| v.is_finite()).ok_or_else(bad)?; }
    Ok(out)
}

/// `str(Path(folder) / name)`
fn join(folder: &str, name: &str) -> String {
    let whole = if name.starts_with('/') || folder == "." { name.to_string() } else { format!("{}/{}", folder, name) };
    let kept: Vec<&str> = whole.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let text = kept.join("/");
    if whole.starts_with('/') { format!("/{}", text) } else if text.is_empty() { ".".to_string() } else { text }
}

fn parent_of(path: &str) -> String {
    match path.rsplit_once('/') { Some(("", _)) => "/".to_string(), Some((p, _)) => p.to_string(), None => ".".to_string() }
}

fn last_name(path: &str) -> &str { if path == "." { "" } else { path.rsplit('/').next().unwrap_or("") } }

/// `_is_version_dir`: `v\d+_\w+` at the start of the name, and a meta.json inside.
fn is_version_dir(folder: &str) -> bool {
    let rest = match last_name(folder).strip_prefix('v') { Some(r) => r, None => return false };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 { return false; }
    let label = match rest[digits..].strip_prefix('_') { Some(l) => l, None => return false };
    label.chars().next().map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false) && Path::new(&join(folder, "meta.json")).exists()
}

/// `_format_custom_angle_name`
fn angle_name(azimuth: f64, elevation: f64) -> String {
    let number = |v: f64| if v == v.trunc() { if v == 0.0 { "0".to_string() } else { pyfmt::fixed(v, 0) } } else { pyfmt::float_repr(v) };
    format!("custom_{}_{}", number(azimuth), number(elevation))
}

/// `_current_step`: the STEP that the current version's metadata records, if it is there.
fn current_step(ctx: &Ctx) -> Option<PathBuf> {
    let manifest = ctx.layout.read_manifest(false).ok()?;
    let current = manifest.some("current")?;
    let entry = manifest.get("versions")?.items().iter().rev()
        .find(|v| v.get("label") == Some(current) && v.get("status").and_then(|s| s.str()) == Some("success"))?;
    let folder = ctx.layout.version_dir(entry).ok()?;
    let meta = project::read_json(&folder.join("meta.json")).ok()?;
    if meta.get("status").and_then(|s| s.str()) != Some("success") { return None; }
    let recorded = meta.get("outputs")?.get("step")?.str().filter(|s| !s.is_empty())?;
    let step = ctx.layout.artifact_path(recorded).ok()?;
    if paths::is_relative_to(&step, &folder) && step.is_file() { Some(step) } else { None }
}

/// `missing_step_payload`
fn missing_step(ctx: &Ctx, command: &str, step_file: &str, options: Vec<(&str, Json)>) -> Json {
    let mut message = format!("STEP file '{}' not found or is not a file. ", step_file);
    let action = match current_step(ctx) {
        Some(step) => {
            message.push_str("To use the current successful version's recorded outputs.step, run the corrected command in next_actions.");
            let mut argv = vec!["agentcad".to_string(), command.to_string(), paths::text(&step)];
            for (option, value) in options {
                match value {
                    Json::Null | Json::Bool(false) => {}
                    Json::Bool(true) => argv.push(option.to_string()),
                    Json::Str(s) => argv.push(format!("{}={}", option, s)),
                    Json::Float(v) => argv.push(format!("{}={}", option, pyfmt::float_repr(v))),
                    other => argv.push(format!("{}={}", option, other.dumps())),
                }
            }
            if ctx.layout.configured() { argv.push("--build-dir".to_string()); argv.push(paths::text(&ctx.layout.build_root)); }
            shlex::join(&argv)
        }
        None => {
            message.push_str("No existing outputs.step is recorded for the current successful version in the selected build directory. Supply an existing STEP path or create a successful build first.");
            "agentcad docs artifacts".to_string()
        }
    };
    json::obj(vec![("command", command.into()), ("status", "error".into()), ("message", message.into()), ("next_actions", json::arr(vec![action]))])
}

/// project.py `derived_dir("render", step_path)`
fn derived_dir(ctx: &Ctx, step: &str) -> Result<String, Stop> {
    if !ctx.layout.configured() { return Ok(parent_of(step)); }
    let first = paths::resolve(Path::new(step));
    if paths::is_relative_to(&first, &ctx.layout.build_root) {
        let parent = first.parent().map(paths::text).unwrap_or_default();
        return Ok(paths::text(&ctx.layout.artifact_path(&parent)?));
    }
    let name = first.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // `\w` of Python's `re` is not quite `is_alphanumeric`.
    if !name.is_ascii() { return Err(Stop::Defer); }
    let stem = match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => &name[..i], _ => name.as_str() };
    let safe: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' }).take(64).collect();
    let digest = sha256::hex(paths::text(&first).as_bytes());
    let folder = ctx.layout.artifact_path(&format!("derived/render/{}-{}", safe, &digest[..16]))?;
    std::fs::create_dir_all(&folder).map_err(|e| Fault::new("build_root_unwritable", format!("Cannot create derived directory {}: {}", paths::text(&folder), e),
        "Choose a writable directory with --build-dir or fix its permissions.".to_string()))?;
    Ok(paths::text(&folder))
}

fn refused(ctx: &mut Ctx, message: String) -> Stop {
    ctx.fail(json::obj(vec![("command", "render".into()), ("status", "error".into()), ("message", message.into()),
        ("next_actions", json::arr(vec!["agentcad render --help"]))]))
}

/// A failure that Python would show as a traceback.
fn broken(ctx: &mut Ctx, message: String) -> Stop {
    ctx.fail(json::obj(vec![("command", "render".into()), ("status", "error".into()), ("message", message.into())]))
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let step_file = args.str("step_file").unwrap_or("").to_string();
    let view = args.str("view").unwrap_or("").to_string();
    let zoom = args.num("zoom").unwrap_or(1.0);
    let size_text = args.str("size").unwrap_or("800x600").to_string();
    let (width, height) = match parse_size(&size_text) { Some(s) => s, None => return Err(Stop::Defer) };
    let msaa = args.int("msaa").unwrap_or(0);
    // cli.json has no lower bound for --msaa.
    if msaa < 0 || (msaa != 0 && width * height > MAX_ANTIALIASED_PIXELS) { return Err(Stop::Defer); }
    let name = args.str("name").map(|s| s.to_string());
    let focus = args.str("focus").map(|s| s.to_string());
    let no_fit = args.flag("no_fit");
    let highlight = args.str("highlight").map(|s| s.to_string());
    let section_spec = args.str("section_spec").map(|s| s.to_string());
    let section_flip = args.flag("section_flip");
    let named = name.as_ref().filter(|n| !n.is_empty()).cloned();
    // Python's float() and `\s` know more than ASCII, and take underscores between digits.
    for text in [Some(&view), focus.as_ref(), section_spec.as_ref()].into_iter().flatten() {
        if !text.is_ascii() { return Err(Stop::Defer); }
    }
    if focus.as_ref().map(|f| f.contains('_')).unwrap_or(false) || (view.contains(':') || view.split(',').count() == 2) && view.replace("lower_iso", "").contains('_') {
        return Err(Stop::Defer);
    }

    let checked = (|| -> Result<(Option<[f64; 3]>, Vec<View>, Option<spec::Section>), String> {
        if no_fit && focus.as_ref().map(|f| f.is_empty()).unwrap_or(true) { return Err("--no-fit requires --focus".to_string()); }
        let point = match &focus { Some(f) => Some(parse_focus(f)?), None => None };
        let views = spec::parse_view_spec(&view)?;
        if named.is_some() && views.len() > 1 { return Err("--name cannot be used with multiple views".to_string()); }
        let cut = match &section_spec {
            Some(text) => match spec::parse_section_spec(text, if section_flip { Some(true) } else { None })? {
                Some(s) => Some(s),
                None => return Err("--section for render requires an axis such as 'x', 'y=0', or 'z=10'.".to_string()),
            },
            None => { if section_flip { return Err("--section-flip requires --section".to_string()); } None }
        };
        Ok((point, views, cut))
    })();
    let (focus_point, views, cut) = match checked { Ok(v) => v, Err(message) => return Err(refused(ctx, message)) };

    if step_file.is_empty() || !Path::new(&step_file).is_file() {
        let options = vec![("--view", view.as_str().into()), ("--zoom", Json::Float(zoom)), ("--size", format!("{}x{}", width, height).into()),
            ("--msaa", Json::Int(msaa)), ("--name", name.clone().into()), ("--focus", focus.clone().into()), ("--no-fit", no_fit.into()),
            ("--highlight", highlight.clone().into()), ("--section", section_spec.clone().into()), ("--section-flip", section_flip.into()),
            ("--no-daemon", args.flag("no_daemon").into())];
        let payload = missing_step(ctx, "render", &step_file, options);
        return Err(ctx.fail(payload));
    }

    let step = join(".", &step_file);
    let parent = derived_dir(ctx, &step)?;
    let versioned = is_version_dir(&parent);
    let mut folder = if versioned { join(&parent, "renders") } else { parent.clone() };
    if let Err(e) = std::fs::create_dir_all(&folder) { return Err(broken(ctx, format!("cannot make {}: {}", folder, e))); }

    let shape = match render::load_cad_shape(Path::new(&step)) {
        Ok(s) => s,
        Err(message) => return Err(ctx.fail(json::obj(vec![("command", "render".into()), ("status", "malformed".into()), ("message", message.into()),
            ("suggestion", "Re-export from your CAD tool; the file may be incomplete or corrupted.".into())]))),
    };

    let mut settings = Settings::new(width, height);
    settings.msaa = msaa;
    let mut validation = None;
    let mut found = Vec::new();
    if highlight.is_some() {
        let checked = geom_validation::validate_shape(Shape(shape), &geom_validation::Options::new("deliverable"))
            .and_then(|report| Ok((markers::validation_markers(Shape(shape), &report)?, report)));
        let (marks, report) = match checked { Ok(v) => v, Err(message) => return Err(broken(ctx, message)) };
        // Ordinary renders are kept when an annotated variant is asked for.
        folder = join(&folder, "validation");
        if let Err(e) = std::fs::create_dir_all(&folder) { return Err(broken(ctx, format!("cannot make {}: {}", folder, e))); }
        found = marks;
        validation = Some(report);
    }
    let (mut target, mut prefix, mut section_meta, mut evidence) = (shape, String::new(), None, None);
    if let Some(wanted) = cut {
        let result = section::cut_shape_by_section(shape, wanted.axis, wanted.offset_mm, wanted.flip, None)
            .and_then(|c| Ok((c, section::analyze_cavity_evidence(shape)?)));
        let (cut, found) = match result { Ok(r) => r, Err(message) => return Err(refused(ctx, message)) };
        target = cut.shape;
        settings.section_cap = cut.cap_shape;
        settings.show_edges = true;
        folder = join(&folder, "sections");
        if let Err(e) = std::fs::create_dir_all(&folder) { return Err(broken(ctx, format!("cannot make {}: {}", folder, e))); }
        let offset = pyfmt::float_repr(cut.metadata.get("offset_mm").and_then(|v| v.num()).unwrap_or(0.0)).replace("-", "m").replace(".", "p");
        let flip = if wanted.flip { "_flip" } else { "" };
        let file = last_name(&step);
        let stem = match file.rfind('.') { Some(i) if i > 0 && i + 1 < file.len() => &file[..i], _ => file };
        let before = if versioned { String::new() } else { format!("{}_", stem) };
        prefix = format!("{}section_{}_{}{}_", before, wanted.axis, offset, flip);
        section_meta = Some(cut.metadata);
        evidence = Some(found);
    }

    let mut renders = Json::Obj(Vec::new());
    let camera = Camera { zoom, focus: focus_point, fit: !no_fit, margin: None };
    let mut scene: Option<Scene> = None;
    for wanted in &views {
        let (key, file) = match (&named, wanted) {
            (Some(n), _) => (n.clone(), format!("{}.png", n)),
            (None, View::Named(v)) => (v.clone(), format!("{}{}.png", prefix, v)),
            (None, View::Angle(az, el)) => { let key = angle_name(*az, *el); let file = format!("{}{}.png", prefix, key); (key, file) }
        };
        let mut path = join(&folder, &file);
        if ctx.layout.configured() { path = paths::text(&ctx.layout.artifact_path(&path)?); }
        // One scene draws every view of the call.
        if scene.is_none() {
            if !found.is_empty() {
                let deflection = match geom_validation::deflection_for_shape(Shape(target)) { Ok(d) => d, Err(e) => return Err(broken(ctx, e)) };
                settings.markers = Some((Json::Arr(found.clone()), (deflection * 3.0).max(0.05)));
            }
            scene = match Scene::open(target, &[], settings.clone()) { Ok(s) => Some(s), Err(e) => return Err(broken(ctx, e)) };
        }
        if let Some(s) = &scene {
            if let Err(e) = s.look(wanted, &camera).and_then(|_| s.save(Path::new(&path))) { return Err(broken(ctx, e)); }
        }
        renders.set(&key, path.into());
    }

    if versioned && section_meta.is_none() && validation.is_none() {
        let meta_path = join(&parent, "meta.json");
        let updated = project::read_json(Path::new(&meta_path)).and_then(|mut meta| {
            let mut all = meta.get("renders").cloned().unwrap_or(Json::Obj(Vec::new()));
            if !meta.is_obj() || !all.is_obj() { return Err("expected an object".to_string()); }
            for (key, value) in renders.entries() {
                let file = last_name(value.str().unwrap_or(""));
                all.set(key, join(&join(last_name(&parent), "renders"), file).into());
            }
            meta.set("renders", all);
            std::fs::write(&meta_path, format!("{}\n", meta.dumps_indent(2))).map_err(|e| e.to_string())
        });
        if let Err(e) = updated { return Err(broken(ctx, format!("Cannot update {}: {}", meta_path, e))); }
    }

    let mut payload = json::obj(vec![("command", "render".into()), ("status", "success".into()), ("renders", renders)]);
    if let Some(report) = validation {
        let is_valid = report.get("is_valid").cloned().unwrap_or(Json::Null);
        payload.set("validation", report);
        payload.set("is_valid", is_valid);
        payload.set("highlight", "validation".into());
        payload.set("highlight_count", found.len().into());
    }
    if let Some(meta) = section_meta { payload.set("section", meta); payload.set("cavity_evidence", evidence.into()); }
    ctx.emit(payload);
    Ok(())
}
