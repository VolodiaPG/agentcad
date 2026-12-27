//! Runs a script and measures its result: workercheck SCRIPT FOLDER [--no-daemon]
use base::json::{self, Json};
use std::time::Instant;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let shapes = format!("{}/shapes.bin", args[2]);
    let start = Instant::now();
    let request = json::obj(vec![("source", std::fs::read_to_string(&args[1]).unwrap().into()), ("runtime", "build123d".into()), ("params", Json::Obj(vec![])),
        ("step", format!("{}/out.step", args[2]).into()), ("shapes", shapes.as_str().into())]);
    match worker::run(request, args.len() < 4) {
        Ok(a) => {
            println!("{} warm={} {} ms", a.result.get("status").unwrap().dumps(), a.warm, start.elapsed().as_millis());
            let begin = Instant::now();
            let loaded = kernel::call("load_parts", &json::obj(vec![("path", shapes.as_str().into())]));
            let opened = begin.elapsed().as_millis();
            if let Ok(l) = loaded { for s in l.get("shapes").unwrap().items() {
                println!("  {}", kernel::call("properties", &json::obj(vec![("shape", s.clone())])).unwrap().dumps());
            } } else if let Err(e) = loaded { println!("  {}", e); }
            println!("kernel ready and shapes loaded in {} ms, measured by {} ms", opened, start.elapsed().as_millis());
        }
        Err(e) => println!("error: {}", e),
    }
}
