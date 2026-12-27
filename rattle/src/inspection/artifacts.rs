//! inspection_artifacts.py: saved evidence in bounded chunks. No geometry work.
use crate::cache::{self, Lease};
use crate::util;
use crate::Failure;
use base::json::{self, Json};
use base::{paths, shlex};
use geom_manifest::{digest, MANIFEST_NAME, SCHEMA_VERSION};
use project::Layout;
use std::path::Path;

pub const DEFAULT_CHUNK_BYTES: i64 = 3072;
pub const MAX_CHUNK_BYTES: i64 = 49152;
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;

fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }
pub fn unavailable(message: &str) -> Failure { Failure::of("ArtifactUnavailable", message.to_string(), "inspection_artifact_unavailable") }

/// `_regular`: checks the path as written, links included.
pub fn regular(path: &str, boundary: &str) -> Result<String, Failure> {
    let (path, boundary) = (util::absolute(path), util::absolute(boundary));
    if !paths::is_relative_to(Path::new(&path), Path::new(&boundary)) { return Err(unavailable("Use a returned artifact from this baseline and build root.")); }
    let mut candidate = Path::new(&path).to_path_buf();
    loop {
        if util::is_link(&candidate) { return Err(unavailable("Inspection artifact reads cannot follow symlinks.")); }
        if candidate.as_path() == Path::new(&boundary) || !candidate.pop() { break; }
    }
    if !Path::new(&path).is_file() { return Err(unavailable("Artifact is missing, expired or evicted. Request fresh evidence; old bytes are not regenerated.")); }
    Ok(path)
}

fn read_object(path: &str) -> Result<(Json, String), Failure> {
    let raw = std::fs::read(path).map_err(|e| util::io(e, Path::new(path)))?;
    if raw.len() > MAX_JSON_BYTES { return Err(unavailable("Inspection JSON exceeds the 32 MiB retrieval validation limit.")); }
    let value = std::str::from_utf8(&raw).map_err(|e| Failure::value(e.to_string())).and_then(|t| json::parse(t).map_err(Failure::value))?;
    if !value.is_obj() { return Err(unavailable("Inspection artifact is not a JSON object.")); }
    Ok((value, geom_base::sha256(&raw)))
}

/// (digest, size, chunk) of one read of the file.
fn read_chunk(path: &str, offset: i64, length: i64) -> Result<(String, i64, Vec<u8>), Failure> {
    let stamp = || std::fs::metadata(path).map(|m| (m.len(), m.modified().ok())).map_err(|e| util::io(e, Path::new(path)));
    let before = stamp()?;
    let data = std::fs::read(path).map_err(|e| util::io(e, Path::new(path)))?;
    if stamp()? != before { return Err(unavailable("Artifact changed during the read; restore its original bytes before retrying.")); }
    let size = data.len() as i64;
    if size == 0 || offset >= size { return Err(unavailable("artifact_offset must be smaller than the nonempty artifact's byte count.")); }
    let chunk = data[offset as usize..size.min(offset.saturating_add(length)) as usize].to_vec();
    Ok((geom_base::sha256(&data), size, chunk))
}

/// `_manifest`: the checked manifest of a baseline and the SHA-256 of its file.
pub fn manifest(step: &str) -> Result<(Json, String), Failure> {
    let path = regular(&geom_manifest::sibling(step, MANIFEST_NAME), &util::parent(step))?;
    let (mut saved, file_sha) = read_object(&path)?;
    let need = |row: &Json, key: &str| row.get(key).cloned().ok_or_else(|| Failure::new("KeyError", format!("'{}'", key)));
    let checksum = saved.remove("manifest_id").ok_or_else(|| Failure::new("KeyError", "'manifest_id'".to_string()))?;
    let baseline = need(&saved, "baseline")?;
    if need(&saved, "schema_version")?.num() != Some(SCHEMA_VERSION as f64) || checksum.str() != Some(digest(&saved).as_str())
        || need(&baseline, "file")?.str() != Some(geom_step::name(step).as_str()) {
        return Err(unavailable("Geometry manifest integrity or baseline binding failed; restore the original manifest."));
    }
    saved.set("manifest_id", checksum);
    let data = std::fs::read(step).map_err(|e| util::io(e, Path::new(step)))?;
    // Reading zero bytes of an empty file is refused, as in Python.
    if data.is_empty() { return Err(unavailable("artifact_offset must be smaller than the nonempty artifact's byte count.")); }
    if need(&baseline, "sha256")?.str() != Some(geom_base::sha256(&data).as_str()) {
        return Err(unavailable("Baseline changed; restore the original geometry before retrieving its artifacts."));
    }
    Ok((saved, file_sha))
}

fn binding(data: Option<&Json>, saved: &Json) -> Result<(), Failure> {
    let fits = data.map(|d| d.is_obj() && d.get("manifest_id") == saved.get("manifest_id")
        && d.get("baseline_sha256") == saved.get("baseline").and_then(|b| b.get("sha256"))).unwrap_or(false);
    if fits { Ok(()) } else { Err(unavailable("Artifact belongs to another geometry manifest or baseline.")) }
}

fn checked_report(path: &str, saved: &Json) -> Result<(Json, String), Failure> {
    let (mut data, file_sha) = read_object(path)?;
    let checksum = data.remove("sha256").ok_or_else(|| Failure::new("KeyError", "'sha256'".to_string()))?;
    binding(Some(&data), saved)?;
    let revision: String = text(&data, "analysis_revision").chars().take(16).collect();
    if checksum.str() != Some(digest(&data).as_str()) || geom_step::name(path) != format!("report_{}.json", revision) {
        return Err(unavailable("Inspection report integrity check failed."));
    }
    Ok((data, file_sha))
}

fn check_derived(path: &str, saved: &Json, cache: &mut Lease) -> Result<String, Failure> {
    let name = geom_step::name(path);
    if name.starts_with("report_") { return Ok(checked_report(path, saved)?.1); }
    if name.starts_with("bundle_") {
        let (data, file_sha) = read_object(path)?;
        if name != format!("bundle_{}.json", &digest(&data)[..16]) { return Err(unavailable("Inspection bundle integrity check failed.")); }
        if data.get("manifest_id").is_some() { binding(Some(&data), saved)?; }
        else {
            // Older catalogues did not carry their own baseline binding.
            let revision: String = text(&data, "analysis_revision").chars().take(16).collect();
            let report = regular(&util::join(&util::parent(path), &format!("report_{}.json", revision)), &util::parent(path))?;
            cache.validate(&[report.clone()], None)?;
            if checked_report(&report, saved)?.0.get("analysis_revision") != data.get("analysis_revision") {
                return Err(unavailable("Inspection bundle analysis binding failed."));
            }
        }
        return Ok(file_sha);
    }
    let suffix = geom_step::suffix(path);
    let metadata = regular(&format!("{}.json", &path[..path.len() - suffix.len()]), &util::parent(path))?;
    cache.validate(&[metadata.clone()], None)?;
    let (mut data, file_sha) = read_object(&metadata)?;
    let checksum = data.remove("metadata_sha256").ok_or_else(|| Failure::new("KeyError", "'metadata_sha256'".to_string()))?;
    let request = data.get("request").cloned().ok_or_else(|| Failure::new("KeyError", "'request'".to_string()))?;
    binding(Some(&request), saved)?;
    let stem = &geom_step::name(path)[..geom_step::name(path).len() - suffix.len()];
    if checksum.str() != Some(digest(&data).as_str()) || !stem.ends_with(&format!("_{}", &digest(&request)[..16])) {
        return Err(unavailable("Inspection image evidence integrity check failed."));
    }
    Ok(if suffix == ".png" { text(&data, "png_sha256").to_string() } else { file_sha })
}

/// The arguments of `read_artifact`.
pub struct Read {
    pub file: String,
    pub artifact: String,
    pub offset: i64,
    pub length: i64,
    pub expected_sha256: Option<String>,
    pub expected_expires_at: Option<String>,
}

/// The checks of `read_artifact` that come before any file is read.
pub fn check_request(read: &Read) -> Result<(), Failure> {
    if read.offset < 0 || read.length < 1 || read.length > MAX_CHUNK_BYTES {
        return Err(unavailable(&format!("Use nonnegative artifact_offset and artifact_bytes from 1 to {}.", MAX_CHUNK_BYTES)));
    }
    if let Some(sha) = &read.expected_sha256 {
        if !util::is_hex(sha, 64) { return Err(unavailable("artifact_sha256 must be the returned 64-character SHA-256.")); }
    }
    if read.offset != 0 && read.expected_sha256.is_none() {
        return Err(unavailable("Continuation requires artifact_sha256 from the first chunk; never combine unpinned reads."));
    }
    if let Some(expiry) = &read.expected_expires_at {
        if !util::from_iso(expiry).map(|t| t.1).unwrap_or(false) { return Err(unavailable("artifact_expires_at must be the expiry returned by the first chunk.")); }
    }
    let a = &read.artifact;
    if a.is_empty() || a.contains('\0') || a.contains('\\') || a.split('/').any(|p| p == "..") {
        return Err(unavailable("Use manifest, baseline, or an exact returned inspection artifact reference."));
    }
    Ok(())
}

fn derived_name(name: &str) -> bool { cache::is_group(name) }

/// `read_artifact` for everything but search snapshots. `output_root` is `derived_dir` of the file.
pub fn read_artifact(layout: &Layout, read: &Read, output_root: &str) -> Result<Json, Failure> {
    let source = util::absolute(&read.file);
    // A link must not expose some other file as the baseline or a companion of it.
    regular(&source, &util::parent(&source))?;
    let step = util::resolve(&source);
    let (saved, manifest_sha) = manifest(&step)?;
    let root = util::join(&util::absolute(output_root), "inspection");
    let path = if read.artifact == "manifest" || read.artifact == MANIFEST_NAME {
        geom_manifest::sibling(&step, MANIFEST_NAME)
    } else if read.artifact == "baseline" {
        step.clone()
    } else if geom_step::name(&read.artifact) == read.artifact {
        util::join(&root, &read.artifact)
    } else {
        util::absolute(&read.artifact)
    };
    let path = util::absolute(&path);
    let durable = path == step || path == geom_manifest::sibling(&step, MANIFEST_NAME);
    // A standalone input can already have a cache beside it.
    let parent = util::parent(&path);
    if !durable && ((parent != root && parent != util::join(&util::parent(&step), "inspection")) || !derived_name(&geom_step::name(&path))) {
        return Err(unavailable("Only this baseline, geometry_manifest.json, and returned inspection reports/bundles/images are retrievable."));
    }
    let mut owner = String::new();
    if durable { regular(&path, &util::parent(&step))?; }
    else {
        owner = util::parent(&util::parent(&path));
        regular(&path, &util::absolute(&owner))?;
    }
    let baseline_sha = text(saved.get("baseline").unwrap_or(&Json::Null), "sha256").to_string();
    let mut required = if path == step { baseline_sha.clone() } else { manifest_sha };
    let mut lease: Option<Lease> = None;
    let retention;
    let expected_expiry = read.expected_expires_at.as_deref();
    if durable {
        retention = json::obj(vec![("state", "durable".into())]);
    } else {
        let mut held = Lease::open(layout, Some(&owner), &[path.clone()])?;
        held.validate(&[path.clone()], expected_expiry)?;
        required = check_derived(&path, &saved, &mut held)?;
        retention = held.reference()?;
        lease = Some(held);
    }
    let expires = retention.get("expires_at").and_then(|e| e.str()).map(|s| s.to_string());
    if expected_expiry.is_some() && expires.as_deref() != expected_expiry {
        return Err(unavailable("Artifact retention changed since the first chunk. Start a new read; old evidence is not substituted."));
    }
    if read.offset != 0 && expires.is_some() && expected_expiry.is_none() {
        return Err(unavailable("Continuation of retained evidence requires artifact_expires_at; copy next.cli or next.mcp from the first chunk."));
    }
    let (digest, total, chunk) = read_chunk(&path, read.offset, read.length)?;
    if digest != required { return Err(unavailable("Artifact bytes do not match their saved evidence hash.")); }
    if read.expected_sha256.as_ref().map(|s| *s != digest).unwrap_or(false) {
        return Err(unavailable("Artifact changed since the first chunk; restore the original bytes. No replacement was returned."));
    }
    let next_offset = read.offset + chunk.len() as i64;
    let complete = next_offset == total;
    let build = paths::text(&layout.build_root);
    let mut args = json::obj(vec![("file", step.as_str().into()), ("cwd", paths::text(&layout.project_root).into()), ("build_dir", build.as_str().into()),
        ("artifact", path.as_str().into()), ("artifact_sha256", digest.as_str().into()), ("artifact_offset", next_offset.into()), ("artifact_bytes", read.length.into())]);
    let mut command: Vec<String> = ["agentcad", "inspect", &step, "--artifact", &path, "--artifact-sha256", &digest, "--artifact-offset", &next_offset.to_string(),
        "--artifact-bytes", &read.length.to_string(), "--build-dir", &build].iter().map(|s| s.to_string()).collect();
    if let Some(expires) = &expires {
        args.set("artifact_expires_at", expires.as_str().into());
        command.push("--artifact-expires-at".to_string());
        command.push(expires.clone());
    }
    let mime = if path == step { "model/step" } else if geom_step::suffix(&path) == ".png" { "image/png" } else { "application/json" };
    let next = if complete { Json::Null } else {
        json::obj(vec![("cli", shlex::join(&command).into()), ("mcp", json::obj(vec![("tool", "inspect".into()), ("arguments", args)]))])
    };
    let answer = json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("manifest_id", saved.get("manifest_id").cloned().unwrap_or(Json::Null)),
        ("version", saved.get("version").cloned().unwrap_or(Json::Null)), ("baseline_sha256", baseline_sha.as_str().into()),
        ("artifact", json::obj(vec![("reference", path.as_str().into()), ("sha256", digest.as_str().into()), ("total_bytes", total.into()), ("mime_type", mime.into()),
            ("encoding", "base64".into()), ("offset", read.offset.into()), ("returned_bytes", chunk.len().into()),
            ("data", viewer::proc::base64(&chunk).into()), ("complete", complete.into()), ("retention", retention)])),
        ("next", next)]);
    drop(lease);
    Ok(answer)
}
