//! The per-call opt-in to the change workflow (experimental_changes.py).
use crate::promotion::PromotionStore;
use crate::store::ChangeStore;
use base::json::{self, Json};
use std::path::Path;
use versioning::{need, Error, Result};

pub const FLAG: &str = "--experimental-changes";

pub fn required(message: &str) -> Error {
    Error::project("experimental_changes_required", message, &format!("Repeat this command with {} to explicitly opt in to the WIP change workflow.", FLAG))
}

pub const DEFAULT_REQUIRED: &str = "This change workflow is experimental and incomplete.";

/// Read only: an ordinary writer can't bypass a selected policy or candidate.
pub fn guard_history(root: &Path, enabled: bool) -> Result<()> {
    if enabled { return Ok(()); }
    let working = root.join(".agentcad/changes/working.json");
    let attempts = root.join(".agentcad/changes/attempts");
    if !working.exists() {
        if attempts.exists() && !versioning::entries(&attempts)?.is_empty() {
            return Err(required("Existing experimental attempts have no working selection; restore or inspect that state with the WIP flag."));
        }
        return Ok(());
    }
    match active(root) {
        Ok(true) => Err(required("This build history has experimental requirements or unpromoted work; an ordinary call cannot bypass them.")),
        Ok(false) => Ok(()),
        Err(e) => if e.caught() { Err(required(&format!("Cannot verify the existing experimental working state: {}", e.message))) } else { Err(e) },
    }
}

fn active(root: &Path) -> Result<bool> {
    let store = ChangeStore::new(root);
    let selection = store.state()?;
    let revision = match need(&selection, "revision_id")?.str() { Some(r) => r, None => return Ok(false) };
    let request = store.attempt(revision)?.read("request.json", "attempt_request")?;
    let promotions = PromotionStore::new(root);
    let manifest = promotions.manifest()?;
    let state = promotions.state(&manifest)?;
    let accepted = need(&state, "operations")?.entries().iter().any(|(_, op)| {
        let request = op.get("request");
        op.get("result").and_then(|r| r.get("outcome")).and_then(|o| o.str()) == Some("promoted")
            && request.and_then(|r| r.get("candidate")).and_then(|c| c.get("revision_id")).and_then(|r| r.str()) == Some(revision)
            && request.and_then(|r| r.get("selection_generation")).and_then(|g| g.int()) == selection.get("selection_generation").and_then(|g| g.int())
    });
    Ok(request.get("check_policy").map(|p| p.truthy()).unwrap_or(false) || !accepted)
}

/// `^(agentcad (?:changes (?:...)|run|import|...))(?=\s|$)`: the length of the command that the flag follows.
fn command_prefix(text: &str) -> Option<usize> {
    let commands = ["changes list", "changes show", "changes compare", "changes restore", "changes repair", "run", "import", "promote",
        "check-spec", "view", "viewer", "context", "recover"];
    let rest = text.strip_prefix("agentcad ")?;
    for command in commands {
        if let Some(after) = rest.strip_prefix(command) {
            if after.chars().next().map(|c| c.is_whitespace()).unwrap_or(true) { return Some(9 + command.len()); }
        }
    }
    None
}

fn action(value: Json) -> Json {
    match value {
        Json::Str(s) => {
            if !s.contains(FLAG) {
                if let Some(at) = command_prefix(&s) { return format!("{} {}{}", &s[..at], FLAG, &s[at..]).into(); }
            }
            Json::Str(s)
        }
        Json::Arr(items) => Json::Arr(items.into_iter().map(|v| action(v)).collect()),
        Json::Obj(items) => Json::Obj(items.into_iter().map(|(k, v)| (k, action(v))).collect()),
        other => other,
    }
}

fn visit(value: Json) -> Json {
    match value {
        Json::Obj(items) => {
            // Signed evidence keeps its exact contents.
            if items.iter().any(|(k, _)| k.as_str() == "content_sha256") && items.iter().any(|(k, _)| k.as_str() == "kind") { return Json::Obj(items); }
            Json::Obj(items.into_iter().map(|(k, v)| {
                let shown = if matches!(k.as_str(), "next_actions" | "suggestion" | "actions" | "mcp") { action(v) } else { visit(v) };
                (k, shown)
            }).collect())
        }
        Json::Arr(items) => Json::Arr(items.into_iter().map(|v| visit(v)).collect()),
        other => other,
    }
}

/// `present(payload)` for a call that opted in.
pub fn present(payload: Json) -> Json {
    let mut out = visit(payload);
    out.set("experimental_changes", json::obj(vec![("enabled", true.into()), ("status", "work_in_progress".into())]));
    out
}

/// Prints a response of a command that takes the flag.
pub fn emit(ctx: &mut project::Ctx, payload: Json, enabled: bool) {
    ctx.emit(if enabled { present(payload) } else { payload });
}

/// Ends a command as Python ends an error that leaves it: a project error is printed without a session log line,
/// and anything unported goes to Python.
pub fn stop(ctx: &mut project::Ctx, error: Error, enabled: bool) -> project::Stop {
    if error.kind == versioning::Kind::Unported { return project::Stop::Defer; }
    let command = ctx.command.clone();
    let payload = if error.reason.as_str() == "promotion_refused" && error.data.is_some() {
        crate::promotion::refused_payload(&command, &error)
    } else if error.kind == versioning::Kind::Project {
        project::Fault::new(&error.reason, error.message.clone(), error.suggestion.clone()).payload(&command)
    } else {
        // Python stops with a traceback here.
        json::obj(vec![("command", command.into()), ("status", "error".into()), ("message", error.message.clone().into())])
    };
    ctx.quiet = true;
    emit(ctx, payload, enabled);
    project::Stop::Exit(1)
}

/// The same for the errors that `ctx` itself raises.
pub fn fault(ctx: &mut project::Ctx, fault: project::Fault, enabled: bool) -> project::Stop {
    let payload = fault.payload(&ctx.command);
    ctx.quiet = true;
    emit(ctx, payload, enabled);
    project::Stop::Exit(1)
}

/// `load_manifest(command=...)`, with the fields of an opted-in call on its error.
pub fn manifest(ctx: &mut project::Ctx, enabled: bool) -> std::result::Result<Json, project::Stop> {
    if !ctx.layout.manifest_path().exists() && !ctx.layout.configured() {
        let command = ctx.command.clone();
        emit(ctx, json::obj(vec![
            ("command", command.into()), ("status", "error".into()), ("message", "agentcad.json not found. Run 'agentcad init' first.".into()),
            ("next_actions", json::arr(vec!["agentcad init"])),
        ]), enabled);
        return Err(project::Stop::Exit(1));
    }
    match ctx.manifest() {
        Err(project::Stop::Fault(f)) => Err(fault(ctx, f, enabled)),
        other => other,
    }
}
