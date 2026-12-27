//! `shlex.quote` and `shlex.join`.
pub fn quote(text: &str) -> String {
    if text.is_empty() { return "''".to_string(); }
    let safe = text.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c));
    if safe { return text.to_string(); }
    format!("'{}'", text.replace("'", "'\"'\"'"))
}

pub fn join(words: &[String]) -> String {
    let quoted: Vec<String> = words.iter().map(|w| quote(w)).collect();
    quoted.join(" ")
}
