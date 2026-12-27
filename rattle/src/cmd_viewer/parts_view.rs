//! `agentcad parts view` (commands/parts.py).
use crate::{refuse, text, tri};
use base::json::{self, Json};
use base::paths;
use cli::Args;
use project::{Ctx, Outcome, Stop};
use viewer::canonical::{self, existing_file, Context};
use viewer::config::{self, Flags};
use viewer::live::{self, Home};
use viewer::render::{self, Page};
use viewer::{proc, util};

/// `int(ref)`
fn integer(text: &str) -> Option<i64> {
    let clean = util::strip(text);
    let digits = clean.strip_prefix('+').or_else(|| clean.strip_prefix('-')).unwrap_or(clean);
    if digits.is_empty() || !digits.split('_').all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit())) { return None; }
    digits.replace('_', "").parse::<i64>().ok().map(|v| if clean.starts_with('-') { -v } else { v })
}

fn resolve_version(manifest: &Json, reference: &str) -> Option<Json> {
    let versions = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    let mut reference = reference.to_string();
    if reference.as_str() == "current" || reference.as_str() == "latest" {
        match manifest.get("current").filter(|c| c.truthy() && reference.as_str() == "current") {
            Some(current) => reference = util::str_of(current),
            None => return versions.iter().filter(|v| v.get("status").and_then(|s| s.str()) == Some("success")).last().cloned(),
        }
    }
    let number = integer(&reference).or_else(|| reference.strip_prefix('v').filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())).and_then(|r| r.parse().ok()));
    let path = util::strip(&reference).trim_matches('/').to_string();
    versions.iter().find(|v| {
        number.map(|n| v.get("version").and_then(|x| x.num()) == Some(n as f64)).unwrap_or(false)
            || v.get("label").and_then(|l| l.str()) == Some(reference.as_str())
            || v.get("path").map(|p| util::str_of(p)).unwrap_or_default().trim_matches('/') == path.as_str()
    }).cloned()
}

/// A part with the string id that agents refer to it by; older versions stored a number.
fn normalize_part(part: &Json, index: usize) -> Json {
    let mut out = part.clone();
    if out.get("id_source").is_none() {
        let raw = out.get("id").cloned().unwrap_or(Json::Int(index as i64));
        let id = match &raw { Json::Int(v) => format!("part_{}", v), Json::Bool(_) => format!("part_{}", util::str_of(&raw)), other => util::str_of(other) };
        out.set("legacy_id", raw);
        out.set("id", id.into());
        out.set("id_source", "legacy".into());
        out.set("version_local", true.into());
    }
    out
}

fn id_of(value: &Json) -> String { value.get("id").map(|i| util::str_of(i)).unwrap_or_else(|| "None".to_string()) }

fn groups_of(meta: &Json, parts: &[Json]) -> Vec<Json> {
    let stored = meta.get("groups").map(|v| v.items().to_vec()).unwrap_or_default();
    if !stored.is_empty() { return stored; }
    let mut groups: Vec<Json> = Vec::new();
    for part in parts {
        let group_id = match part.get("part_of").filter(|g| g.truthy()) { Some(g) => g.clone(), None => continue };
        let at = match groups.iter().position(|g| g.get("id") == Some(&group_id)) {
            Some(i) => i,
            None => {
                groups.push(json::obj(vec![("id", group_id.clone()), ("name", group_id.clone()), ("part_ids", Json::Arr(Vec::new()))]));
                groups.len() - 1
            }
        };
        if let Some(ids) = groups[at].get_mut("part_ids") { ids.push(part.get("id").cloned().unwrap_or(Json::Null)); }
        if let Some(color) = part.get("color").filter(|c| c.truthy()) {
            if groups[at].get("color").is_none() { groups[at].set("color", color.clone()); }
        }
    }
    groups
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values { if !out.iter().any(|v| *v == value) { out.push(value); } }
    out
}

fn parts_for_groups(groups: &[Json], wanted: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for group in groups {
        if !group.get("id").and_then(|i| i.str()).map(|i| wanted.iter().any(|w| w.as_str() == i)).unwrap_or(false) { continue; }
        for id in group.get("part_ids").map(|v| v.items().to_vec()).unwrap_or_default() { out.push(util::str_of(&id)); }
    }
    dedupe(out)
}

/// The ids that no item has, and every id there is.
fn check_ids(items: &[Json], ids: &[String]) -> (Vec<String>, Vec<String>) {
    let mut available: Vec<String> = dedupe(items.iter().map(|i| id_of(i)).collect());
    let missing = ids.iter().filter(|id| !available.iter().any(|a| a == *id)).cloned().collect();
    available.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    (missing, available)
}

fn slug(values: &[String]) -> String {
    let raw = values.iter().filter(|v| !v.is_empty()).cloned().collect::<Vec<String>>().join("_");
    let mut out = String::new();
    let mut replaced = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { out.push(c); replaced = false; }
        else if !replaced { out.push('_'); replaced = true; }
    }
    let slug: String = out.trim_matches(|c| c == '.' || c == '_' || c == '-').chars().take(80).collect();
    if slug.is_empty() { "all".to_string() } else { slug }
}

/// version.meta_value: the version's own metadata, then the manifest's entry.
fn pick(meta: &Json, entry: &Json, key: &str, fallback: &str) -> Json { meta.get(key).or_else(|| entry.get(fallback)).cloned().unwrap_or(Json::Null) }

fn base_response(manifest: &Json, entry: &Json, meta: &Json) -> Json {
    let mut out = json::obj(vec![
        ("project", manifest.get("name").cloned().unwrap_or(Json::Null)), ("version", pick(meta, entry, "version", "version")),
        ("label", pick(meta, entry, "label", "label")), ("version_status", pick(meta, entry, "status", "status")),
        ("path", entry.get("path").cloned().unwrap_or(Json::Null)),
    ]);
    for key in ["viewer", "viewer_glb", "script", "outputs"] {
        if let Some(value) = meta.get(key).filter(|v| v.truthy()) { out.set(key, value.clone()); }
    }
    out
}

fn fail(ctx: &mut Ctx, message: String, extra: Vec<(&str, Json)>) -> Stop { refuse(ctx, "parts", message, extra) }

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    if ctx.layout.configured() { ctx.layout.read_manifest(false)?; }
    ctx.layout.preflight()?;
    let manifest = ctx.manifest()?;
    let reference = args.str("ref").unwrap_or("").to_string();
    let entry = match resolve_version(&manifest, &reference) {
        Some(e) => e,
        None => return Err(fail(ctx, format!("Version '{}' not found.", reference), vec![("ref", reference.as_str().into())])),
    };
    let folder = ctx.layout.version_dir(&entry)?;
    let meta_path = folder.join("meta.json");
    let entry_field = |key: &str| entry.get(key).cloned().unwrap_or(Json::Null);
    if !meta_path.exists() {
        let message = format!("meta.json not found for version '{}'.", util::str_of(&entry_field("label")));
        return Err(fail(ctx, message, vec![("version", entry_field("version")), ("label", entry_field("label")), ("path", paths::text(&meta_path).into())]));
    }
    let meta = match util::read_json(&meta_path) {
        Ok(Some(m)) if m.is_obj() => m,
        _ => return Err(fail(ctx, format!("meta.json is not valid JSON: {}", paths::text(&meta_path)), vec![("path", paths::text(&meta_path).into())])),
    };
    let parts: Vec<Json> = meta.get("parts").map(|v| v.items().to_vec()).unwrap_or_default().iter().enumerate().map(|(i, p)| normalize_part(p, i)).collect();
    let groups = groups_of(&meta, &parts);
    let version = pick(&meta, &entry, "version", "version");
    let label = pick(&meta, &entry, "label", "label");
    let about = vec![("ref", Json::from(reference.as_str())), ("version", version.clone()), ("label", label.clone())];
    if parts.is_empty() { return Err(fail(ctx, format!("Version '{}' has no parts snapshot.", reference), about)); }

    let mut isolate = dedupe(args.list("isolate_ids"));
    let mut hide = dedupe(args.list("hide_ids"));
    let isolate_groups = dedupe(args.list("isolate_group_ids"));
    let hide_groups = dedupe(args.list("hide_group_ids"));
    let focus_group = text(args, "focus_group_id");
    let focus_group_named = focus_group.clone().filter(|g| !g.is_empty());
    let mut requested_groups = isolate_groups.clone();
    requested_groups.extend(hide_groups.clone());
    if let Some(g) = &focus_group_named { requested_groups.push(g.clone()); }
    let (missing, available) = check_ids(&groups, &requested_groups);
    if !missing.is_empty() {
        return Err(fail(ctx, "Unknown group id requested for review viewer.".to_string(),
            vec![("ref", reference.as_str().into()), ("missing_group_ids", json::arr(missing)), ("available_group_ids", json::arr(available))]));
    }
    isolate.extend(parts_for_groups(&groups, &isolate_groups));
    isolate = dedupe(isolate);
    hide.extend(parts_for_groups(&groups, &hide_groups));
    hide = dedupe(hide);
    let group_focus = match &focus_group_named { Some(g) => parts_for_groups(&groups, &[g.clone()]), None => Vec::new() };
    let focus: Option<String> = text(args, "focus_id").filter(|f| !f.is_empty()).or_else(|| group_focus.first().cloned());
    let mut requested = isolate.clone();
    requested.extend(hide.clone());
    if let Some(f) = focus.as_ref().filter(|f| !f.is_empty()) { requested.push(f.clone()); }
    let (missing, available) = check_ids(&parts, &requested);
    if !missing.is_empty() {
        return Err(fail(ctx, "Unknown part id requested for review viewer.".to_string(),
            vec![("ref", reference.as_str().into()), ("missing_ids", json::arr(missing)), ("available_ids", json::arr(available))]));
    }
    let viewer_glb = match meta.get("viewer_glb").filter(|v| v.truthy()) {
        Some(v) => v.clone(),
        None => return Err(fail(ctx, format!("Version '{}' has no viewer_glb artifact.", reference), about)),
    };
    let glb = ctx.layout.artifact_path(&util::str_of(&viewer_glb))?;
    if !glb.exists() {
        return Err(fail(ctx, format!("viewer_glb not found for version '{}'.", reference),
            vec![("ref", reference.as_str().into()), ("viewer_glb", viewer_glb), ("path", paths::text(&glb).into())]));
    }

    let ghost = args.flag("ghost_rest");
    let review_label = text(args, "review_label");
    let note = text(args, "note");
    let selected: Option<String> = focus.clone().filter(|f| !f.is_empty()).or_else(|| isolate.first().cloned());
    let review_state = json::obj(vec![
        ("mode", "part-review".into()), ("source", "agentcad parts view".into()), ("temporary", true.into()), ("persisted", false.into()),
        ("version", version.clone()), ("label", label.clone()), ("review_label", review_label.clone().into()), ("note", note.clone().into()),
        ("selected", selected.clone().into()), ("focus", focus.clone().into()), ("isolated", json::arr(isolate.clone())), ("hidden", json::arr(hide.clone())),
        ("isolated_groups", json::arr(isolate_groups.clone())), ("hidden_groups", json::arr(hide_groups.clone())),
        ("focus_group", focus_group.clone().into()), ("ghost_rest", ghost.into()),
    ]);
    let built = config::build(&Flags {
        config_json: text(args, "config_json"), mode: None, camera_preset: text(args, "camera_preset"), isolate_ids: isolate.clone(), hide_ids: hide.clone(),
        focus_id: focus.clone(), isolate_group_ids: isolate_groups.clone(), hide_group_ids: hide_groups.clone(), focus_group_id: focus_group.clone(),
        ghost_rest: Some(ghost), comments_open: tri(args, "comments_open"), spec_open: None, section_spec: text(args, "section_spec"),
        section_flip: tri(args, "section_flip"), label: review_label.clone(), note: note.clone(), entity_ids: Vec::new(),
    });
    let viewer_config = match built {
        Ok(c) => c,
        Err(e) => return Err(fail(ctx, e, vec![("ref", reference.as_str().into())])),
    };

    let review_named = review_label.clone().filter(|l| !l.is_empty());
    let mut name = vec!["parts_review".to_string()];
    match &review_named {
        Some(l) => name.push(l.clone()),
        None => {
            for (word, ids) in [("isolate", &isolate), ("hide", &hide), ("isolate_group", &isolate_groups), ("hide_group", &hide_groups)] {
                if !ids.is_empty() { name.push(word.to_string()); name.extend(ids.clone()); }
            }
            if let Some(f) = focus.as_ref().filter(|f| !f.is_empty()) { name.push("focus".to_string()); name.push(f.clone()); }
            if ghost { name.push("ghost".to_string()); }
        }
    }
    let html = folder.join(format!("{}.html", slug(&name)));
    let shown = util::str_of(&label);
    let viewer_label = match &review_named { Some(l) => format!("{} \u{b7} {}", shown, l), None => format!("{} parts", shown) };
    let home = Home::for_layout(&ctx.layout)?;
    let view_id = live::make_view_id();
    let context = canonical::build_viewer_context(&home, &Context {
        root: Some(ctx.layout.build_root.clone()), label: Some(label.clone()).filter(|l| !l.is_null()), kind: "parts_view".to_string(),
        version: Some(version.clone()).filter(|v| !v.is_null()), view_id: Some(view_id.clone()),
        models: Some(json::obj(vec![("a", json::obj(vec![("version", version.clone()), ("label", label.clone())]))])), ensure_live_url: true,
        ..Context::default()
    });
    let context = match context { Ok(c) => c, Err(e) => return Err(fail(ctx, e, vec![])) };
    let page = Page {
        glb_a: Some(glb), label_a: Some(viewer_label.clone()),
        preview_png: existing_file(folder.join("preview.png")), diff_side_png: existing_file(folder.join("diff_side.png")),
        diff_overlay_png: existing_file(folder.join("diff_overlay.png")), diff_volume_png: existing_file(folder.join("diff_volume.png")),
        parts: parts.clone(), groups: groups.clone(), part_review: Some(review_state.clone()), viewer_context: Some(context),
        viewer_config: viewer_config.clone(), ..Page::default()
    };
    if let Err(e) = render::render_unified(&html, &page) { return Err(fail(ctx, e, vec![])); }

    let snapshot_url = util::as_uri(&html);
    let mut metadata = json::obj(vec![("version", version.clone()), ("version_label", label.clone())]);
    if let Some(c) = &viewer_config { metadata.set("viewer_config", c.clone()); }
    let open = args.flag("open_browser");
    let project_viewer = live::handoff_view(&home, &ctx.layout.build_root, &html, &viewer_label, "parts_view", Some(&view_id), &metadata, open, false);
    let canonical_url = project_viewer.get("url").filter(|u| u.truthy()).cloned();
    let url = canonical_url.clone().unwrap_or_else(|| snapshot_url.as_str().into());
    if open && canonical_url.is_none() { proc::open_browser(&snapshot_url); }

    let relative = ctx.layout.response_path(&html);
    let handoff_label = review_named.clone().unwrap_or_else(|| "part review".to_string());
    let message = if canonical_url.is_some() {
        format!("Open this live {} viewer to inspect {} and leave persistent comments. Part visibility is temporary; submitted review comments are saved.", handoff_label, shown)
    } else {
        format!("Open this temporary {} snapshot to inspect {}. Browser changes are not saved. Run `agentcad viewer open` for persistent comments.", handoff_label, shown)
    };
    let mut ids: Vec<String> = Vec::new();
    if let Some(s) = &selected { ids.push(s.clone()); }
    ids.extend(isolate.clone());
    let ids = dedupe(ids.into_iter().filter(|i| !i.is_empty()).collect());

    let mut response = json::obj(vec![("command", "parts view".into()), ("status", "success".into())]);
    response.update(base_response(&manifest, &entry, &meta));
    let capabilities = canonical::viewer_capabilities(&project_viewer, false, true, true, false);
    let context = canonical::viewer_handoff_context(&ctx.layout, &version, None, &label, None, &ids);
    response.update(json::obj(vec![
        ("temporary", true.into()), ("persisted", false.into()), ("lifecycle", "temporary".into()), ("review_viewer", relative.as_str().into()),
        ("url", url.clone()), ("snapshot_url", snapshot_url.as_str().into()), ("project_viewer", project_viewer),
        ("viewer_capabilities", capabilities), ("context", context), ("part_review", review_state),
        ("viewer_config", viewer_config.into()),
        ("handoff", json::obj(vec![
            ("kind", "temporary_part_review".into()), ("label", review_label.into()), ("note", note.into()), ("viewer", relative.into()),
            ("url", url), ("snapshot_url", snapshot_url.into()), ("message", message.into()), ("temporary", true.into()), ("persisted", false.into()),
        ])),
    ]));
    if !groups.is_empty() { response.set("groups", Json::Arr(groups)); }
    ctx.emit(response);
    Ok(())
}
