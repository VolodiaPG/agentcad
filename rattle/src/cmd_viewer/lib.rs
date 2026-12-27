//! The commands that show models: `view`, `viewer` and `parts view`.
pub mod models;
pub mod view;
pub mod viewer_cmd;
pub mod parts_view;

use base::json::{self, Json};
use project::{Ctx, Stop};
use viewer::config::Flags;

pub(crate) fn text(args: &cli::Args, name: &str) -> Option<String> { args.str(name).map(|s| s.to_string()) }
pub(crate) fn tri(args: &cli::Args, name: &str) -> Option<bool> { args.get(name).bool() }

/// The ViewerConfig options that `view` and `viewer` share.
pub(crate) fn flags(args: &cli::Args) -> Flags {
    Flags {
        config_json: text(args, "config_json"), mode: text(args, "viewer_mode"), camera_preset: text(args, "camera_preset"),
        isolate_ids: args.list("isolate_ids"), hide_ids: args.list("hide_ids"), focus_id: text(args, "focus_id"),
        isolate_group_ids: args.list("isolate_group_ids"), hide_group_ids: args.list("hide_group_ids"), focus_group_id: text(args, "focus_group_id"),
        ghost_rest: tri(args, "ghost_rest"), comments_open: tri(args, "comments_open"), spec_open: tri(args, "spec_open"),
        section_spec: text(args, "section_spec"), section_flip: tri(args, "section_flip"), label: text(args, "handoff_label"),
        note: text(args, "handoff_note"), entity_ids: args.list("entity_ids"),
    }
}

pub(crate) fn selected_entities(config: &Option<Json>) -> Vec<String> {
    config.as_ref().and_then(|c| c.get("handoff")).and_then(|h| h.get("selected_entity_ids"))
        .map(|v| v.items().iter().filter_map(|s| s.str().map(|s| s.to_string())).collect()).unwrap_or_default()
}

/// The error response of a command, with exit status 1.
pub(crate) fn refuse(ctx: &mut Ctx, command: &str, message: String, extra: Vec<(&str, Json)>) -> Stop {
    let mut payload = json::obj(vec![("command", command.into()), ("status", "error".into()), ("message", message.into())]);
    payload.update(json::obj(extra));
    ctx.fail(payload)
}
