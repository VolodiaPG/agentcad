//! Command lines, parsed from src/data/cli.json as Click parses them.
//!
//! `parse` accepts only what it is sure about. For every other line it returns `Parsed::Defer`, and the Python CLI,
//! which words the usage errors, takes over.
use base::json::{self, Json};

pub fn spec() -> Json { json::parse(data::commands()).unwrap() }

/// The values of one command's parameters, by Python name.
#[derive(Debug, Clone)]
pub struct Args { values: Vec<(String, Json)>, given: Vec<String> }

impl Args {
    pub fn get(&self, name: &str) -> &Json {
        match self.values.iter().find(|(k, _)| k.as_str() == name) { Some((_, v)) => v, None => &Json::Null }
    }
    pub fn str(&self, name: &str) -> Option<&str> { self.get(name).str() }
    pub fn flag(&self, name: &str) -> bool { self.get(name).bool().unwrap_or(false) }
    pub fn int(&self, name: &str) -> Option<i64> { self.get(name).int() }
    pub fn num(&self, name: &str) -> Option<f64> { self.get(name).num() }
    pub fn list(&self, name: &str) -> Vec<String> { self.get(name).items().iter().filter_map(|v| v.str().map(|s| s.to_string())).collect() }
    /// Whether the option was on the command line, rather than a default.
    pub fn given(&self, name: &str) -> bool { self.given.iter().any(|g| g.as_str() == name) }
}

pub enum Parsed {
    /// The command's path without the program's name, and the arguments of each level.
    Run { path: Vec<String>, levels: Vec<Args> },
    Help { path: Vec<String>, text: String },
    Defer,
}

fn matches(param: &Json, key: &str, word: &str) -> bool {
    param.get(key).map(|v| v.items().iter().any(|o| o.str() == Some(word))).unwrap_or(false)
}

fn convert(param: &Json, word: &str) -> Option<Json> {
    match param.get("type").and_then(|t| t.str()).unwrap_or("text") {
        "text" | "path" => {
            // A path type that asks for an existing file has its own error text.
            if param.get("exists").is_some() && !std::path::Path::new(word).exists() { return None; }
            Some(Json::from(word))
        }
        "int" => {
            let v = word.trim().parse::<i64>().ok()?;
            in_range(param, v as f64)?;
            Some(Json::Int(v))
        }
        "float" => {
            let v = word.trim().parse::<f64>().ok()?;
            if !v.is_finite() { return None; }
            in_range(param, v)?;
            Some(Json::Float(v))
        }
        "choice" => {
            let known = param.get("choices").map(|c| c.items().iter().any(|o| o.str() == Some(word))).unwrap_or(false);
            if known { Some(Json::from(word)) } else { None }
        }
        _ => None,
    }
}

fn in_range(param: &Json, v: f64) -> Option<()> {
    let open = |key: &str| param.get(key).and_then(|b| b.bool()).unwrap_or(false);
    if let Some(low) = param.get("min").and_then(|m| m.num()) { if v < low || (open("min_open") && v == low) { return None; } }
    if let Some(high) = param.get("max").and_then(|m| m.num()) { if v > high || (open("max_open") && v == high) { return None; } }
    Some(())
}

pub fn parse(spec: &Json, argv: &[String]) -> Parsed {
    let mut path = Vec::new();
    let mut levels = Vec::new();
    let mut command = spec;
    let mut rest = argv.to_vec();
    loop {
        let group = command.get("commands");
        let (args, words, help) = match level(command, &rest, group.is_some()) { Some(x) => x, None => return Parsed::Defer };
        if help {
            return Parsed::Help { path, text: command.get("help").and_then(|h| h.str()).unwrap_or("").to_string() };
        }
        levels.push(args);
        let commands = match group { Some(c) => c, None => return Parsed::Run { path, levels } };
        if words.is_empty() { return Parsed::Defer; }
        let next = commands.items().iter().find(|c| c.get("name").and_then(|n| n.str()) == Some(words[0].as_str()));
        command = match next { Some(c) => c, None => return Parsed::Defer };
        path.push(words[0].clone());
        rest = words[1..].to_vec();
    }
}

/// One command's own parameters, the words left for a subcommand, and whether help was asked for.
fn level(command: &Json, argv: &[String], group: bool) -> Option<(Args, Vec<String>, bool)> {
    let params = command.get("params")?.items();
    let mut args = Args { values: Vec::new(), given: Vec::new() };
    for p in params {
        let name = p.get("name")?.str()?;
        let many = p.get("multiple").and_then(|m| m.bool()).unwrap_or(false) || p.get("nargs").and_then(|n| n.int()) == Some(-1);
        args.values.push((name.to_string(), if many { Json::Arr(Vec::new()) } else { p.get("default").cloned().unwrap_or(Json::Null) }));
    }
    let mut words = Vec::new();
    let mut help = false;
    let mut i = 0;
    while i < argv.len() {
        let word = argv[i].as_str();
        i += 1;
        if word == "--" { for w in &argv[i..] { words.push(w.clone()); } break; }
        if !word.starts_with('-') || word == "-" {
            words.push(word.to_string());
            if group { for w in &argv[i..] { words.push(w.clone()); } break; }
            continue;
        }
        // Click reads the whole line first, so an unknown option after `--help` is still an error.
        if word == "--help" { help = true; continue; }
        if !word.starts_with("--") { return None; }
        let (name, attached) = match word.split_once('=') { Some((n, v)) => (n, Some(v.to_string())), None => (word, None) };
        let p = params.iter().find(|p| matches(p, "opts", name) || matches(p, "off", name))?;
        let key = p.get("name")?.str()?.to_string();
        let value = if p.get("flag").and_then(|f| f.bool()).unwrap_or(false) {
            if attached.is_some() { return None; }
            Json::Bool(!matches(p, "off", name))
        } else {
            if p.get("nargs").and_then(|n| n.int()) != Some(1) { return None; }
            let word = match attached {
                Some(v) => v,
                None => { let v = argv.get(i)?; if v.starts_with("--") { return None; } i += 1; v.clone() }
            };
            convert(p, &word)?
        };
        store(&mut args, p, &key, value);
    }
    if help { return Some((args, words, true)); }
    for p in params {
        let key = p.get("name")?.str()?.to_string();
        let variable = match p.get("envvar").and_then(|v| v.str()) { Some(v) if !args.given(&key) => v, _ => continue };
        let value = match std::env::var(variable) { Ok(v) if !v.is_empty() => convert(p, &v)?, _ => continue };
        if let Some(slot) = find(&mut args, &key) { *slot = value; }
    }
    if !group {
        let positions: Vec<&Json> = params.iter().filter(|p| p.get("option").and_then(|o| o.bool()) == Some(false)).collect();
        let mut at = 0;
        for p in &positions {
            let key = p.get("name")?.str()?.to_string();
            if p.get("nargs").and_then(|n| n.int()) == Some(-1) {
                while at < words.len() { let v = convert(p, &words[at])?; if let Some(slot) = find(&mut args, &key) { slot.push(v); } at += 1; }
            } else if at < words.len() {
                let v = convert(p, &words[at])?;
                store(&mut args, p, &key, v);
                at += 1;
            }
        }
        if at < words.len() { return None; }
        words.clear();
    }
    for p in params {
        let key = p.get("name")?.str()?;
        if p.get("required").and_then(|r| r.bool()) == Some(true) && !args.given(key) && args.get(key).items().is_empty() { return None; }
    }
    Some((args, words, false))
}

fn find<'a>(args: &'a mut Args, key: &str) -> Option<&'a mut Json> {
    args.values.iter_mut().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
}

fn store(args: &mut Args, param: &Json, key: &str, value: Json) {
    let many = param.get("multiple").and_then(|m| m.bool()).unwrap_or(false);
    if let Some(slot) = find(args, key) { if many { slot.push(value); } else { *slot = value; } }
    if !args.given(key) { args.given.push(key.to_string()); }
}
