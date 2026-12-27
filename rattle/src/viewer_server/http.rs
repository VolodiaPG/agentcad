//! One request, read as Python's `http.server` reads it, and one response.
use std::io::{Read, Write};
use std::net::TcpStream;

const MAX_LINE: usize = 65536;

pub struct Request {
    pub method: String,
    pub target: String,
    /// A request line without a version: the answer is the body alone.
    pub bare: bool,
    headers: Vec<(String, String)>,
}

impl Request {
    /// The first header of that name, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Connection {
    stream: TcpStream,
    buffer: Vec<u8>,
}

pub enum Read1 { Request(Request), Refuse(u16), Close }

fn latin1(data: &[u8]) -> String { data.iter().map(|b| *b as char).collect() }

impl Connection {
    pub fn new(stream: TcpStream) -> Connection { Connection { stream, buffer: Vec::new() } }

    fn fill(&mut self) -> Result<usize, ()> {
        let mut piece = [0u8; 8192];
        let size = self.stream.read(&mut piece).map_err(|_| ())?;
        self.buffer.extend_from_slice(&piece[..size]);
        Ok(size)
    }

    /// A line with its end, or what is left at the end of the stream. None if it is too long.
    fn line(&mut self) -> Result<Option<Vec<u8>>, ()> {
        loop {
            if let Some(at) = self.buffer.iter().position(|b| *b == b'\n') {
                if at + 1 > MAX_LINE { return Ok(None); }
                let rest = self.buffer.split_off(at + 1);
                return Ok(Some(std::mem::replace(&mut self.buffer, rest)));
            }
            if self.buffer.len() > MAX_LINE { return Ok(None); }
            if self.fill()? == 0 { return Ok(Some(std::mem::replace(&mut self.buffer, Vec::new()))); }
        }
    }

    pub fn request(&mut self) -> Read1 {
        let first = match self.line() { Ok(Some(l)) => l, Ok(None) => return Read1::Refuse(414), Err(()) => return Read1::Close };
        let text = latin1(&first);
        let words: Vec<String> = text.split(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)).filter(|w| !w.is_empty()).map(|w| w.to_string()).collect();
        if words.is_empty() { return Read1::Close; }
        if words.len() >= 3 {
            let version = words[words.len() - 1].strip_prefix("HTTP/").and_then(|v| v.split_once('.'));
            let number = |t: &str| if !t.is_empty() && t.len() <= 10 && t.bytes().all(|b| b.is_ascii_digit()) { t.parse::<u64>().ok() } else { None };
            match version.and_then(|(a, b)| Some((number(a)?, number(b)?))) {
                Some((major, _)) => if major >= 2 { return Read1::Refuse(505); },
                None => return Read1::Refuse(400),
            }
        }
        if words.len() < 2 || words.len() > 3 { return Read1::Refuse(400); }
        let bare = words.len() == 2;
        if bare && words[0].as_str() != "GET" { return Read1::Refuse(400); }
        let mut target = words[1].clone();
        if target.starts_with("//") { target = format!("/{}", target.trim_start_matches('/')); }

        let mut block = Vec::new();
        let mut count = 0;
        loop {
            let line = match self.line() { Ok(Some(l)) => l, Ok(None) => return Read1::Refuse(431), Err(()) => return Read1::Close };
            count += 1;
            if count > 100 { return Read1::Refuse(431); }
            if line.is_empty() || line.as_slice() == b"\r\n" || line.as_slice() == b"\n" { break; }
            block.extend_from_slice(&line);
        }
        // As the email parser: a bare CR ends a line too, and the first line that is no header ends the headers.
        let block = latin1(&block).replace("\r\n", "\n").replace('\r', "\n");
        let mut headers: Vec<(String, String)> = Vec::new();
        for line in block.split('\n') {
            if line.starts_with(' ') || line.starts_with('\t') {
                if let Some(last) = headers.last_mut() { last.1.push('\n'); last.1.push_str(line); }
                continue;
            }
            let (name, value) = match line.split_once(':') { Some(p) => p, None => break };
            if !name.chars().all(|c| ('!'..='~').contains(&c)) { break; }
            headers.push((name.to_string(), value.trim_start_matches(|c| c == ' ' || c == '\t').to_string()));
        }
        Read1::Request(Request { method: words[0].clone(), target, bare, headers })
    }

    /// `rfile.read(length)`: shorter only if the client stops sending. Err on a time-out.
    pub fn body(&mut self, length: usize) -> Result<Vec<u8>, ()> {
        while self.buffer.len() < length { if self.fill()? == 0 { break; } }
        let take = if self.buffer.len() < length { self.buffer.len() } else { length };
        let rest = self.buffer.split_off(take);
        Ok(std::mem::replace(&mut self.buffer, rest))
    }

    pub fn reply(&mut self, bare: bool, status: u16, kind: &str, body: &[u8]) {
        let phrase = match status {
            200 => "OK", 201 => "Created", 400 => "Bad Request", 403 => "Forbidden", 404 => "Not Found", 414 => "Request-URI Too Long",
            431 => "Request Header Fields Too Large", 501 => "Not Implemented", 503 => "Service Unavailable", 505 => "HTTP Version Not Supported", _ => "",
        };
        let mut out = Vec::new();
        if !bare {
            out.extend_from_slice(format!("HTTP/1.0 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: SAMEORIGIN\r\nConnection: close\r\n\r\n",
                status, phrase, kind, body.len()).as_bytes());
        }
        out.extend_from_slice(body);
        let _ = self.stream.write_all(&out);
        let _ = self.stream.flush();
    }
}

/// The path and query of `urlsplit(target)`.
pub fn split(target: &str) -> (String, String) {
    let clean: String = target.trim_start_matches(|c: char| c <= ' ').chars().filter(|c| *c != '\t' && *c != '\r' && *c != '\n').collect();
    let mut rest = clean.as_str();
    if let Some(at) = rest.find(':') {
        let scheme = &rest[..at];
        if scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) { rest = &rest[at + 1..]; }
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(|c| c == '/' || c == '?' || c == '#').unwrap_or(after.len());
        rest = &after[end..];
    }
    let rest = rest.split('#').next().unwrap_or("");
    match rest.split_once('?') { Some((p, q)) => (p.to_string(), q.to_string()), None => (rest.to_string(), String::new()) }
}

fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let digit = |c: u8| (c as char).to_digit(16);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (digit(b[i + 1]), digit(b[i + 2])) { out.push((h * 16 + l) as u8); i += 3; continue; }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// The first value of `key` in `parse_qs(query)`, which drops blank values.
pub fn query_value(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if !v.is_empty() && decode(k).as_str() == key { return Some(decode(v)); }
        }
    }
    None
}
