//! `agentcad changes list|show|compare|restore|repair` (commands/changes.py). The script run of a repair is not
//! ported.
use base::json::{self, Json};
use base::{paths, shlex};
use changes_core::experimental;
use changes_core::history::ChangeHistory;
use changes_core::recovery::{RecoveryRequest, Tools};
use changes_core::requests::Reply;
use cli::Args;
use project::{Ctx, Outcome, Stop};
use versioning::{Error, Kind};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn enabled(ctx: &Ctx) -> bool { ctx.argv.iter().any(|a| a.as_str() == experimental::FLAG) }

fn action_name(ctx: &Ctx) -> String {
    ctx.argv.iter().find(|a| matches!(a.as_str(), "list" | "show" | "compare" | "restore" | "repair")).cloned().unwrap_or_default()
}

/// `ChangesGroup.invoke`: every error of a subcommand has the same shape.
fn stop(ctx: &mut Ctx, error: Error) -> Stop {
    if error.kind == Kind::Unported { return Stop::Defer; }
    let mut payload = if error.kind == Kind::Project {
        project::Fault::new(&error.reason, error.message, error.suggestion).payload("changes")
    } else {
        json::obj(vec![("command", "changes".into()), ("status", "error".into()), ("reason", "change_history_unavailable".into()),
            ("message", error.message.into()),
            ("suggestion", "Inspect the selected build directory and retained evidence; see agentcad docs changes.".into())])
    };
    payload.set("action", action_name(ctx).into());
    payload.set("current_advanced", false.into());
    payload.set("more_at", "agentcad docs changes".into());
    let on = enabled(ctx);
    experimental::emit(ctx, payload, on);
    Stop::Exit(1)
}

fn fault(ctx: &mut Ctx, fault: project::Fault) -> Stop { stop(ctx, Error::from(fault)) }

/// The checks of `project_options`.
fn options(ctx: &mut Ctx, writes: bool) -> Result<(), Stop> {
    // Python leaves no session log line for this group.
    ctx.quiet = true;
    if !enabled(ctx) { return Err(stop(ctx, experimental::required(experimental::DEFAULT_REQUIRED))); }
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() {
        if let Err(f) = ctx.layout.read_manifest(false) { return Err(fault(ctx, f)); }
    }
    if writes { if let Err(f) = ctx.layout.preflight() { return Err(fault(ctx, f)); } }
    Ok(())
}

fn load_manifest(ctx: &mut Ctx) -> Result<(), Stop> {
    let on = enabled(ctx);
    // An error of the manifest itself has the group's shape, and a missing one does not.
    if ctx.layout.manifest_path().exists() || ctx.layout.configured() {
        if let Err(f) = ctx.layout.read_manifest(false) { return Err(fault(ctx, f)); }
    }
    experimental::manifest(ctx, on).map(|_| ())
}

fn root(ctx: &Ctx) -> String {
    if ctx.layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&ctx.layout.build_root))) } else { String::new() }
}

fn emit(ctx: &mut Ctx, action: &str, result: Json, actions: Vec<String>) {
    let mut out = json::obj(vec![("command", "changes".into()), ("action", action.into()), ("status", "success".into()), ("current_advanced", false.into())]);
    out.update(result);
    if !actions.is_empty() { out.set("next_actions", json::arr(actions)); }
    out.set("more_at", "agentcad docs changes".into());
    experimental::emit(ctx, out, true);
}

fn text<'a>(args: &'a Args, name: &str) -> &'a str { args.str(name).unwrap_or("") }

pub fn list(ctx: &mut Ctx, args: &Args) -> Outcome {
    options(ctx, false)?;
    load_manifest(ctx)?;
    let history = ChangeHistory::new(&ctx.layout.build_root);
    let result = match history.list(args.int("limit").unwrap_or(20), args.str("before")) { Ok(r) => r, Err(e) => return Err(stop(ctx, e)) };
    let actions = match at(&result, "changes").items().first() {
        Some(first) => vec![format!("agentcad changes show {}{} — inspect the saved attempt", versioning::py_str(at(first, "revision_id")), root(ctx))],
        None => Vec::new(),
    };
    emit(ctx, "list", result, actions);
    Ok(())
}

pub fn show(ctx: &mut Ctx, args: &Args) -> Outcome {
    options(ctx, false)?;
    load_manifest(ctx)?;
    let history = ChangeHistory::new(&ctx.layout.build_root);
    let mut result = match history.show(text(args, "revision")) { Ok(r) => r, Err(e) => return Err(stop(ctx, e)) };
    if at(&result, "promotions").truthy() {
        result.set("notes", json::arr(vec!["Checks are the latest saved evidence; promotion receipts preserve their original decision and evidence. A later passing check does not reopen a final refusal."]));
    }
    let revision = versioning::py_str(at(at(&result, "change"), "revision_id"));
    let mut actions = vec![format!("agentcad check-spec {}{} — inspect the pinned check receipt", revision, root(ctx))];
    if at(&result, "geometry").truthy() {
        actions.insert(0, format!("agentcad view {}{} — open this fixed candidate snapshot", revision, root(ctx)));
    }
    emit(ctx, "show", result, actions);
    Ok(())
}

pub fn compare(ctx: &mut Ctx, args: &Args) -> Outcome {
    options(ctx, false)?;
    load_manifest(ctx)?;
    let history = ChangeHistory::new(&ctx.layout.build_root);
    let result = match history.compare(text(args, "baseline"), text(args, "revision")) { Ok(r) => r, Err(e) => return Err(stop(ctx, e)) };
    let geometry = at(&result, "geometry_comparison");
    let (before, after) = (at(geometry, "baseline"), at(geometry, "candidate"));
    let actions = if before.truthy() && after.truthy() {
        let quoted = format!("{} {}", shlex::quote(&versioning::py_str(at(before, "path"))), shlex::quote(&versioning::py_str(at(after, "path"))));
        vec![format!("agentcad diff {} --no-daemon{} — compare the exact saved occupied geometry", quoted, root(ctx))]
    } else {
        vec![format!("agentcad changes show {}{} — inspect retained source and failure evidence",
            versioning::py_str(at(at(&result, "candidate"), "revision_id")), root(ctx))]
    };
    emit(ctx, "compare", result, actions);
    Ok(())
}

fn finish(ctx: &mut Ctx, reply: Reply) -> Outcome {
    experimental::emit(ctx, reply.payload, true);
    if reply.code == 0 { Ok(()) } else { Err(Stop::Exit(reply.code as i32)) }
}

fn tools() -> Tools {
    Tools {
        measure: change_geometry::measure,
        validate: change_geometry::validate_file,
        enable: |layout| {
            // Optional viewer availability can't prevent a retained edit.
            if let Ok(home) = viewer::live::Home::for_layout(layout) { let _ = change_geometry::enable(&home, &layout.build_root); }
        },
        finish: |layout, revision, payload| change_geometry::finish_response(layout, &layout.build_root, revision, false, payload),
    }
}

fn recover(ctx: &mut Ctx, args: &Args, action: &str) -> Outcome {
    let status = args.flag("request_status");
    options(ctx, !status)?;
    load_manifest(ctx)?;
    let revision = args.str("revision");
    let source = args.str("source");
    let label = args.str("label");
    let params = args.str("params");
    let key = text(args, "idempotency_key");
    if status {
        if revision.is_some() || source.is_some() || label.is_some() || params.is_some() {
            return Err(stop(ctx, Error::project("recovery_status_options", "Status accepts only the key and build directory.",
                "Omit revision, source, label and params with --status.")));
        }
    } else if revision.is_none() || label.is_none() || (action == "repair" && source.is_none()) {
        return Err(stop(ctx, Error::project("recovery_inputs_required", "Supply a revision, --label, and an edited Python source for repair.",
            "See agentcad docs changes; use --status with a key to read an existing operation.")));
    }
    let mut request = match RecoveryRequest::new(ctx.layout.clone(), action, key) { Ok(r) => r, Err(e) => return Err(stop(ctx, e)) };
    let found = if status { request.status().map(|r| Some(r)) } else {
        request.check(revision.unwrap_or(""), source, label.unwrap_or(""), params)
    };
    match found {
        Ok(Some(reply)) => finish(ctx, reply),
        Ok(None) => {
            // A repair runs the edited script.
            if action != "restore" { return Err(Stop::Defer); }
            match request.restore(revision.unwrap_or(""), label.unwrap_or(""), &tools()) {
                Ok(reply) => finish(ctx, reply),
                Err(e) => Err(stop(ctx, e)),
            }
        }
        Err(e) => Err(stop(ctx, e)),
    }
}

pub fn restore(ctx: &mut Ctx, args: &Args) -> Outcome { recover(ctx, args, "restore") }

pub fn repair(ctx: &mut Ctx, args: &Args) -> Outcome { recover(ctx, args, "repair") }
