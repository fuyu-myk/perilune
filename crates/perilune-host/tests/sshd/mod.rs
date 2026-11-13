//! A real ssh reaching a real sshd, which ssh starts for each connection through
//! `ProxyCommand sshd -i`, so no port is opened. sshd gives the far side a home and a
//! runtime directory of its own, with peri linked into the home's `.local/bin` as the
//! README has users install it. Apple's sshd starts sessions only for root, so on macOS
//! the sshd is the one `PERILUNE_TEST_SSHD` names.
#![allow(dead_code)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use perilune_client::{Connection, SshSettings, live_sessions};
use perilune_config::{Config, Paths};
use perilune_proto::{AttachRequest, HostAlias, OwnerToken, ProxyHello, ProxyRequest, SessionId};
use rustix::process::Pid;

use crate::support::{VirtualTerminal, peri_built, size};

const WAIT: Duration = Duration::from_secs(15);
const SSH: &str = "/usr/bin/ssh";

/// The far side of a real ssh, whose sessions are ended when it goes.
pub struct Server {
    pub root: tempfile::TempDir,
    config: Config,
    master: Option<Child>,
}

impl Server {
    pub fn new(test: &str) -> Option<Self> {
        if !peri_built(test) {
            return None;
        }
        let sshd = sshd(test)?;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        for key in ["host_key", "client_key", "stranger_key"] {
            keygen(&dir.join(key));
        }
        std::fs::copy(dir.join("client_key.pub"), dir.join("authorized_keys")).unwrap();
        let host_key = std::fs::read_to_string(dir.join("host_key.pub")).unwrap();
        let host_key: Vec<&str> = host_key.split_whitespace().take(2).collect();
        std::fs::write(
            dir.join("known_hosts"),
            format!("devbox,stranger,bare,shared {}\n", host_key.join(" ")),
        )
        .unwrap();

        let bin = Path::new(env!("CARGO_BIN_EXE_perilune-host"))
            .parent()
            .unwrap();
        let local_bin = dir.join("home/.local/bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        std::os::unix::fs::symlink(bin.join("peri"), local_bin.join("peri")).unwrap();
        std::fs::create_dir_all(dir.join("bare")).unwrap();

        let helpers = helpers(&sshd);
        for (name, home, sessions) in [
            ("home", "home", 10),
            ("bare", "bare", 10),
            ("shared", "home", 1),
        ] {
            let config = server_config(dir, home, sessions) + &helpers;
            std::fs::write(dir.join(format!("sshd_{name}")), config).unwrap();
        }
        script(
            &dir.join("serve"),
            &format!(
                "exec '{}' -i -f '{root}/sshd_'\"$1\" -E '{root}/sshd.log'",
                sshd.display(),
                root = dir.display()
            ),
        );
        std::fs::write(dir.join("ssh_config"), client_config(dir)).unwrap();
        script(
            &dir.join("ssh"),
            &format!(
                "echo $$ > '{root}/ssh.pid'\nexec {SSH} -F '{root}/ssh_config' \"$@\"",
                root = dir.display()
            ),
        );
        let config = Config::parse(
            &format!(
                "[remote]\nssh = {:?}\n",
                dir.join("ssh").display().to_string()
            ),
            Path::new("config.toml"),
        )
        .unwrap();
        Some(Self {
            root,
            config,
            master: None,
        })
    }

    /// Where the far side keeps its files, as `peri proxy` there finds them.
    pub fn paths(&self) -> Paths {
        let base = self.root.path().to_path_buf();
        Paths::from_lookup(|key| match key {
            "HOME" => Some(base.join("home")),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .unwrap()
    }

    pub fn settings(&self, host: &str) -> SshSettings {
        SshSettings::new(&self.config.remote, &host.parse().unwrap())
    }

    pub fn connect(
        &self,
        host: &str,
        request: ProxyRequest,
    ) -> perilune_client::Result<(Connection, ProxyHello)> {
        self.connect_with(&self.settings(host), host, request)
    }

    pub fn connect_with(
        &self,
        settings: &SshSettings,
        host: &str,
        request: ProxyRequest,
    ) -> perilune_client::Result<(Connection, ProxyHello)> {
        let host: HostAlias = host.parse().unwrap();
        Connection::remote(settings, &host, request)
    }

    pub fn attach(&self, host: &str, request: ProxyRequest) -> (VirtualTerminal, SessionId) {
        self.attach_with(&self.settings(host), host, request)
    }

    pub fn attach_with(
        &self,
        settings: &SshSettings,
        host: &str,
        request: ProxyRequest,
    ) -> (VirtualTerminal, SessionId) {
        let (connection, hello) = self
            .connect_with(settings, host, request)
            .unwrap_or_else(|err| panic!("{err}; sshd said: {}", self.log()));
        let id = connection.info().id;
        let (sender, receiver) = connection
            .attach(AttachRequest {
                size: size(),
                env: hello.env,
                replay_scrollback: false,
                role: Some(perilune_proto::AttachRole::Owner),
            })
            .unwrap();
        (
            VirtualTerminal::over(&self.paths(), id, sender, receiver),
            id,
        )
    }

    /// Attaches session `id` on `devbox` as `owner`, taking it from whoever has it if `take`.
    pub fn attach_as(
        &self,
        id: SessionId,
        owner: OwnerToken,
        take: bool,
    ) -> perilune_client::Result<VirtualTerminal> {
        let request = ProxyRequest::Attach { id, or_spawn: None };
        let (connection, hello) = self.connect("devbox", request)?;
        let request = AttachRequest {
            size: size(),
            env: hello.env,
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) = connection.attach_as(request, owner, take)?;
        Ok(VirtualTerminal::over(&self.paths(), id, sender, receiver))
    }

    /// The pid of the ssh run last.
    pub fn ssh_pid(&self) -> Pid {
        let pid = std::fs::read_to_string(self.root.path().join("ssh.pid")).unwrap();
        Pid::from_raw(pid.trim().parse().unwrap()).unwrap()
    }

    /// How many `peri proxy` run on the far side.
    pub fn proxies(&self) -> usize {
        let peri = self.root.path().join("home/.local/bin/peri");
        let found = Command::new("pgrep")
            .arg("-f")
            .arg(format!("{} proxy", peri.display()))
            .output()
            .unwrap();
        String::from_utf8_lossy(&found.stdout).lines().count()
    }

    pub fn wait_until_proxies(&self, count: usize) {
        let deadline = Instant::now() + WAIT;
        while self.proxies() > count {
            assert!(
                Instant::now() < deadline,
                "a proxy outlived its link; sshd said: {}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Starts a master connection to `shared`, whose sshd allows one session on it.
    pub fn start_master(&mut self) {
        let dir = self.root.path();
        let master = Command::new(SSH)
            .arg("-F")
            .arg(dir.join("ssh_config"))
            .args(["-M", "-N", "-o", "ControlMaster=yes", "-o", "BatchMode=yes"])
            .arg("shared")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.master = Some(master);
        let deadline = Instant::now() + WAIT;
        while !dir.join("master").exists() {
            assert!(
                Instant::now() < deadline,
                "the master never started; sshd said: {}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What sshd logged, for a failure to show.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.root.path().join("sshd.log")).unwrap_or_default()
    }
}

/// Sessions outlive their clients by design, so a test must end its own.
impl Drop for Server {
    fn drop(&mut self) {
        let paths = self.paths();
        for info in live_sessions(&paths).unwrap_or_default() {
            if let Ok(connection) = Connection::open(&paths, info.id) {
                connection.kill().ok();
            }
        }
        if let Some(mut master) = self.master.take() {
            master.kill().ok();
            master.wait().ok();
        }
    }
}

/// The sshd to serve the far side: `PERILUNE_TEST_SSHD`, else the system's anywhere but
/// macOS. Without one the tests fail where `PERILUNE_REQUIRE_SSHD` is set, as in CI on
/// Linux, and elsewhere say they skipped where it shows even as tests capture what they
/// print.
#[expect(
    clippy::explicit_write,
    reason = "the test harness captures eprintln, which would hide the notice"
)]
fn sshd(test: &str) -> Option<PathBuf> {
    if let Some(sshd) = std::env::var_os("PERILUNE_TEST_SSHD") {
        return Some(sshd.into());
    }
    let system = Path::new("/usr/sbin/sshd");
    let missing = if cfg!(target_os = "macos") {
        "Apple's sshd starts sessions only for root; set PERILUNE_TEST_SSHD to another"
    } else if system.is_file() {
        return Some(system.to_path_buf());
    } else {
        "no sshd (install openssh-server)"
    };
    assert!(
        std::env::var_os("PERILUNE_REQUIRE_SSHD").is_none(),
        "{test}: {missing}"
    );
    writeln!(std::io::stderr(), "skipping {test}: {missing}").unwrap();
    None
}

/// Where sshd finds its helpers when they sit beside it, as in a build of OpenSSH's source,
/// rather than where it would install them.
fn helpers(sshd: &Path) -> String {
    [
        ("SshdSessionPath", "sshd-session"),
        ("SshdAuthPath", "sshd-auth"),
    ]
    .into_iter()
    .map(|(option, helper)| (option, sshd.with_file_name(helper)))
    .filter(|(_, path)| path.is_file())
    .map(|(option, path)| format!("{option} {}\n", path.display()))
    .collect()
}

fn keygen(path: &Path) {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "perilune-test", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success(), "ssh-keygen failed for {}", path.display());
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Keys only, nothing forwarded, and the far side's home and runtime directory set for
/// every session, with at most `sessions` on one connection.
fn server_config(root: &Path, home: &str, sessions: u32) -> String {
    let root = root.display();
    format!(
        "HostKey {root}/host_key\n\
         AuthorizedKeysFile {root}/authorized_keys\n\
         StrictModes no\n\
         PasswordAuthentication no\n\
         KbdInteractiveAuthentication no\n\
         AllowTcpForwarding no\n\
         AllowAgentForwarding no\n\
         X11Forwarding no\n\
         MaxSessions {sessions}\n\
         SetEnv HOME={root}/{home} PERILUNE_RUNTIME_DIR={root}/run\n"
    )
}

/// `devbox` is the far side; `stranger` offers a key it does not know; `unknown` shows a
/// host key the client has not seen; `bare` has no peri; and `shared` goes through a
/// master connection when one runs.
fn client_config(root: &Path) -> String {
    let root = root.display();
    let host = |name: &str, server: &str, key: &str, more: &str| {
        format!(
            "Host {name}\n  ProxyCommand '{root}/serve' {server}\n  \
             IdentityFile \"{root}/{key}\"\n{more}"
        )
    };
    [
        host("devbox", "home", "client_key", ""),
        host("stranger", "home", "stranger_key", ""),
        host(
            "unknown",
            "home",
            "client_key",
            "  HostKeyAlias nobody-knows\n",
        ),
        host("bare", "bare", "client_key", ""),
        host(
            "shared",
            "shared",
            "client_key",
            &format!("  ControlPath \"{root}/master\"\n"),
        ),
        format!(
            "Host *\n  IdentitiesOnly yes\n  IdentityAgent none\n  \
             UserKnownHostsFile \"{root}/known_hosts\"\n  GlobalKnownHostsFile /dev/null\n  \
             StrictHostKeyChecking yes\n  CheckHostIP no\n"
        ),
    ]
    .concat()
}
