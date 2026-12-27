//! Calls into native/host.c.
use std::path::Path;

unsafe extern "C" {
    fn ac_exec(program: *const u8, words: *const u8, count: usize) -> i32;
    fn ac_lock(path: *const u8, wait: i32) -> i32;
    fn ac_unlock(file: i32);
}

fn terminated(text: &str) -> Vec<u8> { let mut v = text.as_bytes().to_vec(); v.push(0); v }

/// Replaces this process with `program`. It returns only if that fails, with errno.
pub fn exec(program: &str, args: &[String]) -> i32 {
    let mut words = terminated(program);
    for a in args { words.extend_from_slice(&terminated(a)); }
    let path = terminated(program);
    unsafe { ac_exec(path.as_ptr(), words.as_ptr(), args.len() + 1) }
}

/// An exclusive `flock` that ends when this is dropped. The Python code takes the same locks.
pub struct Lock { file: i32 }
impl Lock {
    pub fn acquire(path: &Path, wait: bool) -> Result<Lock, i32> {
        let name = terminated(&crate::paths::text(path));
        let file = unsafe { ac_lock(name.as_ptr(), if wait { 1 } else { 0 }) };
        if file < 0 { Err(-file) } else { Ok(Lock { file }) }
    }
}
impl Drop for Lock { fn drop(&mut self) { unsafe { ac_unlock(self.file) } } }
