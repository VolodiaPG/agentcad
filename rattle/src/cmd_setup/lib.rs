//! `agentcad init`, `agentcad instructions show|install` and `agentcad skill show|install`.
use agent_setup::Failure;
use base::host::Lock;
use base::json::{self, Json};
use base::{paths, shlex};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// `_preferred_cad_input`: a STEP before a BREP, then by name.
fn preferred_input(root: &Path) -> Option<String> {
    let mut found: Vec<(i32, String, String)> = Vec::new();
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        let rank = match lower.rfind('.') {
            Some(at) if at > 0 => match &lower[at..] { ".step" | ".stp" => 0, ".brep" => 1, _ => continue },
            _ => continue,
        };
        if entry.path().is_file() { found.push((rank, lower, name)); }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.as_bytes().cmp(b.1.as_bytes())).then_with(|| a.2.as_bytes().cmp(b.2.as_bytes())));
    found.first().map(|f| f.2.clone())
}

/// Whether CadQuery is in the site-packages of the interpreter that goes with this program. False: ask Python.
fn has_cadquery() -> bool {
    let python = match std::env::var("AGENTCAD_PYTHON") {
        Ok(p) => PathBuf::from(p),
        Err(_) => match std::env::current_exe() { Ok(here) => paths::resolve(&here).with_file_name("python"), Err(_) => return false },
    };
    let lib = match python.parent().and_then(|bin| bin.parent()) { Some(p) => p.join("lib"), None => return false };
    ["python3.10", "python3.11", "python3.12"].iter().any(|v| lib.join(v).join("site-packages/cadquery/__init__.py").is_file())
}

/// `atomic_write_json`, whose temporary file only the owner can read.
fn write_manifest(path: &Path, value: &Json) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(".agentcad.json.{}.{}.tmp", std::process::id(), base::clock::now_ns()));
    let result = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)
        .and_then(|mut file| { file.write_all(format!("{}\n", value.dumps_indent(2)).as_bytes())?; file.sync_all() })
        .and_then(|_| std::fs::rename(&temporary, path));
    if result.is_err() { let _ = std::fs::remove_file(&temporary); }
    result
}

/// `_version_lock`. Ok(false): the manifest appeared while waiting.
fn create_manifest(ctx: &Ctx, manifest: &Json, force: bool) -> Result<bool, Stop> {
    let state = ctx.layout.build_root.join(".agentcad");
    let _held = Lock::acquire(&state.join("version-write.lock"), true).map_err(|_| Stop::Defer)?;
    let folder = state.join("version.lock");
    let marker = folder.join("os-owned");
    if marker.is_file() { let _ = std::fs::remove_file(&marker); let _ = std::fs::remove_dir(&folder); }
    // An older writer holds the empty folder; Python knows when that claim is stale.
    if std::fs::create_dir(&folder).is_err() { return Err(Stop::Defer); }
    let _ = std::fs::write(&marker, std::process::id().to_string());
    let path = ctx.layout.manifest_path();
    let result = if path.exists() && !force { Ok(false) } else { write_manifest(&path, manifest).map(|_| true) };
    let _ = std::fs::remove_file(&marker);
    let _ = std::fs::remove_dir(&folder);
    result.map_err(|_| Stop::Defer)
}

pub fn init(ctx: &mut Ctx, args: &Args) -> Outcome {
    let manifest_path = ctx.layout.manifest_path();
    let force = args.flag("force");
    if manifest_path.is_dir() { return Err(Stop::Defer); }
    agent_setup::preflight(ctx)?;
    if manifest_path.exists() && !force {
        return Err(ctx.fail(json::obj(vec![
            ("command", "init".into()), ("status", "error".into()), ("message", "agentcad.json already exists".into()),
            ("suggestion", "The project is already initialized. Run `agentcad context` to see its state and agent-guide status, or `agentcad instructions install` to refresh the agent guide. Pass --force only to recreate agentcad.json and start over.".into()),
        ])));
    }
    let chosen = args.str("runtime");
    if chosen == Some("cadquery") && !has_cadquery() { return Err(Stop::Defer); }
    let skip = args.flag("no_agent_setup");
    let root = ctx.layout.project_root.clone();
    if !skip && agent_setup::needs_python(&root) { return Err(Stop::Defer); }
    let name = match args.str("name") {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
    };
    let runtime = chosen.unwrap_or("build123d").to_string();
    let mut manifest = json::obj(vec![
        ("name", name.as_str().into()), ("version", data::version().into()), ("created", base::clock::utc_iso().into()),
        ("runtime", runtime.as_str().into()), ("versions", Json::Arr(Vec::new())),
    ]);
    if ctx.layout.configured() { manifest.set("project_root", paths::text(&root).into()); }
    if !create_manifest(ctx, &manifest, force)? {
        return Err(project::Fault::new("already_initialized", format!("{} already exists", paths::text(&manifest_path)),
            "Run agentcad context to inspect the existing history.".to_string()).into());
    }
    let setup = if skip { json::obj(vec![("status", "skipped".into())]) } else {
        match agent_setup::install_all(&root, &runtime) {
            Ok(report) => report,
            Err(Failure::Fault(fault)) => return Err(fault.into()),
            Err(_) => return Err(Stop::Defer),
        }
    };
    let mut response = json::obj(vec![
        ("command", "init".into()), ("status", "success".into()), ("project", name.into()), ("runtime", runtime.as_str().into()),
        ("agent_setup", setup),
    ]);
    let build = if ctx.layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&ctx.layout.build_root))) } else { String::new() };
    match preferred_input(&root) {
        Some(file) => {
            response.set("next_actions", json::arr(vec![format!("agentcad import {}{} — adopt the existing CAD as a versioned baseline and create edit.py", shlex::quote(&file), build)]));
            response.set("more_at", "agentcad docs editing".into());
        }
        None => {
            response.set("next_actions", json::arr(vec![
                format!("agentcad docs quickstart{} — follow the first-script workflow for this project", build),
                format!("agentcad docs preamble{} — see the names available in {} scripts", build, runtime),
            ]));
            response.set("more_at", "agentcad docs quickstart".into());
        }
    }
    if force { response.set("overwrote_existing", true.into()); }
    ctx.emit(response);
    Ok(())
}

fn show(ctx: &mut Ctx, args: &Args, command: &str, content: fn(&str) -> &'static str) -> Outcome {
    agent_setup::group_gate(ctx)?;
    let runtime = agent_setup::runtime(ctx, args.str("runtime"));
    ctx.emit(json::obj(vec![
        ("command", command.into()), ("status", "success".into()), ("runtime", runtime.as_str().into()),
        ("guide_fingerprint", data::fingerprint(&runtime).into()), ("content", content(&runtime).into()),
    ]));
    Ok(())
}

pub fn instructions_show(ctx: &mut Ctx, args: &Args) -> Outcome { show(ctx, args, "instructions show", data::instructions) }
pub fn skill_show(ctx: &mut Ctx, args: &Args) -> Outcome { show(ctx, args, "skill show", data::skill) }

/// A guide file that can't be written. Python stops with a traceback here; this answers in JSON.
fn failed(ctx: &mut Ctx, command: &str, failure: Failure) -> Stop {
    match failure {
        Failure::Fault(fault) => fault.into(),
        Failure::Python => Stop::Defer,
        Failure::Io(why) => {
            ctx.quiet = true;
            ctx.fail(json::obj(vec![("command", command.into()), ("status", "error".into()), ("message", format!("agent guide install failed: {}", why).into())]))
        }
    }
}

pub fn instructions_install(ctx: &mut Ctx, args: &Args) -> Outcome {
    agent_setup::group_gate(ctx)?;
    let runtime = agent_setup::runtime(ctx, args.str("runtime"));
    let target = args.str("target").unwrap_or("auto");
    let files = match agent_setup::install_instructions(&ctx.layout.project_root, target, &runtime) {
        Ok(files) => files,
        Err(failure) => return Err(failed(ctx, "instructions install", failure)),
    };
    ctx.emit(json::obj(vec![
        ("command", "instructions install".into()), ("status", "success".into()), ("runtime", runtime.as_str().into()), ("target", target.into()),
        ("paths", json::arr(files)), ("guide_fingerprint", data::fingerprint(&runtime).into()),
        ("message", "agentcad guide installed. Future agents in this project receive it automatically from their instruction file.".into()),
    ]));
    Ok(())
}

pub fn skill_install(ctx: &mut Ctx, args: &Args) -> Outcome {
    agent_setup::group_gate(ctx)?;
    let runtime = agent_setup::runtime(ctx, args.str("runtime"));
    let path = match agent_setup::install_skill(&ctx.layout.project_root, &runtime) {
        Ok(path) => path,
        Err(failure) => return Err(failed(ctx, "skill install", failure)),
    };
    ctx.emit(json::obj(vec![
        ("command", "skill install".into()), ("status", "success".into()), ("runtime", runtime.as_str().into()), ("path", path.into()),
        ("guide_fingerprint", data::fingerprint(&runtime).into()),
        ("message", "Skill installed. Claude Code will auto-discover it in this project.".into()),
    ]));
    Ok(())
}
