//! A forked copy of this process under a time limit, in place of Python's worker processes.
use std::path::PathBuf;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn fork() -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn _exit(status: i32);
}

/// 0 in the child, the child's process ID in the parent, negative if there is no child.
pub fn split() -> i32 { unsafe { fork() } }
/// Ends a child without running the parent's exit work a second time.
pub fn leave(status: i32) { unsafe { _exit(status) } }

/// Waits for the child. None means that the time ran out and the child was killed. Otherwise the exit status,
/// negative for a signal. `on_wait` hears the elapsed seconds every 5 seconds.
pub fn wait(child: i32, budget: Option<f64>, on_wait: Option<fn(f64)>) -> Option<i32> {
    let started = Instant::now();
    let mut next_beat = 5.0;
    let mut status = 0i32;
    let mut pause = 1u64;
    loop {
        let done = unsafe { waitpid(child, &mut status, 1) };
        if done == child { break; }
        if done < 0 { return Some(1); }
        let elapsed = started.elapsed().as_secs_f64();
        if budget.map(|b| elapsed >= b).unwrap_or(false) {
            unsafe { kill(child, 9); waitpid(child, &mut status, 0); }
            return None;
        }
        if elapsed >= next_beat { if let Some(f) = on_wait { f(elapsed); } next_beat += 5.0; }
        std::thread::sleep(Duration::from_millis(pause));
        if pause < 20 { pause += 1; }
    }
    Some(if status & 0x7f == 0 { (status >> 8) & 0xff } else { -(status & 0x7f) })
}

/// A new folder for a worker's files. The caller removes it.
pub fn scratch(prefix: &str) -> std::io::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("{}{}-{}", prefix, std::process::id(), base::clock::now_ns()));
    std::fs::create_dir_all(&path)?;
    Ok(path)
}
