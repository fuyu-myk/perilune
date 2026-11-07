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

/// The arguments a process was started with, `argv[0]` first. Processes of other users
/// give `None`.
#[cfg(target_os = "macos")]
pub fn process_args(pid: i32) -> Option<Vec<String>> {
    use std::os::raw::{c_int, c_uint, c_void};

    const CTL_KERN: c_int = 1;
    const KERN_ARGMAX: c_int = 8;
    const KERN_PROCARGS2: c_int = 49;

    unsafe extern "C" {
        fn sysctl(
            name: *mut c_int,
            namelen: c_uint,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
    }

    let mut arg_max: c_int = 0;
    let mut size = std::mem::size_of::<c_int>();
    let mut name = [CTL_KERN, KERN_ARGMAX];
    // SAFETY: `name` holds the two-level MIB it is said to, `arg_max` is a live c_int and
    // `size` is its exact size, so the kernel writes at most that many bytes into it.
    let read = unsafe {
        sysctl(
            name.as_mut_ptr(),
            2,
            (&raw mut arg_max).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    let mut buffer = vec![0u8; usize::try_from(arg_max).ok()?];
    let mut size = buffer.len();
    let mut name = [CTL_KERN, KERN_PROCARGS2, pid];
    // SAFETY: `buffer` is a live allocation of exactly `size` bytes; the kernel writes no
    // more than `size` and reports how many it wrote.
    let read = unsafe {
        sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    parse_procargs(buffer.get(..size)?)
}

/// `KERN_PROCARGS2` gives the argument count, the executable's path, padding, then the
/// arguments, each ending in a NUL.
#[cfg(any(target_os = "macos", test))]
fn parse_procargs(data: &[u8]) -> Option<Vec<String>> {
    let count = usize::try_from(i32::from_ne_bytes(data.get(..4)?.try_into().ok()?)).ok()?;
    let rest = data.get(4..)?;
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let rest = &rest[path_end..];
    let start = rest.iter().position(|byte| *byte != 0)?;
    let args: Vec<String> = rest[start..]
        .split(|byte| *byte == 0)
        .take(count)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    (args.len() == count).then_some(args)
}

#[cfg(not(target_os = "macos"))]
pub fn process_args(pid: i32) -> Option<Vec<String>> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = line
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_reports_its_own_arguments() {
        let args = process_args(std::process::id() as i32).expect("our own process");
        let own = std::env::args().next().expect("argv[0]");
        assert_eq!(args.first(), Some(&own));
    }

    #[test]
    fn procargs_skip_the_path_and_padding() {
        let mut data = 2i32.to_ne_bytes().to_vec();
        data.extend_from_slice(b"/usr/bin/node\0\0\0node\0/opt/bin/gemini\0HOME=/x\0");
        assert_eq!(
            parse_procargs(&data),
            Some(vec!["node".to_owned(), "/opt/bin/gemini".to_owned()])
        );
        assert_eq!(parse_procargs(&data[..10]), None);
    }
}
