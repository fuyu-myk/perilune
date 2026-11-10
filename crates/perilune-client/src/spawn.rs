use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use perilune_config::Paths;
use perilune_proto::{SessionId, SessionName, WinSize};

use crate::{ClientError, Result};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const FISH_LOCATIONS: &[&str] = &[
    "/opt/homebrew/bin/fish",
    "/usr/local/bin/fish",
    "/usr/bin/fish",
];

#[derive(Debug, Clone)]
pub struct SpawnOptions {
    pub size: WinSize,
    pub cwd: Option<PathBuf>,
    pub name: Option<SessionName>,
    pub command: Vec<OsString>,
    pub login: bool,
    /// End the session when its client detaches or goes away, instead of keeping it.
    pub ephemeral: bool,
    pub scrollback: usize,
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub host_binary: Option<PathBuf>,
    /// Typed into the shell once its first prompt appears.
    pub typed_command: Option<String>,
    /// `PATH` for the host and its shell; `None` keeps the inherited one.
    pub path: Option<OsString>,
}

impl SpawnOptions {
    pub fn new(size: WinSize) -> Self {
        Self {
            size,
            cwd: None,
            name: None,
            command: vec![default_shell().into_os_string()],
            login: true,
            ephemeral: false,
            scrollback: 10_000,
            foreground: None,
            background: None,
            host_binary: None,
            typed_command: None,
            path: None,
        }
    }
}

/// Starts a session host and waits until it reports that the shell is running.
pub fn spawn_host(paths: &Paths, options: &SpawnOptions) -> Result<SessionId> {
    paths.private_run_dir()?;
    let id = SessionId::random();
    let host = options
        .host_binary
        .clone()
        .or_else(host_binary)
        .ok_or_else(|| {
            ClientError::Spawn("perilune-host was not found next to this program or on PATH".into())
        })?;
    let mut command = Command::new(host);
    command
        .arg("--id")
        .arg(id.as_str())
        .arg("--cols")
        .arg(options.size.cols.to_string())
        .arg("--rows")
        .arg(options.size.rows.to_string())
        .arg("--scrollback")
        .arg(options.scrollback.to_string());
    if let Some(cwd) = &options.cwd {
        command.arg("--cwd").arg(cwd);
    }
    if let Some(name) = &options.name {
        command.arg("--name").arg(name.as_str());
    }
    if options.ephemeral {
        command.arg("--ephemeral");
    }
    if options.login {
        command.arg("--login");
    }
    if let Some(color) = &options.foreground {
        command.arg("--foreground").arg(color);
    }
    if let Some(color) = &options.background {
        command.arg("--background").arg(color);
    }
    // In the environment rather than the arguments, which every user can list.
    match &options.typed_command {
        Some(typed) => command.env("PERILUNE_TYPED_COMMAND", typed),
        None => command.env_remove("PERILUNE_TYPED_COMMAND"),
    };
    command.arg("--").args(&options.command);
    command.envs(paths.env_overrides());
    if let Some(path) = &options.path {
        command.env("PATH", path);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| ClientError::Spawn(format!("could not run perilune-host: {err}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ClientError::Spawn("no stdout".into()))?;
    let (line_tx, line_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        line_tx.send(read).ok();
        child.wait().ok();
    });
    match line_rx.recv_timeout(STARTUP_TIMEOUT) {
        Ok(Ok(line)) if line.trim_end() == "ready" => Ok(id),
        Ok(Ok(line)) => {
            let reason = line.trim().strip_prefix("error ").unwrap_or(line.trim());
            Err(ClientError::Spawn(if reason.is_empty() {
                "the host exited during startup".into()
            } else {
                reason.to_owned()
            }))
        }
        Ok(Err(err)) => Err(ClientError::Io(err)),
        Err(_) => Err(ClientError::Spawn(
            "the host did not report readiness in time".into(),
        )),
    }
}

/// Fish is Perilune's default shell; otherwise the login shell from `$SHELL`.
pub fn default_shell() -> PathBuf {
    find_in_path("fish")
        .or_else(|| {
            FISH_LOCATIONS
                .iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
        })
        .or_else(|| {
            std::env::var_os("SHELL")
                .map(PathBuf::from)
                .filter(|path| path.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// The perilune-host sessions start from: `$PERILUNE_HOST_BIN`, the one beside this
/// program, or the first on PATH.
pub fn host_binary() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PERILUNE_HOST_BIN") {
        return Some(explicit.into());
    }
    sibling_binary("perilune-host").or_else(|| find_in_path("perilune-host"))
}

/// A binary installed beside this one. A symlink to `peri` resolves to the real install first.
pub fn sibling_binary(name: &str) -> Option<PathBuf> {
    sibling_of(&std::env::current_exe().ok()?, name)
}

fn sibling_of(exe: &Path, name: &str) -> Option<PathBuf> {
    let candidate = std::fs::canonicalize(exe).ok()?.parent()?.join(name);
    candidate.is_file().then_some(candidate)
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod sibling_tests {
    use super::*;

    #[test]
    fn siblings_are_found_beside_the_real_binary_behind_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(install.join("peri"), "").unwrap();
        std::fs::write(install.join("perilune-host"), "").unwrap();
        std::os::unix::fs::symlink(install.join("peri"), bin.join("peri")).unwrap();

        let found = sibling_of(&bin.join("peri"), "perilune-host").unwrap();
        let expected = std::fs::canonicalize(install.join("perilune-host")).unwrap();
        assert_eq!(found, expected);
        assert_eq!(sibling_of(&bin.join("peri"), "missing"), None);
    }
}

#[cfg(test)]
mod path_tests {
    use std::io::Write;

    use super::*;

    /// A child process writes it, so no test thread forking meanwhile holds it open for
    /// writing as it runs (ETXTBSY).
    fn write_script(path: &Path, text: &str) {
        let mut writer = Command::new("/bin/sh")
            .arg("-c")
            .arg("cat > \"$0\" && chmod 755 \"$0\"")
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = writer.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        drop(stdin);
        assert!(writer.wait().unwrap().success());
    }

    #[test]
    fn the_host_starts_with_the_path_the_options_carry() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("seen");
        let host = dir.path().join("host");
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$PATH\" > '{}'\necho ready\n",
            seen.display()
        );
        write_script(&host, &script);
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(dir.path().to_path_buf()),
            "PERILUNE_RUNTIME_DIR" => Some(dir.path().join("run")),
            _ => None,
        })
        .unwrap();
        let mut options = SpawnOptions::new(WinSize::cells(80, 24));
        options.host_binary = Some(host);

        options.path = Some("/from/login:/usr/bin".into());
        spawn_host(&paths, &options).unwrap();
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "/from/login:/usr/bin"
        );

        options.path = None;
        spawn_host(&paths, &options).unwrap();
        let inherited = std::env::var("PATH").unwrap_or_default();
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), inherited);
    }
}
