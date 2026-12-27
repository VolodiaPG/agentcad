//! The change attempt of one `run` or `import` call (change_retention.py). The command keeps a `Change` where
//! Python keeps `ctx.meta`.
use crate::promotion::PromotionStore;
use crate::store::{Attempt, Begin, ChangeStore, Measure};
use crate::intent;
use base::json::{self, Json};
use base::shlex;
use project::Layout;
use std::path::Path;
use versioning::{need, need_str, Error, Kind, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// `change_options`: the checks file of `--checks`, refused with `--dry-run`.
pub fn requirements(checks_file: Option<&str>, defer_checks: bool, stage: bool, dry_run: bool) -> Result<Json> {
    if dry_run && (checks_file.is_some() || defer_checks || stage) {
        return Err(Error::project("checks_need_retention", "Declared checks need a retained attempt, not --dry-run.",
            "Remove --dry-run to retain and evaluate the requirements."));
    }
    let file = match checks_file { Some(f) => f, None => return Ok(Json::Null) };
    versioning::read_json(Path::new(file)).and_then(|value| {
        if value.is_obj() { Ok(value) } else { Err(Error::value("The requirements file must contain a JSON object.")) }
    }).map_err(|e| Error::project("invalid_checks", &format!("Cannot read checks JSON: {}", e.message), "Fix the checks file and retry."))
}

pub struct Change {
    pub layout: Layout,
    pub measure: Option<Measure>,
    pub experimental: bool,
    pub requirements: Json,
    pub defer_checks: bool,
    pub stage: bool,
    pub attempt: Option<Attempt>,
    pub start_error: Option<String>,
}

impl Change {
    pub fn new(layout: Layout, experimental: bool) -> Change {
        Change { layout, measure: None, experimental, requirements: Json::Null, defer_checks: false, stage: false, attempt: None, start_error: None }
    }

    /// `begin_change`. `extra` sets the recovery fields. True means that a new attempt exists, which the caller
    /// binds to its request record, and for which Python enables the working viewer.
    pub fn begin(&mut self, command: &str, label: &str, source: &[u8], source_name: &str, model: &Json, extra: Option<(Json, Json, Json)>) -> Result<bool> {
        if !self.experimental || self.attempt.is_some() || !self.layout.manifest_path().is_file() { return Ok(false); }
        let found = self.layout.read_manifest(false).map_err(|f| Error::from(f)).and_then(|manifest| {
            let mut store = ChangeStore::new(&self.layout.build_root);
            store.measure = self.measure;
            let (recovery, expected_selection, recovery_policy) = extra.unwrap_or((Json::Null, Json::Null, Json::Null));
            store.begin(Begin {
                command: command.to_string(), label: label.to_string(), source: source.to_vec(), source_name: source_name.to_string(),
                model: model.clone(), legacy_baseline: at(&manifest, "current").clone(), staged: self.stage,
                requirements: self.requirements.clone(), defer_checks: self.defer_checks, recovery, expected_selection, recovery_policy,
            })
        });
        match found {
            Ok(attempt) => { self.attempt = Some(attempt); Ok(true) }
            Err(e) => {
                if e.kind == Kind::Unported { return Err(e); }
                self.start_error = Some(e.message.clone());
                if matches!(e.kind, Kind::Value | Kind::Key) {
                    return Err(Error::project("invalid_checks", &e.message,
                        "Fix the requirements JSON; policy changes need actor and rationale. See agentcad docs check-spec."));
                }
                let reason = if e.reason.is_empty() { "change_retention_failed" } else { e.reason.as_str() };
                Err(Error::project(reason, &format!("Could not retain the change before execution: {}", e.message),
                    "Check the selected build directory and retry; no new CAD result was accepted."))
            }
        }
    }

    /// The file that `copy_run_source` copies.
    pub fn run_source(&self, original: &Path) -> Result<std::path::PathBuf> {
        match &self.attempt { Some(a) => a.source_path(), None => Ok(original.to_path_buf()) }
    }

    pub fn capture_geometry(&self, path: &Path) -> Result<()> {
        if let Some(attempt) = &self.attempt { if path.is_file() { attempt.capture_geometry(path)?; } }
        Ok(())
    }

    /// `prepare_change`: adds the stable core reference to the payload.
    pub fn prepare(&self, payload: &mut Json, geometry: Option<&Path>) -> Result<()> {
        if let Some(attempt) = &self.attempt {
            let mut reference = attempt.prepare(payload, geometry).map_err(|e| {
                if e.kind == Kind::Unported { return e; }
                Error::project("change_retention_failed", &format!("Could not retain core CAD evidence: {}", e.message),
                    "Inspect the retained request and fix the build directory before retrying; this core result was not accepted.")
            })?;
            reference.remove("status");
            reference.remove("diagnostics");
            payload.set("change", reference);
        }
        Ok(())
    }

    /// `assess_change`: the response of a candidate that is not accepted, or None.
    pub fn assess(&self, payload: &mut Json, geometry: &Path) -> Result<Option<Json>> {
        let attempt = match &self.attempt { Some(a) => a, None => return Ok(None) };
        let request = attempt.read("request.json", "attempt_request")?;
        let staged = need(&request, "promotion_mode")?.str() == Some("staged");
        if !at(&request, "check_policy").truthy() && !staged { return Ok(None); }
        self.prepare(payload, Some(geometry))?;
        let reference = attempt.reference(true)?;
        let checked = need(&reference, "validation_checks")?;
        if at(&request, "check_policy").truthy() {
            let path = need_str(&reference, "geometry")?;
            intent::project_intent(payload, Path::new(&path))?;
        }
        if at(checked, "promotion_ready").truthy() && !staged { return Ok(None); }
        let state = need_str(checked, "validation_state")?;
        let status = match state.as_str() { "valid" => "staged", "invalid" => "checks_failed", "pending" => "checks_pending", _ => "checks_unavailable" };
        let root = if self.layout.configured() { format!(" --build-dir {}", shlex::quote(&base::paths::text(&self.layout.build_root))) } else { String::new() };
        let action = if status == "staged" { format!("agentcad view {}{}", attempt.revision_id, root) }
            else { format!("agentcad check-spec {}{}{}", attempt.revision_id, if state.as_str() == "pending" { " --complete" } else { "" }, root) };
        let mut out = payload.clone();
        out.update(json::obj(vec![
            ("status", status.into()), ("label", need(&request, "label")?.clone()), ("outputs", json::obj(vec![("step", Json::Null)])),
            ("current_advanced", false.into()), ("promotion_mode", need(&request, "promotion_mode")?.clone()),
            ("message", (if status == "staged" { "The candidate is staged and its checks pass; explicitly promote it when ready. The accepted model is unchanged." }
                else { "The candidate is retained, but required checks are not satisfied; the accepted model is unchanged." }).into()),
            ("suggestion", action.into()), ("more_at", "agentcad docs check-spec".into()), ("change", reference.clone()),
        ]));
        if staged {
            out.set("notes", json::arr(vec!["Staging saves the candidate and check results. Prepare diagnostic views or exports from change.geometry; promote accepts only the saved STEP and source."]));
        }
        Ok(Some(out))
    }

    /// `attach_change`, for a `run` or `import` response that is neither a replay nor routed to the daemon.
    pub fn attach(&self, mut payload: Json) -> Json {
        if let Some(message) = &self.start_error {
            payload.set("change", json::obj(vec![("status", "unavailable".into()), ("message", message.as_str().into())]));
            return payload;
        }
        let attempt = match &self.attempt { Some(a) => a, None => return payload };
        match self.close(attempt, payload.clone()) {
            Ok((mut response, reference)) => { response.set("change", reference); response }
            Err(e) => {
                let mut warnings = at(&payload, "warnings").items().to_vec();
                warnings.push("The command result is unchanged, but change retention is incomplete; inspect change.request before relying on retained evidence.".into());
                payload.set("warnings", Json::Arr(warnings));
                payload.set("change", json::obj(vec![
                    ("revision_id", attempt.revision_id.as_str().into()), ("status", "incomplete".into()),
                    ("request", base::paths::text(&attempt.directory.join("request.json")).into()), ("message", e.message.into()),
                ]));
                payload
            }
        }
    }

    fn close(&self, attempt: &Attempt, mut payload: Json) -> Result<(Json, Json)> {
        let promotions = PromotionStore::new(&attempt.store.root);
        if at(&payload, "status").str() == Some("checks_pending") {
            payload.update(promotions.automatic_fields(&attempt.revision_id, true)?);
            if at(&payload, "promotion").truthy() {
                let mut notes = at(&payload, "notes").items().to_vec();
                notes.push("This deferred execution response keeps the original pending snapshot; check-spec reads the separate live check and acceptance decision.".into());
                payload.set("notes", Json::Arr(notes));
            }
        } else {
            payload.update(promotions.response_fields(&format!("auto:{}", attempt.revision_id))?);
        }
        let mut response = payload;
        response.remove("change");
        let prepared = attempt.prepare(&response, None)?;
        if at(&prepared, "geometry").truthy() && !at(at(&response, "outputs"), "step").truthy() {
            if let Some(message) = at(&response, "message").str() {
                let message = message.replace("No STEP was created.", "No accepted STEP was created.");
                response.set("message", message.into());
            }
            let mut notes = at(&response, "notes").items().to_vec();
            notes.push("change.geometry is a diagnostic snapshot, not an accepted STEP deliverable.".into());
            response.set("notes", Json::Arr(notes));
        }
        let mut reference = attempt.finish(&response, None)?;
        if at(&response, "status").str() == Some("checks_pending") { reference = attempt.reference(true)?; }
        Ok((response, reference))
    }
}

