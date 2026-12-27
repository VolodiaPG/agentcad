//! `_safe_label`. `alnum.txt` holds the non-ASCII ranges for which Python's `str.isalnum` is true.

fn alnum(c: char) -> bool {
    if c.is_ascii() { return c.is_ascii_alphanumeric(); }
    let code = c as u32;
    include_str!("alnum.txt").lines().any(|line| {
        let mut ends = line.split(' ').map(|n| u32::from_str_radix(n, 16).unwrap_or(0));
        let (low, high) = (ends.next().unwrap_or(1), ends.next().unwrap_or(0));
        low <= code && code <= high
    })
}

/// A label that can name a folder.
pub fn safe(text: &str) -> String {
    let found: String = text.chars().map(|c| if alnum(c) || c == '-' || c == '_' { c } else { '_' }).collect();
    if found.is_empty() { "import".to_string() } else { found }
}
