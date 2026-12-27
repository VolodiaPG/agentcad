//! Library functions that no command reaches, for parity/geom_api.py (`probes geometry NAME FILE`) and
//! parity/cases/history_interop.py (`probes history NAME ARGS...`). Each call prints its result.
mod history;
use base::json::{self, Json};

fn geometry(name: &str, file: &str) -> Result<Json, String> {
    if name == "assembly" {
        let a = geom_step::assembly::read(file)?;
        return Ok(json::obj(vec![("definitions", Json::Arr(a.definitions)), ("occurrences", Json::Arr(a.occurrences)),
            ("source_length_units", json::arr(a.source_length_units)), ("hierarchy_status", a.hierarchy_status.into())]));
    }
    if name == "bounded" {
        let mut report = geom_validation::bounded_validate_file(file, "deliverable", None, 20, None)?;
        report.remove("timings");
        return Ok(report);
    }
    let shape = geom_step::load(file, None)?;
    Ok(match name {
        "vertices" => Json::Arr(geom_topo::vertex_entries(shape, None)?),
        "faces_legacy" => Json::Arr(geom_topo::face_entries(shape, None, true)?),
        "markers" => {
            let report = geom_validation::validate_shape(shape, &geom_validation::Options::new("deliverable"))?;
            Json::Arr(geom_validation::guidance::validation_markers(shape, &report)?)
        }
        "kernel_profile" => geom_validation::validate_shape(shape, &geom_validation::Options::new("kernel"))?,
        "roundtrip" => {
            let mut options = geom_validation::Options::new("deliverable");
            options.skip_layers = geom_validation::round_trip_skip_layers(shape)?;
            options.skip_reason = Some(geom_validation::ROUND_TRIP_SKIP_REASON.to_string());
            let before = geom_validation::validate_shape(shape, &options)?;
            let after = geom_validation::validate_file(file, "deliverable", 20)?;
            geom_export::compare_step_reports(&before, &after)
        }
        _ => return Err(format!("no probe {}", name)),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0].as_str() == "history" { history::main(&args[1..]); }
    let answer = match geometry(&args[1], &args[2]) { Ok(v) => v, Err(why) => json::obj(vec![("error", why.into())]) };
    println!("{}", answer.dumps());
}
