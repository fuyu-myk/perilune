/// Short name of a running process, used to tell which job holds a terminal.
#[cfg(target_os = "macos")]
pub fn process_name(pid: i32) -> Option<String> {
    use std::os::raw::{c_char, c_int, c_void};

    const MAXCOMLEN_BUFFER: usize = 2 * 16 + 1;

    unsafe extern "C" {
        fn proc_name(pid: c_int, buffer: *mut c_void, buffersize: u32) -> c_int;
    }

    let mut buffer = [0 as c_char; MAXCOMLEN_BUFFER];
    // SAFETY: `buffer` is a live, writable array and its exact length is passed,
    // so `proc_name` cannot write past it. It returns the number of bytes written.
    let written = unsafe { proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written)
        .ok()
        .filter(|&n| n > 0 && n <= buffer.len())?;
    let bytes: Vec<u8> = buffer[..written].iter().map(|&c| c as u8).collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(not(target_os = "macos"))]
pub fn process_name(pid: i32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim_end().to_owned()).filter(|name| !name.is_empty())
}
