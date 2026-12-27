//! The boundary between source and build paths (project.py).
use base::json::{self, Json};
use base::{paths, shlex};
use std::path::{Path, PathBuf};

/// `ProjectError`: a stable reason, a message and what to do about it.
#[derive(Debug, Clone)]
pub struct Fault { pub reason: String, pub message: String, pub suggestion: String, pub next_actions: Option<Vec<String>>, pub recovery: Option<Json> }

impl Fault {
    pub fn new(reason: &str, message: String, suggestion: String) -> Fault {
        Fault { reason: reason.to_string(), message, suggestion, next_actions: None, recovery: None }
    }
    pub fn payload(&self, command: &str) -> Json {
        let mut out = json::obj(vec![
            ("command", command.into()), ("status", "error".into()), ("reason", self.reason.as_str().into()),
            ("message", self.message.as_str().into()), ("suggestion", self.suggestion.as_str().into()),
        ]);
        if let Some(actions) = &self.next_actions { out.set("next_actions", json::arr(actions.clone())); }
        if let Some(recovery) = &self.recovery { out.set("recovery", recovery.clone()); }
        out
    }
}

#[derive(Debug, Clone)]
pub struct Layout { pub project_root: PathBuf, pub build_root: PathBuf, pub source: String }

impl Layout {
    pub fn manifest_path(&self) -> PathBuf { self.build_root.join("agentcad.json") }
    pub fn configured(&self) -> bool { self.source.as_str() != "default" }

    pub fn describe(&self) -> Json {
        json::obj(vec![
            ("project_root", paths::text(&self.project_root).into()), ("build_root", paths::text(&self.build_root).into()),
            ("build_root_source", self.source.as_str().into()),
        ])
    }

    /// A path inside the build directory. It refuses one that leads out of it, through a link too.
    pub fn artifact_path(&self, value: &str) -> Result<PathBuf, Fault> {
        let path = paths::resolve(&self.build_root.join(value));
        if paths::is_relative_to(&path, &self.build_root) { return Ok(path); }
        Err(Fault::new("artifact_path_escape", format!("Artifact path escapes build directory: {}", value),
            "Use a path inside the selected build directory.".to_string()))
    }

    pub fn version_dir(&self, entry: &Json) -> Result<PathBuf, Fault> {
        self.artifact_path(entry.get("path").and_then(|p| p.str()).unwrap_or(""))
    }

    pub fn response_path(&self, path: &Path) -> String {
        let path = paths::resolve(path);
        if !self.configured() && paths::resolve(&paths::cwd()) == self.project_root {
            if let Some(inside) = paths::relative_to(&path, &self.project_root) { return inside; }
        }
        paths::text(&path)
    }

    pub fn missing_manifest(&self) -> Fault {
        let root = paths::text(&self.build_root);
        let initialize = shlex::join(&["agentcad".to_string(), "init".to_string(), "--build-dir".to_string(), root.clone()]);
        let message = format!("No AgentCAD manifest at {}; existing histories were left unchanged.", paths::text(&self.manifest_path()));
        // Only an explicit override can be a mistaken selection, so say what leaving it out would select.
        let existing = if self.source.as_str() == "command" {
            resolve(None, None).ok().filter(|c| c.project_root == self.project_root && c.build_root != self.build_root
                && c.manifest_path().is_file() && c.read_manifest(true).is_ok())
        } else { None };
        if let Some(found) = existing {
            let at = paths::text(&found.build_root);
            let mut fault = Fault::new("build_root_not_initialized", message, format!(
                "Omit --build-dir to use the initialized project at {}. Run `agentcad context` to inspect it, then retry your original command without --build-dir. If the alternate build root was intentional, run `{}` to initialize a fresh history.", at, initialize));
            fault.next_actions = Some(vec!["agentcad context".to_string(), initialize]);
            fault.recovery = Some(json::obj(vec![
                ("detected_project_root", paths::text(&found.project_root).into()), ("requested_build_root", root.into()),
                ("existing_build_root", at.into()), ("action", "use_existing_project".into()), ("command", "agentcad context".into()),
            ]));
            return fault;
        }
        let mut fault = Fault::new("build_root_not_initialized", message, format!(
            "Run `agentcad init --build-dir {}` from {} to initialize a fresh history.", shlex::quote(&root), paths::text(&self.project_root)));
        fault.next_actions = Some(vec![initialize]);
        fault
    }

    pub fn read_manifest(&self, require_context: bool) -> Result<Json, Fault> {
        let path = self.manifest_path();
        if !path.exists() { return Err(self.missing_manifest()); }
        let bad = |why: String| Fault::new("invalid_manifest", format!("Cannot read {}: {}", paths::text(&path), why),
            "Repair the manifest or select an initialized build directory.".to_string());
        if std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false) { return Err(bad("manifest must not be a symlink".to_string())); }
        let text = std::fs::read_to_string(&path).map_err(|e| bad(e.to_string()))?;
        let data = json::parse(&text).map_err(|e| bad(e))?;
        let versions = data.get("versions").cloned().unwrap_or(Json::Arr(Vec::new()));
        if !data.is_obj() || !matches!(versions, Json::Arr(_)) { return Err(bad("expected an object with a versions list".to_string())); }
        if let Some(owner) = data.some("project_root") {
            let owner = owner.str().ok_or_else(|| bad("project_root must be a path string".to_string()))?;
            if paths::resolve(Path::new(owner)) != self.project_root {
                return Err(Fault::new("invalid_manifest", format!("Build directory {} belongs to source project {}.", paths::text(&self.build_root), owner),
                    format!("Run from {}, or initialize a separate build directory for this project.", owner)));
            }
        }
        for entry in versions.items() {
            if entry.get("path").and_then(|p| p.str()).is_none() { return Err(bad("version entries require a path".to_string())); }
            self.version_dir(entry)?;
        }
        if require_context { context_fields(&data).map_err(|e| bad(e))?; }
        Ok(data)
    }

    /// Tries a real atomic write, since mode bits don't tell whether one works.
    pub fn preflight(&self) -> Result<(), Fault> {
        let state = self.artifact_path(".agentcad")?;
        let probe = state.join(format!("preflight-{}-{}", std::process::id(), base::clock::now_ns()));
        let result = std::fs::create_dir_all(&probe).and_then(|_| paths::write_atomic(&probe.join("target"), b"agentcad\n"));
        let _ = std::fs::remove_dir_all(&probe);
        result.map_err(|e| Fault::new("build_root_unwritable", format!("Cannot write build directory {}: {}", paths::text(&self.build_root), e),
            "Choose a writable directory with --build-dir or fix its permissions.".to_string()))
    }
}

fn context_fields(data: &Json) -> Result<(), String> {
    let filled = |v: Option<&Json>| v.and_then(|s| s.str()).map(|s| !s.trim().is_empty()).unwrap_or(false);
    if !filled(data.get("name")) { return Err("context requires a non-empty project name".to_string()); }
    let versions = data.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    for (i, entry) in versions.iter().enumerate() {
        if entry.get("version").and_then(|v| v.int()).unwrap_or(0) < 1 { return Err(format!("versions[{}].version must be a positive integer", i)); }
        for field in ["label", "status", "path"] {
            if !filled(entry.get(field)) { return Err(format!("versions[{}].{} must be a non-empty string", i, field)); }
        }
    }
    Ok(())
}

/// `build_dir = "..."` from agentcad.toml. The outer Option is None for a file that needs a real TOML parser.
fn configured_build_dir(text: &str) -> Option<Option<String>> {
    let mut table = false;
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') { table = true; continue; }
        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        if key.contains('"') || key.contains('\'') || key.starts_with("build_dir.") { return None; }
        if table || key != "build_dir" { continue; }
        let value = value.trim();
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' { return None; }
        let body = &value[1..];
        let end = body.find(quote)?;
        let rest = body[end + 1..].trim();
        if body[..end].contains('\\') || !(rest.is_empty() || rest.starts_with('#')) || body[..end].trim().is_empty() || found.is_some() { return None; }
        found = Some(body[..end].to_string());
    }
    Some(found)
}

/// The reason of a Fault that means "let Python read this configuration".
pub const NEEDS_PYTHON: &str = "needs_python";

pub fn resolve(build_dir: Option<&str>, start: Option<&Path>) -> Result<Layout, Fault> {
    let base = paths::resolve(&start.map(|s| s.to_path_buf()).unwrap_or_else(|| paths::cwd()));
    let mut root = base.clone();
    let mut discovered: Option<PathBuf> = None;
    let mut found = false;
    let mut at = Some(base.clone());
    while let Some(candidate) = at {
        let toml = candidate.join("agentcad.toml").exists();
        if toml || candidate.join("agentcad.json").exists() {
            found = true;
            root = candidate.clone();
            if !toml {
                if let Ok(manifest) = crate::read_json(&candidate.join("agentcad.json")) {
                    if let Some(owner) = manifest.get("project_root").and_then(|o| o.str()) {
                        root = paths::resolve(Path::new(owner));
                        discovered = Some(candidate.clone());
                    }
                }
            }
            break;
        }
        at = candidate.parent().map(|p| p.to_path_buf());
    }
    if let Some(dir) = build_dir {
        if !found && Path::new(dir).is_absolute() {
            if let Ok(selected) = crate::read_json(&Path::new(dir).join("agentcad.json")) {
                if let Some(owner) = selected.get("project_root").and_then(|o| o.str()) {
                    let owner = paths::resolve(Path::new(owner));
                    if paths::is_relative_to(&base, &owner) { root = owner; }
                }
            }
        }
    }
    let config = root.join("agentcad.toml");
    let mut configured = None;
    if config.exists() {
        let parsed = std::fs::read_to_string(&config).ok().and_then(|t| configured_build_dir(&t));
        match parsed { Some(v) => configured = v, None => return Err(Fault::new(NEEDS_PYTHON, String::new(), String::new())) }
    }
    let (value, source) = match (build_dir, configured, discovered) {
        (Some(v), _, _) => (Some(v.to_string()), "command"),
        (None, Some(v), _) => (Some(v), "project_config"),
        (None, None, Some(v)) => (Some(paths::text(&v)), "manifest"),
        _ => (None, "default"),
    };
    // Python words the refusal of an empty value or of a file in the way.
    if value.as_ref().map(|v| v.trim().is_empty()).unwrap_or(false) { return Err(Fault::new(NEEDS_PYTHON, String::new(), String::new())); }
    let build_root = paths::resolve(&root.join(value.as_ref().map(|v| v.as_str()).unwrap_or(".")));
    let mut at = Some(build_root.clone());
    while let Some(ancestor) = at {
        if ancestor.exists() && !ancestor.is_dir() { return Err(Fault::new(NEEDS_PYTHON, String::new(), String::new())); }
        at = ancestor.parent().map(|p| p.to_path_buf());
    }
    Ok(Layout { project_root: root, build_root, source: source.to_string() })
}
