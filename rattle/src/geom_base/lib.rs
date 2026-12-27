//! What the geometry crates share: kernel calls on a shape, and Python's arithmetic where Rust's differs.
use base::json::{self, Json};
use base::pyfmt;

/// A shape held by the kernel.
#[derive(Clone, Copy)]
pub struct Shape(pub i64);

/// Runs a kernel operation on a shape, with more request fields.
pub fn ask(op: &str, shape: Shape, mut more: Vec<(&str, Json)>) -> Result<Json, String> {
    let mut items = vec![("shape", Json::Int(shape.0))];
    items.append(&mut more);
    kernel::call(op, &json::obj(items))
}

/// A number field of a kernel answer.
pub fn num(row: &Json, key: &str) -> f64 { row.get(key).and_then(|v| v.num()).unwrap_or(f64::NAN) }
/// An integer field of a kernel answer.
pub fn int(row: &Json, key: &str) -> i64 { row.get(key).and_then(|v| v.int()).unwrap_or(0) }
/// A list field of a kernel answer.
pub fn list<'a>(row: &'a Json, key: &str) -> &'a [Json] { match row.get(key) { Some(v) => v.items(), None => &[] } }
/// Three numbers from a kernel point.
pub fn point(value: Option<&Json>) -> [f64; 3] {
    let items = match value { Some(v) => v.items(), None => &[] };
    let at = |i: usize| items.get(i).and_then(|v| v.num()).unwrap_or(f64::NAN);
    [at(0), at(1), at(2)]
}

/// `round(v, 4)`.
pub fn round4(v: f64) -> f64 { pyfmt::round(v, 4) }

/// `{"x": .., "y": .., "z": ..}`.
pub fn xyz(p: [f64; 3]) -> Json { json::obj(vec![("x", p[0].into()), ("y", p[1].into()), ("z", p[2].into())]) }
/// `{"x", "y", "z"}` rounded to 4 places.
pub fn xyz4(p: [f64; 3]) -> Json { xyz([round4(p[0]), round4(p[1]), round4(p[2])]) }

/// Python's `repr` of a list of numbers or strings.
pub fn py_list(items: &[Json]) -> String {
    let shown: Vec<String> = items.iter().map(|v| py_repr(v)).collect();
    format!("[{}]", shown.join(", "))
}
/// Python's `str` of a JSON value as `f"{value}"` shows it inside a sentence.
pub fn py_str(value: &Json) -> String { match value { Json::Str(s) => s.clone(), other => py_repr(other) } }
/// Python's `repr` of a JSON value.
pub fn py_repr(value: &Json) -> String {
    match value {
        Json::Null => "None".to_string(),
        Json::Bool(b) => if *b { "True".to_string() } else { "False".to_string() },
        Json::Str(s) => format!("'{}'", s.replace("\\", "\\\\").replace("'", "\\'")),
        Json::Arr(items) => py_list(items),
        Json::Obj(items) => {
            let shown: Vec<String> = items.iter().map(|(k, v)| format!("{}: {}", py_repr(&Json::from(k.as_str())), py_repr(v))).collect();
            format!("{{{}}}", shown.join(", "))
        }
        other => other.dumps(),
    }
}

fn two_product(x: f64, y: f64) -> (f64, f64) { let z = x * y; (z, x.mul_add(y, -z)) }
fn fast_sum(a: f64, b: f64) -> (f64, f64) { let s = a + b; (s, b - (s - a)) }

/// `math.dist` of two points, with CPython's compensated square root, so that limits compare alike.
pub fn dist(a: &[f64], b: &[f64]) -> f64 {
    let diffs: Vec<f64> = a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).collect();
    let mut max = 0.0f64;
    for d in &diffs { if d.is_nan() { return f64::NAN; } if *d > max { max = *d; } }
    if max.is_infinite() || max == 0.0 { return max; }
    // 2 to the minus exponent of `max`, as frexp gives it.
    let exponent = max.log2().floor() as i32 + 1;
    let exponent = if max >= 2.0f64.powi(exponent) { exponent + 1 } else if max < 2.0f64.powi(exponent - 1) { exponent - 1 } else { exponent };
    if exponent < -1000 || exponent > 1000 { return diffs.iter().map(|d| (d / max) * (d / max)).sum::<f64>().sqrt() * max; }
    let scale = 2.0f64.powi(-exponent);
    let mut sum = 1.0f64; let mut low1 = 0.0f64; let mut low2 = 0.0f64;
    for d in &diffs {
        let x = d * scale;
        let (hi, lo) = two_product(x, x);
        let (s, e) = fast_sum(sum, hi);
        sum = s; low1 += lo; low2 += e;
    }
    let mut h = (sum - 1.0 + (low1 + low2)).sqrt();
    let (hi, lo) = two_product(-h, h);
    let (s, e) = fast_sum(sum, hi);
    sum = s; low1 += lo; low2 += e;
    let x = sum - 1.0 + (low1 + low2);
    h += x / (2.0 * h);
    h / scale
}

/// Python's `round(x)` to a whole number: ties go to even. The result of -0.3 is 0, not -0.
pub fn round_even(x: f64) -> f64 {
    let down = x.floor();
    let over = x - down;
    let whole = if over > 0.5 { down + 1.0 } else if over < 0.5 { down } else if (down / 2.0).floor() * 2.0 == down { down } else { down + 1.0 };
    whole + 0.0
}

/// `sum(values)` of floats as CPython 3.12 adds them, with the lost low parts carried along.
pub fn sum(values: &[f64]) -> f64 {
    let mut total = 0.0f64;
    let mut low = 0.0f64;
    for &x in values {
        let t = total + x;
        if total.abs() >= x.abs() { low += (total - t) + x; } else { low += (x - t) + total; }
        total = t;
    }
    if low != 0.0 && low.is_finite() { total + low } else { total }
}

unsafe extern "C" { fn CC_SHA256(data: *const u8, length: u32, digest: *mut u8) -> *mut u8; }

/// SHA-256 as hex from the system library. `base::sha256` takes minutes on a mesh of some megabytes.
pub fn sha256(data: &[u8]) -> String {
    let mut digest = [0u8; 32];
    unsafe { CC_SHA256(data.as_ptr(), data.len() as u32, digest.as_mut_ptr()) };
    let mut out = String::new();
    for byte in digest { out.push_str(&format!("{:02x}", byte)); }
    out
}
