//! `agentcad parts list|show` (commands/parts.py). `parts view` is not ported.
use base::json::{self, Json};
use cli::Args;
use project::{Ctx, Outcome, Stop};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// `int(text)`.
fn int(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits = t.strip_prefix('+').or_else(|| t.strip_prefix('-')).unwrap_or(t);
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__")
        || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'_') { return None; }
    t.replace("_", "").parse::<i64>().ok()
}

fn equals_int(value: &Json, number: i64) -> bool {
    match value { Json::Int(v) => *v == number, Json::Float(v) => *v == number as f64, Json::Bool(b) => (*b as i64) == number, _ => false }
}

/// `_resolve_version`: a number, vN, label, version directory, `current` or `latest`.
pub fn resolve_version(manifest: &Json, reference: &str) -> Option<Json> {
    let versions = at(manifest, "versions").items();
    let mut reference = reference.to_string();
    if reference.as_str() == "current" || reference.as_str() == "latest" {
        if reference.as_str() == "current" && at(manifest, "current").truthy() {
            reference = versioning::py_str(at(manifest, "current"));
        } else {
            return versions.iter().rev().find(|v| at(v, "status").str() == Some("success")).cloned();
        }
    }
    let number = int(&reference).or_else(|| match reference.strip_prefix("v") {
        Some(rest) => if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) { rest.parse::<i64>().ok() } else { None },
        None => None,
    });
    let normalized = reference.trim().trim_matches('/');
    for v in versions {
        if let Some(n) = number { if equals_int(at(v, "version"), n) { return Some(v.clone()); } }
        if at(v, "label").str() == Some(reference.as_str()) { return Some(v.clone()); }
        let path = v.get("path").map(|p| versioning::py_str(p)).unwrap_or_default();
        if path.trim_matches('/') == normalized { return Some(v.clone()); }
    }
    None
}

/// Prints a `parts` error and stops.
fn error(ctx: &mut Ctx, message: String, extra: Vec<(&str, Json)>) -> Stop {
    let mut payload = json::obj(vec![("command", "parts".into()), ("status", "error".into()), ("message", message.into())]);
    payload.update(json::obj(extra));
    ctx.fail(payload)
}

/// `_load_version_meta`. Errors are printed as `parts` errors, from `review` too.
pub fn load_meta(ctx: &mut Ctx, entry: &Json) -> Result<Json, Stop> {
    let path = ctx.layout.version_dir(entry)?.join("meta.json");
    if !path.exists() {
        let message = format!("meta.json not found for version '{}'.", versioning::py_str(at(entry, "label")));
        return Err(error(ctx, message, vec![("version", at(entry, "version").clone()), ("label", at(entry, "label").clone()),
            ("path", base::paths::text(&path).into())]));
    }
    match versioning::read_json(&path) {
        Ok(meta) => if meta.is_obj() { Ok(meta) } else { Err(error(ctx, "meta.json is not an object.".to_string(), Vec::new())) },
        // Python stops with a traceback here.
        Err(e) => Err(error(ctx, e.message, Vec::new())),
    }
}

/// `_parts_from_meta`, with string ids for the parts of old versions.
pub fn parts_from_meta(meta: &Json) -> Vec<Json> {
    at(meta, "parts").items().iter().enumerate().map(|(i, part)| {
        let mut out = part.clone();
        if out.get("id_source").is_none() {
            let raw = out.get("id").cloned().unwrap_or_else(|| i.into());
            out.set("legacy_id", raw.clone());
            let id = match &raw { Json::Int(_) | Json::Bool(_) => format!("part_{}", versioning::py_str(&raw)), _ => versioning::py_str(&raw) };
            out.set("id", id.into());
            out.set("id_source", "legacy".into());
            out.set("version_local", true.into());
        }
        out
    }).collect()
}

fn groups_from_meta(meta: &Json, parts: &[Json]) -> Vec<Json> {
    let saved = at(meta, "groups").items();
    if !saved.is_empty() { return saved.to_vec(); }
    let mut groups: Vec<(Json, Json)> = Vec::new();
    for part in parts {
        let id = at(part, "part_of");
        if !id.truthy() { continue; }
        let index = match groups.iter().position(|(k, _)| k == id) {
            Some(i) => i,
            None => {
                groups.push((id.clone(), json::obj(vec![("id", id.clone()), ("name", id.clone()), ("part_ids", Json::Arr(Vec::new()))])));
                groups.len() - 1
            }
        };
        let group = &mut groups[index].1;
        if let Some(ids) = group.get_mut("part_ids") { ids.push(at(part, "id").clone()); }
        if at(part, "color").truthy() && group.get("color").is_none() { group.set("color", at(part, "color").clone()); }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

fn base_response(command: &str, manifest: &Json, entry: &Json, meta: &Json) -> Json {
    let field = |name: &str, fallback: &str| meta.get(name).cloned().unwrap_or_else(|| at(entry, fallback).clone());
    let mut out = json::obj(vec![
        ("command", command.into()), ("status", "success".into()), ("project", at(manifest, "name").clone()),
        ("version", field("version", "version")), ("label", field("label", "label")),
        ("version_status", field("status", "status")), ("path", at(entry, "path").clone()),
    ]);
    for name in ["viewer", "viewer_glb", "script", "outputs"] {
        if at(meta, name).truthy() { out.set(name, at(meta, name).clone()); }
    }
    out
}

fn open(ctx: &mut Ctx, args: &Args) -> Result<(Json, Json, Json), Stop> {
    if ctx.layout.configured() { ctx.layout.read_manifest(false)?; }
    let manifest = ctx.manifest()?;
    let reference = args.str("ref").unwrap_or("").to_string();
    let entry = match resolve_version(&manifest, &reference) {
        Some(e) => e,
        None => return Err(error(ctx, format!("Version '{}' not found.", reference), vec![("ref", reference.as_str().into())])),
    };
    let meta = load_meta(ctx, &entry)?;
    Ok((manifest, entry, meta))
}

pub fn list(ctx: &mut Ctx, args: &Args) -> Outcome {
    let (manifest, entry, meta) = open(ctx, args)?;
    let parts = parts_from_meta(&meta);
    let groups = groups_from_meta(&meta, &parts);
    let mut out = base_response("parts list", &manifest, &entry, &meta);
    out.set("part_count", parts.len().into());
    out.set("group_count", groups.len().into());
    out.set("parts", Json::Arr(parts));
    out.set("groups", Json::Arr(groups));
    ctx.emit(out);
    Ok(())
}

pub fn show(ctx: &mut Ctx, args: &Args) -> Outcome {
    let (manifest, entry, meta) = open(ctx, args)?;
    let wanted = args.str("part_id").unwrap_or("").to_string();
    let parts = parts_from_meta(&meta);
    if let Some(part) = find_part(&parts, &wanted) {
        let mut out = base_response("parts show", &manifest, &entry, &meta);
        out.set("part", part);
        ctx.emit(out);
        return Ok(());
    }
    let reference = args.str("ref").unwrap_or("").to_string();
    let available: Vec<Json> = parts.iter().map(|p| at(p, "id").clone()).collect();
    Err(error(ctx, format!("Part '{}' not found in version '{}'.", wanted, reference),
        vec![("ref", reference.as_str().into()), ("part_id", wanted.as_str().into()), ("available_ids", Json::Arr(available))]))
}

pub fn find_part(parts: &[Json], wanted: &str) -> Option<Json> {
    parts.iter().find(|part| versioning::py_str(at(part, "id")).as_str() == wanted
        || part.get("legacy_id").map(|id| versioning::py_str(id).as_str() == wanted).unwrap_or(false)).cloned()
}
