//! Remote sessions through a fake ssh, set as `remote.ssh`, that runs the far side on this
//! machine with a home and runtime directory of its own. Skipped when peri is missing.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use perilune_client::{ClientError, Connection, RemoteError, SshSettings, live_sessions};
use perilune_config::{Config, Paths};
use perilune_proto::{
    AttachRequest, ClientMessage, HostAlias, HostMessage, OwnerToken, PROTOCOL_VERSION,
    PROXY_MAGIC, ProxyHello, ProxyRequest, RemoteSpawn, SessionId, WinSize, encode,
};
use support::{CELL_HEIGHT, CELL_WIDTH, COLUMNS, ROWS, VirtualTerminal, peri_built};

const WAIT: Duration = Duration::from_secs(15);

/// Skips options up to `--`, notes the command line and its own pid, then runs the
/// remote command as a login shell would, in the far side's environment alone. `auth`
/// refuses the keys, `noperi` has no peri, `old` has a peri from before this protocol and
/// `junk` prints a lot before the proxy starts.
const FAKE_SSH: &str = r#"#!/bin/sh
for a in "$@"; do printf '[%s]' "$a"; done >> "$R/argv"
echo >> "$R/argv"
echo $$ > "$R/ssh.pid"
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift
host=$1
cmd=$2
path="$BIN:/usr/bin:/bin"
case $host in
auth)
    echo "me@auth: Permission denied (publickey,password)." >&2
    exit 255
    ;;
noperi) path=/usr/bin:/bin ;;
old) path="$R/old:/usr/bin:/bin" ;;
esac
if [ "$host" = junk ]; then
    i=0
    while [ $i -lt 300 ]; do
        echo "Last login: a motd line that goes on for a while, number $i"
        i=$((i + 1))
    done
    printf 'not quite \000PERIPX the greeting\n'
fi
exec env -i HOME="$R/home" PERILUNE_RUNTIME_DIR="$R/run" PATH="$path" \
    sh -c "exec $cmd"
"#;

/// The far side of a fake ssh, whose sessions are ended when it goes.
struct Remote {
    root: tempfile::TempDir,
    config: Config,
}

impl Remote {
    fn new() -> Option<Self> {
        if !peri_built("remote") {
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
                role: Some(perilune_proto::AttachRole::Owner),
            })
            .unwrap();
        (
            VirtualTerminal::over(&self.paths(), id, sender, receiver),
            id,
        )
    }

    /// Attaches session `id` over ssh as `owner`, taking it from whoever has it if `take`.
    fn attach_as(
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

    /// Each command line the fake ssh was run with, one per run.
    fn command_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("argv"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Gives `old` a peri that greets with protocol 0, as one from before this would.
    fn install_old_peri(&self) {
        let old = self.root.path().join("old");
        std::fs::create_dir_all(&old).unwrap();
        let hello = self.root.path().join("old-hello");
        let mut greeting = PROXY_MAGIC.to_vec();
        greeting.extend(encode(&("0.0.9", 0u16, 1u16)).unwrap());
        std::fs::write(&hello, greeting).unwrap();
        let peri = old.join("peri");
        std::fs::write(&peri, format!("#!/bin/sh\ncat '{}'\n", hello.display())).unwrap();
        std::fs::set_permissions(&peri, std::fs::Permissions::from_mode(0o755)).unwrap();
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

    let (mut second, again) = remote.attach("devbox", ProxyRequest::Attach { id, or_spawn: None });
    assert_eq!(again, id);
    second.wait_for("still-here");
    drop(first);
}

#[test]
fn coming_back_over_ssh_never_takes_the_session_from_whoever_took_it_up() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (mut first, id) = remote.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);
    first.lose();
    let owner = OwnerToken::random().unwrap();
    let mut pane = remote
        .attach_as(id, owner, true)
        .expect("the pane attaches");
    pane.type_line("printf '%s-%s\\n' typed here");
    pane.wait_for("typed-here");
    pane.lose();

    let mut back = remote
        .attach_as(id, owner, false)
        .expect("its own lost link is taken over");
    back.wait_for("typed-here");
    back.lose();
    // `peri attach` on the host takes the session up meanwhile.
    let (desktop, _) = Connection::open(&remote.paths(), id)
        .unwrap()
        .attach(AttachRequest {
            size: size(),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        })
        .unwrap();
    assert!(matches!(
        remote.attach_as(id, owner, false),
        Err(ClientError::Taken)
    ));
    let mut reattached = remote
        .attach_as(id, owner, true)
        .expect("Reattach takes it back");
    reattached.wait_for("typed-here");
    drop(desktop);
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
        or_spawn: None,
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
         [-o][ServerAliveCountMax=3][-o][ClearAllForwardings=yes][-o][PermitLocalCommand=no][-o][ControlMaster=no]\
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

fn remote_error(result: perilune_client::Result<(Connection, ProxyHello)>) -> RemoteError {
    match result {
        Err(ClientError::Remote(err)) => err,
        Err(other) => panic!("not a remote error: {other:?}"),
        Ok(_) => panic!("connected"),
    }
}

fn uname(flag: &str) -> String {
    let out = std::process::Command::new("uname")
        .arg(flag)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_host_without_peri_says_what_to_install_for_its_system() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let usual = ["/opt/homebrew/bin/peri", "/usr/local/bin/peri"];
    if usual.iter().any(|path| Path::new(path).exists()) {
        eprintln!("skipping: peri is installed where the far side looks for it");
        return;
    }
    let err = remote_error(remote.connect("noperi", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::NotInstalled { .. }), "{err:?}");
    assert!(!err.retryable());
    let said = err.to_string();
    let system = format!("({} {})", uname("-s"), uname("-m"));
    assert!(
        said.starts_with("Perilune isn't installed on noperi "),
        "{said}"
    );
    assert!(said.contains(&system), "{said}");
    assert!(said.contains("[remote.hosts.\"noperi\"]"), "{said}");
}

#[test]
fn refused_keys_are_an_auth_error_not_tried_again() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let err = remote_error(remote.connect("auth", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::Auth { .. }), "{err:?}");
    assert!(!err.retryable());
    assert!(err.to_string().contains("ssh-copy-id auth"), "{err}");
}

#[test]
fn a_peri_from_before_this_protocol_is_refused_by_both_versions() {
    let Some(remote) = Remote::new() else {
        return;
    };
    remote.install_old_peri();
    let err = remote_error(remote.connect("old", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::Incompatible { .. }), "{err:?}");
    assert!(!err.retryable());
    let said = err.to_string();
    assert!(
        said.contains("Perilune 0.0.9 (protocol 0, proxy 1)"),
        "{said}"
    );
    assert!(
        said.contains(&format!("(protocol {PROTOCOL_VERSION}, proxy ")),
        "{said}"
    );
}

#[test]
fn attaching_a_session_the_host_does_not_have_says_so() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let id: SessionId = "zzzzzzzz".parse().unwrap();
    let err = remote_error(remote.connect("devbox", ProxyRequest::Attach { id, or_spawn: None }));
    assert!(
        matches!(err, RemoteError::NoSession { id: missing, .. } if missing == id),
        "{err:?}"
    );
    assert!(!err.retryable());
}

#[test]
fn a_layout_pane_opens_the_session_of_its_name_there_or_starts_it_from_home() {
    let Some(remote) = Remote::new() else {
        return;
    };
    std::fs::create_dir_all(remote.root.path().join("home/srv/api")).unwrap();
    let open = || ProxyRequest::Open {
        name: "api".parse().unwrap(),
        spawn: RemoteSpawn {
            cwd: Some("~/srv/api".into()),
            ..spawn()
        },
    };
    let (mut terminal, id) = remote.attach("devbox", open());
    wait_for_prompt(&mut terminal);
    terminal.type_line("pwd");
    terminal.wait_for("home/srv/api");
    terminal.lose();

    let (_second, again) = remote.attach("devbox", open());
    assert_eq!(
        again, id,
        "the session of that name is attached, not started again"
    );
    let named = live_sessions(&remote.paths()).unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(
        named[0].name.as_ref().map(|name| name.as_str()),
        Some("api")
    );
}

#[test]
fn two_layouts_opening_one_name_at_once_start_one_session() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let open = || ProxyRequest::Open {
        name: "race".parse().unwrap(),
        spawn: spawn(),
    };
    // Both links stay up until counted, as a proxy ends a session nobody attached.
    let links: Vec<(Connection, ProxyHello)> = std::thread::scope(|scope| {
        let asks: Vec<_> = (0..2)
            .map(|_| scope.spawn(|| remote.connect("devbox", open()).unwrap()))
            .collect();
        asks.into_iter().map(|ask| ask.join().unwrap()).collect()
    });
    assert_eq!(
        links[0].0.info().id,
        links[1].0.info().id,
        "both found the one session started"
    );
    assert_eq!(live_sessions(&remote.paths()).unwrap().len(), 1);
}

#[test]
fn a_named_session_another_pane_found_outlives_the_link_that_started_it() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let open = || ProxyRequest::Open {
        name: "api".parse().unwrap(),
        spawn: spawn(),
    };
    let (started, _) = remote.connect("devbox", open()).unwrap();
    let (mut found, id) = remote.attach("devbox", open());
    assert_eq!(started.info().id, id);
    // The app that started it goes before attaching it.
    drop(started);
    std::thread::sleep(Duration::from_millis(500));
    wait_for_prompt(&mut found);
    found.type_line("printf '%s-%s\\n' still here");
    found.wait_for("still-here");
}

#[test]
fn a_new_pane_opens_a_named_session_left_detached_but_never_one_in_use() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let open = || ProxyRequest::Open {
        name: "api".parse().unwrap(),
        spawn: spawn(),
    };
    let request = || AttachRequest {
        size: size(),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(perilune_proto::AttachRole::Owner),
    };
    // A pane opens it, then its tab closes, leaving its token the last.
    let (connection, _) = remote.connect("devbox", open()).unwrap();
    let id = connection.info().id;
    let first = OwnerToken::random().unwrap();
    let (sender, receiver) = connection.attach_as(request(), first, false).unwrap();
    VirtualTerminal::over(&remote.paths(), id, sender, receiver).detach();
    let deadline = Instant::now() + WAIT;
    while Connection::open(&remote.paths(), id)
        .unwrap()
        .info()
        .attached
    {
        assert!(Instant::now() < deadline, "the host never saw the pane go");
        std::thread::sleep(Duration::from_millis(50));
    }

    // A new pane's first try takes it while nobody has it, as the app does.
    let (connection, _) = remote.connect("devbox", open()).unwrap();
    let free = !connection.info().attached;
    let second = OwnerToken::random().unwrap();
    let (_kept, _receiver) = connection.attach_as(request(), second, free).unwrap();

    let (connection, _) = remote.connect("devbox", open()).unwrap();
    let free = !connection.info().attached;
    let third = OwnerToken::random().unwrap();
    assert!(matches!(
        connection.attach_as(request(), third, free),
        Err(ClientError::Taken)
    ));
}

#[test]
fn a_session_gone_from_the_host_starts_again_in_its_folder() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let folder = remote.root.path().join("home/project");
    std::fs::create_dir_all(&folder).unwrap();
    let gone: SessionId = "zzzzzzzz".parse().unwrap();
    let request = ProxyRequest::Attach {
        id: gone,
        or_spawn: Some(RemoteSpawn {
            cwd: Some(folder.display().to_string()),
            ..spawn()
        }),
    };
    let (mut terminal, id) = remote.attach("devbox", request);
    assert_ne!(id, gone);
    wait_for_prompt(&mut terminal);
    terminal.type_line("pwd");
    terminal.wait_for("home/project");

    let again = ProxyRequest::Attach {
        id,
        or_spawn: Some(spawn()),
    };
    let (_, same) = remote.attach("devbox", again);
    assert_eq!(same, id, "a running session is attached, not started again");
}

#[test]
fn the_last_output_is_asked_for_over_the_link() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (connection, hello) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let (sender, mut receiver) = connection
        .attach(AttachRequest {
            size: size(),
            env: hello.env,
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        })
        .unwrap();
    let (tx, answers) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(Some(message)) = receiver.recv() {
            if tx.send(message).is_err() {
                break;
            }
        }
    });
    sender.send(&ClientMessage::QueryLastOutput).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match answers.recv_timeout(left) {
            Ok(HostMessage::LastOutput(_)) => break,
            Ok(_) => {}
            Err(_) => panic!("the host never answered over the link"),
        }
    }
}

#[test]
fn a_session_started_for_an_app_that_never_attached_is_ended() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (connection, _) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    assert!(remote.paths().socket_path(id.as_str()).exists());
    drop(connection);
    let deadline = Instant::now() + WAIT;
    while Connection::open(&remote.paths(), id).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the unseen session is still running"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_session_started_for_an_app_lives_on_while_someone_watches_it() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (connection, _) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    let watching = Connection::open(&remote.paths(), id)
        .unwrap()
        .view("peri view", 1, false)
        .unwrap();
    let proxy = remote.ssh_pid();
    drop(connection);
    // Once the proxy is gone, it has decided.
    let deadline = Instant::now() + WAIT;
    while !gone(proxy) {
        assert!(Instant::now() < deadline, "the proxy never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        Connection::open(&remote.paths(), id).is_ok(),
        "ended while watched"
    );
    drop(watching);
}

/// Whether process `pid` has ended, waited for or not.
fn gone(pid: i32) -> bool {
    let stat = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&stat.stdout);
    stat.trim().is_empty() || stat.trim().starts_with('Z')
}

#[test]
fn the_proxy_asks_the_mark_key_so_the_link_never_does() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (mut connection, _) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    let over_link = connection.mark_key().unwrap();
    let here = Connection::open(&remote.paths(), id)
        .unwrap()
        .mark_key()
        .unwrap();
    assert!(here.is_some());
    assert_eq!(over_link, here);
}

#[test]
fn the_proxy_asks_the_local_names_so_the_link_never_does() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (mut connection, _) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    let over_link = connection.local_names().unwrap();
    let mut here = Connection::open(&remote.paths(), id).unwrap();
    here.mark_key().unwrap();
    assert_eq!(over_link, here.local_names().unwrap());
    assert_eq!(over_link, [perilune_pty::nodename()]);
    // The link is still the session's, as no question reached its host.
    assert_eq!(connection.query_info().unwrap().id, id);
}

#[test]
fn a_stalled_proxy_is_declared_dead() {
    let Some(remote) = Remote::new() else {
        return;
    };
    let (connection, hello) = remote
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let (sender, mut receiver) = connection
        .attach(AttachRequest {
            size: size(),
            env: hello.env,
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        })
        .unwrap();
    let timings = perilune_client::Timings {
        quiet: Duration::from_millis(300),
        dead: Duration::from_millis(1500),
        dead_after_wake: Duration::from_secs(1),
    };
    sender.watch(
        timings,
        std::sync::Arc::new(perilune_client::wake::Wakes::new()),
    );
    let (tx, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            match receiver.recv() {
                Ok(Some(_)) => {}
                other => {
                    tx.send(other).ok();
                    return;
                }
            }
        }
    });
    let pid = rustix::process::Pid::from_raw(remote.ssh_pid()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::STOP).unwrap();
    let started = Instant::now();
    let ended = ended
        .recv_timeout(WAIT)
        .expect("the stalled link is never declared dead");
    assert!(
        matches!(ended, Err(ClientError::Remote(RemoteError::Silent { .. }))),
        "{ended:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(8));
}
