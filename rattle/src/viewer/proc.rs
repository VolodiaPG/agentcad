//! Other programs: the detached service, the browser and the Python package.
use std::path::Path;

unsafe extern "C" {
    fn av_spawn_detached(words: *const u8, count: usize, folder: *const u8, log: *const u8) -> i32;
    fn av_running(pid: i32) -> i32;
    fn av_terminate(pid: i32);
    fn av_capture(words: *const u8, count: usize, input: *const u8, input_size: usize, out: *mut *mut u8, out_size: *mut usize) -> i32;
    fn av_free(data: *mut u8);
    fn av_base64(data: *const u8, size: usize, out: *mut u8);
    fn av_unbase64(text: *const u8, size: usize, out: *mut u8) -> i64;
    fn av_sha256(data: *const u8, size: usize, digest: *mut u8);
}

fn packed(words: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for w in words { out.extend_from_slice(w.as_bytes()); out.push(0); }
    out
}

pub struct Child { pid: i32 }
impl Child {
    pub fn running(&self) -> bool { unsafe { av_running(self.pid) != 0 } }
    pub fn terminate(&self) { unsafe { av_terminate(self.pid) } }
}

pub fn spawn_detached(words: &[String], folder: &Path, log: &Path) -> Result<Child, i32> {
    let data = packed(words);
    let folder = packed(&[base::paths::text(folder)]);
    let log = packed(&[base::paths::text(log)]);
    let pid = unsafe { av_spawn_detached(data.as_ptr(), words.len(), folder.as_ptr(), log.as_ptr()) };
    if pid < 0 { Err(-pid) } else { Ok(Child { pid }) }
}

/// Runs a program and returns its exit status and standard output.
pub fn capture(words: &[String], input: &[u8]) -> Result<(i32, Vec<u8>), i32> {
    let data = packed(words);
    let mut out: *mut u8 = std::ptr::null_mut();
    let mut size = 0usize;
    let status = unsafe { av_capture(data.as_ptr(), words.len(), input.as_ptr(), input.len(), &mut out, &mut size) };
    if status < 0 { return Err(-status); }
    let answer = if out.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(out as *const u8, size).to_vec() } };
    if !out.is_null() { unsafe { av_free(out) }; }
    Ok((status, answer))
}

/// `base64.b64decode(text, validate=True)`.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![0u8; text.len() / 4 * 3];
    let size = unsafe { av_unbase64(text.as_ptr(), text.len(), out.as_mut_ptr()) };
    if size < 0 { return None; }
    out.truncate(size as usize);
    Some(out)
}

/// The words that run `code` with the Python package.
pub fn python(code: &str) -> Vec<String> {
    let mut words = match base::python::interpreter() { Some(p) => vec![p], None => vec!["/usr/bin/env".to_string(), "python3".to_string()] };
    words.extend(base::python::arguments(code));
    words
}

/// `webbrowser.open`: the BROWSER commands first, then the desktop's opener. True if one took the address.
pub fn open_browser(url: &str) -> bool {
    let mut commands: Vec<Vec<String>> = Vec::new();
    if let Ok(list) = std::env::var("BROWSER") {
        for entry in list.split(':') {
            let mut words: Vec<String> = entry.split_whitespace().map(|w| w.trim_matches(|c| c == '"' || c == '\'').to_string()).collect();
            if words.is_empty() { continue; }
            if words.iter().any(|w| w.contains("%s")) { for w in words.iter_mut() { *w = w.replace("%s", url); } }
            else { words.push(url.to_string()); }
            commands.push(words);
        }
    }
    commands.push(vec!["/usr/bin/open".to_string(), url.to_string()]);
    for words in commands {
        // The browser's own output must not end up in the command's JSON.
        if let Ok((0, _)) = capture(&words, b"") { return true; }
    }
    false
}

/// `hashlib.sha256(data).hexdigest()`.
pub fn sha256(data: &[u8]) -> String {
    let mut digest = [0u8; 32];
    unsafe { av_sha256(data.as_ptr(), data.len(), digest.as_mut_ptr()) };
    let mut out = String::new();
    for b in digest { out.push_str(&format!("{:02x}", b)); }
    out
}

/// `base64.b64encode(data)`.
pub fn base64(data: &[u8]) -> String {
    let mut out = vec![0u8; (data.len() + 2) / 3 * 4];
    unsafe { av_base64(data.as_ptr(), data.len(), out.as_mut_ptr()) };
    String::from_utf8(out).unwrap_or_default()
}
