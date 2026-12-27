//! Arguments of a tool: the JSON Schema check of the closed tools, then pydantic's conversion and its messages.
use base::json::{self, Json};
use cloud::python::{field, repr};

const PAGE: &str = "https://errors.pydantic.dev/2.14/v/";

/// `jsonschema.validate` for the keywords that the tool schemas use.
pub fn conforms(value: &Json, schema: &Json) -> bool {
    if let Some(kind) = schema.get("type").and_then(|t| t.str()) {
        let ok = match kind {
            "object" => value.is_obj(),
            "array" => matches!(value, Json::Arr(_)),
            "string" => value.str().is_some(),
            "boolean" => value.bool().is_some(),
            "null" => value.is_null(),
            "integer" => match value { Json::Int(_) => true, Json::Float(v) => v.is_finite() && v.fract() == 0.0, _ => false },
            "number" => value.num().is_some(),
            _ => true,
        };
        if !ok { return false; }
    }
    if let Some(any) = schema.get("anyOf") {
        if !any.items().iter().any(|s| conforms(value, s)) { return false; }
    }
    if let Some(known) = schema.get("enum") {
        if !known.items().iter().any(|k| same(k, value)) { return false; }
    }
    if let Some(known) = schema.get("const") { if !same(known, value) { return false; } }
    if let (Some(item), Json::Arr(items)) = (schema.get("items"), value) {
        if !items.iter().all(|v| conforms(v, item)) { return false; }
    }
    if let Json::Obj(items) = value {
        if let Some(required) = schema.get("required") {
            if !required.items().iter().all(|r| value.get(r.str().unwrap_or("")).is_some()) { return false; }
        }
        let properties = schema.get("properties");
        for (key, item) in items {
            match properties.and_then(|p| p.get(key)) {
                Some(s) => if !conforms(item, s) { return false; },
                None => match schema.get("additionalProperties") {
                    Some(Json::Bool(false)) => return false,
                    Some(s) if s.is_obj() => if !conforms(item, s) { return false; },
                    _ => {}
                },
            }
        }
    }
    true
}

fn same(a: &Json, b: &Json) -> bool {
    match (a.num(), b.num()) { (Some(x), Some(y)) => x == y, _ => a == b }
}

fn type_name(value: &Json) -> &'static str {
    match value {
        Json::Null => "NoneType", Json::Bool(_) => "bool", Json::Int(_) => "int", Json::Float(_) => "float",
        Json::Str(_) => "str", Json::Arr(_) => "list", Json::Obj(_) => "dict",
    }
}

/// pydantic cuts a long representation in the middle, counting bytes.
fn shortened(text: &str) -> String {
    let n = text.len();
    if n <= 50 { return text.to_string(); }
    let mut head = 25;
    while !text.is_char_boundary(head) { head -= 1; }
    let mut tail = n - 24;
    while !text.is_char_boundary(tail) { tail += 1; }
    format!("{}...{}", &text[..head], &text[tail..])
}

struct Errors { lines: Vec<String>, count: usize }

impl Errors {
    fn add(&mut self, place: &str, message: &str, kind: &str, input: &Json) {
        self.count += 1;
        self.lines.push(format!("{}\n  {} [type={}, input_value={}, input_type={}]\n    For further information visit {}{}",
            place, message, kind, shortened(&repr(input)), type_name(input), PAGE, kind));
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.split('_').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
}

fn parse_int(text: &str) -> Option<i64> {
    let mut body = text.trim();
    let mut sign = 1;
    if let Some(rest) = body.strip_prefix('-') { sign = -1; body = rest; } else if let Some(rest) = body.strip_prefix('+') { body = rest; }
    if let Some((whole, part)) = body.split_once('.') {
        if part.is_empty() || !part.bytes().all(|c| c == b'0') { return None; }
        body = whole;
    }
    if !digits(body) { return None; }
    body.replace("_", "").parse::<i64>().ok().map(|v| v * sign)
}

fn parse_float(text: &str) -> Option<f64> {
    let body = text.trim();
    if body.starts_with('_') || body.ends_with('_') || body.contains("__") { return None; }
    body.replace("_", "").parse::<f64>().ok()
}

fn boolean(value: &Json) -> Result<bool, &'static str> {
    match value {
        Json::Bool(b) => Ok(*b),
        Json::Int(v) => if *v == 0 { Ok(false) } else if *v == 1 { Ok(true) } else { Err("bool_parsing") },
        Json::Float(v) => if *v == 0.0 { Ok(false) } else if *v == 1.0 { Ok(true) }
            else if v.is_finite() && v.fract() == 0.0 { Err("bool_parsing") } else { Err("bool_type") },
        Json::Str(s) => match s.to_ascii_lowercase().as_str() {
            "0" | "off" | "f" | "false" | "n" | "no" => Ok(false),
            "1" | "on" | "t" | "true" | "y" | "yes" => Ok(true),
            _ => Err("bool_parsing"),
        },
        _ => Err("bool_type"),
    }
}

fn expected(values: &[Json]) -> String {
    let shown: Vec<String> = values.iter().map(|v| repr(v)).collect();
    if shown.len() < 2 { return shown.join(""); }
    format!("{} or {}", shown[..shown.len() - 1].join(", "), shown[shown.len() - 1])
}

fn choose(value: &Json, values: &[Json], place: &str, errors: &mut Errors) -> Json {
    let found = values.iter().find(|k| match (k, value) {
        (Json::Str(a), Json::Str(b)) => a == b,
        (Json::Int(a), Json::Int(b)) => a == b,
        (Json::Int(a), Json::Float(b)) => *a as f64 == *b,
        _ => false,
    });
    match found {
        Some(v) => v.clone(),
        None => { errors.add(place, &format!("Input should be {}", expected(values)), "literal_error", value); Json::Null }
    }
}

fn float(value: &Json, place: &str, errors: &mut Errors) -> Json {
    match value {
        Json::Int(v) => Json::Float(*v as f64),
        Json::Float(v) => Json::Float(*v),
        Json::Bool(b) => Json::Float(if *b { 1.0 } else { 0.0 }),
        Json::Str(s) => match parse_float(s) {
            Some(v) => Json::Float(v),
            None => { errors.add(place, "Input should be a valid number, unable to parse string as a number", "float_parsing", value); Json::Null }
        },
        _ => { errors.add(place, "Input should be a valid number", "float_type", value); Json::Null }
    }
}

fn convert(value: &Json, kind: &str, values: &[Json], name: &str, errors: &mut Errors) -> Json {
    match kind {
        "str" => match value {
            Json::Str(_) => value.clone(),
            _ => { errors.add(name, "Input should be a valid string", "string_type", value); Json::Null }
        },
        "bool" => match boolean(value) {
            Ok(b) => Json::Bool(b),
            Err(kind) => {
                let message = if kind == "bool_parsing" { "Input should be a valid boolean, unable to interpret input" } else { "Input should be a valid boolean" };
                errors.add(name, message, kind, value);
                Json::Null
            }
        },
        "int" => match value {
            Json::Int(_) => value.clone(),
            Json::Bool(b) => Json::Int(if *b { 1 } else { 0 }),
            Json::Float(v) => {
                if !v.is_finite() { errors.add(name, "Input should be a finite number", "finite_number", value); Json::Null }
                else if v.fract() != 0.0 { errors.add(name, "Input should be a valid integer, got a number with a fractional part", "int_from_float", value); Json::Null }
                else if v.abs() >= 9.2e18 { errors.add(name, "Unable to parse input string as an integer, exceeded maximum size", "int_parsing_size", value); Json::Null }
                else { Json::Int(*v as i64) }
            }
            Json::Str(s) => match parse_int(s) {
                Some(v) => Json::Int(v),
                None => { errors.add(name, "Input should be a valid integer, unable to parse string as an integer", "int_parsing", value); Json::Null }
            },
            _ => { errors.add(name, "Input should be a valid integer", "int_type", value); Json::Null }
        },
        "float" => float(value, name, errors),
        "dict" => match value {
            Json::Obj(_) => value.clone(),
            _ => { errors.add(name, "Input should be a valid dictionary", "dict_type", value); Json::Null }
        },
        "literal" => choose(value, values, name, errors),
        "literals" => match value {
            Json::Arr(items) => Json::Arr(items.iter().enumerate().map(|(i, v)| choose(v, values, &format!("{}.{}", name, i), errors)).collect()),
            _ => { errors.add(name, "Input should be a valid list", "list_type", value); Json::Null }
        },
        _ => match value {
            Json::Str(_) => value.clone(),
            Json::Arr(items) => {
                let mut inner = Errors { lines: Vec::new(), count: 0 };
                let out: Vec<Json> = items.iter().enumerate().map(|(i, v)| float(v, &format!("{}.list[float].{}", name, i), &mut inner)).collect();
                if inner.count == 0 { return Json::Arr(out); }
                errors.add(&format!("{}.str", name), "Input should be a valid string", "string_type", value);
                errors.count += inner.count;
                errors.lines.append(&mut inner.lines);
                Json::Null
            }
            _ => {
                errors.add(&format!("{}.str", name), "Input should be a valid string", "string_type", value);
                errors.add(&format!("{}.list[float]", name), "Input should be a valid list", "list_type", value);
                Json::Null
            }
        },
    }
}

/// The function's arguments by name, with defaults, or pydantic's message. `rows` come from server.json:
/// name, kind, may be None, the values of a Literal, required, default.
pub fn arguments(tool: &str, rows: &Json, given: &Json) -> Result<Json, String> {
    // A string that holds a JSON object, list or null stands for it, unless the parameter is a plain string.
    let mut parsed = given.clone();
    for row in rows.items() {
        let row = row.items();
        let name = row[0].str().unwrap_or("");
        let plain = row[1].str() == Some("str") && row[2].bool() == Some(false);
        if plain { continue; }
        let decoded = match field(given, name).str() { Some(s) => json::parse(s).ok(), None => None };
        if let Some(v) = decoded {
            if matches!(v, Json::Arr(_) | Json::Obj(_) | Json::Null) { parsed.set(name, v); }
        }
    }
    let mut errors = Errors { lines: Vec::new(), count: 0 };
    let mut out = Json::Obj(Vec::new());
    for row in rows.items() {
        let row = row.items();
        let name = row[0].str().unwrap_or("");
        let kind = row[1].str().unwrap_or("");
        let optional = row[2].bool().unwrap_or(false);
        let value = match parsed.get(name) {
            None => {
                if row[4].bool().unwrap_or(false) { errors.add(name, "Field required", "missing", &parsed); Json::Null } else { row[5].clone() }
            }
            Some(Json::Null) if optional => Json::Null,
            Some(v) => convert(v, kind, row[3].items(), name, &mut errors),
        };
        out.set(name, value);
    }
    if errors.count == 0 { return Ok(out); }
    Err(format!("{} validation error{} for {}Arguments\n{}", errors.count, if errors.count == 1 { "" } else { "s" }, tool, errors.lines.join("\n")))
}
