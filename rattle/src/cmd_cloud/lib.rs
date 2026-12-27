//! The `cloud ...` commands (commands/cloud.py). All network behavior is in the `cloud` crate.
use base::json::Json;
use cli::Args;
use cloud::client::cloud_call;
use project::{Ctx, Outcome, Stop};

/// These responses carry no project fields, and Python leaves no line in the session log for them.
fn emit_result(result: Json) -> Outcome {
    project::say(&result.dumps());
    if matches!(result.get("status").and_then(|s| s.str()), Some("error") | Some("failed")) { return Err(Stop::Exit(1)); }
    Ok(())
}

/// Calls an operation with the named parameters of the command line, under the method's argument names.
fn emit(operation: &str, args: &Args, names: &[(&str, &str)], extra: Vec<(&str, Json)>) -> Outcome {
    let mut given = Json::Obj(Vec::new());
    for (argument, parameter) in names { given.set(argument, args.get(parameter).clone()); }
    for (key, value) in extra { given.set(key, value); }
    emit_result(cloud_call(operation, "remote_cli", &given))
}

fn plain(operation: &str, args: &Args, names: &[&str]) -> Outcome {
    let pairs: Vec<(&str, &str)> = names.iter().map(|n| (*n, *n)).collect();
    emit(operation, args, &pairs, Vec::new())
}

pub fn projects_create(_: &mut Ctx, args: &Args) -> Outcome { plain("create_project", args, &["name", "runtime"]) }
pub fn projects_list(_: &mut Ctx, args: &Args) -> Outcome { plain("projects", args, &[]) }
pub fn projects_get(_: &mut Ctx, args: &Args) -> Outcome { plain("project", args, &["project"]) }

pub fn run(_: &mut Ctx, args: &Args) -> Outcome {
    let glb = args.str("mesh_format") == Some("glb");
    emit("run", args, &[("project", "project"), ("script", "script"), ("label", "label"), ("idempotency_key", "idempotency_key"), ("cwd", "cwd")],
        vec![("export_glb", glb.into())])
}

pub fn import(_: &mut Ctx, args: &Args) -> Outcome { plain("import_step", args, &["project", "file", "idempotency_key", "cwd"]) }
pub fn measure(_: &mut Ctx, args: &Args) -> Outcome { plain("measure", args, &["project", "version"]) }
pub fn inspect(_: &mut Ctx, args: &Args) -> Outcome {
    plain("inspect", args, &["project", "version", "ids", "summary", "limit", "validate_only", "idempotency_key"])
}
pub fn check_spec(_: &mut Ctx, args: &Args) -> Outcome { plain("check_spec", args, &["project", "version", "spec_file", "idempotency_key", "cwd"]) }
pub fn render(_: &mut Ctx, args: &Args) -> Outcome { plain("render", args, &["project", "version", "idempotency_key"]) }
pub fn diff(_: &mut Ctx, args: &Args) -> Outcome { plain("diff", args, &["project", "from_version", "to_version", "idempotency_key"]) }

pub fn export(_: &mut Ctx, args: &Args) -> Outcome {
    let formats: Vec<String> = args.str("formats").unwrap_or("").split(',').map(|f| f.trim().to_string()).collect();
    emit("export", args, &[("project", "project"), ("version", "version"), ("idempotency_key", "idempotency_key")],
        vec![("formats", base::json::arr(formats))])
}

pub fn job(_: &mut Ctx, args: &Args) -> Outcome {
    let seconds = match args.int("wait_seconds") { Some(v) => v, None => if args.flag("wait") { 30 } else { 0 } };
    emit("job", args, &[("project", "project"), ("job", "job"), ("experimental_changes", "experimental_changes")],
        vec![("wait_seconds", Json::Int(seconds))])
}

pub fn download(_: &mut Ctx, args: &Args) -> Outcome {
    plain("download", args, &["project", "destination", "job", "kind", "version", "path", "overwrite", "cwd"])
}
pub fn activity(_: &mut Ctx, args: &Args) -> Outcome { plain("activity", args, &["limit", "cursor"]) }

/// Click drops ANSI escape sequences when the output is not a terminal.
fn without_styles(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let at = match rest.find("\u{1b}[") { Some(a) => a, None => break };
        let after = &rest[at + 2..];
        let skip = after.find(|c: char| !(c.is_ascii_digit() || c == ';' || c == '?')).unwrap_or(after.len());
        match after[skip..].chars().next() {
            Some(c) if c.is_ascii_alphabetic() => { out.push_str(&rest[..at]); rest = &after[skip + 1..]; }
            _ => { out.push_str(&rest[..at + 2]); rest = after; }
        }
    }
    out.push_str(rest);
    out
}

unsafe extern "C" { fn ac_stdout_is_terminal() -> i32; }

pub fn docs(_: &mut Ctx, args: &Args) -> Outcome {
    let result = cloud::docs::read(args.str("page"));
    if result.get("status").and_then(|s| s.str()) == Some("error") || args.str("output_format") != Some("markdown") {
        return emit_result(result);
    }
    let content = match result.get("content").and_then(|c| c.str()) {
        Some(c) => c.to_string(),
        None => {
            let pages: Vec<String> = result.get("pages").map(|p| p.items()).unwrap_or(&[]).iter().map(|item| {
                let text = |k: &str| item.get(k).and_then(|v| v.str()).unwrap_or("").to_string();
                format!("- {}: {} ({})\n  {}", text("id"), text("title"), text("availability"), text("url"))
            }).collect();
            format!("# Cloud guides\n\n{}", pages.join("\n"))
        }
    };
    let mut shown = if unsafe { ac_stdout_is_terminal() } != 0 { content.clone() } else { without_styles(&content) };
    if !content.ends_with('\n') { shown.push('\n'); }
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(shown.as_bytes());
    let _ = out.flush();
    Ok(())
}

pub fn billing_prices(_: &mut Ctx, args: &Args) -> Outcome { plain("billing_prices", args, &[]) }
pub fn billing_status(_: &mut Ctx, args: &Args) -> Outcome { plain("billing", args, &[]) }
pub fn billing_statement(_: &mut Ctx, args: &Args) -> Outcome { plain("billing_statement", args, &["limit", "before"]) }

pub fn billing_top_up(_: &mut Ctx, args: &Args) -> Outcome {
    let given = base::json::obj(vec![("amount_usd", args.get("amount_usd").clone()), ("idempotency_key", args.get("idempotency_key").clone()),
        ("accepted_credit_terms_version", args.get("accept_credit_terms").clone()), ("test_mode", args.get("test_mode").clone())]);
    let mut result = cloud_call("billing_top_up", "remote_cli", &given);
    if result.get("status").and_then(|s| s.str()) == Some("success") {
        let link = result.get("checkout_url").and_then(|u| u.str()).map(|u| u.to_string());
        let open_now = !args.flag("no_browser") && result.get("checkout_state").and_then(|s| s.str()) == Some("open");
        let opened = match link { Some(l) => open_now && browser::open(&l), None => false };
        result.set("browser_opened", opened.into());
    }
    emit_result(result)
}

pub fn billing_top_up_status(_: &mut Ctx, args: &Args) -> Outcome { plain("billing_top_up_status", args, &["top_up_id", "test_mode"]) }

pub fn changes_run(_: &mut Ctx, args: &Args) -> Outcome {
    plain("stage", args, &["project", "script", "label", "idempotency_key", "requirements_file", "experimental_changes", "cwd"])
}
pub fn changes_show(_: &mut Ctx, args: &Args) -> Outcome { plain("change", args, &["project", "revision", "experimental_changes"]) }
pub fn changes_download(_: &mut Ctx, args: &Args) -> Outcome {
    plain("change_download", args, &["project", "revision", "destination", "kind", "experimental_changes", "overwrite", "cwd"])
}

pub fn retention_status(_: &mut Ctx, args: &Args) -> Outcome { plain("retention", args, &[]) }

fn duration(args: &Args) -> Json {
    match args.str("after") {
        Some("1h") => Json::Int(3600),
        Some("1d") => Json::Int(86400),
        Some("7d") => Json::Int(604800),
        Some("30d") => Json::Int(2592000),
        _ => Json::Null,
    }
}

pub fn retention_preview(_: &mut Ctx, args: &Args) -> Outcome { emit("retention_preview", args, &[], vec![("delete_after_seconds", duration(args))]) }
pub fn retention_set(_: &mut Ctx, args: &Args) -> Outcome {
    emit("retention_set", args, &[("expected_revision", "revision"), ("confirmation", "confirm")], vec![("delete_after_seconds", duration(args))])
}
