//! The library calls of parity/cases/history_interop.py.
use base::json::{self, Json};
use changes_core::store::{Begin, ChangeStore};
use changes_core::{contract, checks, requests};
use std::path::{Path, PathBuf};
use versioning::Result;

fn read(path: &str) -> Result<Json> { versioning::read_json(Path::new(path)) }

fn measured(path: &Path, boxes: &[Json]) -> std::result::Result<Json, String> {
    let _ = (path, boxes);
    let file = std::env::var("AGENTCAD_PROBE_MEASURE").map_err(|_| "no measurement".to_string())?;
    read(&file).map_err(|e| e.message)
}

/// Between two turns of a writer, so that waiting processes get theirs.
fn pause() { std::thread::sleep(std::time::Duration::from_millis(30)); }

fn run(args: &[String]) -> Result<Json> {
    let arg = |i: usize| args[i].as_str();
    let root = PathBuf::from(arg(1));
    match arg(0) {
        "reserve" => {
            let mut numbers = Vec::new();
            for _ in 0..arg(2).parse::<usize>().unwrap_or(0) {
                let reservation = versioning::reserve_version(&root, arg(3), "")?;
                let mut meta = json::obj(vec![("version", reservation.number.into())]);
                let entry = json::obj(vec![("version", reservation.number.into()), ("label", arg(3).into()), ("status", "success".into()),
                    ("path", format!("{}/", reservation.dir_name).into())]);
                changes_core::promotion::commit_version(&reservation, &mut meta, &entry, false, false)?;
                numbers.push(reservation.number);
                pause();
            }
            Ok(json::arr(numbers))
        }
        "comment" => {
            let mut ids = Vec::new();
            for _ in 0..arg(2).parse::<usize>().unwrap_or(0) {
                let payload = json::obj(vec![("text", "native".into()), ("anchor", json::obj(vec![("kind", "view".into())]))]);
                ids.push(reviews::create_comment(&root, &payload, "human", None)?.get("id").cloned().unwrap_or(Json::Null));
                pause();
            }
            Ok(Json::Arr(ids))
        }
        "review" => reviews::update_draft_comment(&root, arg(3), &read(arg(4))?).and_then(|updated| {
            if arg(2) == "delete" { reviews::delete_draft_comment(&root, arg(3)) } else { Ok(updated) }
        }),
        "summary" => reviews::review_summary(&root),
        "attempt" => {
            // attempt ROOT SPEC.json: begin, prepare and finish.
            let spec = read(arg(2))?;
            let get = |name: &str| spec.get(name).cloned().unwrap_or(Json::Null);
            let mut store = ChangeStore::new(&root);
            store.measure = Some(measured);
            let attempt = store.begin(Begin {
                command: "run".to_string(), label: get("label").str().unwrap_or("").to_string(),
                source: get("source").str().unwrap_or("").as_bytes().to_vec(), source_name: "part.PY".to_string(),
                model: get("model"), legacy_baseline: get("baseline"), staged: get("staged").truthy(),
                requirements: get("requirements"), defer_checks: get("defer").truthy(), recovery: Json::Null,
                expected_selection: Json::Null, recovery_policy: Json::Null,
            })?;
            let response = get("response");
            let geometry = get("geometry");
            attempt.prepare(&response, geometry.str().map(|g| Path::new(g)))?;
            let mut reference = attempt.finish(&response, None)?;
            if get("complete").truthy() { reference = store.complete_checks(&attempt.revision_id)?; }
            Ok(reference)
        }
        "change" => {
            // change ROOT SPEC.json: the calls that `run` makes, from begin to attach.
            let spec = read(arg(2))?;
            let get = |name: &str| spec.get(name).cloned().unwrap_or(Json::Null);
            let layout = project::layout::resolve(None, Some(&root))?;
            let mut change = changes_core::retention::Change::new(layout.clone(), true);
            change.measure = Some(measured);
            change.stage = get("staged").truthy();
            change.defer_checks = get("defer").truthy();
            change.requirements = get("requirements");
            let label = get("label").str().unwrap_or("").to_string();
            change.begin("run", &label, get("source").str().unwrap_or("").as_bytes(), "part.PY", &get("model"), None)?;
            let geometry = PathBuf::from(get("geometry").str().unwrap_or(""));
            change.capture_geometry(&geometry)?;
            let mut response = get("response");
            if let Some(mut blocked) = change.assess(&mut response, &geometry)? {
                return Ok(change.attach(blocked.clone())).map(|out| { blocked = out; blocked });
            }
            let reservation = versioning::reserve_version(&layout.build_root, &label, "")?;
            let delivered = reservation.path.join("output.step");
            let _ = std::fs::copy(&geometry, &delivered);
            let _ = std::fs::write(reservation.path.join("script.py"), get("source").str().unwrap_or(""));
            let mut meta = response.clone();
            meta.set("version", reservation.number.into());
            meta.set("outputs", json::obj(vec![("step", format!("{}/output.step", reservation.dir_name).into())]));
            change.prepare(&mut meta, Some(&delivered))?;
            let entry = json::obj(vec![("version", reservation.number.into()), ("label", label.as_str().into()), ("status", "success".into()),
                ("path", format!("{}/", reservation.dir_name).into())]);
            changes_core::promotion::commit_version(&reservation, &mut meta, &entry, true, true)?;
            Ok(change.attach(response))
        }
        "complete" => {
            let mut store = ChangeStore::new(&root);
            store.measure = Some(measured);
            store.complete_checks(arg(2))
        }
        "read" => ChangeStore::new(&root).read(arg(2)),
        "evaluate" => {
            // evaluate ROOT INPUT.json: the receipt of the pinned records and measurements.
            let input = read(arg(2))?;
            let get = |name: &str| input.get(name).cloned().unwrap_or(Json::Null);
            let (candidate, policy, measurements) = (get("candidate"), get("policy"), get("measurements"));
            let baselines: Vec<(String, Json)> = get("baselines").entries().to_vec();
            let results = checks::evaluate(&candidate, &policy, Some(&measurements), &baselines, None)?;
            contract::make_change_receipt(&candidate, &policy, &results, Json::Null)
        }
        "compile" => {
            let input = read(arg(2))?;
            let get = |name: &str| input.get(name).cloned().unwrap_or(Json::Null);
            let previous = get("previous");
            Ok(checks::compile_policy(&get("declaration"), Some(&previous), true, &"deliverable".into())?.unwrap_or(Json::Null))
        }
        "run-request" | "import-request" => {
            // NAME ROOT KEY FILE: claim the key and, for new work, save the response of a finished call.
            let layout = project::layout::resolve(None, Some(&root))?;
            let semantic = json::obj(vec![("label", "x".into()), ("scale", Json::Float(1.5)), ("note", "é".into())]);
            let response = json::obj(vec![("command", (if arg(0) == "run-request" { "run" } else { "import" }).into()),
                ("status", "success".into()), ("outputs", json::obj(vec![("step", Json::Null)]))]);
            if arg(0) == "run-request" {
                let mut request = requests::RunRequest::new(layout, arg(2), Some((arg(3), semantic)))?;
                Ok(match request.begin()? {
                    requests::Claim::Replay(reply) => reply.payload,
                    requests::Claim::Execute(_lock) => request.complete(response)?.payload,
                })
            } else {
                let mut request = requests::ImportRequest::new(layout, arg(2), arg(3), semantic, false)?;
                Ok(match request.begin()? {
                    requests::Claim::Replay(reply) => reply.payload,
                    requests::Claim::Execute(_lock) => request.complete(response, 0)?,
                })
            }
        }
        "status" => {
            let layout = project::layout::resolve(None, Some(&root))?;
            Ok(requests::RunRequest::new(layout, arg(2), None)?.lookup()?.payload)
        }
        other => Err(versioning::Error::value(other)),
    }
}

/// Runs a probe and ends the process.
pub fn main(args: &[String]) -> ! {
    match run(args) {
        Ok(out) => { println!("{}", out.dumps()); std::process::exit(0); }
        Err(e) => { println!("{}", json::obj(vec![("error", e.message.into()), ("reason", e.reason.into())]).dumps()); std::process::exit(1); }
    }
}
