//! `agentcad recover` (commands/recover.py).
use base::json::{self, Json};
use base::paths;
use changes_core::experimental;
use changes_core::promotion::{commit_version, PromotionStore};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use std::path::Path;
use versioning::{need, Error, Kind, Reservation};

/// `validated_metrics(load_cad_shape(path))`: the metrics and the validation report. Err is the text of the
/// load failure.
pub type Validate = fn(&Path) -> Result<(Json, Json), String>;

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

struct Call<'a> { ctx: &'a mut Ctx, on: bool }

impl<'a> Call<'a> {
    /// A refusal that the command prints itself.
    fn refuse(&mut self, status: &str, reason: &str, fields: Vec<(&str, Json)>) -> Stop {
        let mut out = json::obj(vec![("command", "recover".into()), ("status", status.into()), ("reason", reason.into())]);
        out.update(json::obj(fields));
        out.set("recovery_performed", false.into());
        experimental::emit(self.ctx, out, self.on);
        Stop::Exit(1)
    }
    fn stop(&mut self, error: Error) -> Stop { experimental::stop(self.ctx, error, self.on) }
}

fn entry_path(entry: &Json) -> String {
    entry.get("path").map(|p| versioning::py_str(p)).unwrap_or_default().trim_end_matches('/').to_string()
}

fn number_is(value: &Json, number: i64) -> bool { value.num() == Some(number as f64) }

fn first_truthy(a: Option<&Json>, b: Option<&Json>, name: &str, fallback: Json) -> Json {
    for record in [a, b] {
        if let Some(value) = record.and_then(|r| r.get(name)) { if value.truthy() { return value.clone(); } }
    }
    fallback
}

/// The names that match `source.*`.
fn source_files(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = versioning::entries(path).map(|e| e.into_iter().map(|(n, _)| n).filter(|n| n.starts_with("source.")).collect()).unwrap_or_default();
    names.sort();
    names
}

fn modified(path: &Path) -> String {
    let ns = std::fs::metadata(path).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0);
    // `fromtimestamp` rounds to microseconds.
    base::clock::iso((ns + 500) / 1000 * 1000)
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome { run_with(ctx, args, Some(change_geometry::validate)) }

pub fn run_with(ctx: &mut Ctx, args: &Args, validate: Option<Validate>) -> Outcome {
    let on = args.flag("experimental_changes");
    if let Err(e) = experimental::guard_history(&ctx.layout.build_root, on) { return Err(experimental::stop(ctx, e, on)); }
    if ctx.layout.configured() {
        if let Err(f) = ctx.layout.read_manifest(false) { return Err(experimental::fault(ctx, f, on)); }
    }
    if let Err(f) = ctx.layout.preflight() { return Err(experimental::fault(ctx, f, on)); }
    let manifest = experimental::manifest(ctx, on)?;
    let requested = args.str("version_dir").unwrap_or("").to_string();
    let parts: Vec<&str> = requested.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let parsed = if !requested.starts_with('/') && parts.len() == 1 { versioning::parse_version_dir_name(parts[0]) } else { None };
    let mut call = Call { ctx, on };
    let (number, inferred) = match parsed {
        Some(p) => p,
        None => return Err(call.refuse("error", "not_a_version_directory", vec![("message", "Pass a direct project version directory such as v3_edit.".into())])),
    };
    let name = parts[0].to_string();
    let project_dir = call.ctx.layout.build_root.clone();
    let path = project_dir.join(&name);
    let link = std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    if !path.is_dir() || link {
        let message = if link { format!("Version directory '{}' must be a real direct project directory, not a symlink.", name) }
            else { format!("Version directory '{}' does not exist.", name) };
        return Err(call.refuse("error", if link { "version_directory_symlink" } else { "version_directory_missing" }, vec![("message", message.into())]));
    }
    if at(&manifest, "promotion_state").truthy() {
        let state = match PromotionStore::new(&project_dir).state(&manifest) {
            Ok(s) => s,
            Err(e) => {
                let e = if matches!(e.kind, Kind::Value | Kind::Store) {
                    Error::project("promotion_history_unavailable", &e.message, "Restore the promotion history before using legacy recovery.")
                } else { e };
                return Err(call.stop(e));
            }
        };
        for (_, operation) in at(&state, "operations").entries() {
            if at(at(operation, "materialization"), "dir_name").str() == Some(name.as_str()) && at(at(operation, "result"), "outcome").str() != Some("promoted") {
                let request = at(operation, "request");
                let mut out = json::obj(vec![
                    ("command", "recover".into()), ("status", "error".into()), ("reason", "promotion_required".into()),
                    ("request_key", at(request, "request_key").clone()), ("revision_id", at(at(request, "candidate"), "revision_id").clone()),
                    ("message", "These files belong to an unaccepted promotion operation; legacy recovery cannot accept them.".into()),
                    ("suggestion", "Use promote with the original key to resume, or --status to inspect its refusal before a new attempt.".into()),
                ]);
                out.set("recovery_performed", false.into());
                out.set("current_advanced", false.into());
                experimental::emit(call.ctx, out, on);
                return Err(Stop::Exit(1));
            }
        }
    }
    let relative = format!("{}/", name);
    let versions = at(&manifest, "versions").items();
    let matching = versions.iter().find(|e| entry_path(e) == name);
    if let Some(other) = versions.iter().find(|e| number_is(at(e, "version"), number) && entry_path(e) != name) {
        let registered = at(other, "path").clone();
        let message = format!("Version {} already points to {}; no files were changed.", number, versioning::py_str(&registered));
        return Err(call.refuse("conflict", "version_number_already_registered",
            vec![("version", number.into()), ("path", relative.into()), ("registered_path", registered), ("message", message.into())]));
    }
    let matching_truthy = matching.map(|m| m.truthy()).unwrap_or(false);
    if let Some(entry) = matching {
        if matching_truthy && !number_is(at(entry, "version"), number) {
            return Err(call.refuse("conflict", "manifest_version_mismatch", vec![("path", relative.into()), ("directory_version", number.into()),
                ("manifest_version", at(entry, "version").clone()), ("message", "The directory and manifest disagree on the version number; no files were changed.".into())]));
        }
    }
    let all = match versioning::entries(&project_dir) { Ok(a) => a, Err(e) => return Err(call.stop(e)) };
    let mut duplicates: Vec<String> = all.into_iter().filter(|(n, p)| p.is_dir() && *n != name
        && versioning::parse_version_dir_name(n).map(|v| v.0) == Some(number)).map(|(n, _)| n).collect();
    duplicates.sort();
    if !duplicates.is_empty() {
        let mut listed = vec![name.clone()];
        listed.append(&mut duplicates);
        return Err(call.refuse("conflict", "duplicate_version_directories", vec![("version", number.into()), ("paths", json::arr(listed)),
            ("message", "Multiple directories claim this version number; no files were changed.".into())]));
    }
    let meta_path = path.join("meta.json");
    let mut existing: Option<Json> = None;
    if meta_path.exists() {
        match versioning::read_json(&meta_path) {
            Ok(v) if v.is_obj() => existing = Some(v),
            _ => return Err(call.refuse("unrecoverable", "corrupt_metadata", vec![("path", relative.into()),
                ("message", "meta.json is corrupt; it was preserved and no history was changed.".into())])),
        }
    }
    let present = existing.as_ref().filter(|m| m.truthy());
    if let Some(meta) = present {
        if let Some(version) = meta.get("version") {
            if !number_is(version, number) {
                return Err(call.refuse("conflict", "metadata_version_mismatch", vec![("path", relative.into()), ("directory_version", number.into()),
                    ("metadata_version", version.clone()), ("message", "The directory and metadata disagree on the version number; no files were changed.".into())]));
            }
        }
        if ["outputs", "core", "artifacts"].iter().any(|k| meta.get(k).map(|v| !v.is_obj()).unwrap_or(false)) {
            return Err(call.refuse("unrecoverable", "corrupt_metadata", vec![("path", relative.into()),
                ("message", "meta.json has an invalid outputs/core/artifacts structure; it was preserved unchanged.".into())]));
        }
    }
    let failed = |record: &Json| record.get("status").map(|s| s.str() != Some("success")).unwrap_or(false);
    if matching_truthy && matching.map(|m| failed(m)).unwrap_or(false) {
        return Err(call.refuse("conflict", "manifest_status_not_success", vec![("path", relative.into()),
            ("message", "The existing history entry is not successful; no files were changed.".into())]));
    }
    if present.map(|m| failed(m)).unwrap_or(false) {
        return Err(call.refuse("conflict", "metadata_status_not_success", vec![("path", relative.into()),
            ("message", "Existing metadata is not successful; no files were changed.".into())]));
    }
    let step = path.join("output.step");
    if let Some(entry) = matching {
        if existing.is_some() && step.is_file() {
            let out = json::obj(vec![
                ("command", "recover".into()), ("status", "success".into()), ("recovered", false.into()), ("reason", "already_consistent".into()),
                ("version", number.into()), ("label", at(entry, "label").clone()), ("path", relative.into()),
                ("message", "This version already has metadata and a matching history entry; no files or current selection were changed.".into()),
                ("recovery_performed", false.into()), ("current_advanced", false.into()),
            ]);
            experimental::emit(call.ctx, out, on);
            return Ok(());
        }
    }
    if !step.is_file() {
        return Err(call.refuse("unrecoverable", "missing_core_step", vec![("path", relative.into()),
            ("message", "No output.step exists; the directory was preserved unchanged.".into())]));
    }
    let validate = match validate { Some(v) => v, None => return Err(Stop::Defer) };
    let (metrics, validation) = match validate(&step) {
        Ok(found) => found,
        Err(why) => return Err(call.refuse("malformed", "core_step_unreadable", vec![("path", relative.into()),
            ("message", format!("output.step could not be loaded: {}", why).into())])),
    };
    if at(&metrics, "is_valid").bool() != Some(true) {
        let detail = if at(&validation, "message").truthy() { versioning::py_str(at(&validation, "message")) } else { "output.step is not deliverable".to_string() };
        return Err(call.refuse("invalid_geometry", "invalid_core_geometry", vec![("path", relative.into()), ("metrics", metrics), ("validation", validation),
            ("message", format!("{} It was preserved but not registered.", detail).into())]));
    }
    let label = first_truthy(matching, existing.as_ref(), "label", inferred.as_str().into());
    let scripted = path.join("script.py").is_file();
    let sources = source_files(&path);
    let inferred_source = if scripted { "script" } else if !sources.is_empty() { "import" } else { "recovered" };
    let source = first_truthy(matching, existing.as_ref(), "source", inferred_source.into());
    let reconciled_at = base::clock::utc_iso();
    let original = existing.is_some();
    let mut meta = existing.clone().unwrap_or_else(|| Json::Obj(Vec::new()));
    if meta.get("command").is_none() { meta.set("command", "recover".into()); }
    meta.update(json::obj(vec![
        ("status", "success".into()), ("version", number.into()), ("label", label.clone()), ("source", source.clone()),
        ("metrics", metrics.clone()), ("validation", validation), ("validation_profile", "deliverable".into()),
    ]));
    if meta.get("created").is_none() { meta.set("created", modified(&step).into()); }
    let object = |meta: &Json, key: &str| if at(meta, key).truthy() { at(meta, key).clone() } else { Json::Obj(Vec::new()) };
    let mut outputs = object(&meta, "outputs");
    outputs.set("step", format!("{}/output.step", name).into());
    if scripted {
        if outputs.get("script").is_none() { outputs.set("script", format!("{}/script.py", name).into()); }
        if meta.get("script").is_none() { meta.set("script", format!("{}/script.py", name).into()); }
    }
    if let Some(first) = sources.first() {
        if outputs.get("source").is_none() { outputs.set("source", format!("{}/{}", name, first).into()); }
    }
    meta.set("outputs", outputs.clone());
    let mut core = object(&meta, "core");
    core.set("status", "success".into());
    core.set("recovered_at", reconciled_at.as_str().into());
    meta.set("core", core);
    let mut artifacts = object(&meta, "artifacts");
    if let Json::Obj(items) = &mut artifacts {
        for (_, state) in items.iter_mut() {
            if state.is_obj() && state.get("status").and_then(|s| s.str()) == Some("pending") {
                state.set("status", "unavailable".into());
                state.set("message", "Completion was unknown after interruption; recovery did not rerun this optional artifact.".into());
            }
        }
    }
    if artifacts.truthy() { meta.set("artifacts", artifacts.clone()); }
    meta.set("recovery", json::obj(vec![("reconciled", true.into()), ("reconciled_at", reconciled_at.as_str().into()),
        ("original_metadata_present", original.into())]));
    let text = match label.str() { Some(s) => s.to_string(), None => versioning::py_str(&label) };
    let reservation = Reservation { number, label: text, dir_name: name.clone(), path: path.clone() };
    let mut entry = matching.filter(|m| m.truthy()).cloned().unwrap_or_else(|| Json::Obj(Vec::new()));
    entry.update(json::obj(vec![("version", number.into()), ("label", label.clone()), ("status", "success".into()), ("source", source.clone()),
        ("path", relative.as_str().into())]));
    let make_current = args.flag("make_current");
    if let Err(e) = commit_version(&reservation, &mut meta, &entry, make_current, on) {
        if e.kind == Kind::Conflict {
            let registered = e.data.clone().unwrap_or(Json::Null);
            return Err(call.refuse("conflict", "version_number_already_registered",
                vec![("version", number.into()), ("path", relative.into()), ("registered_path", registered), ("message", e.message.into())]));
        }
        return Err(call.stop(e));
    }
    let mut out = json::obj(vec![
        ("command", "recover".into()), ("status", "success".into()), ("recovered", true.into()), ("version", number.into()),
        ("label", label), ("source", source), ("path", relative.into()), ("outputs", outputs), ("metrics", metrics),
        ("current_advanced", make_current.into()),
    ]);
    if artifacts.truthy() { out.set("artifacts", artifacts); }
    experimental::emit(call.ctx, out, on);
    Ok(())
}
