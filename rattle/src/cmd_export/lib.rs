//! `agentcad export` (commands/export_cmd.py).
use base::json::{self, Json};
use base::{paths, shlex};
use project::{Ctx, Layout, Outcome, Stop};
use std::path::{Path, PathBuf};

pub const NO_FORMATS_MESSAGE: &str = "No export formats specified. Supported: stl, glb, obj";

/// `parse_export_formats`: trimmed, non-empty entries.
pub fn parse_formats(formats: &str) -> Vec<String> { formats.split(',').map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect() }
/// `unsupported_export_formats`.
pub fn unsupported_formats(formats: &str) -> Vec<String> { parse_formats(formats).into_iter().filter(|f| !["stl", "glb", "obj"].contains(&f.as_str())).collect() }

fn text<'a>(row: &'a Json, key: &str) -> Option<&'a str> { row.get(key).and_then(|v| v.str()) }

/// The STEP that the current successful version recorded.
fn current_step(layout: &Layout) -> Option<PathBuf> {
    let manifest = layout.read_manifest(false).ok()?;
    let current = manifest.some("current")?.clone();
    let entry = manifest.get("versions")?.items().iter().rev().find(|v| v.get("label") == Some(&current) && text(v, "status") == Some("success"))?;
    let folder = layout.version_dir(entry).ok()?;
    let meta = project::read_json(&folder.join("meta.json")).ok()?;
    if text(&meta, "status") != Some("success") { return None; }
    let recorded = meta.get("outputs")?.get("step")?.str()?;
    if recorded.is_empty() { return None; }
    let step = layout.artifact_path(recorded).ok()?;
    if paths::is_relative_to(&step, &folder) && step.is_file() { Some(step) } else { None }
}

/// `missing_step_payload` (commands/_input_recovery.py). `options` are (flag, value): null and false are left out.
pub fn missing_step_payload(layout: &Layout, command: &str, step_file: &str, options: &[(&str, Json)]) -> Json {
    let mut message = format!("STEP file '{}' not found or is not a file. ", step_file);
    let action = match current_step(layout) {
        Some(step) => {
            message.push_str("To use the current successful version's recorded outputs.step, run the corrected command in next_actions.");
            let mut argv = vec!["agentcad".to_string(), command.to_string(), paths::text(&step)];
            for (option, value) in options {
                match value {
                    Json::Null | Json::Bool(false) => {}
                    Json::Bool(true) => argv.push(option.to_string()),
                    other => argv.push(format!("{}={}", option, geom_base::py_str(other))),
                }
            }
            if layout.configured() { argv.push("--build-dir".to_string()); argv.push(paths::text(&layout.build_root)); }
            shlex::join(&argv)
        }
        None => {
            message.push_str("No existing outputs.step is recorded for the current successful version in the selected build directory. Supply an existing STEP path or create a successful build first.");
            "agentcad docs artifacts".to_string()
        }
    };
    json::obj(vec![("command", command.into()), ("status", "error".into()), ("message", message.into()), ("next_actions", json::arr(vec![action]))])
}

/// `derived_dir`: beside the input, or inside the configured build folder.
pub fn derived_dir(layout: &Layout, command: &str, input: &str) -> Result<String, Stop> {
    let parent = match input.rfind('/') { Some(0) => "/".to_string(), Some(at) => input[..at].to_string(), None => ".".to_string() };
    if !layout.configured() { return Ok(parent); }
    let first = paths::resolve(Path::new(input));
    if paths::is_relative_to(&first, &layout.build_root) {
        let folder = first.parent().map(paths::text).unwrap_or_default();
        return Ok(paths::text(&layout.artifact_path(&folder)?));
    }
    let digest = base::sha256::hex(paths::text(&first).as_bytes())[..16].to_string();
    let stem: String = stem_of(&paths::text(&first)).chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' }).take(64).collect();
    let result = layout.artifact_path(&format!("derived/{}/{}-{}", command, stem, digest))?;
    if let Err(e) = std::fs::create_dir_all(&result) {
        return Err(project::Fault::new("build_root_unwritable", format!("Cannot create derived directory {}: {}", paths::text(&result), e),
            "Choose a writable directory with --build-dir or fix its permissions.".to_string()).into());
    }
    Ok(paths::text(&result))
}

fn stem_of(path: &str) -> String {
    let name = geom_step::name(path);
    let suffix = geom_step::suffix(path);
    name[..name.len() - suffix.len()].to_string()
}

fn version_name(name: &str) -> bool {
    let rest = match name.strip_prefix("v") { Some(r) => r, None => return false };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 { return false; }
    rest[digits..].strip_prefix("_").and_then(|r| r.chars().next()).map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false)
}

pub fn run(ctx: &mut Ctx, args: &cli::Args) -> Outcome {
    let step_file = args.str("step_file").unwrap_or("").to_string();
    let formats = args.str("formats").unwrap_or("").to_string();
    let requested = parse_formats(&formats);
    let refuse = |ctx: &mut Ctx, message: String| Err(ctx.fail(json::obj(vec![("command", "export".into()), ("status", "error".into()), ("message", message.into()),
        ("next_actions", json::arr(vec!["agentcad export --help"]))])));
    if requested.is_empty() { return refuse(ctx, NO_FORMATS_MESSAGE.to_string()); }
    let invalid = unsupported_formats(&formats);
    if !invalid.is_empty() {
        return refuse(ctx, format!("Unsupported format(s): {}. Supported: stl, glb, obj. The input is already STEP; a successful run returns it in outputs.step. Export is only for mesh formats.", invalid.join(", ")));
    }
    let step = geom_step::posix(&step_file);
    if step_file.is_empty() || !Path::new(&step).is_file() {
        let payload = missing_step_payload(&ctx.layout, "export", &step_file, &[("--format", formats.as_str().into()), ("--no-daemon", args.flag("no_daemon").into())]);
        return Err(ctx.fail(payload));
    }
    let shape = match geom_step::load(&step, None) {
        Ok(s) => s,
        Err(why) => return Err(ctx.fail(json::obj(vec![("command", "export".into()), ("status", "malformed".into()), ("message", why.into()),
            ("suggestion", "Re-export from your CAD tool; the file may be incomplete or corrupted.".into())]))),
    };
    let report = match geom_validation::validate_shape(shape, &geom_validation::Options::new("deliverable")) {
        Ok(r) => r,
        Err(why) => return refuse(ctx, why),
    };
    let valid = report.get("is_valid").cloned().unwrap_or(Json::Null);
    let parent = derived_dir(&ctx.layout, "export", &step)?;
    let stem = stem_of(&step);

    let mut outputs = json::obj(vec![]);
    let mut checks = json::obj(vec![]);
    for format in &requested {
        let file_name = format!("{}.{}", stem, format);
        let mut out = if parent.as_str() == "." { file_name.clone() } else { format!("{}/{}", parent.trim_end_matches('/'), file_name) };
        if ctx.layout.configured() { out = paths::text(&ctx.layout.artifact_path(&out)?); }
        if let Err(why) = geom_export::export(shape, format, Path::new(&out)) {
            let warnings = geom_export::mesh_warnings(&checks);
            return Err(ctx.fail(json::obj(vec![("command", "export".into()), ("status", "error".into()), ("failed_format", format.as_str().into()),
                ("message", format!("Could not write {}: {}", format.to_uppercase(), why).into()), ("outputs", outputs), ("mesh_validation", checks),
                ("is_valid", valid), ("validation", report), ("warnings", json::arr(warnings))])));
        }
        outputs.set(format, out.as_str().into());
        let check = geom_export::written::validate_written_mesh(&out, None);
        checks.set(format, check.clone());
        // Keep earlier outputs and checks if a later format fails.
        let folder_name = geom_step::name(&parent);
        let meta_path = Path::new(&parent).join("meta.json");
        if version_name(&folder_name) && meta_path.exists() {
            let updated = project::read_json(&meta_path).and_then(|mut meta| {
                for (key, value) in [("outputs", Json::from(format!("{}/{}", folder_name, file_name))), ("mesh_validation", check)] {
                    if meta.get(key).is_none() { meta.set(key, json::obj(vec![])); }
                    if let Some(map) = meta.get_mut(key) { map.set(format, value); }
                }
                std::fs::write(&meta_path, format!("{}\n", meta.dumps_indent(2))).map_err(|e| e.to_string())
            });
            if let Err(why) = updated { return refuse(ctx, format!("Cannot update {}: {}", paths::text(&meta_path), why)); }
        }
    }
    let warnings = geom_export::mesh_warnings(&checks);
    ctx.emit(json::obj(vec![("command", "export".into()), ("status", "success".into()), ("outputs", outputs), ("is_valid", valid),
        ("validation", report), ("mesh_validation", checks), ("warnings", json::arr(warnings))]));
    Ok(())
}
