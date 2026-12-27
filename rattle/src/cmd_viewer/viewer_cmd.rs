//! `agentcad viewer` (commands/viewer.py).
use crate::{flags, selected_entities};
use base::json::{self, Json};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use viewer::live::{self, Home};
use viewer::{canonical, config, util};

/// What the project's viewer shows now, for the capabilities and the handoff context.
struct Active { version: Json, label: Json, revision_id: Json, has_b: bool, has_parts: bool, has_agent_view: bool, has_review: bool }

fn active(ctx: &Ctx, home: &Home) -> Result<Active, String> {
    let record = if home.has_config() { live::record(home, &live::project_token(home, &ctx.layout.build_root)?)? } else { json::obj(vec![]) };
    let shown = ["active", "latest", "last_view"].iter().filter_map(|k| record.get(k)).find(|v| v.truthy()).cloned().unwrap_or_else(|| json::obj(vec![]));
    let field = |key: &str| shown.get(key).cloned().unwrap_or(Json::Null);
    let kind = shown.get("kind").and_then(|k| k.str()).unwrap_or("");
    let mut out = Active { version: field("version"), label: field("label"), revision_id: field("revision_id"), has_b: kind == "diff",
        has_parts: kind == "parts_view", has_agent_view: kind == "parts_view", has_review: field("revision_id").truthy() };
    if !out.version.is_null() && ctx.layout.manifest_path().is_file() {
        // Whatever is wrong here leaves what the record says.
        if let Ok(manifest) = ctx.layout.read_manifest(false) {
            let versions = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
            let entry = versions.iter().rev().find(|v| match (v.get("version").and_then(|n| n.num()), out.version.num()) {
                (Some(a), Some(b)) => a == b,
                _ => v.get("version") == Some(&out.version),
            });
            if let Some(entry) = entry {
                if let Ok(folder) = ctx.layout.version_dir(entry) {
                    if let Ok(meta) = util::read_json(&folder.join("meta.json")) {
                        let meta = meta.unwrap_or_else(|| json::obj(vec![]));
                        if meta.get("viewer_context").and_then(|c| c.get("models")).and_then(|m| m.get("b")).is_some() { out.has_b = true; }
                        if meta.get("parts").map(|p| p.truthy()).unwrap_or(false) { out.has_parts = true; }
                        if ["preview.png", "diff_side.png", "diff_overlay.png", "diff_volume.png"].iter().any(|n| folder.join(n).is_file()) { out.has_agent_view = true; }
                        if !out.label.truthy() {
                            out.label = meta.get("label").filter(|l| l.truthy()).or_else(|| entry.get("label")).cloned().unwrap_or(Json::Null);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

enum Fail { Message(String), Stop(Stop) }
impl From<String> for Fail { fn from(m: String) -> Fail { Fail::Message(m) } }

fn say(message: &str) -> Fail { Fail::Message(message.to_string()) }

fn respond(ctx: &mut Ctx, args: &Args) -> Result<Json, Fail> {
    let action = args.str("action").unwrap_or("open").to_string();
    let viewer_config = config::build(&flags(args))?;
    let reset = args.flag("reset_config");
    let configures = viewer_config.is_some() || reset;
    if reset && viewer_config.is_some() { return Err(say("Cannot combine --reset-config with viewer configuration options.")); }
    let reading = action.as_str() == "status" || action.as_str() == "stop";
    if reading && configures { return Err(Fail::Message(format!("Viewer configuration options require 'viewer configure' or 'viewer open', not 'viewer {}'.", action))); }
    if action.as_str() == "configure" && !configures {
        return Err(say("Provide at least one configuration option (such as --mode, --camera, --comments-open, --config-json) or --reset-config."));
    }
    let home = match Home::for_layout(&ctx.layout) { Ok(h) => h, Err(f) => return Err(Fail::Stop(f.into())) };
    let root = ctx.layout.build_root.clone();
    if !reading {
        // The change workflow's guard over its own history is Python's to judge.
        let changes = root.join(".agentcad/changes");
        if changes.join("working.json").exists() || changes.join("attempts").exists() { return Err(Fail::Stop(Stop::Defer)); }
        if home.has_config() {
            let record = live::record(&home, &live::project_token(&home, &root)?)?;
            if record.get("experimental_changes").map(|v| v.truthy()).unwrap_or(false) { return Err(Fail::Stop(Stop::Defer)); }
        }
    }
    if action.as_str() == "status" {
        ctx.quiet = true;
        if !home.has_config() { return Ok(json::obj(vec![("running", false.into()), ("port", Json::Null)])); }
        let mut result = live::service_status(&home, true)?;
        let record = live::record(&home, &live::project_token(&home, &root)?)?;
        if let Some(c) = record.some("viewer_config") { result.set("viewer_config", c.clone()); }
        return Ok(result);
    }
    if action.as_str() == "stop" { return Ok(live::stop_service(&home)?); }
    let mut result = if action.as_str() == "configure" {
        live::configure_project(&home, &root, viewer_config.as_ref(), args.flag("open_browser"), reset)?
    } else if configures {
        live::configure_project(&home, &root, viewer_config.as_ref(), true, reset)?
    } else {
        live::open_project(&home, &root)?
    };
    let shown = active(ctx, &home)?;
    let capabilities = canonical::viewer_capabilities(&result, shown.has_b, shown.has_parts, shown.has_agent_view, shown.has_review);
    result.set("viewer_capabilities", capabilities);
    let revision = shown.revision_id.str().map(|s| s.to_string());
    let context = canonical::viewer_handoff_context(&ctx.layout, &shown.version, revision.as_ref().map(|s| s.as_str()), &shown.label, None, &selected_entities(&viewer_config));
    result.set("context", context);
    Ok(result)
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    if args.flag("experimental_changes") || args.str("revision").is_some() { return Err(Stop::Defer); }
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() { ctx.layout.read_manifest(false)?; }
    let mut response = json::obj(vec![("command", "viewer".into())]);
    match respond(ctx, args) {
        Ok(result) => {
            response.set("status", "success".into());
            response.update(result);
            ctx.emit(response);
            Ok(())
        }
        Err(Fail::Message(message)) => {
            response.set("status", "error".into());
            response.set("message", message.into());
            Err(ctx.fail(response))
        }
        Err(Fail::Stop(stop)) => Err(stop),
    }
}
