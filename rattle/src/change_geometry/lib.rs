//! What retained changes need from the geometry kernel: the measurement of declared checks
//! (change_checks.py `measure_geometry`), the validation of `recover`, and the viewer page of a
//! candidate revision (working_viewer.py).
use base::json::{self, Json};
use base::paths;
use changes_core::store::ChangeStore;
use project::Layout;
use std::path::{Path, PathBuf};
use viewer::live::{self, Home};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// `validated_metrics(load_cad_shape(path))`. The error text is that of the load.
pub fn validate(path: &Path) -> Result<(Json, Json), String> {
    let shape = geom_step::load(&paths::text(path), None)?;
    geom_build::validated_metrics(shape, "deliverable", None)
}

/// `validated_metrics(load_cad_shape(path), profile, source_path=path)`.
pub fn validate_file(path: &Path, profile: &str) -> Result<(Json, Json), String> {
    let text = paths::text(path);
    let shape = geom_step::load(&text, None)?;
    geom_build::validated_metrics(shape, profile, Some(&text))
}

/// `measure_geometry`.
pub fn measure(path: &Path, probe_boxes: &[Json]) -> Result<Json, String> {
    let shape = geom_step::load(&paths::text(path), None)?;
    let answer = geom_base::ask("bounds", shape, vec![("optimal", true.into())])?;
    if answer.get("low").is_none() { return Err("Bnd_Box is void".to_string()); }
    let (low, high) = (geom_base::point(answer.get("low")), geom_base::point(answer.get("high")));
    let dimensions = json::obj(vec![("x", (high[0] - low[0]).into()), ("y", (high[1] - low[1]).into()), ("z", (high[2] - low[2]).into())]);
    Ok(json::obj(vec![
        ("dimensions", dimensions),
        ("cylinders", Json::Arr(geom_features::extract_cylinders(shape)?)),
        ("material_volumes", Json::Arr(geom_features::material_volumes(shape, probe_boxes)?)),
    ]))
}

/// `enable`: the project record follows the working selection.
pub fn enable(home: &Home, root: &Path) -> Result<String, String> {
    let root = paths::resolve(root);
    let token = live::project_token(home, &root)?;
    let _lock = home.locked("registry")?;
    let mut record = live::record(home, &token)?;
    if !record.truthy() { record = json::obj(vec![("root", paths::text(&root).into()), ("versions", json::obj(vec![]))]); }
    record.set("experimental_changes", true.into());
    save(home, &token, &record)?;
    Ok(token)
}

fn save(home: &Home, token: &str, record: &Json) -> Result<(), String> {
    versioning::atomic_write_json(&home.record_path(token)?, record).map_err(|e| e.message)
}

/// `d.setdefault(key, {})`
fn child<'a>(value: &'a mut Json, key: &str) -> Result<&'a mut Json, String> {
    if value.get(key).is_none() { value.set(key, json::obj(vec![])); }
    value.get_mut(key).filter(|v| v.is_obj()).ok_or_else(|| format!("Viewer record field {} is not an object.", key))
}

fn file_hash(path: &Path) -> Result<String, String> {
    versioning::read_bytes(path).map(|d| versioning::sha256_hex(&d)).map_err(|e| e.message)
}

/// `prepare`: publishes one complete HTML and GLB pair of a revision, never a partial render.
pub fn prepare(home: &Home, root: &Path, revision: &str, ensure_live_url: bool) -> Result<(), String> {
    let store = ChangeStore::new(root);
    let saved = store.read(revision).map_err(|e| e.message)?;
    let checked = store.read_checks(revision).map_err(|e| e.message)?;
    let geometry = at(at(at(&saved, "candidate"), "deliverables"), "cad").items().first().cloned();
    let token = enable(home, root)?;
    if ensure_live_url { let _ = live::ensure_service(home); }
    let receipt = at(&checked, "receipt").clone();
    let geometry = match geometry { Some(g) if receipt.truthy() => g, _ => return Ok(()) };
    let key = at(&receipt, "content_sha256").str().unwrap_or("").to_string();
    let parent = store.path(&format!(".agentcad/working_viewer/{}", revision)).map_err(|e| e.message)?;
    std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let target = store.path(&format!(".agentcad/working_viewer/{}/{}", revision, key)).map_err(|e| e.message)?;
    let lock = versioning::file_lock(&parent.join("prepare.lock"), changes_core::requests::WAIT_MS, 50).map_err(|e| e.message)?;
    if lock.is_none() { return Err("Candidate view is being prepared; retry view REVISION.".to_string()); }
    let label = at(at(&saved, "request"), "label").clone();
    if !target.exists() {
        let directory = parent.join(format!("prepare-{}", versioning::token_hex(4).map_err(|e| e.message)?));
        std::fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let made = render_pair(home, &store, &saved, &receipt, &geometry, revision, &directory, ensure_live_url)
            // Fails if a source or check changed while the page was made.
            .and_then(|_| store.read(revision).map_err(|e| e.message))
            .and_then(|_| std::fs::rename(&directory, &target).map_err(|e| e.to_string()));
        if made.is_err() { let _ = std::fs::remove_dir_all(&directory); }
        made?;
    }
    let inside = |name: &str| store.path(&format!(".agentcad/working_viewer/{}/{}/{}", revision, key, name)).map_err(|e| e.message);
    let (html, glb) = (inside("viewer.html")?, inside("output.glb")?);
    let artifact = format!("revisions/{}/{}/viewer.html", revision, key);
    let record = live::record(home, &token)?;
    let previous = at(&record, "revision_artifacts").get(&artifact).cloned();
    if let Some(previous) = previous.filter(|p| p.truthy()) {
        if at(&previous, "sha256").str() != Some(file_hash(&html)?.as_str()) || at(&previous, "glb_sha256").str() != Some(file_hash(&glb)?.as_str()) {
            return Err("Published candidate media changed; retained source is unchanged.".to_string());
        }
    }
    let relative = |path: &Path| paths::text(path.strip_prefix(&store.root).unwrap_or(path));
    let item = json::obj(vec![
        ("revision_id", revision.into()), ("version", revision.into()), ("label", label), ("receipt_sha256", key.as_str().into()),
        ("generation", at(at(&saved, "request"), "selection_generation").clone()), ("artifact", artifact.as_str().into()),
        ("html", relative(&html).into()), ("sha256", file_hash(&html)?.into()), ("glb_sha256", file_hash(&glb)?.into()),
    ]);
    let _registry = home.locked("registry")?;
    let mut record = live::record(home, &token)?;
    if let Some(failures) = Some(child(&mut record, "view_failures")?) { failures.remove(revision); }
    child(&mut record, "revision_artifacts")?.set(&artifact, item.clone());
    // A late rendering of an old receipt can't overwrite the newest one of this revision.
    let newest = store.read_checks(revision).map_err(|e| e.message)?;
    if at(at(&newest, "receipt"), "content_sha256").str() == Some(key.as_str()) {
        child(&mut record, "working_snapshots")?.set(revision, item.clone());
    }
    if store.working_revision_id().map_err(|e| e.message)?.str() == Some(revision) {
        record.set("last_working_visual", item);
    }
    save(home, &token, &record)
}

fn render_pair(home: &Home, store: &ChangeStore, saved: &Json, receipt: &Json, geometry: &Json, revision: &str, directory: &Path,
    ensure_live_url: bool) -> Result<(), String> {
    let source = store.attempt(revision).map_err(|e| e.message)?.verify(geometry).map_err(|e| e.message)?;
    let glb: PathBuf = directory.join("output.glb");
    let shape = geom_step::load(&paths::text(&source), None)?;
    geom_export::glb(shape, &paths::text(&glb), geom_export::LINEAR_DEFLECTION, &[])?;
    let label = at(at(saved, "request"), "label").clone();
    let key = at(receipt, "content_sha256").str().map(|s| s.to_string());
    let context = viewer::canonical::build_viewer_context(home, &viewer::canonical::Context {
        root: Some(store.root.clone()), label: Some(label.clone()), kind: "revision".to_string(), version: None,
        revision_id: Some(revision.to_string()), receipt_sha256: key, view_id: None, source: None,
        models: Some(json::obj(vec![("a", json::obj(vec![("version", Json::Null), ("revision_id", revision.into()),
            ("receipt_sha256", at(receipt, "content_sha256").clone()), ("label", label)]))])),
        live_url: None, ensure_live_url,
    })?;
    let mut page = viewer::render::Page::default();
    page.glb_a = Some(glb);
    page.label_a = Some(revision.to_string());
    page.default_mode = "spec".to_string();
    page.review = Some(json::obj(vec![("change_receipt", receipt.clone()), ("check_policy", at(saved, "policy").clone())]));
    page.viewer_context = Some(context);
    viewer::render::render_unified(&directory.join("viewer.html"), &page)
}

/// `reference`: how to open a revision in the live viewer.
pub fn reference(home: &Home, root: &Path, revision: &str, open_browser: bool) -> Result<Json, String> {
    let token = enable(home, root)?;
    let record = live::record(home, &token)?;
    let config = if open_browser { live::ensure_service(home)? } else { live::configuration(home)? };
    let url = if config.port != 0 { Some(format!("http://127.0.0.1:{}/projects/{}/", config.port, token)) } else { None };
    let mut result = json::obj(vec![("revision_id", revision.into()), ("opened", false.into()), ("comments_enabled", url.is_some().into()),
        ("pinned_revision_id", Json::Null)]);
    if let Some(url) = url {
        result.set("url", url.as_str().into());
        result.set("canonical_url", url.into());
    }
    if let Some(html) = at(&record, "working_snapshots").get(revision).and_then(|item| item.get("html")).and_then(|h| h.str()) {
        result.set("snapshot", paths::text(&root.join(html)).into());
    }
    if open_browser { result.update(live::open_project(home, root)?); }
    Ok(result)
}

/// `finish_response` for a newly executed attempt: prepares its view and adds it to the response.
pub fn finish_response(layout: &Layout, root: &Path, revision: &str, open_browser: bool, mut payload: Json) -> Json {
    if !matches!(at(&payload, "command").str(), Some("run") | Some("import") | Some("changes") | Some("check-spec")) { return payload; }
    let found = Home::for_layout(layout).map_err(|f| f.message).and_then(|home| {
        let made = prepare(&home, root, revision, open_browser).and_then(|_| reference(&home, root, revision, open_browser));
        if let Err(message) = &made { let _ = note_failure(&home, root, revision, message); }
        made
    });
    match found {
        Ok(mut result) => {
            let opened = at(&result, "opened").truthy() || at(at(&payload, "project_viewer"), "opened").truthy();
            result.set("opened", opened.into());
            payload.set("project_viewer", result);
            payload.set("viewer_opened", opened.into());
        }
        Err(message) => payload.set("project_viewer", json::obj(vec![("status", "unavailable".into()), ("opened", false.into()),
            ("revision_id", revision.into()), ("message", message.into())])),
    }
    payload
}

fn note_failure(home: &Home, root: &Path, revision: &str, message: &str) -> Result<(), String> {
    let token = enable(home, root)?;
    let _lock = home.locked("registry")?;
    let mut record = live::record(home, &token)?;
    let short: String = message.chars().take(2000).collect();
    child(&mut record, "view_failures")?.set(revision, short.into());
    save(home, &token, &record)
}
