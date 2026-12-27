//! The geometry kernel: OpenCascade behind one call that takes and returns JSON (native/kernel/).
use base::json::{self, Json};

unsafe extern "C" {
    fn ac_kernel_open(path: *const u8, error: *mut u8, room: usize) -> i32;
    fn ac_kernel_call(name: *const u8, name_size: usize, input: *const u8, input_size: usize, out: *mut *mut u8, out_size: *mut usize) -> i32;
    fn ac_kernel_free(data: *mut u8);
}

/// The library beside the executable, or `AGENTCAD_KERNEL`.
fn library() -> String {
    if let Ok(path) = std::env::var("AGENTCAD_KERNEL") { return path; }
    let here = std::env::current_exe().map(|p| base::paths::resolve(&p)).unwrap_or_default();
    base::paths::text(&here.with_file_name("libagentcad_kernel.dylib"))
}

fn open() -> Result<(), String> {
    let mut path = library().into_bytes();
    path.push(0);
    let mut error = vec![0u8; 2048];
    if unsafe { ac_kernel_open(path.as_ptr(), error.as_mut_ptr(), error.len()) } == 0 { return Ok(()); }
    let end = error.iter().position(|b| *b == 0).unwrap_or(0);
    Err(format!("cannot load the geometry kernel: {}", String::from_utf8_lossy(&error[..end])))
}

/// Runs one kernel operation. An OpenCascade exception comes back as Err with its text.
pub fn call(name: &str, input: &Json) -> Result<Json, String> {
    open()?;
    let text = input.dumps_compact();
    let mut data: *mut u8 = std::ptr::null_mut();
    let mut size = 0usize;
    let status = unsafe { ac_kernel_call(name.as_ptr(), name.len(), text.as_ptr(), text.len(), &mut data, &mut size) };
    if data.is_null() { return Err(format!("the geometry kernel gave no answer to {}", name)); }
    let answer = unsafe { std::slice::from_raw_parts(data as *const u8, size).to_vec() };
    unsafe { ac_kernel_free(data) };
    let answer = String::from_utf8_lossy(&answer).to_string();
    if status != 0 { return Err(answer); }
    json::parse(&answer).map_err(|e| format!("bad answer from the geometry kernel: {}", e))
}
