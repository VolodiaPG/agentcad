//! `agentcad review` (commands/review.py).
use base::json::{self, Json};
use changes_core::store::ChangeStore;
use cli::Args;
use project::{Ctx, Outcome, Stop};
use versioning::{Error, Kind};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn fail(ctx: &mut Ctx, message: String) -> Stop {
    ctx.fail(json::obj(vec![("command", "review".into()), ("status", "error".into()), ("message", message.into())]))
}

/// `ReviewGroup` catches OSError and ValueError. A KeyError names a missing comment.
fn stop(ctx: &mut Ctx, error: Error, comment: &str) -> Stop {
    match error.kind {
        Kind::Key => fail(ctx, format!("Comment '{}' not found", comment)),
        Kind::Unported => Stop::Defer,
        Kind::Project => project::Fault::new(&error.reason, error.message, error.suggestion).into(),
        _ => fail(ctx, error.message),
    }
}

fn open(ctx: &mut Ctx) -> Result<Json, Stop> {
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() { ctx.layout.read_manifest(false)?; }
    ctx.manifest()
}

fn success(ctx: &mut Ctx, action: &str, fields: Json) {
    let mut out = json::obj(vec![("command", "review".into()), ("action", action.into()), ("status", "success".into())]);
    out.update(fields);
    ctx.emit(out);
}

fn text<'a>(args: &'a Args, name: &str) -> &'a str { args.str(name).unwrap_or("") }

pub fn list(ctx: &mut Ctx, args: &Args) -> Outcome {
    open(ctx)?;
    let status = args.str("status");
    let mut comments = match reviews::list_comments(&ctx.layout.build_root, status) { Ok(c) => c, Err(e) => return Err(stop(ctx, e, "")) };
    if status.is_none() { comments.retain(|c| at(c, "status").str() != Some("draft")); }
    let count = comments.len();
    success(ctx, "list", json::obj(vec![("filter", status.map(|s| s.to_string()).into()), ("count", count.into()), ("comments", Json::Arr(comments))]));
    Ok(())
}

pub fn show(ctx: &mut Ctx, args: &Args) -> Outcome {
    open(ctx)?;
    let id = text(args, "comment_id");
    match reviews::get_comment(&ctx.layout.build_root, id) {
        Ok(Some(comment)) => { success(ctx, "show", json::obj(vec![("comment", comment)])); Ok(()) }
        Ok(None) => Err(fail(ctx, format!("Comment '{}' not found", id))),
        Err(e) => Err(stop(ctx, e, id)),
    }
}

pub fn submit(ctx: &mut Ctx, args: &Args) -> Outcome {
    open(ctx)?;
    match reviews::submit_drafts(&ctx.layout.build_root, &args.list("comment_ids")) {
        Ok(batch) => { success(ctx, "submit", batch); Ok(()) }
        Err(e) => Err(stop(ctx, e, "")),
    }
}

/// A version number, or a retained revision that reads back. Json::Null for none.
fn version_or_revision(ctx: &mut Ctx, manifest: &Json, reference: &str) -> Result<Json, Stop> {
    if let Some(entry) = cmd_parts::resolve_version(manifest, reference) { return Ok(at(&entry, "version").clone()); }
    if changes_core::checks::is_revision(reference) {
        match ChangeStore::new(&ctx.layout.build_root).read(reference) {
            Ok(_) => return Ok(reference.into()),
            Err(e) => if !matches!(e.kind, Kind::Value | Kind::Store) { return Err(stop(ctx, e, "")); },
        }
    }
    Ok(Json::Null)
}

fn required_version(ctx: &mut Ctx, manifest: &Json, reference: &str) -> Result<Json, Stop> {
    let version = version_or_revision(ctx, manifest, reference)?;
    if version.is_null() { return Err(fail(ctx, format!("Version '{}' not found", reference))); }
    Ok(version)
}

fn transition(ctx: &mut Ctx, args: &Args, name: &str, action: &str, version: &Json) -> Outcome {
    let id = text(args, "comment_id");
    match reviews::transition_comment(&ctx.layout.build_root, id, action, version, Some("agent"), text(args, "message")) {
        Ok(comment) => { success(ctx, name, json::obj(vec![("comment", comment)])); Ok(()) }
        Err(e) => Err(stop(ctx, e, id)),
    }
}

pub fn mark_addressed(ctx: &mut Ctx, args: &Args) -> Outcome {
    let manifest = open(ctx)?;
    let version = required_version(ctx, &manifest, text(args, "version_ref"))?;
    transition(ctx, args, "mark-addressed", "address", &version)
}

pub fn resolve(ctx: &mut Ctx, args: &Args) -> Outcome {
    let manifest = open(ctx)?;
    let version = match args.str("version_ref") { Some(r) => required_version(ctx, &manifest, r)?, None => Json::Null };
    transition(ctx, args, "resolve", "resolve", &version)
}

pub fn reopen(ctx: &mut Ctx, args: &Args) -> Outcome {
    open(ctx)?;
    transition(ctx, args, "reopen", "reopen", &Json::Null)
}

pub fn reply(ctx: &mut Ctx, args: &Args) -> Outcome {
    let manifest = open(ctx)?;
    let version = match args.str("version_ref") { Some(r) => required_version(ctx, &manifest, r)?, None => Json::Null };
    let id = text(args, "comment_id");
    match reviews::reply_to_comment(&ctx.layout.build_root, id, text(args, "message"), "agent", &version) {
        Ok(comment) => { success(ctx, "reply", json::obj(vec![("comment", comment)])); Ok(()) }
        Err(e) => Err(stop(ctx, e, id)),
    }
}

fn previous_successful(manifest: &Json, entry: &Json) -> Option<Json> {
    let mut previous = None;
    for candidate in at(manifest, "versions").items() {
        if at(candidate, "version") == at(entry, "version") && at(candidate, "path") == at(entry, "path") { return previous; }
        if at(candidate, "status").str() == Some("success") { previous = Some(candidate.clone()); }
    }
    previous
}

/// The part and the metadata of a version.
fn part_of(ctx: &mut Ctx, entry: &Json, wanted: &str) -> Result<(Json, Json), Stop> {
    let meta = cmd_parts::load_meta(ctx, entry)?;
    let parts = cmd_parts::parts_from_meta(&meta);
    if let Some(part) = cmd_parts::find_part(&parts, wanted) { return Ok((part, meta)); }
    let mut available: Vec<String> = parts.iter().map(|p| versioning::py_str(at(p, "id"))).collect();
    available.sort();
    let shown = if available.is_empty() { "none".to_string() } else { available.join(", ") };
    Err(fail(ctx, format!("Part '{}' not found in revision '{}'. Available parts: {}", wanted, versioning::py_str(at(entry, "label")), shown)))
}

/// `float(text)`.
fn float(text: &str) -> Option<f64> {
    let t = text.trim();
    let bytes = t.as_bytes();
    let between_digits = (0..bytes.len()).all(|i| bytes[i] != b'_'
        || (i > 0 && i + 1 < bytes.len() && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit()));
    if !between_digits { return None; }
    t.replace("_", "").parse::<f64>().ok()
}

fn number(value: &Json) -> Option<f64> {
    match value { Json::Str(s) => float(s), Json::Bool(b) => Some(if *b { 1.0 } else { 0.0 }), other => other.num() }
}

fn point_anchor(ctx: &mut Ctx, part: &Json, point: Option<&str>) -> Result<Json, Stop> {
    let point = match point { Some(p) => p, None => return Ok(json::obj(vec![("kind", "part".into())])) };
    let values: Vec<Option<f64>> = point.split(',').map(|v| float(v)).collect();
    let values: Vec<f64> = if values.iter().all(|v| v.is_some()) { values.into_iter().flatten().collect() } else { Vec::new() };
    if values.len() != 3 || !values.iter().all(|v| v.is_finite()) {
        return Err(fail(ctx, "--point-mm must be three finite comma-separated values: X,Y,Z".to_string()));
    }
    let bounds = at(at(part, "metrics"), "bounding_box");
    let mut relative = Vec::new();
    for (value, name) in values.iter().zip(["x", "y", "z"]) {
        let axis = at(bounds, name);
        let ends = if matches!(axis, Json::Arr(_)) && axis.items().len() == 2 {
            number(&axis.items()[0]).and_then(|low| number(&axis.items()[1]).map(|high| (low, high)))
        } else { None };
        let (low, high) = match ends {
            Some(e) => e,
            None => return Err(fail(ctx, format!("Part '{}' has no bounding box for --point-mm anchoring", versioning::py_str(at(part, "id"))))),
        };
        let extent = high - low;
        relative.push(if extent != 0.0 { (value - low) / extent } else { 0.5 });
    }
    Ok(json::obj(vec![("kind", "surface".into()), ("point_mm", json::arr(values)),
        ("part_relative", json::arr(vec![relative[0], relative[2], 1.0 - relative[1]]))]))
}

pub fn comment(ctx: &mut Ctx, args: &Args) -> Outcome {
    let manifest = open(ctx)?;
    let reference = text(args, "version_ref");
    let current = match cmd_parts::resolve_version(&manifest, reference) {
        Some(v) => v,
        None => return Err(fail(ctx, format!("Version '{}' not found", reference))),
    };
    if at(&current, "status").str() != Some("success") { return Err(fail(ctx, "Comments require a successful saved revision".to_string())); }
    let meta = cmd_parts::load_meta(ctx, &current)?;
    let models = at(at(&meta, "viewer_context"), "models");
    let mut previous = previous_successful(&manifest, &current);
    if !models.is_null() {
        previous = if models.get("b").is_some() {
            match models.get("a").and_then(|a| a.get("version")) {
                Some(v) => cmd_parts::resolve_version(&manifest, &versioning::py_str(v)),
                None => return Err(fail(ctx, "meta.json has no saved previous version".to_string())),
            }
        } else { None };
    }
    let scope = text(args, "scope");
    if (scope == "previous" || scope == "both") && previous.is_none() {
        return Err(fail(ctx, format!("Revision '{}' has no previous successful revision", reference)));
    }
    let source = match (&previous, scope) { (Some(p), "previous") => p.clone(), _ => current.clone() };
    let wanted = text(args, "part_id");
    let (part, source_meta) = part_of(ctx, &source, wanted)?;
    if scope == "both" { if let Some(p) = &previous { part_of(ctx, p, wanted)?; } }
    let has_previous = previous.is_some();
    let model = match scope { "current" => if has_previous { "b" } else { "a" }, "previous" => "a", _ => "both" };
    let source_model = if scope == "previous" { "a" } else if has_previous { "b" } else { "a" };
    let mode = if scope == "both" { "side-by-side".to_string() } else { format!("single-{}", source_model) };
    let anchor = point_anchor(ctx, &part, args.str("point_mm"))?;
    let field = |name: &str| source_meta.get(name).cloned().unwrap_or_else(|| at(&source, name).clone());
    let payload = json::obj(vec![
        ("text", text(args, "message").into()), ("source_version", field("version")), ("source_label", field("label")),
        ("target", json::obj(vec![("model", model.into()), ("scope", scope.into()), ("source_model", source_model.into()),
            ("part_id", versioning::py_str(at(&part, "id")).into())])),
        ("anchor", anchor), ("view", json::obj(vec![("mode", mode.into())])),
    ]);
    match reviews::create_comment(&ctx.layout.build_root, &payload, "agent", Some("open")) {
        Ok(comment) => { success(ctx, "comment", json::obj(vec![("comment", comment)])); Ok(()) }
        Err(e) => Err(stop(ctx, e, "")),
    }
}
