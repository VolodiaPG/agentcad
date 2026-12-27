//! Calls one kernel operation after `load`: kernelcheck FILE OPERATION
use base::json;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let start = std::time::Instant::now();
    let loaded = match kernel::call("load", &json::obj(vec![("path", args[1].as_str().into())])) { Ok(v) => v, Err(e) => { println!("error: {}", e); return; } };
    let middle = start.elapsed();
    let answer = kernel::call(&args[2], &loaded);
    match answer { Ok(v) => println!("{}", v.dumps()), Err(e) => println!("error: {}", e) }
    eprintln!("load {} us, {} {} us", middle.as_micros(), args[2], (start.elapsed() - middle).as_micros());
}
