//! Remote sessions through a fake ssh, set as `remote.ssh`, that runs the far side on this
//! machine with a home and runtime directory of its own. Skipped when peri is missing.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use perilune_client::{Connection, SshSettings, live_sessions};
use perilune_config::{Config, Paths};
use perilune_proto::{
    AttachRequest, HostAlias, PROTOCOL_VERSION, ProxyHello, ProxyRequest, RemoteSpawn, SessionId,
    WinSize,
};
use support::{CELL_HEIGHT, CELL_WIDTH, COLUMNS, ROWS, VirtualTerminal, peri_next_to_host};

const WAIT: Duration = Duration::from_secs(15);

/// Skips options up to `--`, notes the command line and its own pid, then runs the
/// remote command as a login shell would, in the far side's environment alone.
const FAKE_SSH: &str = r#"#!/bin/sh
for a in "$@"; do printf '[%s]' "$a"; done >> "$R/argv"
echo >> "$R/argv"
echo $$ > "$R/ssh.pid"
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift
host=$1
cmd=$2
if [ "$host" = junk ]; then
    i=0
    while [ $i -lt 300 ]; do
        echo "Last login: a motd line that goes on for a while, number $i"
        i=$((i + 1))
    done
    printf 'not quite \000PERIPX the greeting\n'
fi
exec env -i HOME="$R/home" PERILUNE_RUNTIME_DIR="$R/run" PATH="$BIN:/usr/bin:/bin" \
    sh -c "exec $cmd"
"#;

/// The far side of a fake ssh, whose sessions are ended when it goes.
struct Remote {
    root: tempfile::TempDir,
    config: Config,
}

impl Remote {
    fn new() -> Option<Self> {
        if !peri_next_to_host() {
            eprintln!("skipping: build peri first (cargo build -p perilune-cli)");
            return None;
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        let bin = Path::new(env!("CARGO_BIN_EXE_perilune-host"))
            .parent()
            .unwrap();
        let script = format!(
            "{}\n",
            FAKE_SSH
                .replacen(
                    "#!/bin/sh\n",
                    &format!(
                        "#!/bin/sh\nR='{}'\nBIN='{}'\n",
                        root.path().display(),
                        bin.display()
                    ),
                    1
                )
                .trim_end()
        );
        let ssh = root.path().join("ssh");
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config::parse(
            &format!("[remote]\nssh = {:?}\n", ssh.display().to_string()),
            Path::new("config.toml"),
        )
        .unwrap();
        Some(Self { root, config })
    }

    /// Where the far side keeps its files, as `peri proxy` there finds them.
    fn paths(&self) -> Paths {
        let base = self.root.path().to_path_buf();
        Paths::from_lookup(|key| match key {
            "HOME" => Some(base.join("home")),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .unwrap()
    }

    fn connect(
        &self,
        host: &str,
        request: ProxyRequest,
    ) -> perilune_client::Result<(Connection, ProxyHello)> {
        let host: HostAlias = host.parse().unwrap();
        let settings = SshSettings::new(&self.config.remote, &host);
        Connection::remote(&settings, &host, request)
    }

    fn attach(&self, host: &str, request: ProxyRequest) -> (VirtualTerminal, SessionId) {
        let (connection, hello) = self.connect(host, request).unwrap();
        let id = connection.info().id;
        let (sender, receiver) = connection
            .attach(AttachRequest {
                size: size(),
                env: hello.env,
                replay_scrollback: false,
            })
            .unwrap();
        (
            VirtualTerminal::over(&self.paths(), id, sender, receiver),
            id,
        )
    }

    /// Each command line the fake ssh was run with, one per run.
    fn command_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("argv"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn ssh_pid(&self) -> i32 {
        std::fs::read_to_string(self.root.path().join("ssh.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
}

/// Sessions outlive their clients by design, so a test must end its own.
impl Drop for Remote {
    fn drop(&mut self) {
        let paths = self.paths();
        for info in live_sessions(&paths).unwrap_or_default() {
            if let Ok(connection) = Connection::open(&paths, info.id) {
                connection.kill().ok();
            }
        }
    }
}

fn size() -> WinSize {
    WinSize {
        cols: COLUMNS,
        rows: ROWS,
        pixel_width: COLUMNS * CELL_WIDTH,
        pixel_height: ROWS * CELL_HEIGHT,
    }
}

fn spawn() -> RemoteSpawn {
    RemoteSpawn {
        cwd: None,
        name: None,
        typed_command: None,
        size: size(),
        scrollback: 1000,
        colors: None,
    }
}

fn wait_for_prompt(terminal: &mut VirtualTerminal) {
    terminal.wait_until("the shell to start", |screen| !screen.trim().is_empty());
}

#[test]
fn a_remote_session_runs_on_the_far_side_of_ssh() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (mut terminal, id) = remote.attach("devbox", ProxyRequest::Spawn(spawn()));
    assert!(remote.paths().socket_path(id.as_str()).exists());
    let here = Paths::discover().unwrap();
    assert!(!here.socket_path(id.as_str()).exists());

    wait_for_prompt(&mut terminal);
    terminal.type_line("printf '%s-%s\\n' far side");
    terminal.wait_for("far-side");
}

#[test]
fn killing_ssh_leaves_the_session_to_attach_again() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (mut first, id) = remote.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);
    first.type_line("printf '%s-%s\\n' still here");
    first.wait_for("still-here");

    let pid = rustix::process::Pid::from_raw(remote.ssh_pid()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let info = Connection::open(&remote.paths(), id)
            .expect("the session outlives ssh")
            .info()
            .clone();
        if !info.attached {
            break;
        }
        assert!(Instant::now() < deadline, "the host never saw ssh go");
        std::thread::sleep(Duration::from_millis(50));
    }

    let (mut second, again) = remote.attach("devbox", ProxyRequest::Attach { id });
    assert_eq!(again, id);
    second.wait_for("still-here");
    drop(first);
}

#[test]
fn what_startup_files_print_before_the_proxy_is_skipped() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (connection, hello) = remote
        .connect("junk", ProxyRequest::Spawn(spawn()))
        .unwrap();
    assert_eq!(hello.protocol, PROTOCOL_VERSION);
    assert!(hello.host_found);
    assert!(!hello.hostname.is_empty());
    assert!(
        remote
            .paths()
            .socket_path(connection.info().id.as_str())
            .exists()
    );
}

#[test]
fn hostile_requests_leave_the_ssh_command_line_alone() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let plain = remote.connect("devbox", ProxyRequest::Spawn(spawn()));
    assert!(plain.is_ok());
    let hostile = RemoteSpawn {
        cwd: Some("/tmp/$(touch pwned)';\"`id`\n-oProxyCommand=evil".into()),
        name: Some("x'; touch pwned #".parse().unwrap()),
        typed_command: Some("printf '%s\\n' \"-oProxyCommand=sh\" '$(id)' 'a;b'".into()),
        ..spawn()
    };
    // Whether the far side starts it matters not here, only how ssh was run.
    let outcome = remote.connect("devbox", ProxyRequest::Spawn(hostile));
    drop(outcome);
    let attach = ProxyRequest::Attach {
        id: "zzzzzzzz".parse().unwrap(),
    };
    drop(remote.connect("devbox", attach));

    let lines = remote.command_lines();
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(
        lines.iter().all(|line| *line == lines[0]),
        "every request runs the same command line:\n{lines:#?}"
    );
    assert!(lines[0].starts_with(
        "[-T][-e][none][-o][BatchMode=yes][-o][ConnectTimeout=15][-o][ServerAliveInterval=15]\
         [-o][ServerAliveCountMax=3][-o][ClearAllForwardings=yes][-o][PermitLocalCommand=no]\
         [--][devbox][sh -c '"
    ));
    for needle in ["pwned", "evil", "`id`", "$(id)", "a;b"] {
        assert!(
            !lines[0].contains(needle),
            "{needle} reached ssh: {}",
            lines[0]
        );
    }
    assert!(!remote.root.path().join("home/pwned").exists());

    for host in ["-x", "a;b", "-oProxyCommand=sh", "a b"] {
        assert!(host.parse::<HostAlias>().is_err(), "{host}");
        let text = format!("[remote.hosts.\"{host}\"]\n");
        assert!(
            Config::parse(&text, Path::new("config.toml")).is_err(),
            "{host}"
        );
    }
}
