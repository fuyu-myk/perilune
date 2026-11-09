use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::toolchain::Toolchain;

/// Everything a render needs to know about the shell and machine.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptInput {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub status: i32,
    pub pipestatus: Vec<i32>,
    pub duration_ms: Option<u64>,
    pub jobs: usize,
    /// Terminal width; 0 when unknown, which turns off right alignment and fitting.
    pub columns: u16,
    pub user: String,
    pub hostname: String,
    pub is_ssh: bool,
    pub is_root: bool,
    /// Local wall-clock time as hour, minute, second.
    pub now: (u8, u8, u8),
    pub final_rendering: bool,
    pub trust_warning: bool,
    pub read_only: bool,
    /// Root of the enclosing repository, for `directory.repo_relative`.
    pub repo_root: Option<PathBuf>,
    /// Versions of the toolchains the project uses, as last asked; empty when unknown.
    pub toolchains: Vec<(Toolchain, String)>,
}

const DEFAULT_COLUMNS: u16 = 80;

impl PromptInput {
    /// Fills the machine-derived fields; shell state (status, duration, jobs) stays at its
    /// default for the caller to set.
    pub fn gather(lookup: impl Fn(&str) -> Option<OsString>) -> PromptInput {
        let lookup = |key: &str| lookup(key).filter(|value| !value.is_empty());
        let cwd = logical_cwd(&lookup);
        PromptInput {
            read_only: is_read_only(&cwd),
            home: lookup("HOME").map(PathBuf::from),
            columns: lookup("COLUMNS")
                .and_then(|value| value.to_str()?.trim().parse().ok())
                .filter(|columns| *columns > 0)
                .unwrap_or(DEFAULT_COLUMNS),
            user: user_name(&lookup),
            hostname: short_hostname(),
            is_ssh: is_ssh(&lookup),
            is_root: rustix::process::geteuid().is_root(),
            now: local_time(),
            cwd,
            ..PromptInput::default()
        }
    }

    pub fn failed(&self) -> bool {
        self.status != 0
    }
}

/// The shell's idea of the directory, which keeps symlinked paths as the user typed them.
fn logical_cwd(lookup: &impl Fn(&str) -> Option<OsString>) -> PathBuf {
    lookup("PWD")
        .map(PathBuf::from)
        .filter(|pwd| pwd.is_absolute())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

pub(crate) fn is_ssh(lookup: &impl Fn(&str) -> Option<OsString>) -> bool {
    lookup("SSH_CONNECTION").is_some() || lookup("SSH_TTY").is_some()
}

pub(crate) fn is_read_only(dir: &Path) -> bool {
    !dir.as_os_str().is_empty() && rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_err()
}

fn user_name(lookup: &impl Fn(&str) -> Option<OsString>) -> String {
    lookup("USER")
        .or_else(|| lookup("LOGNAME"))
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| rustix::process::geteuid().as_raw().to_string())
}

fn short_hostname() -> String {
    let uname = rustix::system::uname();
    let name = uname.nodename().to_string_lossy();
    name.split('.').next().unwrap_or_default().to_owned()
}

fn local_time() -> (u8, u8, u8) {
    let now = jiff::Zoned::now();
    (
        now.hour().unsigned_abs(),
        now.minute().unsigned_abs(),
        now.second().unsigned_abs(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn ssh_is_detected_from_either_variable() {
        assert!(is_ssh(&env(&[("SSH_CONNECTION", "1.2.3.4 22 5.6.7.8 22")])));
        assert!(is_ssh(&env(&[("SSH_TTY", "/dev/ttys001")])));
        assert!(!is_ssh(&env(&[("TERM", "xterm")])));
    }

    #[test]
    fn gather_reads_the_environment() {
        let input = PromptInput::gather(env(&[
            ("PWD", "/"),
            ("HOME", "/Users/me"),
            ("USER", "me"),
            ("COLUMNS", "132"),
            ("SSH_TTY", ""),
        ]));
        assert_eq!(input.cwd, Path::new("/"));
        assert_eq!(input.home.as_deref(), Some(Path::new("/Users/me")));
        assert_eq!(input.user, "me");
        assert_eq!(input.columns, 132);
        assert!(!input.is_ssh, "empty variables do not count");
        assert!(input.now.0 < 24 && input.now.1 < 60 && input.now.2 < 61);
        assert!(!input.hostname.contains('.'));
    }

    #[test]
    fn missing_columns_fall_back_to_eighty() {
        let input = PromptInput::gather(env(&[("PWD", "relative/is/ignored")]));
        assert_eq!(input.columns, DEFAULT_COLUMNS);
        assert!(input.cwd.is_absolute());
    }

    #[test]
    fn unwritable_directories_are_read_only() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_read_only(dir.path()));
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o555);
        std::fs::set_permissions(&locked, mode).unwrap();
        let running_as_root = rustix::process::geteuid().is_root();
        assert_eq!(is_read_only(&locked), !running_as_root);
    }
}
