//! What `run` and `import` share after a build (core_build.py, part_overlap.py, commands/run.py).
//!
//! Elsewhere already: validated metrics, delivery readiness, input provenance and the warnings are in `geom_build`;
//! registering a version is `changes_core::promotion::commit_version`, with `requests::mark_core` before it; the
//! automatic comparison is `compare::automatic`; the part changes are `viewer::render::part_change_summary`.
pub mod overlap;

use base::json::{self, Json};
use std::path::{Path, PathBuf};
use viewer::live::Home;

/// `_find_prev_success`: the latest successful version, the baseline of the automatic comparison.
pub fn find_prev_success(versions: &[Json]) -> Option<&Json> {
    versions.iter().rev().find(|e| e.get("status").and_then(|s| s.str()) == Some("success"))
}

pub fn artifact_state(enabled: bool, skipped_message: &str) -> Json {
    if enabled { json::obj(vec![("status", "pending".into())]) }
    else { json::obj(vec![("status", "skipped".into()), ("message", skipped_message.into())]) }
}

/// `ArtifactLifecycle`: keeps `meta.json` up to date without changing the success of the build.
pub struct Lifecycle { pub meta_path: PathBuf, pub meta: Json }

impl Lifecycle {
    pub fn new(meta_path: PathBuf, meta: Json) -> Lifecycle { Lifecycle { meta_path, meta } }

    /// `intent_validation.persist_metadata`: does not overwrite a check that another process saved.
    pub fn persist(&mut self) -> versioning::Result<()> {
        let step = self.meta_path.with_file_name("output.step");
        let root = self.meta_path.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_default();
        let lock = root.join(".agentcad/intent-write.lock");
        let _held = versioning::file_lock(&lock, 10_000, 50)?;
        let checked = self.meta.get("intent_validation").map(|v| v.truthy()).unwrap_or(false) || !changes_core::intent::read_checks(&step).is_empty();
        if checked && self.meta.get("delivery_readiness").map(|v| v.truthy()).unwrap_or(false) {
            changes_core::intent::project_intent(&mut self.meta, &step)?;
        }
        versioning::atomic_write_json(&self.meta_path, &self.meta)
    }

    fn entry(&mut self, name: &str) -> &mut Json {
        if self.meta.get("artifacts").is_none() { self.meta.set("artifacts", Json::Obj(Vec::new())); }
        let artifacts = self.meta.get_mut("artifacts").unwrap();
        if artifacts.get(name).is_none() { artifacts.set(name, Json::Obj(Vec::new())); }
        artifacts.get_mut(name).unwrap()
    }

    pub fn status(&self, name: &str) -> Option<&str> { self.meta.get("artifacts")?.get(name)?.get("status")?.str() }

    pub fn set_artifact(&mut self, name: &str, status: &str, message: Option<&str>) -> versioning::Result<()> {
        let entry = self.entry(name);
        entry.set("status", status.into());
        match message.filter(|m| !m.is_empty()) { Some(m) => entry.set("message", m.into()), None => { entry.remove("message"); } }
        self.persist()
    }

    pub fn finish_pending(&mut self, message: &str) -> versioning::Result<()> {
        if let Some(Json::Obj(entries)) = self.meta.get_mut("artifacts") {
            for (_, entry) in entries.iter_mut() {
                if entry.get("status").and_then(|s| s.str()) == Some("pending") {
                    entry.set("status", "skipped".into());
                    entry.set("message", message.into());
                }
            }
        }
        self.persist()
    }

    pub fn add_warning(&mut self, warning: &str) -> versioning::Result<()> {
        let mut warnings = self.meta.get("warnings").map(|w| w.items().to_vec()).unwrap_or_default();
        if !warnings.iter().any(|w| w.str() == Some(warning)) { warnings.push(warning.into()); }
        self.meta.set("warnings", Json::Arr(warnings));
        self.persist()
    }
}

/// What the live viewer says about a finished version: hands it over, records the `browser` artifact and returns
/// (`project_viewer`, `viewer_opened`). `viewer_ok` is false if no viewer.html was written.
pub fn open_viewer(lifecycle: &mut Lifecycle, home: &Home, root: &Path, version_dir: &Path, viewer_ok: bool, open_view: bool,
                   started_ns: Option<i64>) -> versioning::Result<(Option<Json>, bool)> {
    let project_viewer = if viewer_ok { viewer::live::handoff(home, root, version_dir, open_view, started_ns) } else { None };
    let flag = |name: &str| project_viewer.as_ref().and_then(|p| p.get(name)).map(|v| v.truthy()).unwrap_or(false);
    let opened = flag("opened");
    if open_view && viewer_ok {
        if opened || flag("reused") {
            lifecycle.set_artifact("browser", "success", None)?;
        } else {
            let message = project_viewer.as_ref().and_then(|p| p.get("message")).and_then(|m| m.str()).unwrap_or("Browser did not open.").to_string();
            lifecycle.set_artifact("browser", "unavailable", Some(&message))?;
        }
    }
    Ok((project_viewer, opened))
}
