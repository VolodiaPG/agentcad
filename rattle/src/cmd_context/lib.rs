//! `agentcad context` (commands/context.py, recovery.py, and the status half of instructions.py and skill.py).
use base::json::{self, Json};
use changes_core::{experimental, intent};
use changes_core::store::ChangeStore;
use base::{paths, shlex};
use project::{Ctx, Outcome, Stop};
use std::path::Path;

use data::{fingerprint, skill as skill_text, version};

/// The fingerprint in the first complete guide marker.
fn installed_fingerprint(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(at) = rest.find("<!-- agentcad-guide: ") {
        rest = &rest[at + 21..];
        let size = rest.bytes().take_while(|b| b.is_ascii_digit() || (*b >= b'a' && *b <= b'f')).count();
        if size > 0 && rest[size..].starts_with(" -->") { return Some(&rest[..size]); }
    }
    None
}

fn instructions_status(root: &Path, runtime: &str) -> Result<Json, Stop> {
    let mut files = Vec::new();
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let data = match std::fs::read(root.join(name)) { Ok(d) => d, Err(_) => continue };
        // Python falls back to the locale's encoding.
        let text = String::from_utf8(data).map_err(|_| Stop::Defer)?;
        if !text.contains("<!-- agentcad:start -->") { continue; }
        files.push((name.to_string(), Json::from(if installed_fingerprint(&text) == Some(fingerprint(runtime)) { "current" } else { "stale" })));
    }
    let state = if files.is_empty() { "missing" } else if files.iter().any(|(_, v)| v.str() == Some("current")) { "current" } else { "stale" };
    Ok(json::obj(vec![("state", state.into()), ("files", Json::Obj(files))]))
}

fn skill_status(root: &Path, runtime: &str) -> Result<Json, Stop> {
    let path = root.join(".claude/skills/agentcad/SKILL.md");
    let state = match std::fs::read(&path) {
        Err(_) => "missing",
        Ok(data) => if String::from_utf8(data).map_err(|_| Stop::Defer)?.as_str() == skill_text(runtime) { "current" } else { "stale" },
    };
    Ok(json::obj(vec![("state", state.into()), ("path", paths::text(&path).into())]))
}

/// `v3_label` gives 3 and "label"; `v3` gives 3 and "v3".
fn version_folder(name: &str) -> Option<(i64, String)> {
    let rest = name.strip_prefix("v")?;
    let size = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    let number = rest[..size].parse::<i64>().ok()?;
    if number < 1 { return None; }
    let tail = &rest[size..];
    if tail.is_empty() { return Some((number, name.to_string())); }
    let label = tail.strip_prefix("_")?;
    if label.is_empty() || label.contains('\n') { None } else { Some((number, label.to_string())) }
}

fn success(row: Option<&Json>) -> bool { row.and_then(|r| r.get("status")).map(|s| s.str() == Some("success")).unwrap_or(true) }

/// Version folders whose history is incomplete. It only reads.
pub fn recovery_summary(root: &Path, manifest: &Json) -> Json {
    let versions = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    let trimmed = |v: &Json| v.get("path").and_then(|p| p.str()).unwrap_or("").trim_end_matches('/').to_string();
    let mut folders: Vec<(i64, String, String)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) { continue; }
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some((number, label)) = version_folder(&name) { folders.push((number, name, label)); }
        }
    }
    folders.sort();
    let mut candidates = Vec::new();
    for (number, name, inferred) in &folders {
        // The last of two entries with one path wins, as in the dict that Python builds.
        let entry = versions.iter().rev().find(|v| trimmed(v) == *name);
        let step = root.join(name).join("output.step");
        let meta = root.join(name).join("meta.json");
        let (metadata, corrupt) = if !meta.exists() { (None, false) } else {
            match project::read_json(&meta) { Ok(m) if m.is_obj() => (Some(m), false), _ => (None, true) }
        };
        let mut issues: Vec<&str> = Vec::new();
        if entry.is_none() { issues.push("missing_manifest_entry"); }
        if corrupt { issues.push("corrupt_metadata"); } else if metadata.is_none() { issues.push("missing_metadata"); }
        if (entry.is_none() || metadata.is_none() || success(entry) || success(metadata.as_ref())) && !step.is_file() { issues.push("missing_core_step"); }
        if versions.iter().any(|v| v.get("version").and_then(|n| n.int()) == Some(*number) && trimmed(v) != *name) { issues.push("version_number_conflict"); }
        if folders.iter().filter(|f| f.0 == *number).count() > 1 { issues.push("duplicate_version_number"); }
        if entry.map(|e| e.get("version").and_then(|n| n.int()) != Some(*number)).unwrap_or(false) { issues.push("manifest_version_mismatch"); }
        if metadata.as_ref().and_then(|m| m.get("version")).map(|n| n.int() != Some(*number)).unwrap_or(false) { issues.push("metadata_version_mismatch"); }
        if issues.is_empty() { continue; }
        let named = |row: Option<&Json>| row.and_then(|r| r.get("label")).filter(|l| l.truthy()).cloned();
        let label = named(entry).or_else(|| named(metadata.as_ref())).unwrap_or(Json::from(inferred.as_str()));
        let blocked = issues.iter().any(|i| ["version_number_conflict", "duplicate_version_number", "manifest_version_mismatch", "metadata_version_mismatch"].contains(i));
        let recoverable = step.is_file() && !corrupt && !blocked && success(entry) && success(metadata.as_ref());
        let mut row = json::obj(vec![
            ("version", Json::Int(*number)), ("label", label), ("path", format!("{}/", name).into()),
            ("step", if step.is_file() { format!("{}/output.step", name).into() } else { Json::Null }),
            ("issues", json::arr(issues)), ("recoverable", recoverable.into()),
        ]);
        if recoverable { row.set("recovery_command", format!("agentcad recover {}", name).into()); }
        candidates.push(row);
    }
    let recoverable = candidates.iter().filter(|c| c.get("recoverable").and_then(|r| r.bool()) == Some(true)).count();
    json::obj(vec![("status", if candidates.is_empty() { "clean" } else { "needed" }.into()), ("candidate_count", candidates.len().into()),
        ("recoverable_count", recoverable.into()), ("candidates", Json::Arr(candidates))])
}

/// The delivery state of each version that has saved specification checks.
fn artifact_readiness(ctx: &Ctx, versions: &[Json]) -> Result<Vec<Json>, versioning::Error> {
    let mut rows = Vec::new();
    for v in versions {
        let folder = ctx.layout.version_dir(v).map_err(|f| versioning::Error::value(&f.message))?;
        let step = folder.join("output.step");
        if !step.is_file() || intent::read_checks(&step).is_empty() { continue; }
        // Python stops with a traceback on corrupt metadata. Without it, there is no evidence that the geometry is ready.
        let meta = project::read_json(&folder.join("meta.json")).unwrap_or(Json::Null);
        let saved = |key: &str| meta.get(key).filter(|g| g.truthy()).cloned();
        let mut geometry = saved("geometry_readiness").or_else(|| saved("delivery_readiness")).unwrap_or_else(|| json::obj(Vec::new()));
        let digest = base::sha256::file(&step).map_err(|e| versioning::Error::os(e, &step))?;
        if geometry.get("artifact_sha256").and_then(|d| d.str()) != Some(digest.as_str()) {
            geometry.set("ready", false.into());
            geometry.set("blocking_reasons", json::arr(vec!["geometry_evidence_stale"]));
        }
        let field = |key: &str| v.get(key).cloned().unwrap_or(Json::Null);
        let mut row = json::obj(vec![("version", field("version")), ("label", field("label")), ("delivery_readiness", geometry)]);
        intent::project_intent(&mut row, &step)?;
        rows.push(row);
    }
    Ok(rows)
}

fn working_change(root: &Path) -> Result<Json, versioning::Error> {
    let store = ChangeStore::new(root);
    let working = store.working_revision_id()?;
    let revision = working.str().ok_or_else(|| versioning::Error::value("no working revision is selected"))?;
    let saved = store.read(revision)?;
    let checks = store.read_checks(revision)?;
    let request = versioning::need(&saved, "request")?;
    let state = checks.some("receipt").and_then(|r| r.get("validation_state")).cloned().unwrap_or("pending".into());
    Ok(json::obj(vec![("revision_id", versioning::need(request, "revision_id")?.clone()), ("promotion_mode", versioning::need(request, "promotion_mode")?.clone()),
        ("status", versioning::need(&saved, "status")?.clone()), ("validation_state", state)]))
}

pub fn run(ctx: &mut Ctx, args: &cli::Args) -> Outcome {
    let opted_in = args.flag("experimental_changes");
    let manifest = experimental::manifest(ctx, opted_in)?;
    let root = ctx.layout.build_root.clone();
    let versions = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    let runtime = manifest.get("runtime").filter(|r| r.truthy()).and_then(|r| r.str()).unwrap_or("build123d").to_string();
    let instructions = instructions_status(&ctx.layout.project_root, &runtime)?;
    let skill = skill_status(&ctx.layout.project_root, &runtime)?;
    let option = if ctx.layout.configured() { format!(" --build-dir {}", shlex::quote(&paths::text(&root))) } else { String::new() };
    let mut actions = Vec::new();
    let state = |report: &Json| report.get("state").and_then(|s| s.str()).unwrap_or("").to_string();
    if state(&instructions) != "current" {
        let what = if state(&instructions) == "missing" { "install the agent guide into AGENTS.md/CLAUDE.md" } else { "refresh the outdated agent guide in AGENTS.md/CLAUDE.md" };
        actions.push(format!("agentcad instructions{} install \u{2014} {}", option, what));
    }
    if state(&skill) != "current" {
        let what = if state(&skill) == "missing" { "install the Claude Code skill" } else { "refresh the outdated Claude Code skill" };
        actions.push(format!("agentcad skill{} install \u{2014} {}", option, what));
    }
    let field = |v: &Json, key: &str| v.get(key).cloned().unwrap_or(Json::Null);
    let rows = versions.iter().map(|v| json::obj(vec![
        ("version", field(v, "version")), ("label", field(v, "label")), ("status", field(v, "status")), ("path", field(v, "path")),
        ("source", v.get("source").cloned().unwrap_or("script".into())),
    ])).collect();
    let mut response = json::obj(vec![
        ("command", "context".into()), ("status", "success".into()), ("project", field(&manifest, "name")), ("tool_version", version().into()),
        ("current", field(&manifest, "current")), ("version_count", versions.len().into()), ("versions", Json::Arr(rows)),
        ("recovery", recovery_summary(&root, &manifest)),
        ("agent_setup", json::obj(vec![("guide_fingerprint", fingerprint(&runtime).into()), ("instructions", instructions), ("skill", skill)])),
    ]);
    let reviews = reviews::review_summary(&root).map_err(|e| experimental::stop(ctx, e, opted_in))?;
    let open = reviews.get("open_review_comments").map(|n| n.truthy()).unwrap_or(false);
    response.update(reviews);
    let rows = artifact_readiness(ctx, &versions).map_err(|e| experimental::stop(ctx, e, opted_in))?;
    if !rows.is_empty() { response.set("artifact_readiness", Json::Arr(rows)); }
    if opted_in && root.join(".agentcad/changes/working.json").exists() {
        response.set("working_change", match working_change(&root) {
            Ok(change) => change,
            Err(e) => json::obj(vec![("status", "unavailable".into()), ("message", e.message.into())]),
        });
    }
    if !actions.is_empty() { response.set("next_actions", json::arr(actions)); }
    if open { response.set("review_next_action", format!("agentcad review{} list --status open", option).into()); }
    experimental::emit(ctx, response, opted_in);
    Ok(())
}
