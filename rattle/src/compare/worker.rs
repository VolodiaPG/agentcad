//! The bounded workers: a forked copy of this program compares, so that a Boolean that hangs or crashes is only an answer.
use crate::{exact, voxels, Comparison};
use base::json::{self, Json};
use base::{paths, pyfmt};
use geom_base::{ask, int, Shape};
use std::path::{Path, PathBuf};

/// A `_positive_env_float` value: None takes the default.
fn env_float(name: &str) -> Option<f64> {
    let value: f64 = std::env::var(name).ok()?.trim().parse().ok()?;
    if value.is_finite() && value >= 0.0 { Some(value) } else { None }
}

/// The time limit in seconds; 0 in the variable means none.
fn budget(name: &str) -> Option<f64> {
    match env_float(name) { Some(v) if v == 0.0 => None, Some(v) => Some(v), None => Some(30.0) }
}

struct Folder(PathBuf);
impl Drop for Folder { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

enum Ran { Timeout, Failed(String), Done(Comparison), Launch(String), BadResult(String), BadShape(String) }

fn save(folder: &Path, result: Comparison) -> Result<(), String> {
    std::fs::write(folder.join("result.json"), result.data.dumps()).map_err(|e| e.to_string())?;
    if !result.available() { return Ok(()); }
    for (name, shape) in [("shared", result.shared), ("reference_only", result.reference_only), ("candidate_only", result.candidate_only)] {
        let volume = result.data.get("volumes").and_then(|v| v.get(name)).and_then(|v| v.num()).unwrap_or(0.0);
        if let Some(shape) = shape {
            if volume > 0.0 {
                let file = format!("{}.brep", name);
                let answer = ask("compare_save_brep", shape, vec![("path", paths::text(&folder.join(&file)).into())])?;
                if answer.get("written").and_then(|w| w.bool()) != Some(true) { return Err(format!("Could not write worker result {}", file)); }
            }
        }
    }
    Ok(())
}

fn load(folder: &Path, name: &str) -> Result<Option<Shape>, String> {
    let path = folder.join(format!("{}.brep", name));
    if !path.exists() { return Ok(None); }
    geom_step::load(&paths::text(&path), None).map(Some)
}

/// The shape as Python's worker sees it, after a trip through a BREP file: its mesh, and so a few voxels, differ.
fn reread(shape: Shape) -> Result<Shape, String> {
    let path = std::env::temp_dir().join(format!("agentcad-input-{}-{}.brep", std::process::id(), base::clock::now_ns()));
    let saved = ask("compare_save_brep", shape, vec![("path", paths::text(&path).into())]);
    let loaded = saved.and_then(|_| geom_step::load(&paths::text(&path), None));
    let _ = std::fs::remove_file(&path);
    loaded
}

fn run(prefix: &str, timeout: Option<f64>, work: impl FnOnce() -> Result<Comparison, String>) -> Ran {
    let folder = Folder(std::env::temp_dir().join(format!("{}{}-{}", prefix, std::process::id(), base::clock::now_ns())));
    if let Err(e) = std::fs::create_dir(&folder.0) { return Ran::Launch(e.to_string()); }
    let log = folder.0.join("stderr");
    let mut request = json::obj(vec![("log", paths::text(&log).into())]);
    if let Some(t) = timeout { request.set("timeout", t.into()); }
    let answer = match kernel::call("compare_fork", &request) { Ok(a) => a, Err(e) => return Ran::Launch(e) };
    if answer.get("child").and_then(|c| c.bool()) == Some(true) {
        let code: i64 = match work().and_then(|found| save(&folder.0, found)) {
            Ok(()) => 0,
            Err(e) => { eprintln!("{}", e); 1 }
        };
        let _ = kernel::call("compare_exit", &json::obj(vec![("code", code.into())]));
        std::process::exit(code as i32);
    }
    if answer.get("timed_out").and_then(|t| t.bool()) == Some(true) { return Ran::Timeout; }
    let result = folder.0.join("result.json");
    if int(&answer, "code") != 0 || !result.exists() {
        let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).trim().to_string();
        let chars: Vec<char> = text.chars().collect();
        let tail: String = chars.iter().skip(chars.len().saturating_sub(1000)).collect();
        return Ran::Failed(if tail.is_empty() { tail } else { format!(": {}", tail) });
    }
    let data = match std::fs::read_to_string(&result).map_err(|e| e.to_string()).and_then(|text| json::parse(&text)) {
        Ok(d) => d,
        Err(e) => return Ran::BadResult(e),
    };
    let mut found = Comparison { data, shared: None, reference_only: None, candidate_only: None };
    if found.available() {
        let shapes = load(&folder.0, "shared").and_then(|s| Ok((s, load(&folder.0, "reference_only")?, load(&folder.0, "candidate_only")?)));
        match shapes {
            Ok((shared, reference_only, candidate_only)) => {
                found.shared = shared;
                found.reference_only = reference_only;
                found.candidate_only = candidate_only;
            }
            Err(e) => return Ran::BadShape(e),
        }
    }
    Ran::Done(found)
}

pub fn exact(reference: Shape, candidate: Shape) -> Comparison {
    let timeout = budget("AGENTCAD_DIFF_TIMEOUT_S");
    let unavailable = |code: &str, message: String| exact::unavailable(code, &message, None, None);
    match run("agentcad-exact-", timeout, || Ok(exact::compare(reference, candidate))) {
        Ran::Done(found) => found,
        Ran::Timeout => {
            let seconds = timeout.unwrap_or(0.0);
            let mut found = unavailable("exact_comparison_timeout", format!("Exact 3D comparison exceeded its {}s budget.", pyfmt::general(seconds)));
            found.data.set("status", "timeout".into());
            found.data.set("timeout_s", seconds.into());
            found
        }
        Ran::Launch(e) => unavailable("exact_worker_launch_failed", format!("Could not start the exact comparison worker: {}", e)),
        Ran::Failed(suffix) => unavailable("exact_worker_failed", format!("Exact comparison worker exited without a result{}", suffix)),
        Ran::BadResult(e) => unavailable("exact_worker_result_invalid", format!("Exact comparison worker returned an invalid result: {}", e)),
        Ran::BadShape(e) => unavailable("exact_worker_shape_invalid", format!("Could not load exact comparison worker geometry: {}", e)),
    }
}

pub fn approximate(reference: Shape, candidate: Shape) -> Comparison {
    let timeout = budget("AGENTCAD_APPROX_DIFF_TIMEOUT_S");
    let resolution = env_float("AGENTCAD_APPROX_RESOLUTION_MM").filter(|r| *r != 0.0);
    let unavailable = |code: &str, message: String| voxels::unavailable(code, &message);
    match run("agentcad-approximate-", timeout, || voxels::compare(reread(reference)?, reread(candidate)?, resolution)) {
        Ran::Done(found) => found,
        Ran::Timeout => {
            let seconds = timeout.unwrap_or(0.0);
            Comparison {
                data: json::obj(vec![
                    ("method", "approximate_voxel_volume".into()), ("status", "timeout".into()), ("timeout_s", seconds.into()),
                    ("reason", json::obj(vec![("code", "approximate_comparison_timeout".into()),
                        ("message", format!("Approximate 3D comparison exceeded its {}s budget.", pyfmt::general(seconds)).into())])),
                    ("suggestion", "Retry the same saved-model `agentcad diff` with a larger AGENTCAD_APPROX_DIFF_TIMEOUT_S; do not rerun the CAD build or import.".into()),
                ]),
                shared: None, reference_only: None, candidate_only: None,
            }
        }
        Ran::Launch(e) => unavailable("approximate_worker_launch_failed", format!("Could not start the approximate comparison worker: {}", e)),
        Ran::Failed(suffix) => unavailable("approximate_worker_failed", format!("Approximate worker exited without a result{}", suffix)),
        Ran::BadResult(e) => unavailable("approximate_worker_result_invalid", format!("Approximate worker returned an invalid result: {}", e)),
        Ran::BadShape(e) => unavailable("approximate_worker_shape_invalid", format!("Could not load approximate worker geometry: {}", e)),
    }
}
