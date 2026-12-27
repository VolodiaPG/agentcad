//! cloud.py: the hosted CAD API, shared by the CLI and the MCP server.
use crate::account::{self, State, absolute, expand, is_credential, pathlib};
use crate::http::{self, Request, Response, Sha, terminated};
use crate::python::{self, body_json, env, env_set, field, is, is_hex, made_of, str_of};
use crate::url;
use base::json::{self, Json};
use base::paths;

pub const VERSION: &str = "0.8.5";
const JSON_LIMIT: usize = 8 * 1024 * 1024;
const SCRIPT_LIMIT: usize = 256 * 1024;
const IMPORT_LIMIT: usize = 20 * 1024 * 1024;
const STEP_LIMIT: usize = 150 * 1024 * 1024;
const MESH_LIMIT: usize = 32 * 1024 * 1024;

unsafe extern "C" {
    fn ac_temporary(path: *mut u8) -> i32;
    fn ac_write(file: i32, data: *const u8, size: usize) -> i32;
    fn ac_close(file: i32);
    fn ac_link(from: *const u8, to: *const u8) -> i32;
}

pub fn agent() -> String { format!("agentcad-native/{}", VERSION) }

/// `json.loads(bytes)`, without the UTF-16 and UTF-32 that no service sends.
pub fn loads(raw: &[u8]) -> Option<Json> {
    let text = std::str::from_utf8(raw).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    json::parse(text).ok()
}

#[derive(Debug, Clone)]
pub struct Error {
    pub reason: String,
    pub message: String,
    pub details: Vec<(String, Json)>,
}

pub fn fail(reason: &str, message: &str) -> Error {
    Error { reason: reason.to_string(), message: message.to_string(), details: Vec::new() }
}

impl Error {
    fn detail(&mut self, key: &str, value: Json) {
        for item in self.details.iter_mut() {
            if item.0.as_str() == key { item.1 = value; return; }
        }
        self.details.push((key.to_string(), value));
    }

    fn http_status(&self) -> Option<i64> {
        self.details.iter().find(|(k, _)| k.as_str() == "http_status").and_then(|(_, v)| v.int())
    }

    pub fn payload(&self, operation: &str) -> Json {
        let mut result = json::obj(vec![("command", "cloud".into()), ("mode", "cloud".into()), ("operation", operation.into()),
            ("status", "error".into()), ("reason", self.reason.as_str().into()), ("message", self.message.as_str().into())]);
        for (key, value) in &self.details { result.set(key, value.clone()); }
        result.set("more_at", "agentcad docs cloud".into());
        result
    }
}

type Answer = Result<Json, Error>;

fn prefixed(value: &Json, prefix: &str) -> Option<String> {
    let text = value.str()?;
    let rest = text.strip_prefix(prefix)?.strip_prefix('_')?;
    if is_hex(rest, 24) { Some(text.to_string()) } else { None }
}

fn id(value: &Json, prefix: &str) -> Result<String, Error> {
    prefixed(value, prefix).ok_or_else(|| fail("invalid_reference", &format!("Use the returned {} ID, not a local path.", prefix)))
}

fn version_number(value: &Json) -> Result<i64, Error> {
    match value {
        Json::Int(v) if *v >= 1 => Ok(*v),
        _ => Err(fail("invalid_version", "Version must be a positive integer.")),
    }
}

fn revision_id(value: &str) -> bool { value.strip_prefix("r_").map(|r| is_hex(r, 32)).unwrap_or(false) }

fn retry_key_ok(key: &str) -> bool { made_of(key, "._:-", 1, 128) }

fn label_ok(label: &str) -> bool {
    let n = label.len();
    n >= 1 && n <= 64 && label.starts_with(|c: char| c.is_ascii_alphabetic()) && !label.ends_with(' ')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-')
}

/// `(?:0|[1-9]\d{0,more})(?:\.\d{1,places})?`, as a count of the smallest unit.
fn amount(text: &str, whole_digits: usize, places: usize) -> Option<(u128, u128)> {
    let (whole, part) = match text.split_once('.') { Some((w, p)) => (w, Some(p)), None => (text, None) };
    if whole.is_empty() || whole.len() > whole_digits || !whole.bytes().all(|c| c.is_ascii_digit()) { return None; }
    if whole.len() > 1 && whole.starts_with('0') { return None; }
    let part = match part {
        Some(p) => { if p.is_empty() || p.len() > places || !p.bytes().all(|c| c.is_ascii_digit()) { return None; } p }
        None => "",
    };
    let mut scaled: u128 = 0;
    for c in part.bytes() { scaled = scaled * 10 + (c - b'0') as u128; }
    for _ in part.len()..places { scaled *= 10; }
    let whole_value = whole.parse::<u128>().ok()?;
    Some((whole_value, scaled))
}

fn cents(value: &Json) -> Option<u128> {
    let (w, p) = amount(value.str()?, 4, 2)?;
    Some(w * 100 + p)
}

fn statement_cursor(text: &str) -> bool {
    // dddd-dd-ddTdd:dd:dd.ddddddZ|name
    let pattern = "0000-00-00T00:00:00.000000Z|";
    let b = text.as_bytes();
    if b.len() <= pattern.len() { return false; }
    for (i, want) in pattern.bytes().enumerate() {
        if want == b'0' { if !b[i].is_ascii_digit() { return false; } }
        else if b[i] != want { return false; }
    }
    made_of(&text[pattern.len()..], "_.:-", 1, 128)
}

fn activity_cursor(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 20 + 5 + 24 + 5 || !text.is_ascii() { return false; }
    b[..20].iter().all(|c| c.is_ascii_digit()) && &text[20..25] == "_job_" && is_hex(&text[25..49], 24) && &text[49..] == ".json"
}

/// `_local_path`.
fn local_path(value: &str, cwd: Option<&str>) -> Result<String, Error> {
    if value.is_empty() || value.contains('\0') { return Err(fail("invalid_file", "Supply an explicit local file path.")); }
    let base = match cwd {
        Some(c) if !c.is_empty() => paths::text(&paths::resolve(std::path::Path::new(&expand(c)))),
        _ => paths::text(&paths::cwd()),
    };
    if !std::path::Path::new(&base).is_dir() { return Err(fail("invalid_directory", "cwd must name an existing directory.")); }
    let path = expand(value);
    Ok(if path.starts_with('/') { path } else if path.as_str() == "." { base } else { pathlib(&format!("{}/{}", base, path)) })
}

fn file_name(path: &str) -> &str { path.rsplit_once('/').map(|(_, n)| n).unwrap_or(path) }

/// `_input`: the name and the bytes of an explicit local file.
fn input(value: &str, limit: usize, cwd: Option<&str>, suffixes: &[&str]) -> Result<(String, Vec<u8>), Error> {
    let path = local_path(value, cwd)?;
    let unreadable = || fail("invalid_file", "The selected file could not be read.");
    let missing = || fail("invalid_file", "The selected file is missing or is not a regular file.");
    match std::fs::metadata(&path) {
        Ok(m) => if !m.is_file() { return Err(missing()); },
        // ENOENT, ENOTDIR and ELOOP make `is_file` false. Others are raised.
        Err(e) => return Err(if matches!(e.raw_os_error(), Some(2) | Some(9) | Some(20) | Some(62)) { missing() } else { unreadable() }),
    }
    let name = file_name(&path).to_string();
    if !suffixes.is_empty() {
        let suffix = match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_lowercase(), _ => String::new() };
        if !suffixes.iter().any(|s| *s == suffix.as_str()) {
            return Err(fail("invalid_file", &format!("Use a file ending in {}.", suffixes.join(" or "))));
        }
    }
    let data = {
        use std::io::Read;
        let file = std::fs::File::open(&path).map_err(|_| unreadable())?;
        let mut data = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut data).map_err(|_| unreadable())?;
        data
    };
    if data.is_empty() || data.len() > limit {
        return Err(fail("invalid_file", &format!("The file must be nonempty and no larger than {} bytes.", limit)));
    }
    if name.chars().count() > 128 || !name.chars().all(|c| python::printable(c)) || url::hides_separator(&name) {
        return Err(fail("invalid_file", "Use a simple filename no longer than 128 characters."));
    }
    Ok((name, data))
}

enum Body {
    Nothing,
    Json(Json),
    Form { fields: Vec<(&'static str, String)>, name: String, data: Vec<u8>, kind: &'static str },
}

/// A form value or file name, escaped as httpx does it.
fn form_name(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c == '"' { out.push_str("%22"); }
        else if c == '\\' { out.push_str("\\\\"); }
        else if (c as u32) < 32 && c != '\u{1b}' { out.push_str(&format!("%{:02X}", c as u32)); }
        else { out.push(c); }
    }
    out
}

fn multipart(fields: &[(&'static str, String)], name: &str, data: &[u8], kind: &str) -> (String, Vec<u8>) {
    let boundary = http::hex(&http::random(16));
    let mut out = Vec::new();
    for (key, value) in fields {
        out.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n", boundary, key).as_bytes());
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", boundary, form_name(name), kind).as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
    (format!("multipart/form-data; boundary={}", boundary), out)
}

fn params(items: Vec<(&str, String)>) -> String {
    let parts: Vec<String> = items.iter().map(|(k, v)| format!("{}={}", k, url::quote(v, "").replace("%20", "+"))).collect();
    format!("?{}", parts.join("&"))
}

pub struct Client {
    base: String,
    /// What is removed from every response: the credential, or the pilot key's secret.
    secret: String,
    headers: Vec<(String, String)>,
}

impl Client {
    fn new(api_url: &Json, key_id: Option<&str>, secret: Option<&str>, credential: Option<&Json>, mode: &str) -> Result<Client, Error> {
        let not_origin = || fail("invalid_config", "AGENTCAD_API_URL must be an HTTPS origin without credentials, a path, query, or fragment. HTTP is allowed only for loopback development.");
        let text = api_url.str().ok_or_else(not_origin)?;
        let parsed = url::split(text).ok_or_else(not_origin)?;
        let host = parsed.hostname.clone().unwrap_or_default();
        let local = host.as_str() == "localhost" || url::loopback_address(&host);
        let valid = url::plain(text) && !host.is_empty() && parsed.port != Some(0) && !parsed.has_username
            && (parsed.path.is_empty() || parsed.path.as_str() == "/") && parsed.query.is_empty() && parsed.fragment.is_empty()
            && (parsed.scheme.as_str() == "https" || (parsed.scheme.as_str() == "http" && local))
            && url::simple_netloc(&parsed.netloc);
        if !valid { return Err(not_origin()); }
        let mut headers = Vec::new();
        let kept;
        match credential {
            Some(c) => {
                let wrong = || fail("invalid_config", "Use an API key from account settings or reconnect with agentcad account connect.");
                let text = c.str().ok_or_else(wrong)?;
                if !(is_credential(text) || personal_key(text)) { return Err(wrong()); }
                headers.push(("Authorization".to_string(), format!("Bearer {}", text)));
                kept = text.to_string();
            }
            None => {
                let wrong = || fail("invalid_config", "Set the issued AGENTCAD_KEY_ID and AGENTCAD_KEY_SECRET in the process environment.");
                let key = key_id.ok_or_else(wrong)?;
                let secret = secret.ok_or_else(wrong)?;
                let n = secret.chars().count();
                if !(prefixed(&Json::from(key), "key").is_some() && n >= 20 && n <= 128) { return Err(wrong()); }
                // Python can't put other characters in a header.
                if !secret.is_ascii() { return Err(wrong()); }
                headers.push(("X-AgentCAD-Key-ID".to_string(), key.to_string()));
                headers.push(("X-AgentCAD-Key-Secret".to_string(), secret.to_string()));
                kept = secret.to_string();
            }
        }
        headers.push(("X-AgentCAD-Client-Mode".to_string(), mode.to_string()));
        headers.push(("X-AgentCAD-Client-Version".to_string(), VERSION.to_string()));
        headers.push(("X-AgentCAD-Client-Source".to_string(), if mode == "local_mcp" { "mcp_client" } else { "cli" }.to_string()));
        headers.push(("User-Agent".to_string(), agent()));
        // httpx puts the host and the scheme in lower case, and leaves out a default port.
        let mut netloc = parsed.netloc.to_ascii_lowercase();
        let default = if parsed.scheme.as_str() == "https" { ":443" } else { ":80" };
        if let Some(short) = netloc.strip_suffix(default) { netloc = short.to_string(); }
        Ok(Client { base: format!("{}://{}", parsed.scheme, netloc), secret: kept, headers })
    }

    pub fn from_env(mode: &str) -> Result<Client, Error> {
        let values: Vec<Option<String>> = ["AGENTCAD_API_URL", "AGENTCAD_KEY_ID", "AGENTCAD_KEY_SECRET"].iter().map(|n| env(n)).collect();
        let given = |i: usize| values[i].as_ref().map(|v| !v.is_empty()).unwrap_or(false);
        let as_str = |i: usize| values[i].as_ref().map(|v| v.as_str());
        let url_value = match as_str(0) { Some(v) => Json::from(v), None => Json::Null };
        if let Some(key) = env("AGENTCAD_API_KEY") {
            if !given(0) || given(1) || given(2) {
                return Err(fail("invalid_config", "Set AGENTCAD_API_URL and AGENTCAD_API_KEY together; unset pilot KEY_ID and KEY_SECRET when using a personal key."));
            }
            return Client::new(&url_value, None, None, Some(&Json::from(key)), mode);
        }
        if !given(1) && !given(2) {
            let saved = State::new().load().map_err(|e: account::Error| fail(&e.reason, &e.message))?;
            let credential = field(&saved, "credential");
            if credential.truthy() {
                let api = field(&saved, "api_url");
                if let Some(v) = env_set("AGENTCAD_API_URL") {
                    if api.str() != Some(v.trim_end_matches('/')) {
                        return Err(fail("profile_origin_mismatch", "The saved connection belongs to another cloud API. Use its original API or a separate AGENTCAD_ACCOUNT_STATE profile."));
                    }
                }
                return Client::new(api, None, None, Some(credential), mode);
            }
        }
        if !(given(0) && given(1) && given(2)) {
            return Err(fail("missing_config", "Run agentcad account connect, approve in the browser, then agentcad account status. Existing pilot credentials can still use AGENTCAD_API_URL, AGENTCAD_KEY_ID, and AGENTCAD_KEY_SECRET."));
        }
        Client::new(&url_value, as_str(1), as_str(2), None, mode)
    }

    fn redact_text(&self, text: &str) -> String { text.replace(self.secret.as_str(), "<redacted>") }

    pub fn redact(&self, value: &Json) -> Json {
        match value {
            Json::Str(s) => Json::Str(self.redact_text(s)),
            Json::Obj(items) => {
                let mut out = Json::Obj(Vec::new());
                for (key, item) in items { out.set(&self.redact_text(key), self.redact(item)); }
                out
            }
            Json::Arr(items) => Json::Arr(items.iter().map(|v| self.redact(v)).collect()),
            other => other.clone(),
        }
    }

    fn send(&self, method: &'static str, path: &str, extra: Vec<(String, String)>, body: Body, timeout: f64) -> Result<Response, http::Lost> {
        let mut headers = self.headers.clone();
        headers.extend(extra);
        let body = match body {
            Body::Nothing => None,
            Body::Json(value) => {
                headers.push(("Content-Type".to_string(), "application/json".to_string()));
                Some(body_json(&value).into_bytes())
            }
            Body::Form { fields, name, data, kind } => {
                let (header, bytes) = multipart(&fields, &name, &data, kind);
                headers.push(("Content-Type".to_string(), header));
                Some(bytes)
            }
        };
        http::send(&Request { method, url: format!("{}{}", self.base, path), headers, body, timeout })
    }

    fn response_error(&self, status: i32, raw: &[u8]) -> Result<(), Error> {
        if (300..400).contains(&status) {
            let mut error = fail("redirect_not_allowed", "The API redirected the request. Check AGENTCAD_API_URL; credentials were not forwarded.");
            error.detail("http_status", Json::Int(status as i64));
            return Err(error);
        }
        if (400..600).contains(&status) {
            let detail = match loads(raw) {
                Some(Json::Obj(items)) => items.into_iter().find(|(k, _)| k.as_str() == "detail").map(|(_, v)| v)
                    .unwrap_or_else(|| Json::from("API request rejected")),
                _ => Json::from("API request rejected"),
            };
            let reason = match detail.get("reason") { Some(v) => str_of(v), None => "http_error".to_string() };
            let message = if detail.is_obj() {
                match detail.get("message") { Some(v) => str_of(v), None => "API request rejected".to_string() }
            } else { str_of(&detail) };
            let reason: String = self.redact_text(&reason).chars().take(80).collect();
            let message: String = self.redact_text(&message).chars().take(500).collect();
            let mut error = fail(&reason, &message);
            error.detail("http_status", Json::Int(status as i64));
            if status == 402 {
                if let Some(billing) = detail.get("billing") {
                    if billing.is_obj() { error.detail("billing", self.redact(billing)); }
                }
            }
            return Err(error);
        }
        Ok(())
    }

    fn request_with(&self, method: &'static str, path: &str, extra: Vec<(String, String)>, body: Body, timeout: f64) -> Answer {
        let lost = || fail(if method == "POST" { "request_outcome_unknown" } else { "request_failed" },
            "The API response was not received. Retry the same submission with its idempotency key; poll the same job rather than submitting again.");
        let mut response = self.send(method, path, extra, body, timeout).map_err(|_| lost())?;
        let raw = match response.body(JSON_LIMIT).map_err(|_| lost())? {
            Some(r) => r,
            None => return Err(fail("response_too_large", "API JSON exceeds the 8 MiB client limit.")),
        };
        self.response_error(response.status, &raw)?;
        match loads(&raw) {
            Some(result) if result.is_obj() && python::finite(&result) => Ok(self.redact(&result)),
            _ => Err(fail("invalid_response", "The API did not return a finite JSON object.")),
        }
    }

    fn get(&self, path: &str) -> Answer { self.request_with("GET", path, Vec::new(), Body::Nothing, 30.0) }
    fn post(&self, path: &str, value: Json) -> Answer { self.request_with("POST", path, Vec::new(), Body::Json(value), 30.0) }

    fn topup_result(data: Json, environment: &str, require_link: bool) -> Answer {
        let good = is(&data, "status", "success") && is(&data, "currency", "USD") && is(&data, "environment", environment)
            && prefixed(field(&data, "top_up_id"), "tup").is_some()
            && matches!(field(&data, "checkout_state").str(), Some("creating") | Some("open") | Some("paid") | Some("expired"))
            && cents(field(&data, "amount_usd")).is_some();
        if !good { return Err(fail("invalid_checkout_response", "The service did not return a verified checkout.")); }
        let unverified = || fail("invalid_checkout_response", "The checkout link could not be verified.");
        match field(&data, "checkout_url") {
            Json::Null => if require_link { return Err(unverified()); },
            Json::Str(link) => {
                let parsed = url::split(link).ok_or_else(unverified)?;
                if parsed.scheme.as_str() != "https" || parsed.netloc.as_str() != "checkout.stripe.com" || parsed.username_set || parsed.password_set {
                    return Err(unverified());
                }
            }
            _ => return Err(unverified()),
        }
        Ok(data)
    }

    pub fn billing_top_up(&self, amount_usd: &Json, key: &Json, terms: &Json, test_mode: bool) -> Answer {
        let invalid = || fail("invalid_top_up", "Use a USD amount from 10 to 1000, a saved 16–128 character request key, and the reviewed credit terms version.");
        let asked = cents(amount_usd).filter(|v| *v >= 1000 && *v <= 100000).ok_or_else(invalid)?;
        let request_key = key.str().filter(|k| made_of(k, "_.:-", 16, 128)).ok_or_else(invalid)?;
        let version = terms.str().filter(|t| { let n = t.chars().count(); n >= 1 && n <= 80 }).ok_or_else(invalid)?;
        let environment = if test_mode { "test" } else { "live" };
        let mut payload = json::obj(vec![("amount_usd", amount_usd.clone()), ("idempotency_key", request_key.into()),
            ("accepted_credit_terms_version", version.into())]);
        if test_mode { payload.set("test_mode", true.into()); }
        let outcome = self.post("/v1/billing/top-ups", payload)
            .and_then(|data| Client::topup_result(data, environment, true))
            .and_then(|data| if cents(field(&data, "amount_usd")) == Some(asked) { Ok(data) }
                else { Err(fail("invalid_checkout_response", "The checkout amount does not match the reviewed amount.")) });
        outcome.map_err(|mut error| {
            error.detail("idempotency_key", request_key.into());
            error.detail("test_mode", test_mode.into());
            error
        })
    }

    pub fn billing_top_up_status(&self, top_up_id: &Json, test_mode: bool) -> Answer {
        let wanted = prefixed(top_up_id, "tup").ok_or_else(|| fail("invalid_top_up", "Use the top_up_id returned by checkout."))?;
        let environment = if test_mode { "test" } else { "live" };
        let query = if test_mode { "?test_mode=true" } else { "" };
        let data = Client::topup_result(self.get(&format!("/v1/billing/top-ups/{}{}", wanted, query))?, environment, false)?;
        let credited = cents(field(&data, "credited_usd"));
        if field(&data, "top_up_id").str() != Some(wanted.as_str()) || credited.is_none() || field(&data, "dispute_open").bool().is_none() {
            return Err(fail("invalid_checkout_response", "The service did not return a verified payment receipt."));
        }
        let credited = credited.unwrap_or(0);
        if credited > cents(field(&data, "amount_usd")).unwrap_or(0) || (!is(&data, "checkout_state", "paid") && credited != 0) {
            return Err(fail("invalid_checkout_response", "The payment receipt has inconsistent confirmation."));
        }
        Ok(data)
    }

    pub fn billing_prices(&self) -> Answer { self.get("/v1/billing/prices") }

    pub fn billing(&self) -> Answer {
        let data = self.get("/v1/billing")?;
        let amounts = ["signup_credit_usd", "trial_credit_usd", "paid_credit_usd", "reserved_credit_usd", "available_credit_usd", "amount_due_usd", "payment_shortfall_usd"];
        let good = is(&data, "status", "success") && is(&data, "currency", "USD") && is(&data, "environment", "live")
            && field(&data, "spending_blocked").bool().is_some()
            && matches!(field(&data, "billing_mode").str(), Some("trial") | Some("prepaid") | Some("free_preview"))
            && field(&data, "payments_enabled").bool().is_some()
            && amounts.iter().all(|k| field(&data, k).str().and_then(|v| amount(v, 18, 12)).is_some());
        if !good { return Err(fail("invalid_billing_response", "The service did not return a verified balance. Retry the same read; no payment was started.")); }
        Ok(data)
    }

    pub fn billing_statement(&self, limit: &Json, before: &Json) -> Answer {
        let wrong = || fail("invalid_billing_query", "Use a limit from 1 to 100 and the exact returned next_cursor.");
        let count = limit.int().filter(|v| *v >= 1 && *v <= 100).ok_or_else(wrong)?;
        let mut query = vec![("limit", count.to_string())];
        if !before.is_null() {
            let cursor = before.str().filter(|c| statement_cursor(c)).ok_or_else(wrong)?;
            query.push(("before", cursor.to_string()));
        }
        let data = self.get(&format!("/v1/billing/statement{}", params(query)))?;
        let entries = field(&data, "entries");
        let good = is(&data, "status", "success") && is(&data, "currency", "USD") && matches!(entries, Json::Arr(_))
            && entries.items().len() <= count as usize && (field(&data, "next_cursor").is_null() || field(&data, "next_cursor").str().is_some());
        if !good { return Err(fail("invalid_billing_response", "The service did not return a verified statement. Retry the same read.")); }
        Ok(data)
    }

    pub fn retention(&self) -> Answer { self.get("/v1/retention") }

    fn duration(value: &Json) -> Result<(), Error> {
        match value {
            Json::Null | Json::Int(3600) | Json::Int(86400) | Json::Int(604800) | Json::Int(2592000) => Ok(()),
            _ => Err(fail("invalid_retention", "Use 3600, 86400, 604800, 2592000 seconds, or null for Keep.")),
        }
    }

    pub fn retention_preview(&self, seconds: &Json) -> Answer {
        Client::duration(seconds)?;
        self.post("/v1/retention/preview", json::obj(vec![("delete_after_seconds", seconds.clone())]))
    }

    pub fn retention_set(&self, seconds: &Json, revision: &Json, confirmation: &Json) -> Answer {
        Client::duration(seconds)?;
        if !(revision.int().map(|v| v >= 0).unwrap_or(false) && confirmation.str().map(|c| is_hex(c, 64)).unwrap_or(false)) {
            return Err(fail("invalid_retention_confirmation", "Use the revision and confirmation returned by a fresh policy preview."));
        }
        let body = json::obj(vec![("delete_after_seconds", seconds.clone()), ("expected_revision", revision.clone()), ("confirmation", confirmation.clone())]);
        self.request_with("PUT", "/v1/retention", Vec::new(), Body::Json(body), 30.0)
    }

    pub fn activity(&self, limit: &Json, cursor: &Json) -> Answer {
        let wrong = || fail("invalid_activity_query", "Use a limit from 1 to 100 and the returned activity cursor.");
        let count = limit.int().filter(|v| *v >= 1 && *v <= 100).ok_or_else(wrong)?;
        let mut query = vec![("limit", count.to_string())];
        if !cursor.is_null() {
            let c = cursor.str().filter(|c| activity_cursor(c)).ok_or_else(wrong)?;
            query.push(("cursor", c.to_string()));
        }
        let mut data = self.get(&format!("/v1/activity{}", params(query)))?;
        let next = field(&data, "next_cursor").clone();
        let items = field(&data, "items");
        let good = matches!(items, Json::Arr(_)) && items.items().len() <= count as usize
            && (next.is_null() || next.str().map(|c| activity_cursor(c)).unwrap_or(false));
        if !good { return Err(fail("invalid_response", "The activity response is invalid. Retry the same request.")); }
        if next.truthy() {
            data.set("next_actions", json::arr(vec![format!("agentcad cloud activity --limit {} --cursor {}", count, next.str().unwrap_or(""))]));
        }
        data.set("more_at", "agentcad docs cloud".into());
        Ok(data)
    }

    fn project_route(&self, project: &Json) -> Result<String, Error> { Ok(format!("/v1/projects/{}", id(project, "prj")?)) }

    fn version_route(&self, project: &Json, version: &Json) -> Result<String, Error> {
        let route = self.project_route(project)?;
        Ok(format!("{}/versions/{}", route, version_number(version)?))
    }

    fn submit(&self, path: &str, kind: &str, idempotency_key: &Json, body: Body) -> Answer {
        let wrong_key = || fail("invalid_idempotency_key", "Use 1 to 128 letters, digits, or . _ : - for the retry key.");
        let key = match idempotency_key {
            Json::Null => http::uuid4().replace("-", ""),
            other => other.str().filter(|k| retry_key_ok(k)).ok_or_else(wrong_key)?.to_string(),
        };
        let outcome = self.request_with("POST", path, vec![("Idempotency-Key".to_string(), key.clone())], body, 30.0).and_then(|result| {
            if !(matches!(field(&result, "status").str(), Some("queued") | Some("running") | Some("succeeded") | Some("failed")) && is(&result, "kind", kind)) {
                return Err(fail("invalid_response", "The API did not return the expected cloud job."));
            }
            let project = path.split('/').nth(3).unwrap_or("");
            if prefixed(field(&result, "id"), "job").is_none() || prefixed(field(&result, "project_id"), "prj").as_ref().map(|p| p.as_str()) != Some(project) {
                return Err(fail("invalid_response", "The API returned an invalid project or job reference."));
            }
            Ok(result)
        });
        let mut result = outcome.map_err(|mut error| { error.detail("idempotency_key", self.redact_text(&key).into()); error })?;
        result.set("idempotency_key", key.into());
        let action = format!("agentcad cloud job {} {} --wait", field(&result, "project_id").str().unwrap_or(""), field(&result, "id").str().unwrap_or(""));
        result.set("next_actions", json::arr(vec![action]));
        result.set("more_at", "agentcad docs cloud".into());
        Ok(result)
    }

    pub fn create_project(&self, name: &Json, runtime: &Json) -> Answer {
        let good = name.str().map(|n| !n.trim().is_empty() && n.chars().count() <= 100).unwrap_or(false)
            && matches!(runtime.str(), Some("build123d") | Some("cadquery"));
        if !good { return Err(fail("invalid_project", "Supply a short project name and runtime build123d or cadquery.")); }
        self.post("/v1/projects", json::obj(vec![("name", name.clone()), ("runtime", runtime.clone())])).map_err(|mut error| {
            if error.reason.as_str() == "request_outcome_unknown" {
                error.message = "Project creation may have succeeded. Check cloud_projects before creating another project.".to_string();
            }
            error
        })
    }

    pub fn projects(&self) -> Answer { self.get("/v1/projects") }

    pub fn project(&self, project: &Json) -> Answer {
        let route = self.project_route(project)?;
        self.get(&route)
    }

    pub fn run(&self, project: &Json, script: &Json, label: &Json, cwd: &Json, key: &Json, export_glb: bool) -> Answer {
        let route = self.project_route(project)?;
        let label = label.str().filter(|l| label_ok(l)).ok_or_else(|| fail("invalid_label",
            "Use 1 to 64 ASCII letters, digits, spaces, _ or -; start with a letter and do not end with a space."))?;
        let (name, data) = input(script.str().unwrap_or(""), SCRIPT_LIMIT, cwd.str(), &[".py"])?;
        if std::str::from_utf8(&data).is_err() || data.iter().any(|b| *b == 0) {
            return Err(fail("invalid_script", "The script must be UTF-8 Python source without NUL bytes."));
        }
        let mut fields = vec![("label", label.to_string())];
        if export_glb { fields.push(("export_glb", "true".to_string())); }
        let result = self.submit(&format!("{}/runs", route), "run", key, Body::Form { fields, name, data, kind: "text/x-python" })?;
        if export_glb && field(&result, "export_glb").bool() != Some(true) {
            let used = field(&result, "idempotency_key").clone();
            let mut error = fail("build_export_unconfirmed",
                "The host did not confirm the GLB request. Preserve this job and poll it; do not submit another build. Use a matching host build for build-time GLB.");
            error.detail("job", result);
            error.detail("idempotency_key", used);
            return Err(error);
        }
        Ok(result)
    }

    fn opt_in(experimental: bool) -> Result<(), Error> {
        if experimental { Ok(()) } else { Err(fail("experimental_changes_required", "WIP: explicitly supply experimental_changes=true on every change call.")) }
    }

    pub fn stage(&self, project: &Json, script: &Json, label: &Json, cwd: &Json, key: &Json, experimental: bool, requirements_file: &Json) -> Answer {
        Client::opt_in(experimental)?;
        if !key.str().map(|k| retry_key_ok(k)).unwrap_or(false) {
            return Err(fail("invalid_idempotency_key", "Save and supply an Idempotency-Key before submitting a staged change."));
        }
        let route = self.project_route(project)?;
        let label = label.str().filter(|l| label_ok(l)).ok_or_else(|| fail("invalid_label", "Use a short run label starting with a letter and without trailing spaces."))?;
        let (name, data) = input(script.str().unwrap_or(""), SCRIPT_LIMIT, cwd.str(), &[".py"])?;
        if std::str::from_utf8(&data).is_err() || data.iter().any(|b| *b == 0) {
            return Err(fail("invalid_script", "Supply nonempty UTF-8 Python without NUL bytes."));
        }
        let mut fields = vec![("label", label.to_string()), ("experimental_changes", "true".to_string())];
        if let Some(file) = requirements_file.str() {
            let (_, raw) = input(file, SCRIPT_LIMIT, cwd.str(), &[])?;
            let wrong = || fail("invalid_requirements", "Requirements must be a finite JSON object no larger than 256 KiB.");
            let requirements = loads(&raw).filter(|v| v.is_obj() && python::finite(v)).ok_or_else(wrong)?;
            let encoded = requirements.dumps();
            if encoded.len() > SCRIPT_LIMIT { return Err(wrong()); }
            fields.push(("requirements", encoded));
        }
        let mut result = self.submit(&format!("{}/changes/runs", route), "staged_run", key, Body::Form { fields, name, data, kind: "text/x-python" })?;
        let action = format!("agentcad cloud job {} {} --wait --experimental-changes", project.str().unwrap_or(""), field(&result, "id").str().unwrap_or(""));
        result.set("next_actions", json::arr(vec![action]));
        Ok(result)
    }

    pub fn change(&self, project: &Json, revision: &Json, experimental: bool) -> Answer {
        Client::opt_in(experimental)?;
        let wanted = revision.str().filter(|r| revision_id(r)).ok_or_else(|| fail("invalid_revision", "Use the returned retained revision ID."))?;
        let result = self.get(&format!("{}/changes/{}?experimental_changes=true", self.project_route(project)?, wanted))?;
        if !(is(&result, "revision_id", wanted) && field(&result, "project_id") == project && is(&result, "promotion_mode", "staged")
            && field(&result, "current_advanced").bool() == Some(false)) {
            return Err(fail("invalid_response", "The API returned a mismatched staged revision."));
        }
        Ok(result)
    }

    pub fn change_download(&self, project: &Json, revision: &Json, destination: &Json, kind: &str, cwd: &Json, overwrite: bool, experimental: bool) -> Answer {
        Client::opt_in(experimental)?;
        if kind != "step" && kind != "source" { return Err(fail("invalid_artifact", "Choose diagnostic step or saved source, with boolean overwrite.")); }
        let base = self.project_route(project)?;
        let wanted = revision.str().filter(|r| revision_id(r)).ok_or_else(|| fail("invalid_revision", "Use the returned retained revision ID."))?;
        let route = format!("{}/changes/{}", base, wanted);
        let info = self.get(&format!("{}/artifact-info/{}?experimental_changes=true", route, kind)).and_then(|artifact| {
            if !(field(&artifact, "project_id") == project && is(&artifact, "revision_id", wanted) && is(&artifact, "kind", kind)) {
                return Err(fail("invalid_artifact", "The API returned mismatched artifact metadata."));
            }
            let experimental = field(&artifact, "experimental_changes").clone();
            Ok((artifact, experimental))
        });
        let (artifact, experimental) = match info {
            Ok(x) => x,
            Err(error) => {
                if error.http_status() != Some(404) { return Err(error); }
                // Hosts of the first staged API have no artifact-only read.
                let change = self.change(project, revision, true)?;
                let artifact = field(field(&change, "artifacts"), if kind == "step" { "geometry" } else { "source" }).clone();
                (artifact, field(&change, "experimental_changes").clone())
            }
        };
        if field(&artifact, "available").bool() != Some(true) {
            return Err(fail("artifact_unavailable", "This candidate has no available artifact of that kind; accepted geometry is never substituted."));
        }
        let limit = if kind == "step" { STEP_LIMIT } else { SCRIPT_LIMIT };
        let digest = field(&artifact, "sha256").str().filter(|d| is_hex(d, 64));
        let size = field(&artifact, "size_bytes").int().filter(|s| *s > 0 && *s <= limit as i64);
        let (digest, size) = match (digest, size) {
            (Some(d), Some(s)) => (d.to_string(), s as usize),
            _ => return Err(fail("invalid_artifact", "The API returned an invalid retained artifact binding.")),
        };
        let suffix = if kind == "step" { "geometry/output.step" } else { "source.py" };
        let route = format!("{}/artifacts/{}?experimental_changes=true", route, suffix);
        let mut result = self.fetch_artifact(&route, project, destination, kind, cwd, overwrite, limit, Some((digest, size)))?;
        result.set("revision_id", revision.clone());
        result.set("diagnostic", true.into());
        result.set("experimental_changes", experimental);
        Ok(result)
    }

    pub fn import_step(&self, project: &Json, file: &Json, cwd: &Json, key: &Json) -> Answer {
        let route = self.project_route(project)?;
        let (name, data) = input(file.str().unwrap_or(""), IMPORT_LIMIT, cwd.str(), &[".step", ".stp"])?;
        self.submit(&format!("{}/imports", route), "import", key, Body::Form { fields: Vec::new(), name, data, kind: "model/step" })
    }

    pub fn measure(&self, project: &Json, version: &Json) -> Answer {
        let route = self.version_route(project, version)?;
        self.get(&format!("{}/measure", route))
    }

    pub fn export(&self, project: &Json, version: &Json, formats: &Json, key: &Json) -> Answer {
        let route = self.version_route(project, version)?;
        let mut names: Vec<String> = Vec::new();
        let mut good = matches!(formats, Json::Arr(_)) && formats.items().len() >= 1 && formats.items().len() <= 3;
        for item in formats.items() {
            match item.str() {
                Some(f) if (f == "stl" || f == "obj" || f == "glb") && !names.iter().any(|n| n.as_str() == f) => names.push(f.to_string()),
                _ => good = false,
            }
        }
        if !good { return Err(fail("invalid_formats", "Choose each format once from stl, obj, glb; supply a nonempty list.")); }
        names.sort();
        self.submit(&format!("{}/exports", route), "export", key, Body::Json(json::obj(vec![("formats", json::arr(names))])))
    }

    pub fn inspect(&self, project: &Json, version: &Json, ids: bool, summary: bool, limit: &Json, validate_only: bool, key: &Json) -> Answer {
        let route = self.version_route(project, version)?;
        let good = limit.int().map(|v| v >= 1 && v <= 1000).unwrap_or(false) && !(validate_only && (ids || summary));
        if !good { return Err(fail("invalid_options", "Use boolean inspection options and limit 1 to 1000; validate_only cannot be combined with ids or summary.")); }
        let body = json::obj(vec![("ids", ids.into()), ("summary", summary.into()), ("limit", limit.clone()), ("validate_only", validate_only.into())]);
        self.submit(&format!("{}/inspect", route), "inspect", key, Body::Json(body))
    }

    pub fn check_spec(&self, project: &Json, version: &Json, spec_file: &Json, cwd: &Json, key: &Json) -> Answer {
        let route = self.version_route(project, version)?;
        let (_, data) = input(spec_file.str().unwrap_or(""), SCRIPT_LIMIT, cwd.str(), &[])?;
        let spec = loads(&data).filter(|v| v.is_obj() && python::finite(v)).ok_or_else(|| fail("invalid_spec", "The selected spec must be a finite JSON object."))?;
        self.submit(&format!("{}/check-spec", route), "check_spec", key, Body::Json(spec))
    }

    pub fn render(&self, project: &Json, version: &Json, key: &Json) -> Answer {
        let route = self.version_route(project, version)?;
        self.submit(&format!("{}/render", route), "render", key, Body::Json(Json::Obj(Vec::new())))
    }

    pub fn diff(&self, project: &Json, from: &Json, to: &Json, key: &Json) -> Answer {
        let route = self.project_route(project)?;
        let body = json::obj(vec![("from_version", Json::Int(version_number(from)?)), ("to_version", Json::Int(version_number(to)?))]);
        self.submit(&format!("{}/diff", route), "diff", key, Body::Json(body))
    }

    pub fn job(&self, project: &Json, job: &Json, wait_seconds: &Json, experimental: bool) -> Answer {
        let base = self.project_route(project)?;
        let route = format!("{}/jobs/{}", base, id(job, "job")?);
        let wait = wait_seconds.int().filter(|v| *v >= 0 && *v <= 60).ok_or_else(|| fail("invalid_wait",
            "wait_seconds must be an integer from 0 to 60. Poll the same job again if it is still running."))?;
        let flag = if experimental { "?experimental_changes=true" } else { "" };
        let started = std::time::Instant::now();
        let left = |started: &std::time::Instant| wait as f64 - started.elapsed().as_secs_f64();
        let pending = |result: &Json| matches!(field(result, "status").str(), Some("queued") | Some("running"));
        let mut result = Json::Null;
        loop {
            let timeout = if wait > 0 { left(&started).max(0.1).min(30.0) } else { 30.0 };
            match self.request_with("GET", &format!("{}{}", route, flag), Vec::new(), Body::Nothing, timeout) {
                Ok(next) => result = next,
                Err(error) => {
                    // A last bounded read can outlast the window. Keep a pending answer that was really given.
                    if pending(&result) && wait > 0 && left(&started) <= 0.0 && error.reason.as_str() == "request_failed" && error.http_status().is_none() { break; }
                    return Err(error);
                }
            }
            if matches!(field(&result, "status").str(), Some("succeeded") | Some("failed")) || left(&started) <= 0.0 { break; }
            std::thread::sleep(std::time::Duration::from_millis((left(&started).max(0.0).min(2.0) * 1000.0) as u64));
            if left(&started) <= 0.0 { break; }
        }
        let with_job = |mut error: Error, result: &Json| { error.detail("job", result.clone()); error };
        if is(&result, "kind", "staged_run") && field(&result, "revision_id").truthy() {
            let revision = field(&result, "revision_id").clone();
            let change = self.change(project, &revision, experimental).map_err(|e| with_job(e, &result))?;
            result.set("change", change);
        }
        if is(&result, "status", "succeeded") {
            if field(&result, "result_url").truthy() {
                let value = self.get(&format!("{}/result", route)).map_err(|e| with_job(e, &result))?;
                result.set("result", value);
            } else if field(&result, "measure_url").truthy() {
                let version = field(&result, "version").clone();
                let value = self.measure(project, &version).map_err(|e| with_job(e, &result))?;
                result.set("measurement", value);
            }
        } else if pending(&result) {
            let action = format!("agentcad cloud job {} {} --wait{}", project.str().unwrap_or(""), job.str().unwrap_or(""),
                if experimental { " --experimental-changes" } else { "" });
            result.set("next_actions", json::arr(vec![action]));
            result.set("more_at", "agentcad docs cloud".into());
        }
        Ok(result)
    }

    pub fn download(&self, project: &Json, destination: &Json, job: &Json, kind: &str, version: &Json, path: &Json, cwd: &Json, overwrite: bool) -> Answer {
        let mut route = self.project_route(project)?;
        let mesh = matches!(kind, "stl" | "obj" | "glb");
        if !(mesh || matches!(kind, "step" | "render" | "report")) {
            return Err(fail("invalid_artifact", "Choose artifact kind step, render, report, stl, obj, or glb."));
        }
        let mut version = version.clone();
        let mut path = path.clone();
        if !job.is_null() {
            if !version.is_null() || !path.is_null() { return Err(fail("invalid_artifact", "Choose a job or a version/path reference, not both.")); }
            let job = id(job, "job")?;
            if kind == "step" {
                let record = self.get(&format!("{}/jobs/{}", route, job))?;
                let artifact = field(&record, "artifact");
                if !(is(&record, "status", "succeeded") && field(artifact, "project") == project) {
                    return Err(fail("artifact_unavailable", "This job has no completed STEP download."));
                }
                version = field(artifact, "version").clone();
                path = field(artifact, "path").clone();
            } else {
                let name = if mesh { format!("output.{}", kind) } else if kind == "render" { "iso.png".to_string() } else { "result.json".to_string() };
                route = format!("{}/jobs/{}/artifacts/{}", route, job, name);
            }
        } else if version.is_null() || path.is_null() || kind != "step" {
            return Err(fail("invalid_artifact", "STEP needs a version/path reference or job ID; render/report/mesh needs a job ID."));
        }
        if kind == "step" {
            let number = version_number(&version)?;
            let text = path.str().filter(|p| p.chars().count() <= 256 && !p.contains('\\') && !p.starts_with('/')
                && !p.split('/').any(|part| part == "." || part == "..") && pathlib(p).as_str() == *p && p.ends_with("/output.step"));
            let text = text.ok_or_else(|| fail("invalid_artifact", "Use the returned version-relative output.step path."))?;
            route = format!("{}/versions/{}/artifacts/{}", route, number, url::quote(text, "/"));
        }
        let limit = if kind == "step" { STEP_LIMIT } else if mesh { MESH_LIMIT } else { JSON_LIMIT };
        self.fetch_artifact(&route, project, destination, kind, cwd, overwrite, limit, None)
    }

    fn fetch_artifact(&self, route: &str, project: &Json, destination: &Json, kind: &str, cwd: &Json, overwrite: bool, limit: usize,
            expected: Option<(String, usize)>) -> Answer {
        let target = local_path(destination.str().unwrap_or(""), cwd.str())?;
        let folder = match target.rsplit_once('/') { Some((f, _)) => if f.is_empty() { "/".to_string() } else { f.to_string() }, None => ".".to_string() };
        let found = std::fs::symlink_metadata(&target);
        if !std::path::Path::new(&folder).is_dir() || found.as_ref().map(|m| m.file_type().is_symlink() || m.is_dir()).unwrap_or(false) {
            return Err(fail("invalid_destination", "Choose a file in an existing directory; symlinks and directories are not download destinations."));
        }
        let taken = || fail("destination_exists", "The destination exists. Choose a new filename or explicitly set overwrite.");
        if std::path::Path::new(&target).exists() && !overwrite { return Err(taken()); }
        let interrupted = || fail("download_failed", "The download was interrupted. No partial destination was published; retry this download.");
        let unwritten = || fail("download_failed", "The destination could not be written. Check its directory and permissions.");
        let mut response = self.send("GET", route, Vec::new(), Body::Nothing, 30.0).map_err(|_| interrupted())?;
        if response.status >= 300 {
            let raw = match response.body(JSON_LIMIT).map_err(|_| interrupted())? {
                Some(r) => r,
                None => return Err(fail("response_too_large", "API error exceeds the client limit.")),
            };
            self.response_error(response.status, &raw)?;
        }
        let encoded = response.header("content-encoding").map(|v| !v.is_empty()).unwrap_or(false);
        let declared = match response.header("content-length") {
            Some(text) if !encoded => Some(text.trim().parse::<i64>().map_err(|_| fail("invalid_response", "The API returned an invalid artifact length."))?),
            _ => None,
        };
        if let Some(n) = declared {
            if n < 0 || n as u64 > limit as u64 { return Err(fail("artifact_too_large", "Artifact exceeds the client download limit.")); }
        }
        let mut name = terminated(&format!("{}/.agentcad-download-XXXXXXXX", folder));
        let file = unsafe { ac_temporary(name.as_mut_ptr()) };
        if file < 0 { return Err(unwritten()); }
        name.pop();
        let temporary = Temporary { path: String::from_utf8_lossy(&name).to_string(), file };
        let mut digest = Sha::new();
        let mut size = 0usize;
        let mut part = vec![0u8; 65536];
        loop {
            let got = response.read(&mut part).map_err(|_| interrupted())?;
            if got == 0 { break; }
            size += got;
            if size > limit { return Err(fail("artifact_too_large", "Artifact exceeds the client download limit.")); }
            digest.add(&part[..got]);
            if unsafe { ac_write(temporary.file, part.as_ptr(), got) } != 0 { return Err(unwritten()); }
        }
        if size == 0 { return Err(fail("invalid_response", "The API returned an empty artifact.")); }
        if declared.map(|n| n as usize != size).unwrap_or(false) {
            return Err(fail("invalid_response", "The artifact ended before its declared length. No partial destination was published."));
        }
        let sha = digest.hex();
        if let Some((wanted_hash, wanted_size)) = expected {
            if size != wanted_size || sha != wanted_hash {
                return Err(fail("artifact_mismatch", "Retained artifact bytes do not match the saved size/hash. No destination was published."));
            }
        }
        if overwrite {
            std::fs::rename(&temporary.path, &target).map_err(|_| unwritten())?;
        } else {
            let from = terminated(&temporary.path);
            let to = terminated(&target);
            let failed = unsafe { ac_link(from.as_ptr(), to.as_ptr()) };
            if failed == 17 { return Err(taken()); }
            if failed != 0 { return Err(unwritten()); }
        }
        Ok(json::obj(vec![("command", "cloud".into()), ("status", "success".into()), ("project", project.clone()), ("kind", kind.into()),
            ("destination", absolute(&target).into()), ("bytes", size.into()), ("sha256", sha.into())]))
    }

    /// `getattr(client, operation)(**kwargs)`. An argument that isn't given is null, which every method reads as
    /// its Python default.
    fn call(&self, operation: &str, args: &Json) -> Answer {
        let get = |k: &str| field(args, k);
        let flag = |k: &str| get(k).bool().unwrap_or(false);
        let or = |k: &str, default: Json| match args.get(k) { Some(v) => v.clone(), None => default };
        let project = get("project");
        let kind = get("kind").str().unwrap_or("step").to_string();
        match operation {
            "billing_prices" => self.billing_prices(),
            "billing_top_up" => self.billing_top_up(get("amount_usd"), get("idempotency_key"), get("accepted_credit_terms_version"), flag("test_mode")),
            "billing_top_up_status" => self.billing_top_up_status(get("top_up_id"), flag("test_mode")),
            "billing" => self.billing(),
            "billing_statement" => self.billing_statement(&or("limit", Json::Int(50)), get("before")),
            "create_project" => self.create_project(get("name"), &or("runtime", Json::from("build123d"))),
            "projects" => self.projects(),
            "project" => self.project(project),
            "run" => self.run(project, get("script"), get("label"), get("cwd"), get("idempotency_key"), flag("export_glb")),
            "import_step" => self.import_step(project, get("file"), get("cwd"), get("idempotency_key")),
            "measure" => self.measure(project, get("version")),
            "inspect" => self.inspect(project, get("version"), flag("ids"), flag("summary"), &or("limit", Json::Int(100)), flag("validate_only"), get("idempotency_key")),
            "check_spec" => self.check_spec(project, get("version"), get("spec_file"), get("cwd"), get("idempotency_key")),
            "render" => self.render(project, get("version"), get("idempotency_key")),
            "diff" => self.diff(project, get("from_version"), get("to_version"), get("idempotency_key")),
            "export" => self.export(project, get("version"), get("formats"), get("idempotency_key")),
            "job" => self.job(project, get("job"), &or("wait_seconds", Json::Int(0)), flag("experimental_changes")),
            "download" => self.download(project, get("destination"), get("job"), &kind, get("version"), get("path"), get("cwd"), flag("overwrite")),
            "activity" => self.activity(&or("limit", Json::Int(25)), get("cursor")),
            "stage" => self.stage(project, get("script"), get("label"), get("cwd"), get("idempotency_key"), flag("experimental_changes"), get("requirements_file")),
            "change" => self.change(project, get("revision"), flag("experimental_changes")),
            "change_download" => self.change_download(project, get("revision"), get("destination"), &kind, get("cwd"), flag("overwrite"), flag("experimental_changes")),
            "retention" => self.retention(),
            "retention_preview" => self.retention_preview(get("delete_after_seconds")),
            "retention_set" => self.retention_set(get("delete_after_seconds"), get("expected_revision"), get("confirmation")),
            _ => Err(fail("invalid_operation", "Unknown cloud operation.")),
        }
    }
}

struct Temporary { path: String, file: i32 }
impl Drop for Temporary {
    fn drop(&mut self) {
        unsafe { ac_close(self.file) };
        let _ = std::fs::remove_file(&self.path);
    }
}

fn personal_key(text: &str) -> bool {
    let rest = match text.strip_prefix("acad_sk_") { Some(r) => r, None => return false };
    let (key, secret) = match rest.split_once('.') { Some(x) => x, None => return false };
    is_hex(key, 24) && made_of(secret, "_-", 43, 43)
}

/// `cloud_call`: one path for the CLI and the MCP server. `args` holds the method's arguments by name.
pub fn cloud_call(operation: &str, mode: &str, args: &Json) -> Json {
    let client = match Client::from_env(mode) { Ok(c) => c, Err(e) => return e.payload(operation) };
    match client.call(operation, args) {
        Ok(mut result) => {
            if result.get("command").is_none() { result.set("command", "cloud".into()); }
            if result.get("status").is_none() { result.set("status", "success".into()); }
            result.set("mode", "cloud".into());
            result.set("operation", operation.into());
            client.redact(&result)
        }
        Err(e) => e.payload(operation),
    }
}
