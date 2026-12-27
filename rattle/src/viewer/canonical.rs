//! What every preview embeds and reports (canonical_viewer.py).
use crate::live::{self, Home};
use crate::util::{self, resolve};
use base::json::{self, Json};
use base::paths;
use project::{Fault, Layout};
use std::path::{Path, PathBuf};

/// Refuses an uninitialized configured build root, or a bad manifest, before anything is written.
pub fn validate_project_for_view(layout: &Layout) -> Result<(), Fault> {
    if layout.manifest_path().exists() { layout.read_manifest(false)?; return Ok(()); }
    if layout.configured() { return Err(layout.missing_manifest()); }
    Ok(())
}

pub struct Recorded {
    pub version: Json,
    pub label: Json,
    pub version_dir: PathBuf,
    pub glb: Option<PathBuf>,
    pub parts: Vec<Json>,
    pub groups: Vec<Json>,
    pub preview_png: Option<PathBuf>,
    pub diff_side_png: Option<PathBuf>,
    pub diff_overlay_png: Option<PathBuf>,
    pub diff_volume_png: Option<PathBuf>,
}

pub fn existing_file(path: PathBuf) -> Option<PathBuf> { if path.is_file() { Some(path) } else { None } }

/// The assets of the recorded version that holds `file`.
pub fn resolve_recorded_version_assets(layout: &Layout, file: &str) -> Option<Recorded> {
    if !layout.manifest_path().is_file() { return None; }
    let target = resolve(Path::new(file));
    let manifest = layout.read_manifest(false).ok()?;
    let versions = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    for entry in versions.iter().rev() {
        let version_dir = match layout.version_dir(entry) { Ok(d) => d, Err(_) => continue };
        if !paths::is_relative_to(&target, &version_dir) { continue; }
        let meta = util::read_json(&version_dir.join("meta.json")).ok().flatten().unwrap_or_else(|| json::obj(vec![]));
        let list = |key: &str| meta.get(key).map(|v| v.items().to_vec()).unwrap_or_default();
        let field = |key: &str| meta.get(key).or_else(|| entry.get(key)).cloned().unwrap_or(Json::Null);
        return Some(Recorded {
            version: field("version"), label: field("label"),
            glb: existing_file(version_dir.join("output.glb")), parts: list("parts"), groups: list("groups"),
            preview_png: existing_file(version_dir.join("preview.png")), diff_side_png: existing_file(version_dir.join("diff_side.png")),
            diff_overlay_png: existing_file(version_dir.join("diff_overlay.png")), diff_volume_png: existing_file(version_dir.join("diff_volume.png")),
            version_dir,
        });
    }
    None
}

/// The arguments of `build_viewer_context`. A null or None is left out.
#[derive(Default)]
pub struct Context {
    pub root: Option<PathBuf>,
    pub label: Option<Json>,
    pub kind: String,
    pub version: Option<Json>,
    pub revision_id: Option<String>,
    pub receipt_sha256: Option<String>,
    pub view_id: Option<String>,
    pub source: Option<String>,
    pub models: Option<Json>,
    pub live_url: Option<String>,
    pub ensure_live_url: bool,
}

/// The `VIEWER_CONTEXT` that viewer.html embeds.
pub fn build_viewer_context(home: &Home, args: &Context) -> Result<Json, String> {
    let mut url = args.live_url.clone();
    if url.is_none() {
        if let Some(root) = &args.root {
            if args.ensure_live_url { let _ = live::ensure_service(home); }
            let version = if args.kind.as_str() == "version" { args.version.as_ref() } else { None };
            url = live::live_project_url(home, root, args.view_id.as_ref().map(|s| s.as_str()), args.revision_id.as_ref().map(|s| s.as_str()), version)?;
        }
    }
    let mut context = json::obj(vec![("kind", args.kind.as_str().into())]);
    let mut model = json::obj(vec![]);
    if let Some(v) = &args.version { context.set("version", v.clone()); model.set("version", v.clone()); }
    if let Some(v) = &args.revision_id { context.set("revision_id", v.as_str().into()); model.set("revision_id", v.as_str().into()); }
    if let Some(v) = &args.receipt_sha256 { context.set("receipt_sha256", v.as_str().into()); model.set("receipt_sha256", v.as_str().into()); }
    if let Some(v) = &args.label { context.set("label", v.clone()); model.set("label", v.clone()); }
    if let Some(v) = &args.source { context.set("source", v.as_str().into()); model.set("source", v.as_str().into()); }
    if let Some(root) = &args.root { context.set("project_root", paths::text(&resolve(root)).into()); }
    if let Some(u) = url { context.set("live_url", u.into()); }
    context.set("models", match &args.models { Some(m) => m.clone(), None => json::obj(vec![("a", model)]) });
    Ok(context)
}

pub fn viewer_capabilities(project_viewer: &Json, has_b: bool, has_parts: bool, has_agent_view: bool, has_review: bool) -> Json {
    let live_ok = project_viewer.get("url").map(|u| u.truthy()).unwrap_or(false) && project_viewer.get("status").and_then(|s| s.str()) != Some("unavailable");
    let mut modes = vec!["single-a"];
    if has_b { modes.push("single-b"); modes.push("side-by-side"); modes.push("overlay"); }
    if has_agent_view { modes.push("agent-view"); }
    if has_parts { modes.push("parts"); }
    if has_review { modes.push("spec"); }
    let comments = live_ok && project_viewer.get("comments_enabled").map(|c| c.truthy()).unwrap_or(true);
    json::obj(vec![("canonical", live_ok.into()), ("live_updates", live_ok.into()), ("configurable", live_ok.into()),
        ("comments_enabled", comments.into()), ("available_modes", json::arr(modes))])
}

/// Which project, model and selection a handoff is about.
pub fn viewer_handoff_context(layout: &Layout, version: &Json, revision_id: Option<&str>, label: &Json, source: Option<&str>, selected_ids: &[String]) -> Json {
    let mut out = json::obj(vec![("project_root", paths::text(&layout.project_root).into()), ("build_root", paths::text(&layout.build_root).into())]);
    if !version.is_null() { out.set("version", version.clone()); }
    if let Some(r) = revision_id { out.set("revision_id", r.into()); }
    if !label.is_null() { out.set("label", label.clone()); }
    if let Some(s) = source { out.set("source", s.into()); }
    if !selected_ids.is_empty() { out.set("selected_ids", json::arr(selected_ids.to_vec())); }
    out
}
