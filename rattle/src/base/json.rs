//! JSON values that keep key order and the int/float distinction, and print exactly as Python's `json.dumps`.
use crate::pyfmt::float_repr;
use json_text::Problem;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

/// Builds an object. `obj(vec![("a", 1.into())])`.
pub fn obj(items: Vec<(&str, Json)>) -> Json {
    Json::Obj(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

pub fn arr<T: Into<Json>>(items: Vec<T>) -> Json {
    Json::Arr(items.into_iter().map(|x| x.into()).collect())
}

impl From<&str> for Json { fn from(v: &str) -> Json { Json::Str(v.to_string()) } }
impl From<String> for Json { fn from(v: String) -> Json { Json::Str(v) } }
impl From<bool> for Json { fn from(v: bool) -> Json { Json::Bool(v) } }
impl From<i64> for Json { fn from(v: i64) -> Json { Json::Int(v) } }
impl From<usize> for Json { fn from(v: usize) -> Json { Json::Int(v as i64) } }
impl From<f64> for Json { fn from(v: f64) -> Json { Json::Float(v) } }
impl<T: Into<Json>> From<Option<T>> for Json {
    fn from(v: Option<T>) -> Json { match v { Some(x) => x.into(), None => Json::Null } }
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k.as_str() == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// `get` that treats a missing key and an explicit null alike.
    pub fn some(&self, key: &str) -> Option<&Json> {
        match self.get(key) { Some(Json::Null) => None, other => other }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Obj(items) => items.iter_mut().find(|(k, _)| k.as_str() == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// Python's `d[key] = value`: replaces in place, or appends.
    pub fn set(&mut self, key: &str, value: Json) {
        if let Json::Obj(items) = self {
            for item in items.iter_mut() {
                if item.0.as_str() == key { item.1 = value; return; }
            }
            items.push((key.to_string(), value));
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Json> {
        if let Json::Obj(items) = self {
            let mut i = 0;
            while i < items.len() {
                if items[i].0.as_str() == key { return Some(items.remove(i).1); }
                i += 1;
            }
        }
        None
    }
    /// Python's `d.update(other)`.
    pub fn update(&mut self, other: Json) {
        if let Json::Obj(items) = other { for (k, v) in items { self.set(&k, v); } }
    }
    pub fn str(&self) -> Option<&str> { match self { Json::Str(s) => Some(s.as_str()), _ => None } }
    pub fn int(&self) -> Option<i64> { match self { Json::Int(v) => Some(*v), _ => None } }
    /// A number of either kind. A bool is not a number here.
    pub fn num(&self) -> Option<f64> {
        match self { Json::Int(v) => Some(*v as f64), Json::Float(v) => Some(*v), _ => None }
    }
    pub fn bool(&self) -> Option<bool> { match self { Json::Bool(v) => Some(*v), _ => None } }
    pub fn items(&self) -> &[Json] { match self { Json::Arr(v) => v.as_slice(), _ => &[] } }
    pub fn entries(&self) -> &[(String, Json)] { match self { Json::Obj(v) => v.as_slice(), _ => &[] } }
    pub fn is_null(&self) -> bool { matches!(self, Json::Null) }
    pub fn is_obj(&self) -> bool { matches!(self, Json::Obj(_)) }
    pub fn push(&mut self, value: Json) { if let Json::Arr(v) = self { v.push(value); } }
    /// Python truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::Int(v) => *v != 0,
            Json::Float(v) => *v != 0.0,
            Json::Str(s) => !s.is_empty(),
            Json::Arr(v) => !v.is_empty(),
            Json::Obj(v) => !v.is_empty(),
        }
    }

    fn written(&self, style: &Style) -> String {
        let mut out = Vec::new();
        write(self, &mut out, style, 0);
        String::from_utf8(out).unwrap()
    }

    /// `json.dumps(value)`.
    pub fn dumps(&self) -> String { self.written(&Style { indent: None, sort: false, compact: false }) }
    /// `json.dumps(value, indent=n)`.
    pub fn dumps_indent(&self, indent: usize) -> String { self.written(&Style { indent: Some(indent), sort: false, compact: false }) }
    /// `json.dumps(value, indent=n, sort_keys=True)`.
    pub fn dumps_indent_sorted(&self, indent: usize) -> String { self.written(&Style { indent: Some(indent), sort: true, compact: false }) }
    /// `json.dumps(value, sort_keys=True)`.
    pub fn dumps_sorted(&self) -> String { self.written(&Style { indent: None, sort: true, compact: false }) }
    /// `json.dumps(value, sort_keys=True, separators=(",", ":"))`, the canonical form used for digests.
    pub fn dumps_canonical(&self) -> String { self.written(&Style { indent: None, sort: true, compact: true }) }
    /// `json.dumps(value, separators=(",", ":"))`.
    pub fn dumps_compact(&self) -> String { self.written(&Style { indent: None, sort: false, compact: true }) }
}

struct Style { indent: Option<usize>, sort: bool, compact: bool }

fn newline(out: &mut Vec<u8>, width: usize) {
    out.push(b'\n');
    for _ in 0..width { out.push(b' '); }
}

fn write(value: &Json, out: &mut Vec<u8>, style: &Style, depth: usize) {
    match value {
        Json::Null => out.extend_from_slice(b"null"),
        Json::Bool(true) => out.extend_from_slice(b"true"),
        Json::Bool(false) => out.extend_from_slice(b"false"),
        Json::Int(v) => out.extend_from_slice(v.to_string().as_bytes()),
        Json::Float(v) => out.extend_from_slice(float_repr(*v).as_bytes()),
        Json::Str(s) => json_text::write(s, out),
        Json::Arr(items) => {
            if items.is_empty() { out.extend_from_slice(b"[]"); return; }
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                separate(i, out, style, depth);
                write(item, out, style, depth + 1);
            }
            if let Some(n) = style.indent { newline(out, n * depth); }
            out.push(b']');
        }
        Json::Obj(items) => {
            if items.is_empty() { out.extend_from_slice(b"{}"); return; }
            out.push(b'{');
            let mut order: Vec<usize> = (0..items.len()).collect();
            // Python sorts by code point, which is the order of UTF-8 bytes.
            if style.sort { order.sort_by(|a, b| items[*a].0.as_bytes().cmp(items[*b].0.as_bytes())); }
            for (i, at) in order.iter().enumerate() {
                separate(i, out, style, depth);
                json_text::write(&items[*at].0, out);
                out.extend_from_slice(if style.compact { b":" } else { b": " });
                write(&items[*at].1, out, style, depth + 1);
            }
            if let Some(n) = style.indent { newline(out, n * depth); }
            out.push(b'}');
        }
    }
}

fn separate(i: usize, out: &mut Vec<u8>, style: &Style, depth: usize) {
    match style.indent {
        Some(n) => { if i > 0 { out.push(b','); } newline(out, n * (depth + 1)); }
        None => if i > 0 { out.extend_from_slice(if style.compact { b"," } else { b", " }); },
    }
}

pub fn parse(text: &str) -> Result<Json, String> {
    let mut p = Parser { bytes: text.as_bytes(), text, at: 0, depth: 0 };
    p.space();
    let value = p.value()?;
    p.space();
    if p.at < p.bytes.len() { return Err(p.fail("Extra data")); }
    Ok(value)
}

struct Parser<'a> { bytes: &'a [u8], text: &'a str, at: usize, depth: usize }

impl<'a> Parser<'a> {
    /// The message that Python's `json.JSONDecodeError` prints.
    fn fail(&self, what: &str) -> String { self.fail_at(what, self.at) }
    fn fail_at(&self, what: &str, at: usize) -> String {
        let mut line = 1; let mut column = 1; let mut chars = 0;
        for (i, c) in self.text.char_indices() {
            if i >= at { break; }
            chars += 1;
            if c == '\n' { line += 1; column = 1; } else { column += 1; }
        }
        format!("{}: line {} column {} (char {})", what, line, column, chars)
    }
    fn peek(&self) -> u8 { if self.at < self.bytes.len() { self.bytes[self.at] } else { 0 } }
    fn space(&mut self) {
        while self.at < self.bytes.len() && matches!(self.bytes[self.at], b' ' | b'\n' | b'\r' | b'\t') { self.at += 1; }
    }
    fn word(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) { self.at += word.len(); Ok(value) }
        else { Err(self.fail("Expecting value")) }
    }
    fn value(&mut self) -> Result<Json, String> {
        if self.at >= self.bytes.len() { return Err(self.fail("Expecting value")); }
        if self.depth > 900 { return Err("maximum recursion depth exceeded".to_string()); }
        match self.peek() {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'N' => self.word("NaN", Json::Float(f64::NAN)),
            b'I' => self.word("Infinity", Json::Float(f64::INFINITY)),
            b'"' => { self.at += 1; Ok(Json::Str(self.string()?)) }
            b'[' => {
                self.at += 1; self.depth += 1;
                let mut items = Vec::new();
                self.space();
                if self.peek() == b']' { self.at += 1; self.depth -= 1; return Ok(Json::Arr(items)); }
                loop {
                    self.space();
                    items.push(self.value()?);
                    self.space();
                    match self.peek() {
                        b',' => self.at += 1,
                        b']' => { self.at += 1; self.depth -= 1; return Ok(Json::Arr(items)); }
                        _ => return Err(self.fail("Expecting ',' delimiter")),
                    }
                }
            }
            b'{' => {
                self.at += 1; self.depth += 1;
                let mut items: Vec<(String, Json)> = Vec::new();
                self.space();
                if self.peek() == b'}' { self.at += 1; self.depth -= 1; return Ok(Json::Obj(items)); }
                loop {
                    self.space();
                    if self.peek() != b'"' { return Err(self.fail("Expecting property name enclosed in double quotes")); }
                    self.at += 1;
                    let key = self.string()?;
                    self.space();
                    if self.peek() != b':' { return Err(self.fail("Expecting ':' delimiter")); }
                    self.at += 1;
                    self.space();
                    let value = self.value()?;
                    // The last of two equal keys wins, in the first one's place, as in a dict.
                    match items.iter().position(|(k, _)| *k == key) {
                        Some(i) => items[i].1 = value,
                        None => items.push((key, value)),
                    }
                    self.space();
                    match self.peek() {
                        b',' => self.at += 1,
                        b'}' => { self.at += 1; self.depth -= 1; return Ok(Json::Obj(items)); }
                        _ => return Err(self.fail("Expecting ',' delimiter")),
                    }
                }
            }
            _ => self.number(),
        }
    }
    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_ascii_digit() { self.at += 1; }
        self.at - start
    }
    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        if self.peek() == b'-' {
            self.at += 1;
            if self.peek() == b'I' { return self.word("Infinity", Json::Float(f64::NEG_INFINITY)); }
        }
        if self.peek() == b'0' { self.at += 1; }
        else if self.digits() == 0 { return Err(self.fail_at("Expecting value", start)); }
        let mut float = false;
        let mark = self.at;
        if self.peek() == b'.' { self.at += 1; if self.digits() == 0 { self.at = mark; } else { float = true; } }
        let mark = self.at;
        if matches!(self.peek(), b'e' | b'E') {
            self.at += 1;
            if matches!(self.peek(), b'+' | b'-') { self.at += 1; }
            if self.digits() == 0 { self.at = mark; } else { float = true; }
        }
        let word = &self.text[start..self.at];
        if !float { if let Ok(v) = word.parse::<i64>() { return Ok(Json::Int(v)); } }
        word.parse::<f64>().map(Json::Float).map_err(|_| self.fail_at("Expecting value", start))
    }
    /// Behind the opening quote. `json_text` proves that it reads whatever `write` writes as the same text.
    fn string(&mut self) -> Result<String, String> {
        match json_text::read(&self.bytes[self.at..]) {
            Ok((text, used)) => { self.at += used; String::from_utf8(text).map_err(|_| self.fail("Invalid text")) }
            Err((problem, place)) => Err(match problem {
                Problem::Unterminated => self.fail_at("Unterminated string starting at", self.at - 1),
                Problem::Control => self.fail_at("Invalid control character at", self.at + place),
                // Python points at the backslash.
                Problem::Escape => self.fail_at("Invalid \\escape", self.at + place - 1),
                Problem::Unicode => self.fail_at("Invalid \\uXXXX escape", self.at + place),
            }),
        }
    }
}
