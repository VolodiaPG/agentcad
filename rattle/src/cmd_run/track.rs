//! The phases of a run, what a timeout or a failure can still report (`_PhaseTracker`, `_recover_committed_core`),
//! and the watchdog that replaces SIGALRM.
use crate::reply::{self, Invocation};
use crate::text;
use base::json::{self, Json};
use base::{paths, shlex};
use build_core::Lifecycle;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Tracker {
    pub timings: Vec<(String, Json)>,
    pub completed: Vec<String>,
    active: Option<(String, Instant)>,
    next: Option<String>,
    pub lifecycle: Option<Lifecycle>,
    pub reservation: Option<PathBuf>,
    /// The runtime and its source, once chosen: the watchdog's copy of the invocation is older.
    pub runtime: Option<(String, String)>,
    /// The previews that another process draws, until they are noted here.
    pub drawing: Option<Drawing>,
}

/// What to record once the previews exist.
pub struct Drawing {
    /// The file that the drawing process writes last: the two phases' times.
    pub times: PathBuf,
    /// Where the two phases stand among the completed ones.
    pub at: usize,
    pub dir: String,
    pub ids: Vec<String>,
}

pub type Shared = Arc<Mutex<Tracker>>;

pub fn milliseconds(started: Instant) -> Json { Json::Int((started.elapsed().as_secs_f64() * 1000.0).round_ties_even() as i64) }

impl Tracker {
    pub fn mark(&mut self, key: &str, value: Json) {
        match self.timings.iter().position(|t| t.0.as_str() == key) {
            Some(at) => self.timings[at].1 = value,
            None => self.timings.push((key.to_string(), value)),
        }
    }

    pub fn start(&mut self, phase: &str) -> Instant {
        let now = Instant::now();
        self.active = Some((phase.to_string(), now));
        self.next = Some(phase.to_string());
        now
    }

    pub fn complete(&mut self, phase: &str) {
        if !self.completed.iter().any(|p| p.as_str() == phase) { self.completed.push(phase.to_string()); }
        if self.active.as_ref().map(|a| a.0.as_str() == phase).unwrap_or(false) { self.active = None; }
        self.next = None;
    }

    /// A phase that ran beside others, noted where it stands in the sequence.
    pub fn insert_completed(&mut self, at: usize, phase: &str) {
        let at = at.min(self.completed.len());
        self.completed.insert(at, phase.to_string());
    }

    /// Notes the previews as soon as they are all drawn, so that a later timeout or crash finds them recorded, as
    /// it does where they are drawn first. True once they are noted.
    pub fn settle_previews(&mut self) -> versioning::Result<bool> {
        let found = match &self.drawing { Some(d) => project::read_json(&d.times).ok(), None => return Ok(false) };
        let times = match found { Some(t) if t.items().len() == 2 => t, _ => return Ok(false) };
        let drawing = match self.drawing.take() { Some(d) => d, None => return Ok(false) };
        let parts = !drawing.ids.is_empty();
        self.mark("preview_ms", times.items()[0].clone());
        self.insert_completed(drawing.at, "preview");
        if parts {
            self.mark("parts_preview_ms", times.items()[1].clone());
            self.insert_completed(drawing.at + 1, "parts_preview");
        }
        if let Some(life) = self.lifecycle.as_mut() {
            life.meta.set("preview", format!("{}/preview.png", drawing.dir).into());
            life.set_artifact("preview", "success", None)?;
            if parts {
                if let Some(Json::Arr(rows)) = life.meta.get_mut("parts") {
                    for (row, id) in rows.iter_mut().zip(drawing.ids.iter()) { row.set("preview", format!("{}/parts/{}.png", drawing.dir, id).into()); }
                }
                life.set_artifact("parts_preview", "success", None)?;
            }
        }
        Ok(true)
    }

    /// `_finish_phase`
    pub fn finish(&mut self, phase: &str, started: Instant) -> versioning::Result<()> {
        self.mark(&format!("{}_ms", phase), milliseconds(started));
        self.complete(phase);
        if let (Some(artifact), Some(lifecycle)) = (text::phase_artifact(phase), self.lifecycle.as_mut()) {
            if lifecycle.status(artifact) == Some("pending") { lifecycle.set_artifact(artifact, "success", None)?; }
        }
        Ok(())
    }

    pub fn timings(&self) -> Json { Json::Obj(self.timings.clone()) }
    pub fn completed_phases(&self) -> Json { json::arr(self.completed.clone()) }

    /// Adds `timings`, `completed_phases` and `phase_timings` to a response that ends the run.
    pub fn close(&mut self, payload: &mut Json, total: Instant) {
        self.mark("total_ms", milliseconds(total));
        payload.set("timings", self.timings());
        payload.set("completed_phases", self.completed_phases());
        payload.set("phase_timings", self.timings());
    }

    pub fn discard_reservation(&self) {
        if self.lifecycle.is_some() { return; }
        if let Some(path) = &self.reservation {
            if !path.join("meta.json").exists() { let _ = std::fs::remove_dir_all(path); }
        }
    }

    pub fn timeout_payload(&self, seconds: f64) -> Json {
        let phase = self.active.as_ref().map(|a| a.0.clone()).or(self.next.clone()).unwrap_or("unknown".to_string());
        let during = if phase.as_str() != "unknown" { format!(" during {}", phase) } else { String::new() };
        let mut payload = json::obj(vec![
            ("command", "run".into()), ("status", "failed".into()), ("error_kind", "timeout".into()), ("timeout_s", seconds.into()),
            ("timeout_phase", phase.as_str().into()), ("completed_phases", self.completed_phases()), ("phase_timings", self.timings()),
            ("timings", self.timings()), ("message", format!("agentcad run timed out after {}s{}", base::pyfmt::general(seconds), during).into()),
            ("suggestion", text::timeout_suggestion(&phase, &self.completed).into()),
        ]);
        if let Some((_, started)) = &self.active { payload.set("active_phase_elapsed_ms", milliseconds(*started)); }
        if let Some(last) = self.completed.last() { payload.set("last_completed_phase", last.as_str().into()); }
        payload
    }

    /// `_recover_committed_core`: the response of a run whose STEP is saved and whose later work failed or timed out.
    pub fn recover(&mut self, message: &str, timeout: Option<&Json>, call: &Invocation) -> Option<Json> {
        let _ = self.settle_previews();
        let phase = timeout.and_then(|t| t.get("timeout_phase")).and_then(|p| p.str()).map(|s| s.to_string())
            .or(self.active.as_ref().map(|a| a.0.clone())).or(self.next.clone()).unwrap_or("post_processing".to_string());
        let completed = self.completed_phases();
        let timings = self.timings();
        let lifecycle = self.lifecycle.as_mut()?;
        let status = if timeout.is_some() { "timeout" } else { "failed" };
        let message = timeout.and_then(|t| t.get("message")).and_then(|m| m.str()).unwrap_or(message).to_string();
        if let Some(artifact) = text::phase_artifact(&phase) { let _ = lifecycle.set_artifact(artifact, status, Some(&message)); }
        if let Some(Json::Obj(entries)) = lifecycle.meta.get_mut("comparison_phases") {
            for (name, entry) in entries.iter_mut() {
                if name.as_str() == phase.as_str() {
                    let mut replaced = json::obj(vec![("status", status.into())]);
                    if let Some(t) = timeout { replaced.set("duration_ms", t.get("active_phase_elapsed_ms").cloned().unwrap_or(Json::Int(0))); }
                    replaced.set("message", message.as_str().into());
                    *entry = replaced;
                }
            }
            for (_, entry) in entries.iter_mut() {
                if entry.get("status").and_then(|s| s.str()) == Some("pending") {
                    entry.set("status", "skipped".into());
                    entry.set("message", format!("Skipped after {} {}.", phase, status).into());
                }
            }
        }
        let _ = lifecycle.finish_pending(&format!("Skipped after {} {}.", phase, status));
        let _ = lifecycle.add_warning(&format!("Optional {} work {}; core STEP remains successful: {}", phase, status, message));
        lifecycle.meta.set("completed_phases", completed);
        lifecycle.meta.set("phase_timings", timings);
        let _ = lifecycle.persist();
        let mut response = lifecycle.meta.clone();
        if let Some(s) = timeout.and_then(|t| t.get("suggestion")) { response.set("suggestion", s.clone()); }
        if phase.as_str() == "geometry_manifest" {
            let step = response.get("outputs").and_then(|o| o.get("step")).and_then(|s| s.str()).unwrap_or("");
            let step = call.layout.artifact_path(step).map(|p| call.layout.response_path(&p)).unwrap_or_default();
            let mut action = vec!["agentcad".to_string(), "inspect".to_string(), step, "--ids".to_string()];
            if call.layout.configured() { action.push("--build-dir".to_string()); action.push(paths::text(&call.layout.build_root)); }
            response.set("next_actions", json::arr(vec![shlex::join(&action)]));
        }
        if response.get("sketch_only").map(|s| s.truthy()).unwrap_or(false) { response.set("status", "success".into()); }
        Some(response)
    }
}

/// `_run_timeout_seconds`
pub fn timeout_seconds() -> Option<f64> {
    let raw = std::env::var("AGENTCAD_RUN_TIMEOUT_S").unwrap_or_default();
    if raw.is_empty() { return Some(115.0); }
    match raw.trim().parse::<f64>() {
        Ok(v) => if v <= 0.0 { None } else { Some(v) },
        Err(_) => Some(115.0),
    }
}

/// Ends the process when the run takes too long, with what was saved until then.
pub fn watch(shared: &Shared, call: &Invocation, seconds: f64) {
    let shared = shared.clone();
    let call = call.clone();
    let _ = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs_f64(seconds));
        // Held until the process ends, so that the run can't commit anything more.
        let mut tracker = match shared.lock() { Ok(t) => t, Err(_) => return };
        let timeout = tracker.timeout_payload(seconds);
        let mut call = call;
        if let Some((name, from)) = &tracker.runtime { call.runtime = Some(name.clone()); call.runtime_source = Some(from.clone()); }
        let (payload, status) = match tracker.recover("", Some(&timeout), &call) {
            Some(response) => (response, 0),
            None => { tracker.discard_reservation(); (timeout, 1) }
        };
        let shown = reply::finish(reply::contract(payload, &call), &call, None, None, false);
        match project::Ctx::new("run", &call.argv, None) {
            Ok(mut ctx) => {
                ctx.layout = call.layout.clone();
                ctx.quiet = call.dry_run;
                ctx.emit(shown);
                ctx.log();
            }
            Err(_) => project::say(&shown.dumps()),
        }
        std::process::exit(status);
    });
}
