//! One HTTP request through native/cloud_http.c. No redirect is followed, and a failure says nothing about the
//! request, so no header or address can reach a message.

#[repr(C)]
struct Handle { _private: u8 }
#[repr(C)]
struct Hash { _private: u8 }

unsafe extern "C" {
    fn ac_http_open(method: *const u8, url: *const u8, headers: *const u8, count: usize, body: *const u8, body_size: usize, has_body: i32, timeout_ms: i64) -> *mut Handle;
    fn ac_http_status(handle: *mut Handle) -> i32;
    fn ac_http_read(handle: *mut Handle, out: *mut u8, room: usize) -> i64;
    fn ac_http_headers(handle: *mut Handle, out: *mut u8, room: usize) -> usize;
    fn ac_http_close(handle: *mut Handle);
    fn ac_random(out: *mut u8, size: usize);
    fn ac_sha_new() -> *mut Hash;
    fn ac_sha_add(hash: *mut Hash, data: *const u8, size: usize);
    fn ac_sha_end(hash: *mut Hash, out: *mut u8);
}

pub fn terminated(text: &str) -> Vec<u8> { let mut v = text.as_bytes().to_vec(); v.push(0); v }

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Seconds of silence after which the request has failed.
    pub timeout: f64,
}

/// The response was not received, or not completely.
pub struct Lost;

pub struct Response {
    handle: *mut Handle,
    pub status: i32,
    headers: Vec<(String, String)>,
}

impl Drop for Response { fn drop(&mut self) { unsafe { ac_http_close(self.handle) } } }

pub fn send(request: &Request) -> Result<Response, Lost> {
    let mut words: Vec<u8> = Vec::new();
    let mut count = 0;
    for (name, value) in &request.headers {
        // A line break would start another header.
        if value.chars().any(|c| c == '\r' || c == '\n' || c == '\0') { return Err(Lost); }
        words.extend_from_slice(&terminated(&format!("{}: {}", name, value)));
        count += 1;
    }
    if request.url.contains('\0') { return Err(Lost); }
    let method = terminated(request.method);
    let url = terminated(&request.url);
    let empty: Vec<u8> = Vec::new();
    let body: &Vec<u8> = match &request.body { Some(b) => b, None => &empty };
    let millis = (request.timeout * 1000.0) as i64;
    let handle = unsafe {
        ac_http_open(method.as_ptr(), url.as_ptr(), words.as_ptr(), count, body.as_ptr(), body.len(), if request.body.is_some() { 1 } else { 0 }, millis)
    };
    if handle.is_null() { return Err(Lost); }
    let mut response = Response { handle, status: 0, headers: Vec::new() };
    let status = unsafe { ac_http_status(handle) };
    if status < 0 { return Err(Lost); }
    response.status = status;
    let size = unsafe { ac_http_headers(handle, std::ptr::null_mut(), 0) };
    let mut raw = vec![0u8; size];
    if size > 0 { unsafe { ac_http_headers(handle, raw.as_mut_ptr(), size) }; }
    for line in String::from_utf8_lossy(&raw).to_string().split('\n') {
        if let Some((name, value)) = line.split_once(':') {
            response.headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Ok(response)
}

impl Response {
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<String> = self.headers.iter().filter(|(k, _)| k.as_str() == name).map(|(_, v)| v.clone()).collect();
        if values.is_empty() { None } else { Some(values.join(", ")) }
    }

    /// Fills the start of `buffer`; 0 at the end of the body.
    pub fn read(&mut self, buffer: &mut Vec<u8>) -> Result<usize, Lost> {
        let got = unsafe { ac_http_read(self.handle, buffer.as_mut_ptr(), buffer.len()) };
        if got < 0 { Err(Lost) } else { Ok(got as usize) }
    }

    /// The whole body, or None if it is longer than `limit`.
    pub fn body(&mut self, limit: usize) -> Result<Option<Vec<u8>>, Lost> {
        let mut all = Vec::new();
        let mut part = vec![0u8; 65536];
        loop {
            let got = self.read(&mut part)?;
            if got == 0 { return Ok(Some(all)); }
            all.extend_from_slice(&part[..got]);
            if all.len() > limit { return Ok(None); }
        }
    }
}

pub fn random(count: usize) -> Vec<u8> {
    let mut out = vec![0u8; count];
    unsafe { ac_random(out.as_mut_ptr(), count) };
    out
}

pub fn hex(data: &[u8]) -> String {
    let mut out = String::new();
    for b in data { out.push_str(&format!("{:02x}", b)); }
    out
}

/// `str(uuid.uuid4())`.
pub fn uuid4() -> String {
    let mut b = random(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A running SHA-256, for a body that goes to a file.
pub struct Sha { state: *mut Hash }
impl Sha {
    pub fn new() -> Sha { Sha { state: unsafe { ac_sha_new() } } }
    pub fn add(&mut self, data: &[u8]) { unsafe { ac_sha_add(self.state, data.as_ptr(), data.len()) } }
    pub fn hex(&mut self) -> String {
        let mut out = vec![0u8; 32];
        unsafe { ac_sha_end(self.state, out.as_mut_ptr()) };
        self.state = std::ptr::null_mut();
        hex(&out)
    }
}
impl Drop for Sha {
    fn drop(&mut self) {
        if !self.state.is_null() { let _ = self.hex(); }
    }
}
