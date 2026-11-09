//! This user's processes, read straight from the OS: enough to find programs running
//! anywhere on the machine and where they run.

/// One process belonging to the current user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: i32,
    pub parent: i32,
    pub name: String,
    pub started_unix: u64,
}

pub use platform::{own_processes, process_cwd, process_path};

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_int, c_void};
    use std::path::PathBuf;

    use super::ProcessEntry;

    const PROC_PIDTBSDINFO: c_int = 3;
    const PROC_PIDVNODEPATHINFO: c_int = 9;
    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
    const MAXPATHLEN: usize = 1024;

    /// `struct proc_bsdinfo` from <sys/proc_info.h>.
    #[repr(C)]
    pub(super) struct BsdInfo {
        flags: u32,
        status: u32,
        xstatus: u32,
        pid: u32,
        ppid: u32,
        uid: u32,
        gid: u32,
        ruid: u32,
        rgid: u32,
        svuid: u32,
        svgid: u32,
        rfu: u32,
        comm: [c_char; 16],
        name: [c_char; 32],
        nfiles: u32,
        pgid: u32,
        pjobc: u32,
        tdev: u32,
        tpgid: u32,
        nice: i32,
        start_sec: u64,
        start_usec: u64,
    }

    /// `struct vnode_info_path`: a `struct vnode_info`, then the path.
    #[repr(C)]
    struct VnodePath {
        info: [u8; 152],
        path: [c_char; MAXPATHLEN],
    }

    /// `struct proc_vnodepathinfo`: the current and the root directory.
    #[repr(C)]
    pub(super) struct VnodePathInfo {
        cwd: VnodePath,
        root: VnodePath,
    }

    unsafe extern "C" {
        fn proc_listallpids(buffer: *mut c_void, buffersize: c_int) -> c_int;
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            buffersize: c_int,
        ) -> c_int;
        fn proc_pidpath(pid: c_int, buffer: *mut c_void, buffersize: u32) -> c_int;
    }

    /// Fills `info` with the flavour's struct, which is plain data the kernel writes whole.
    fn pid_info<T>(pid: i32, flavor: c_int, info: &mut T) -> bool {
        let size = std::mem::size_of::<T>();
        // SAFETY: `info` is a live, writable value of exactly `size` bytes, which is the
        // size passed, so the kernel cannot write past it; it returns the bytes written.
        let written = unsafe {
            proc_pidinfo(
                pid,
                flavor,
                0,
                std::ptr::from_mut(info).cast(),
                size as c_int,
            )
        };
        usize::try_from(written).is_ok_and(|written| written == size)
    }

    fn text(chars: &[c_char]) -> String {
        let bytes: Vec<u8> = chars
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn own_processes() -> Vec<ProcessEntry> {
        // SAFETY: a null buffer of size zero asks only for the count.
        let count = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
        let Ok(count) = usize::try_from(count) else {
            return Vec::new();
        };
        // Room for processes started between the two calls.
        let mut pids = vec![0 as c_int; count + 64];
        let bytes = (pids.len() * std::mem::size_of::<c_int>()) as c_int;
        // SAFETY: `pids` is a live buffer of exactly `bytes` bytes; the call writes at most
        // that many and returns how many pids it wrote.
        let listed = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        let listed = usize::try_from(listed).unwrap_or(0).min(pids.len());
        let uid = rustix::process::geteuid().as_raw();
        pids[..listed]
            .iter()
            .filter(|pid| **pid > 0)
            .filter_map(|pid| {
                // SAFETY: BsdInfo is plain integers and bytes, valid when all zero.
                let mut info: BsdInfo = unsafe { std::mem::zeroed() };
                if !pid_info(*pid, PROC_PIDTBSDINFO, &mut info) || info.uid != uid {
                    return None;
                }
                let name = match text(&info.name) {
                    name if name.is_empty() => text(&info.comm),
                    name => name,
                };
                Some(ProcessEntry {
                    pid: *pid,
                    parent: i32::try_from(info.ppid).ok()?,
                    name,
                    started_unix: info.start_sec,
                })
            })
            .collect()
    }

    pub fn process_cwd(pid: i32) -> Option<PathBuf> {
        // SAFETY: VnodePathInfo is plain bytes, valid when all zero.
        let mut info: VnodePathInfo = unsafe { std::mem::zeroed() };
        if !pid_info(pid, PROC_PIDVNODEPATHINFO, &mut info) {
            return None;
        }
        let path = text(&info.cwd.path);
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    pub fn process_path(pid: i32) -> Option<PathBuf> {
        let mut buffer = vec![0 as c_char; PROC_PIDPATHINFO_MAXSIZE];
        // SAFETY: `buffer` is live and its exact length is passed; the path written is
        // NUL-terminated within it.
        let written = unsafe { proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        if written <= 0 {
            return None;
        }
        // SAFETY: proc_pidpath succeeded, so the buffer holds a NUL-terminated string.
        let path = unsafe { CStr::from_ptr(buffer.as_ptr()) };
        Some(PathBuf::from(path.to_string_lossy().into_owned()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn structs_match_the_kernel_layout() {
            assert_eq!(std::mem::size_of::<BsdInfo>(), 136);
            assert_eq!(std::mem::size_of::<VnodePathInfo>(), 2352);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;

    use super::ProcessEntry;

    fn boot_unix() -> Option<u64> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        stat.lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()
    }

    /// The parent and start time from `/proc/<pid>/stat`, whose second field (the name)
    /// may itself hold spaces and parentheses.
    fn stat_fields(pid: &str) -> Option<(i32, u64)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields: Vec<&str> = stat
            .get(stat.rfind(')')? + 1..)?
            .split_whitespace()
            .collect();
        Some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
    }

    pub fn own_processes() -> Vec<ProcessEntry> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let uid = rustix::process::geteuid().as_raw();
        let boot = boot_unix().unwrap_or(0);
        let ticks = rustix::param::clock_ticks_per_second().max(1);
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let pid_text = name.to_str()?;
                let pid: i32 = pid_text.parse().ok()?;
                if entry.metadata().ok()?.uid() != uid {
                    return None;
                }
                let (parent, started_ticks) = stat_fields(pid_text)?;
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
                Some(ProcessEntry {
                    pid,
                    parent,
                    name: comm.trim_end().to_owned(),
                    started_unix: boot + started_ticks / ticks,
                })
            })
            .collect()
    }

    pub fn process_cwd(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    pub fn process_path(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn canonical(path: PathBuf) -> PathBuf {
        path.canonicalize().unwrap_or(path)
    }

    #[test]
    fn this_process_is_listed_with_its_parent_start_cwd_and_executable() {
        let pid = std::process::id() as i32;
        let own = own_processes()
            .into_iter()
            .find(|entry| entry.pid == pid)
            .expect("our own process is listed");
        assert_eq!(own.parent, std::os::unix::process::parent_id() as i32);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(
            own.started_unix <= now && own.started_unix + 3600 > now,
            "{own:?}"
        );
        assert_eq!(
            canonical(process_cwd(pid).unwrap()),
            canonical(std::env::current_dir().unwrap())
        );
        assert_eq!(
            canonical(process_path(pid).unwrap()),
            canonical(std::env::current_exe().unwrap())
        );
    }
}
