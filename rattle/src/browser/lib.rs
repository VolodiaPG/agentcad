//! `webbrowser.open` on macOS: the programs of `BROWSER` first, then the system's `open`.
use std::os::darwin::process::Command;

fn started(program: &str, arguments: &[String]) -> bool {
    let mut command = Command::new(program);
    for a in arguments { command.arg(a); }
    match command.status() { Ok(status) => status.success(), Err(_) => false }
}

pub fn open(link: &str) -> bool {
    if let Ok(chosen) = std::env::var("BROWSER") {
        for entry in chosen.split(':').filter(|e| !e.is_empty()) {
            let mut words: Vec<String> = entry.split_whitespace().map(|w| w.to_string()).collect();
            if words.is_empty() { continue; }
            let program = words.remove(0);
            if words.iter().any(|w| w.contains("%s")) {
                for w in words.iter_mut() { *w = w.replace("%s", link); }
            } else {
                words.push(link.to_string());
            }
            if started(&program, &words) { return true; }
        }
    }
    started("/usr/bin/open", &[link.to_string()])
}
