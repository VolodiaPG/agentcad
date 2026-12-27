//! `shlex.split`.
pub fn split(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut current: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => { if let Some(w) = current.take() { words.push(w); } }
            '\\' => current.get_or_insert_with(String::new).push(chars.next()?),
            '\'' => {
                let word = current.get_or_insert_with(String::new);
                loop { let c = chars.next()?; if c == '\'' { break; } word.push(c); }
            }
            '"' => {
                let word = current.get_or_insert_with(String::new);
                loop {
                    let c = chars.next()?;
                    if c == '"' { break; }
                    if c == '\\' {
                        let next = chars.next()?;
                        if next != '"' && next != '\\' { word.push('\\'); }
                        word.push(next);
                    } else { word.push(c); }
                }
            }
            c => current.get_or_insert_with(String::new).push(c),
        }
    }
    if let Some(w) = current.take() { words.push(w); }
    Some(words)
}
