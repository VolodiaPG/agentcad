//! Installing the agent guide, shared by `init`, `skill` and `instructions` (commands/init.py, skill.py, instructions.py).
use base::json::{self, Json};
use base::paths;
use project::{Ctx, Fault, Stop};
use std::path::{Path, PathBuf};
use usage::py;

const START: &str = "<!-- agentcad:start -->";
const END: &str = "<!-- agentcad:end -->";

pub enum Failure {
    /// Python's text for the `OSError`.
    Io(String),
    Fault(Fault),
    /// Only Python can decode this file.
    Python,
}

/// `effective_runtime`: the flag, else the project's, else build123d.
pub fn runtime(ctx: &Ctx, chosen: Option<&str>) -> String {
    if let Some(r) = chosen { return r.to_string(); }
    let pinned = ctx.layout.read_manifest(false).ok().and_then(|m| m.get("runtime").and_then(|r| r.str()).map(|s| s.to_string()));
    match pinned { Some(r) if r.as_str() == "cadquery" => r, _ => "build123d".to_string() }
}

/// What the `skill` and `instructions` groups do before their subcommand.
pub fn group_gate(ctx: &Ctx) -> Result<(), Stop> {
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() { ctx.layout.read_manifest(false)?; }
    Ok(())
}

/// `Path.mkdir(parents=True, exist_ok=True)`, with Python's error text.
pub fn make_dirs(path: &Path) -> Result<(), String> {
    let error = match std::fs::create_dir(path) { Ok(()) => return Ok(()), Err(e) => e };
    if error.kind() == std::io::ErrorKind::NotFound {
        if let Some(parent) = path.parent() {
            make_dirs(parent)?;
            return std::fs::create_dir(path).map_err(|e| py::os_error(&e, &paths::text(path)));
        }
    }
    if path.is_dir() { return Ok(()); }
    Err(py::os_error(&error, &paths::text(path)))
}

/// The write probe of `project_options`.
pub fn preflight(ctx: &Ctx) -> Result<(), Stop> {
    let state = ctx.layout.artifact_path(".agentcad")?;
    if let Err(why) = make_dirs(&ctx.layout.build_root).and_then(|_| make_dirs(&state)) {
        let root = paths::text(&ctx.layout.build_root);
        return Err(Fault::new("build_root_unwritable", format!("Cannot write build directory {}: {}", root, why),
            "Choose a writable directory with --build-dir or fix its permissions.".to_string()).into());
    }
    Ok(ctx.layout.preflight()?)
}

/// Whether Python's "locale" encoding can differ from UTF-8 here.
fn legacy_locale() -> bool {
    for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
        let value = std::env::var(name).unwrap_or_default();
        if value.is_empty() { continue; }
        let value = value.to_lowercase();
        return !(value == "c" || value == "posix" || value.contains("utf"));
    }
    false
}

/// `read_text_file` of an existing file.
fn read_text(path: &Path) -> Result<String, Failure> {
    let bytes = std::fs::read(path).map_err(|e| Failure::Io(py::os_error(&e, &paths::text(path))))?;
    match String::from_utf8(bytes) {
        Ok(text) => Ok(py::newlines(text)),
        Err(_) => {
            if legacy_locale() { return Err(Failure::Python); }
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            Err(Failure::Fault(Fault::new("instructions_encoding_error", format!("Cannot decode {} as UTF-8 or the current locale encoding.", name),
                format!("Convert {} from its original encoding to UTF-8, then retry.", paths::text(path)))))
        }
    }
}

fn replace_or_append(content: &str, block: &str) -> String {
    let block = py::rstrip(block);
    if let (Some(start), Some(end)) = (content.find(START), content.find(END)) {
        if start < end {
            let mut prefix = py::rstrip(&content[..start]).to_string();
            if !prefix.is_empty() { prefix.push_str("\n\n"); }
            let updated = format!("{}{}{}", prefix, block, &content[end + END.len()..]);
            return format!("{}\n", py::rstrip(&updated));
        }
    }
    if py::strip(content).is_empty() { return format!("{}\n", block); }
    format!("{}\n\n{}\n", py::rstrip(content), block)
}

fn targets(target: &str, root: &Path) -> Vec<PathBuf> {
    let agents = root.join("AGENTS.md");
    let claude = root.join("CLAUDE.md");
    match target {
        "agents" => vec![agents],
        "claude" => vec![claude],
        "all" => vec![agents, claude],
        _ => {
            let mut found = Vec::new();
            if agents.exists() { found.push(agents.clone()); }
            if claude.exists() { found.push(claude); }
            if found.is_empty() { found.push(agents); }
            found
        }
    }
}

/// Whether a guide file needs Python to decode it. `init` asks before it writes anything.
pub fn needs_python(root: &Path) -> bool {
    legacy_locale() && targets("auto", root).iter().any(|p| std::fs::read(p).map(|b| std::str::from_utf8(&b).is_err()).unwrap_or(false))
}

/// `install_instructions`: every target is read before one is written.
pub fn install_instructions(root: &Path, target: &str, runtime: &str) -> Result<Vec<String>, Failure> {
    let block = data::instructions(runtime);
    let mut originals = Vec::new();
    for path in targets(target, root) {
        let original = if path.exists() { read_text(&path)? } else { String::new() };
        originals.push((path, original));
    }
    let mut written = Vec::new();
    for (path, original) in originals {
        let name = paths::text(&path);
        std::fs::write(&path, replace_or_append(&original, block)).map_err(|e| Failure::Io(py::os_error(&e, &name)))?;
        written.push(name);
    }
    Ok(written)
}

/// `install_skill`: the path that it wrote.
pub fn install_skill(root: &Path, runtime: &str) -> Result<String, Failure> {
    let folder = root.join(".claude").join("skills").join("agentcad");
    make_dirs(&folder).map_err(Failure::Io)?;
    let path = folder.join("SKILL.md");
    let name = paths::text(&path);
    std::fs::write(&path, data::skill(runtime)).map_err(|e| Failure::Io(py::os_error(&e, &name)))?;
    Ok(name)
}

/// `install_agent_setup`: an OS error is reported in the status, any other failure ends the command.
pub fn install_all(root: &Path, runtime: &str) -> Result<Json, Failure> {
    let installed = install_skill(root, runtime).and_then(|skill| install_instructions(root, "auto", runtime).map(|files| (skill, files)));
    let (skill, files) = match installed {
        Ok(x) => x,
        Err(Failure::Io(why)) => return Ok(json::obj(vec![
            ("status", "error".into()), ("message", format!("agent guide install failed: {}", why).into()),
            ("suggestion", "Run `agentcad instructions install` and `agentcad skill install` once the underlying issue is fixed.".into()),
        ])),
        Err(other) => return Err(other),
    };
    Ok(json::obj(vec![
        ("status", "ready".into()), ("guide_fingerprint", data::fingerprint(runtime).into()),
        ("targets", Json::Arr(vec![
            json::obj(vec![("name", "claude-skill".into()), ("paths", json::arr(vec![skill])), ("activation", "skill-discovery".into())]),
            json::obj(vec![("name", "project-instructions".into()), ("paths", json::arr(files)), ("activation", "always-loaded".into())]),
        ])),
    ]))
}
