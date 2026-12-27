//! SHA-256, by the system's library.
unsafe extern "C" { fn ac_sha256(data: *const u8, size: usize, digest: *mut u8); }

/// The digest as 64 lowercase hexadecimal digits.
pub fn hex(data: &[u8]) -> String {
    let mut digest = [0u8; 32];
    unsafe { ac_sha256(data.as_ptr(), data.len(), digest.as_mut_ptr()) };
    let mut out = String::new();
    for byte in digest { out.push_str(&format!("{:02x}", byte)); }
    out
}

pub fn file(path: &std::path::Path) -> std::io::Result<String> { Ok(hex(&std::fs::read(path)?)) }
