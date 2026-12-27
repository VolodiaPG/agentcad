//! Prints what the base crate makes of each line of standard input, for check.py to compare with Python.
use base::json::{self, Json};
use std::io::Read;
fn main() {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    for line in text.lines() {
        let case = json::parse(line).unwrap();
        let kind = case.items()[0].str().unwrap().to_string();
        let arg = &case.items()[1];
        let out = match kind.as_str() {
            "dumps" => json::arr(vec![arg.dumps(), arg.dumps_indent(2), arg.dumps_sorted(), arg.dumps_indent_sorted(2), arg.dumps_canonical(), arg.dumps_compact()]),
            "bad" => match json::parse(arg.str().unwrap()) { Ok(v) => Json::Str(v.dumps()), Err(e) => Json::Str(format!("error {}", e)) },
            "round" => {
                let v = arg.items()[0].num().unwrap(); let n = arg.items()[1].int().unwrap() as usize;
                json::arr(vec![base::pyfmt::float_repr(base::pyfmt::round(v, n)), base::pyfmt::fixed(v, n), base::pyfmt::general(v), base::pyfmt::general_digits(v, n)])
            }
            "sha" => Json::Str(base::sha256::hex(arg.str().unwrap().as_bytes())),
            "quote" => Json::Str(base::shlex::quote(arg.str().unwrap())),
            "resolve" => Json::Str(base::paths::text(&base::paths::resolve(std::path::Path::new(arg.str().unwrap())))),
            "relpath" => Json::Str(base::paths::relpath(std::path::Path::new(arg.items()[0].str().unwrap()), std::path::Path::new(arg.items()[1].str().unwrap()))),
            "iso" => Json::Str(base::clock::iso(arg.int().unwrap())),
            _ => Json::Null,
        };
        println!("{}", out.dumps());
    }
}
