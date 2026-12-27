//! `part_overlap.bounded_overlaps`: the shared volume of part pairs, computed in a forked copy under a time limit.
//! Finished pairs survive a timeout. `overlaps` has the signature `geom_validation::guidance::Overlaps`.
use base::json::{self, Json};
use geom_base::Shape;
use geom_validation::worker;
use std::io::Write;
use std::path::Path;

const MAX_PAIRS: usize = 128;
const TIMEOUT_S: f64 = 5.0;

fn unavailable(reason: Json) -> Json { json::obj(vec![("status", "unavailable".into()), ("reason", reason)]) }

fn check(a: Shape, b: Shape) -> Json {
    let found = compare::compare_with_fallback(a, b, None);
    // Voxels can't prove an overlap, so only the exact answer counts.
    let approximate = found.data.get("accuracy").and_then(|a| a.str()) == Some("approximate");
    let failed = if approximate { found.data.get("exact_attempt") } else if !found.available() { Some(&found.data) } else { None };
    if let Some(failed) = failed {
        return unavailable(failed.get("reason").cloned().unwrap_or("solid_comparison_unavailable".into()));
    }
    let largest = |name: &str| found.data.get("volumes").and_then(|v| v.get(name)).and_then(|v| v.num()).unwrap_or(0.0);
    // An empty shared region has no properties to ask for; its rounded volume is then the answer.
    let measured = found.shared.and_then(|shape| kernel::call("properties", &json::obj(vec![("shape", Json::Int(shape.0))])).ok())
        .and_then(|p| p.get("volume").and_then(|v| v.num()));
    let volume = measured.or(found.data.get("volumes").and_then(|v| v.get("shared")).and_then(|v| v.num()));
    match volume {
        Some(v) if v.is_finite() && v >= 0.0 => {
            let tolerance = 1e-6f64.max(largest("reference").max(largest("candidate")) * 1e-12);
            json::obj(vec![("status", "complete".into()), ("volume_mm3", v.into()), ("volume_tolerance_mm3", tolerance.into())])
        }
        _ => unavailable("solid_comparison_failed".into()),
    }
}

fn run(shapes: &[Shape], pairs: &[(usize, usize)], results: &Path) {
    let mut output = match std::fs::File::create(results) { Ok(f) => f, Err(_) => return };
    for &(a, b) in pairs {
        let row = check(shapes[a], shapes[b]);
        let _ = output.write_all(format!("{}\n", row.dumps()).as_bytes());
        let _ = output.flush();
    }
}

pub fn overlaps(shapes: &[Shape], pairs: &[(usize, usize)]) -> Vec<Json> {
    let mut rows: Vec<Json> = pairs.iter().map(|_| unavailable("pair_limit".into())).collect();
    let selected = &pairs[..pairs.len().min(MAX_PAIRS)];
    if selected.is_empty() { return rows; }
    let folder = worker::scratch("agentcad-part-overlap-");
    let mut reason = "worker_failed";
    let mut done = String::new();
    if let Ok(folder) = &folder {
        let results = folder.join("results.jsonl");
        let child = worker::split();
        if child == 0 {
            run(shapes, selected, &results);
            worker::leave(0);
        }
        if child > 0 {
            reason = match worker::wait(child, Some(TIMEOUT_S), None) {
                None => "timeout",
                Some(0) => "worker_result_missing",
                Some(_) => "worker_failed",
            };
        }
        done = std::fs::read_to_string(&results).unwrap_or_default();
        let _ = std::fs::remove_dir_all(folder);
    }
    for row in rows.iter_mut().take(selected.len()) { *row = unavailable(reason.into()); }
    for (row, line) in rows.iter_mut().zip(done.lines()) {
        if let Ok(found) = json::parse(line) { *row = found; }
    }
    rows
}
