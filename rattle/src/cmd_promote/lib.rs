//! `agentcad promote` (commands/promote.py).
use base::json::{self, Json};
use base::{paths, shlex};
use changes_core::experimental;
use changes_core::promotion::{current_target, legacy_current, PromotionStore};
use cli::Args;
use project::{Ctx, Outcome, Stop};
use std::path::{Path, PathBuf};
use versioning::{need, need_str, Error, Kind, Result};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// `runtime_dir()` of project_viewer.py, which creates the folder.
fn viewer_dir(ctx: &Ctx) -> Result<PathBuf> {
    let path = if ctx.layout.configured() { ctx.layout.artifact_path(".agentcad/viewer")? } else {
        match std::env::var("AGENTCAD_VIEWER_HOME") {
            Ok(home) => PathBuf::from(home),
            Err(_) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache/agentcad/viewer"),
        }
    };
    if !path.exists() {
        std::fs::create_dir_all(&path).map_err(|e| Error::os(e, &path))?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).map_err(|e| Error::os(e, &path))?;
    }
    Ok(paths::resolve(&path))
}

fn viewer_lock(dir: &Path) -> Result<base::host::Lock> {
    versioning::file_lock(&dir.join("registry.lock"), 8000, 50)?.ok_or_else(|| {
        let mut error = Error::value("Viewer registry is busy; retry shortly.");
        // Python's ViewerUnavailable is neither OSError nor ValueError.
        error.kind = Kind::Project;
        error
    })
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes().chunks(2).map(|c| u8::from_str_radix(&String::from_utf8_lossy(c), 16).unwrap_or(0)).collect()
}

/// HMAC-SHA256 in hexadecimal.
fn hmac(key: &[u8], message: &[u8]) -> String {
    let mut block = if key.len() > 64 { unhex(&versioning::sha256_hex(key)) } else { key.to_vec() };
    while block.len() < 64 { block.push(0); }
    let mut inner: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(message);
    let mut outer: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    outer.extend(unhex(&versioning::sha256_hex(&inner)));
    versioning::sha256_hex(&outer)
}

/// `record_failure`: marks the registered project of the live viewer, if there is a viewer.
fn record_failure(ctx: &Ctx, root: &Path, label: &str, status: &str, started_ns: i64) -> Result<()> {
    let dir = viewer_dir(ctx)?;
    if !dir.join("config.json").exists() { return Ok(()); }
    let config = {
        let _lock = viewer_lock(&dir)?;
        versioning::read_json(&dir.join("config.json"))?
    };
    let secret = need_str(&config, "secret")?;
    let token = hmac(secret.as_bytes(), paths::text(&paths::resolve(root)).as_bytes());
    let _lock = viewer_lock(&dir)?;
    let path = dir.join(format!("project-{}.json", token));
    if !path.exists() { return Ok(()); }
    let mut record = versioning::read_json(&path)?;
    let latest = at(at(&record, "attempt"), "started_ns").int().unwrap_or(0);
    if record.truthy() && started_ns >= latest {
        record.set("attempt", json::obj(vec![("status", status.into()), ("label", label.into()), ("started_ns", Json::Int(started_ns)),
            ("finished_at", Json::Float(base::clock::now_ns() as f64 / 1e9))]));
        versioning::atomic_write_json(&path, &record)?;
    }
    Ok(())
}

fn payload(ctx: &Ctx, args: &Args, started_ns: i64) -> Result<Json> {
    let store = PromotionStore::new(&ctx.layout.build_root);
    let revision = args.str("revision").filter(|r| !r.is_empty());
    let target = args.str("target_id").unwrap_or("cad");
    let status_only = args.flag("status_only");
    let key = match args.str("idempotency_key") {
        Some(k) if !k.is_empty() => k,
        _ => return Err(Error::project("promotion_key_required", "A caller-known --idempotency-key is required.",
            "Choose and save one key before requesting promotion; reuse it for retries and --status.")),
    };
    let mut replayed = false;
    let operation = if status_only {
        let operation = store.read(key)?;
        let request = need(&operation, "request")?;
        let other = match revision { Some(r) => need(need(request, "candidate")?, "revision_id")?.str() != Some(r), None => false };
        if other || need(request, "target_id")?.str() != Some(target) {
            return Err(Error::project("promotion_request_conflict", "This key names another revision.",
                "Use the original revision or omit it for --status."));
        }
        operation
    } else {
        let revision = match revision {
            Some(r) => r,
            None => return Err(Error::project("promotion_revision_required", "Pass a retained revision ID, or use --status.",
                "Inspect the staged result's change.revision_id.")),
        };
        replayed = store.promote(revision, key, target)?.1;
        store.read(key)?
    };
    let result = need(&operation, "result")?;
    let manifest = store.manifest()?;
    let now = current_target(&manifest, &store.state(&manifest)?, "cad");
    let promoted = at(result, "outcome").str() == Some("promoted");
    let advanced = !status_only && !replayed && promoted;
    let accepted = if promoted { need(&operation, "accepted_version")?.clone() } else { Json::Null };
    let status = if at(result, "outcome").str() == Some("not_promoted") { "not_promoted" } else { "success" };
    let mut out = json::obj(vec![
        ("command", "promote".into()), ("status", status.into()), ("request_key", key.into()),
        ("revision_id", need(need(need(&operation, "request")?, "candidate")?, "revision_id")?.clone()),
    ]);
    out.update(store.response_fields(key)?);
    let step = if accepted.truthy() { format!("{}output.step", need_str(&accepted, "path")?).into() } else { Json::Null };
    out.update(json::obj(vec![
        ("current_advanced", advanced.into()), ("status_only", status_only.into()), ("replayed", replayed.into()),
        ("accepted_revision_now", at(&now, "revision_id").clone()), ("accepted_version_now", at(&legacy_current(&manifest), "version").clone()),
        ("working_revision_now", store.changes.working_revision_id()?), ("outputs", json::obj(vec![("step", step)])),
        ("more_at", "agentcad docs promote".into()),
    ]));
    let root = if ctx.layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&store.root))) } else { String::new() };
    if accepted.truthy() {
        out.set("version", need(&accepted, "version")?.clone());
        out.set("label", need(&accepted, "label")?.clone());
        let plan = at(&operation, "materialization");
        if plan.truthy() { out.set("outputs", need(need(plan, "meta")?, "outputs")?.clone()); }
        if advanced {
            let label = format!("v{} · {}", versioning::py_str(at(&accepted, "version")), versioning::py_str(at(&accepted, "label")));
            if let Err(e) = record_failure(ctx, &store.root, &label, "accepted_without_viewer", started_ns) {
                if e.kind != Kind::Os { return Err(e); }
                out.set("warnings", json::arr(vec![format!("The model was accepted, but the live viewer status could not update: {}", e.message)]));
            }
        }
    }
    if replayed || status_only {
        out.set("notes", json::arr(vec!["The receipt and before/after versions describe the original decision; this lookup/replay changes no selection."]));
    }
    let revision_id = versioning::py_str(at(&out, "revision_id"));
    if at(result, "lifecycle").str() != Some("completed") {
        out.set("status", "pending".into());
        out.set("suggestion", format!("agentcad promote {} --idempotency-key {}{} — resume the same saved operation", revision_id, shlex::quote(key), root).into());
    } else if at(result, "outcome").str() == Some("not_promoted") {
        out.set("suggestion", format!("agentcad check-spec {}{} — inspect saved checks; after repair or new evidence, use a new promotion key", shlex::quote(&revision_id), root).into());
    } else if !status_only {
        let step = need_str(need(&out, "outputs")?, "step")?;
        let step = shlex::quote(&ctx.layout.response_path(&store.root.join(step)));
        out.set("next_actions", json::arr(vec![format!("agentcad view {}{} — inspect the accepted model", step, root),
            format!("agentcad inspect {}{} — inspect the saved geometry", step, root)]));
    }
    Ok(out)
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let started_ns = base::clock::now_ns();
    let on = args.flag("experimental_changes");
    if !on {
        ctx.quiet = true;
        return Err(experimental::stop(ctx, experimental::required(experimental::DEFAULT_REQUIRED), false));
    }
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() {
        if let Err(f) = ctx.layout.read_manifest(false) { return Err(experimental::fault(ctx, f, on)); }
    }
    ctx.quiet = args.flag("status_only");
    let key: Json = args.str("idempotency_key").map(|s| s.to_string()).into();
    let revision: Json = args.str("revision").map(|s| s.to_string()).into();
    let outputs = json::obj(vec![("step", Json::Null)]);
    match payload(ctx, args, started_ns) {
        Ok(out) => {
            let refused = at(&out, "status").str() == Some("not_promoted");
            experimental::emit(ctx, out, on);
            if refused { Err(Stop::Exit(1)) } else { Ok(()) }
        }
        Err(e) => {
            if e.kind == Kind::Unported { return Err(Stop::Defer); }
            let mut out = if e.kind == Kind::Project && !e.reason.is_empty() {
                let mut out = if e.reason.as_str() == "promotion_refused" { changes_core::promotion::refused_payload("promote", &e) }
                    else { project::Fault::new(&e.reason, e.message.clone(), e.suggestion.clone()).payload("promote") };
                out.update(json::obj(vec![("request_key", key), ("revision_id", revision), ("current_advanced", false.into()), ("outputs", outputs)]));
                out
            } else {
                let shown = shlex::quote(&versioning::py_str(&key));
                json::obj(vec![
                    ("command", "promote".into()), ("status", "error".into()), ("reason", "promotion_unavailable".into()),
                    ("message", format!("Could not finish or read promotion: {}", e.message).into()), ("request_key", key),
                    ("revision_id", revision), ("current_advanced", false.into()), ("outputs", outputs),
                    ("more_at", "agentcad docs promote".into()),
                    ("suggestion", format!("Inspect the retained revision and retry the same key, or run agentcad promote --idempotency-key {} --status.", shown).into()),
                ])
            };
            if out.get("command").is_none() { out.set("command", "promote".into()); }
            experimental::emit(ctx, out, on);
            Err(Stop::Exit(1))
        }
    }
}
