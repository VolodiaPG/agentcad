//! account.py: the private state file and the browser approval of this installation.
//!
//! No credential or pending secret is ever put in a URL, a message or the printed result.
use crate::http::{self, Request, terminated};
use crate::python::{env_set, field, is_hex, made_of};
use crate::url;
use base::json::{self, Json};
use base::paths;

pub const DEFAULT_SITE: &str = "https://agentcad.dev";

unsafe extern "C" {
    fn ac_private_read(path: *const u8, out: *mut u8, room: usize) -> i64;
    fn ac_account_lock(path: *const u8) -> i32;
    fn ac_close(file: i32);
    fn ac_mkdir_private(path: *const u8) -> i32;
    fn ac_temporary(path: *mut u8) -> i32;
    fn ac_write(file: i32, data: *const u8, size: usize) -> i32;
    fn ac_sync(file: i32) -> i32;
    fn ac_hostname(out: *mut u8, room: usize) -> i32;
}

#[derive(Debug, Clone)]
pub struct Error {
    pub reason: String,
    pub message: String,
    pub credential_rejected: bool,
}

pub fn error(reason: &str, message: &str) -> Error {
    Error { reason: reason.to_string(), message: message.to_string(), credential_rejected: false }
}

fn unavailable() -> Error { error("state_unavailable", "Account state is unavailable. Check your private state file and retry.") }

/// `credential` matches `CREDENTIAL` of account.py.
pub fn is_credential(text: &str) -> bool {
    let rest = match text.strip_prefix("acli_") { Some(r) => r, None => return false };
    let (id, secret) = match rest.split_once('.') { Some(x) => x, None => return false };
    is_uuid4(id) && secret.len() == 43 && made_of(secret, "_-", 43, 43)
}

fn is_uuid4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5 && is_hex(parts[0], 8) && is_hex(parts[1], 4) && is_hex(parts[2], 4) && parts[2].starts_with('4')
        && is_hex(parts[3], 4) && parts[3].starts_with(|c: char| "89ab".contains(c)) && is_hex(parts[4], 12)
}

pub fn origin(value: &Json) -> Result<String, Error> {
    if let Some(text) = value.str() {
        if let Some(parsed) = url::split(text) {
            let local = matches!(parsed.hostname.as_ref().map(|h| h.as_str()), Some("localhost") | Some("127.0.0.1") | Some("::1"));
            if parsed.hostname.is_some() && parsed.port != Some(0) && !parsed.username_set && !parsed.password_set
                && (parsed.path.is_empty() || parsed.path.as_str() == "/") && parsed.query.is_empty() && parsed.fragment.is_empty()
                && url::plain(text) && url::simple_netloc(&parsed.netloc)
                && (parsed.scheme.as_str() == "https" || (local && parsed.scheme.as_str() == "http")) {
                return Ok(text.trim_end_matches('/').to_string());
            }
        }
    }
    Err(error("invalid_origin", "Use an HTTPS origin; HTTP is allowed only for loopback development."))
}

/// `Path(text)`: no doubled or trailing slashes and no `.` parts.
pub fn pathlib(text: &str) -> String {
    let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let joined = parts.join("/");
    if text.starts_with('/') { format!("/{}", joined) } else if joined.is_empty() { ".".to_string() } else { joined }
}

/// `Path(text).expanduser()` for `~`; another user's home is left as written.
pub fn expand(text: &str) -> String {
    let path = pathlib(text);
    let home = env_set("HOME").unwrap_or_else(|| "/".to_string());
    if path.as_str() == "~" { return pathlib(&home); }
    match path.strip_prefix("~/") { Some(rest) => pathlib(&format!("{}/{}", home, rest)), None => path }
}

pub fn absolute(path: &str) -> String {
    if path.starts_with('/') { return path.to_string(); }
    let here = paths::text(&paths::cwd());
    if path == "." { here } else { pathlib(&format!("{}/{}", here, path)) }
}

pub struct State { pub path: String }

pub struct Lock { file: i32 }
impl Drop for Lock { fn drop(&mut self) { unsafe { ac_close(self.file) } } }

fn parent(path: &str) -> String {
    match path.rsplit_once('/') { Some((head, _)) => if head.is_empty() { "/".to_string() } else { head.to_string() }, None => ".".to_string() }
}

/// `path.mkdir(parents=True, mode=0o700, exist_ok=True)`: only the last folder is private, as in Python.
fn make_folder(path: &str) -> Result<(), Error> {
    if std::path::Path::new(path).is_dir() { return Ok(()); }
    let above = parent(path);
    if above.as_str() != path && !std::path::Path::new(&above).exists() {
        std::fs::create_dir_all(&above).map_err(|_| unavailable())?;
    }
    let name = terminated(path);
    let failed = unsafe { ac_mkdir_private(name.as_ptr()) };
    if failed != 0 && !std::path::Path::new(path).is_dir() { return Err(unavailable()); }
    Ok(())
}

impl State {
    pub fn new() -> State {
        let chosen = env_set("AGENTCAD_ACCOUNT_STATE").unwrap_or_else(|| {
            let home = env_set("HOME").unwrap_or_else(|| "/".to_string());
            format!("{}/.config/agentcad/account.json", home)
        });
        State { path: absolute(&expand(&chosen)) }
    }

    pub fn load(&self) -> Result<Json, Error> {
        let not_private = || error("unsafe_state", "Account state must be owned by you and readable only by you (chmod 600).");
        let unreadable = || error("invalid_state", "Account state could not be read. Preserve it for recovery or choose a new AGENTCAD_ACCOUNT_STATE path.");
        let name = terminated(&self.path);
        let mut data = vec![0u8; 16384];
        let size = unsafe { ac_private_read(name.as_ptr(), data.as_mut_ptr(), data.len()) };
        if size == -1 { return Ok(Json::Obj(Vec::new())); }
        if size == -2 { return Err(error("unsafe_state", "Account state must be a private regular file, not a symlink.")); }
        if size == -3 { return Err(not_private()); }
        if size < 0 { return Err(unavailable()); }
        data.truncate(size as usize);
        let text = String::from_utf8(data).map_err(|_| unreadable())?;
        let value = json::parse(&text).map_err(|_| unreadable())?;
        if value.is_obj() { Ok(value) } else { Err(unreadable()) }
    }

    pub fn lock(&self) -> Result<Lock, Error> {
        make_folder(&parent(&self.path))?;
        let name = terminated(&format!("{}.lock", self.path));
        let file = unsafe { ac_account_lock(name.as_ptr()) };
        if file == -2 { return Err(error("unsafe_state", "Account lock must be a private file owned by you.")); }
        if file == -3 { return Err(error("account_busy", "Another account command is using this profile. Let it finish and retry.")); }
        if file < 0 { return Err(error("unsafe_state", "Could not open the private account lock. Check your state path.")); }
        Ok(Lock { file })
    }

    pub fn save(&self, value: &Json) -> Result<(), Error> {
        // Never replace an unsafe existing destination.
        self.load()?;
        make_folder(&parent(&self.path))?;
        let failed = || error("state_write_failed", "Could not save private account state. Keep the existing profile and retry.");
        let mut name = terminated(&format!("{}/.account-XXXXXXXX", parent(&self.path)));
        let file = unsafe { ac_temporary(name.as_mut_ptr()) };
        if file < 0 { return Err(failed()); }
        name.pop();
        let temporary = String::from_utf8_lossy(&name).to_string();
        let data = value.dumps().into_bytes();
        let written = unsafe { ac_write(file, data.as_ptr(), data.len()) == 0 && ac_sync(file) == 0 };
        unsafe { ac_close(file) };
        let replaced = written && std::fs::rename(&temporary, &self.path).is_ok();
        if !replaced {
            let _ = std::fs::remove_file(&temporary);
            return Err(failed());
        }
        Ok(())
    }
}

fn token() -> String {
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let data = http::random(32);
    let mut out = String::new();
    let mut bits: u32 = 0;
    let mut count = 0;
    for b in data {
        bits = (bits << 8) | b as u32;
        count += 8;
        while count >= 6 {
            count -= 6;
            out.push(letters[((bits >> count) & 63) as usize] as char);
        }
        bits &= (1 << count) - 1;
    }
    if count > 0 { out.push(letters[((bits << (6 - count)) & 63) as usize] as char); }
    out
}

fn host_name() -> String {
    let mut data = vec![0u8; 256];
    if unsafe { ac_hostname(data.as_mut_ptr(), 255) } != 0 { return String::new(); }
    let end = data.iter().position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&data[..end]).to_string()
}

fn output(connection: &str, fields: Vec<(&str, Json)>) -> Json {
    let action = if connection == "connected" { "agentcad cloud projects list" }
        else if connection == "not_connected" { "agentcad account connect" }
        else { "agentcad account status" };
    let mut result = json::obj(vec![("command", "account".into()), ("status", "success".into()), ("connection", connection.into())]);
    for (k, v) in fields { result.set(k, v); }
    result.set("next_actions", json::arr(vec![action]));
    result.set("more_at", "agentcad docs account".into());
    result
}

pub struct Client {
    state: State,
    saved: Json,
    site: String,
    _lock: Lock,
}

fn same_service(saved: &Json, site: &str) -> Result<(), Error> {
    if field(saved, "site").truthy() && field(saved, "site").str() != Some(site) {
        return Err(error("profile_origin_mismatch", "This profile belongs to another account service. Use a separate AGENTCAD_ACCOUNT_STATE path."));
    }
    Ok(())
}

fn workspace(result: &Json) -> Option<String> {
    let text = field(result, "workspace_id").str()?;
    let rest = text.strip_prefix("wsp_")?;
    if is_hex(rest, 24) { Some(text.to_string()) } else { None }
}

impl Client {
    pub fn open() -> Result<Client, Error> {
        let state = State::new();
        let saved = state.load()?;
        let chosen = match env_set("AGENTCAD_ACCOUNT_URL") {
            Some(v) => Json::from(v),
            None => if field(&saved, "site").truthy() { field(&saved, "site").clone() } else { Json::from(DEFAULT_SITE) },
        };
        let site = origin(&chosen)?;
        same_service(&saved, &site)?;
        let lock = state.lock()?;
        let saved = state.load()?;
        let client = Client { state, saved, site, _lock: lock };
        client.validate()?;
        same_service(&client.saved, &client.site)?;
        Ok(client)
    }

    fn validate(&self) -> Result<(), Error> {
        let pending = field(&self.saved, "pending");
        if pending.is_null() { return Ok(()); }
        let text = |k: &str| field(pending, k).str().unwrap_or("").to_string();
        let secret = text("secret");
        let name = text("name").chars().count();
        if pending.is_obj() && is_uuid4(&text("id")) && is_uuid4(&text("installation_id"))
            && made_of(&secret, "_-", 43, 43) && name >= 1 && name <= 80 {
            return Ok(());
        }
        Err(error("invalid_state", "The pending account state is invalid. Preserve it for recovery or choose a new profile."))
    }

    fn request(&self, method: &'static str, path: &str, credential: Option<&str>, body: Option<Json>) -> Result<Json, Error> {
        let lost = || error("request_failed", "The response was not received. Your saved account state is preserved; retry the same command.");
        let invalid = || error("invalid_response", "The account service returned an invalid response. Retry without deleting your saved state.");
        let mut headers = vec![("User-Agent".to_string(), crate::client::agent())];
        if let Some(c) = credential {
            // httpx can't encode a header outside ASCII.
            if !c.is_ascii() { return Err(invalid()); }
            if c.chars().any(|x| x.is_ascii_control()) { return Err(lost()); }
            headers.push(("Authorization".to_string(), format!("Bearer {}", c)));
        }
        if body.is_some() { headers.push(("Content-Type".to_string(), "application/json".to_string())); }
        let request = Request {
            method, url: format!("{}{}", self.site, path), headers, timeout: 15.0,
            body: body.map(|b| crate::python::body_json(&b).into_bytes()),
        };
        let mut response = http::send(&request).map_err(|_| lost())?;
        let raw = match response.body(16384).map_err(|_| lost())? {
            Some(r) => r,
            None => return Err(error("invalid_response", "The account service returned an oversized response.")),
        };
        let kind = response.header("content-type").unwrap_or_default();
        let is_json = kind.split(';').next().unwrap_or("").trim().to_lowercase().as_str() == "application/json";
        let result = if is_json { crate::client::loads(&raw).unwrap_or(Json::Null) } else { Json::Null };
        let reason = field(&result, "reason").str();
        let status = response.status;
        let credential_rejected = credential.is_some() && status == 401 && reason == Some("invalid_credentials");
        let request_unavailable = credential.is_none()
            && ((status == 404 && reason == Some("installation_unavailable")) || (status == 410 && reason == Some("request_expired")));
        if credential_rejected || request_unavailable {
            let message = if credential.is_some() {
                "This CLI installation is revoked, disabled, or unavailable. Clear its local state with agentcad account disconnect --forget, then connect again."
            } else {
                "This approval request is expired, canceled, or unavailable. Clear pending state with agentcad account disconnect --forget, then connect again."
            };
            return Err(Error { reason: "not_connected".to_string(), message: message.to_string(), credential_rejected });
        }
        if status == 429 { return Err(error("rate_limited", "Too many connection requests. Keep the existing request and try later.")); }
        if !(200..300).contains(&status) {
            return Err(error("account_unavailable", &format!("The account service returned HTTP {}. Your saved account state is preserved; retry later.", status)));
        }
        if !result.is_obj() { return Err(invalid()); }
        Ok(result)
    }

    fn approval_url(&self, id: &str) -> String { format!("{}/account/connect?cli_request={}", self.site, id) }

    pub fn connect(&mut self, name: Option<&str>) -> Result<Json, Error> {
        if field(&self.saved, "credential").truthy() { return self.status(); }
        if let Some(n) = name {
            if n.trim().is_empty() || n.chars().count() > 80 || n.chars().any(|c| (c as u32) < 32 || (c as u32) == 127) {
                return Err(error("invalid_name", "Use a nonempty installation name of at most 80 characters without control characters."));
            }
        }
        if !field(&self.saved, "pending").truthy() {
            let chosen = match name {
                Some(n) => n.to_string(),
                None => {
                    let host: String = host_name().chars().take(80).collect();
                    if host.is_empty() { "AgentCAD CLI".to_string() } else { host }
                }
            };
            self.saved = json::obj(vec![("site", self.site.as_str().into()), ("pending", json::obj(vec![
                ("id", http::uuid4().into()), ("installation_id", http::uuid4().into()), ("secret", token().into()), ("name", chosen.into())]))]);
            // Save the proof before the request, so that a lost response can be recovered.
            self.state.save(&self.saved)?;
        }
        let pending = field(&self.saved, "pending").clone();
        let secret = field(&pending, "secret").str().unwrap_or("");
        let body = json::obj(vec![("id", field(&pending, "id").clone()), ("installation_id", field(&pending, "installation_id").clone()),
            ("name", field(&pending, "name").clone()), ("challenge", base::sha256::hex(secret.as_bytes()).into())]);
        self.request("POST", "/api/account/cli/requests", None, Some(body))?;
        Ok(output("approval_pending", vec![
            ("approval_url", self.approval_url(field(&pending, "id").str().unwrap_or("")).into()),
            ("message", "Open approval_url, sign up or sign in, then explicitly approve this CLI installation. Run account status afterward.".into()),
            ("credential_storage", "private_file".into())]))
    }

    pub fn status(&mut self) -> Result<Json, Error> {
        let credential = field(&self.saved, "credential").clone();
        let result;
        if credential.truthy() {
            let text = credential.str().unwrap_or("").to_string();
            if !is_credential(&text) { return Err(error("invalid_state", "The saved credential is invalid. Choose a new account state path or disconnect.")); }
            result = self.request("GET", "/api/account/cli/me", Some(&text), None)?;
        } else if field(&self.saved, "pending").truthy() {
            let pending = field(&self.saved, "pending").clone();
            let id = field(&pending, "id").str().unwrap_or("").to_string();
            let secret = field(&pending, "secret").str().unwrap_or("").to_string();
            let body = json::obj(vec![("id", id.as_str().into()), ("secret", secret.as_str().into())]);
            result = self.request("POST", "/api/account/cli/exchange", None, Some(body))?;
            if field(&result, "state").str() == Some("approval_pending") {
                return Ok(output("approval_pending", vec![("approval_url", self.approval_url(&id).into())]));
            }
            if field(&result, "state").str() != Some("connected") {
                return Err(error("invalid_response", "The account service did not confirm connection."));
            }
            if workspace(&result).is_none() {
                return Err(error("invalid_response", "The account service did not return a valid workspace. Your pending connection is preserved."));
            }
            let api_url = origin(field(&result, "api_url"))?;
            self.saved = json::obj(vec![("site", self.site.as_str().into()), ("api_url", api_url.into()),
                ("credential", format!("acli_{}.{}", id, secret).into())]);
            self.state.save(&self.saved)?;
        } else {
            return Ok(output("not_connected", vec![("message", "Run agentcad account connect to sign up or connect an existing account.".into())]));
        }
        match workspace(&result) {
            Some(id) if field(&result, "state").str() == Some("connected") =>
                Ok(output("connected", vec![("workspace_id", id.into()), ("credential_storage", "private_file".into())])),
            _ => Err(error("invalid_response", "The account service did not return a valid workspace.")),
        }
    }

    pub fn disconnect(&mut self, forget: bool) -> Result<Json, Error> {
        let mut credential = field(&self.saved, "credential").clone();
        if !credential.truthy() && field(&self.saved, "pending").truthy() {
            let pending = field(&self.saved, "pending");
            credential = format!("acli_{}.{}", field(pending, "id").str().unwrap_or(""), field(pending, "secret").str().unwrap_or("")).into();
        }
        let mut server_revoked = false;
        let mut already_invalid = false;
        if credential.truthy() && !forget {
            // Python crashes on a saved credential that isn't text.
            let text = match credential.str() {
                Some(t) => t.to_string(),
                None => return Err(error("invalid_state", "The saved credential is invalid. Choose a new account state path or disconnect.")),
            };
            match self.request("POST", "/api/account/cli/disconnect", Some(&text), Some(Json::Obj(Vec::new()))) {
                Ok(result) => {
                    if field(&result, "state").str() != Some("disconnected") {
                        return Err(error("invalid_response", "The service did not confirm disconnection. Your saved account state is preserved; retry later."));
                    }
                    server_revoked = true;
                }
                // Only an explicit rejection of the credential proves that it no longer grants access.
                Err(e) => { if !e.credential_rejected { return Err(e); } already_invalid = true; }
            }
        }
        self.state.save(&Json::Obj(Vec::new()))?;
        self.saved = Json::Obj(Vec::new());
        let message = if forget { "Local connection cleared." }
            else if already_invalid { "The installation is already unavailable; local connection cleared." }
            else { "Installation disconnected." };
        Ok(output("not_connected", vec![("message", message.into()), ("server_revoked", server_revoked.into())]))
    }
}
