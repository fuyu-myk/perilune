use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use perilune_client::{
    ClientError, Connection, SessionEntry, SessionReceiver, SessionSender, SpawnOptions,
    list_sessions, live_sessions, prune_stale, spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{AgentStatus, AttachRequest, HostMessage, OwnerToken, SessionId, WinSize};

const WAIT: Duration = Duration::from_secs(10);

struct Sandbox {
    _root: tempfile::TempDir,
    paths: Paths,
    spawned: std::cell::RefCell<Vec<SessionId>>,
}

/// Sessions outlive their clients by design, so a failing test must end its own.
impl Drop for Sandbox {
    fn drop(&mut self) {
        for id in self.spawned.borrow().iter() {
            if let Ok(connection) = Connection::open(&self.paths, *id) {
                connection.kill().ok();
            }
        }
    }
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().to_path_buf();
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(base.clone()),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            "PERILUNE_DATA_DIR" => Some(base.join("data")),
            "PERILUNE_CACHE_DIR" => Some(base.join("cache")),
            _ => None,
        })
        .unwrap();
        Self {
            _root: root,
            paths,
            spawned: std::cell::RefCell::default(),
        }
    }

    fn spawn(&self, command: &[&str]) -> SessionId {
        self.spawn_with(command, false)
    }

    fn spawn_with(&self, command: &[&str], ephemeral: bool) -> SessionId {
        let mut options = SpawnOptions::new(WinSize::cells(80, 24));
        options.ephemeral = ephemeral;
        options.command = command.iter().map(Into::into).collect();
        options.login = false;
        options.cwd = Some(PathBuf::from("/"));
        options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
        let id = spawn_host(&self.paths, &options).unwrap();
        self.spawned.borrow_mut().push(id);
        id
    }

    fn attach(&self, id: SessionId) -> (SessionSender, mpsc::Receiver<HostMessage>) {
        let request = AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) = Connection::open(&self.paths, id)
            .unwrap()
            .attach(request)
            .unwrap();
        (sender, pump(receiver))
    }

    fn attach_as(
        &self,
        id: SessionId,
        owner: OwnerToken,
        take: bool,
    ) -> perilune_client::Result<(SessionSender, mpsc::Receiver<HostMessage>)> {
        let request = AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) =
            Connection::open(&self.paths, id)?.attach_as(request, owner, take)?;
        Ok((sender, pump(receiver)))
    }
}

fn wait_for_elsewhere(messages: &mpsc::Receiver<HostMessage>) {
    let deadline = Instant::now() + WAIT;
    loop {
        match messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(HostMessage::AttachedElsewhere) => return,
            Ok(_) => {}
            Err(_) => panic!("the client was never told"),
        }
    }
}

fn pump(mut receiver: SessionReceiver) -> mpsc::Receiver<HostMessage> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(Some(message)) = receiver.recv() {
            if tx.send(message).is_err() {
                break;
            }
        }
    });
    rx
}

fn read_until(messages: &mpsc::Receiver<HostMessage>, needle: &str) -> String {
    let deadline = Instant::now() + WAIT;
    let mut seen = String::new();
    while !seen.contains(needle) {
        let left = deadline.saturating_duration_since(Instant::now());
        match messages.recv_timeout(left) {
            Ok(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes)) => {
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(_) => {}
            Err(_) => panic!("never saw {needle:?}; got {seen:?}"),
        }
    }
    seen
}

fn wait_for_exit(messages: &mpsc::Receiver<HostMessage>) -> Option<i32> {
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match messages.recv_timeout(left) {
            Ok(HostMessage::Exited(status)) => return status.code,
            Ok(_) => {}
            Err(_) => panic!("session never exited"),
        }
    }
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "condition never became true");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sessions_survive_detach_and_redraw_on_reattach() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);

    let (sender, messages) = sandbox.attach(id);
    sender.input(b"echo answer=$((6*7))\n").unwrap();
    read_until(&messages, "answer=42");
    sender.detach().unwrap();

    wait_until(|| {
        live_sessions(&sandbox.paths)
            .unwrap()
            .iter()
            .any(|info| info.id == id && !info.attached)
    });

    let (sender, messages) = sandbox.attach(id);
    read_until(&messages, "answer=42");
    sender.input(b"exit 7\n").unwrap();
    assert_eq!(wait_for_exit(&messages), Some(7));
    wait_until(|| !sandbox.paths.socket_path(id.as_str()).exists());
}

#[test]
fn a_new_attach_takes_over_from_the_previous_client() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let (_first, first_messages) = sandbox.attach(id);
    let (second, _second_messages) = sandbox.attach(id);
    let deadline = Instant::now() + WAIT;
    loop {
        match first_messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(HostMessage::AttachedElsewhere) => break,
            Ok(_) => {}
            Err(_) => panic!("the first client was never told"),
        }
    }
    second.input(b"exit\n").unwrap();
}

#[test]
fn a_client_coming_back_takes_over_only_from_its_own_lost_link() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = OwnerToken::random().unwrap();
    let (lost, lost_messages) = sandbox
        .attach_as(id, owner, false)
        .expect("a session nobody has attached takes any owner");
    drop((lost, lost_messages));

    let (_back, back_messages) = sandbox
        .attach_as(id, owner, false)
        .expect("its own lost link is taken over");
    // Then the session is taken up elsewhere, as `peri attach` does.
    let (desktop, _desktop_messages) = sandbox.attach(id);
    wait_for_elsewhere(&back_messages);

    assert!(matches!(
        sandbox.attach_as(id, owner, false),
        Err(ClientError::Taken)
    ));
    let stranger = OwnerToken::random().unwrap();
    assert!(matches!(
        sandbox.attach_as(id, stranger, false),
        Err(ClientError::Taken)
    ));
    sandbox
        .attach_as(id, owner, true)
        .expect("taking it over on purpose");
    desktop.input(b"exit\n").ok();
}

#[test]
fn the_host_answers_terminal_queries_while_detached() {
    let sandbox = Sandbox::new();
    let script = "stty -icanon -echo; printf '\\033[c'; IFS= read -r -d c reply; printf 'reply=%s\\n' \"${reply#?}\"; sleep 30";
    let id = sandbox.spawn(&["/bin/bash", "-c", script]);
    std::thread::sleep(Duration::from_millis(300));
    let (sender, messages) = sandbox.attach(id);
    read_until(&messages, "reply=[?62;4;22");
    sender.input(b"\x03").unwrap();
}

#[test]
fn an_ephemeral_session_ends_when_its_client_goes() {
    let sandbox = Sandbox::new();
    let detached = sandbox.spawn_with(&["/bin/sh", "-c", "sleep 600"], true);
    let (sender, _messages) = sandbox.attach(detached);
    sender.detach().unwrap();
    wait_until(|| !sandbox.paths.socket_path(detached.as_str()).exists());

    let dropped = sandbox.spawn_with(&["/bin/sh", "-c", "sleep 600"], true);
    let request = AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(perilune_proto::AttachRole::Owner),
    };
    let halves = Connection::open(&sandbox.paths, dropped)
        .unwrap()
        .attach(request)
        .unwrap();
    drop(halves);
    wait_until(|| !sandbox.paths.socket_path(dropped.as_str()).exists());
}

#[test]
fn kill_ends_the_session_and_its_jobs() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh", "-c", "sleep 600"]);
    let info = Connection::open(&sandbox.paths, id)
        .unwrap()
        .query_info()
        .unwrap();
    assert_eq!(info.id, id);
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .kill()
        .unwrap();
    wait_until(|| live_sessions(&sandbox.paths).unwrap().is_empty());
}

#[test]
fn renaming_is_visible_to_other_clients() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh", "-c", "sleep 600"]);
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .rename(Some("build".parse().unwrap()))
        .unwrap();
    let info = Connection::open(&sandbox.paths, id)
        .unwrap()
        .query_info()
        .unwrap();
    assert_eq!(info.name.unwrap().as_str(), "build");
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .kill()
        .unwrap();
}

#[test]
fn a_session_names_its_machine_after_its_mark_key() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh", "-c", "sleep 600"]);
    let mut connection = Connection::open(&sandbox.paths, id).unwrap();
    connection.mark_key().unwrap();
    let names = connection.local_names().unwrap();
    assert_eq!(names, [perilune_pty::nodename()]);
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .kill()
        .unwrap();
}

#[test]
fn clients_that_are_not_attached_can_type_into_a_session() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh", "-c", "read line; echo \"got:$line\"; sleep 30"]);
    let mut connection = Connection::open(&sandbox.paths, id).unwrap();
    let shell = i32::try_from(connection.info().shell_pid).unwrap();
    let refused = connection.type_bytes(Some(shell + 1), b"wrong\r");
    assert!(
        matches!(refused, Err(perilune_client::ClientError::Refused(_))),
        "{refused:?}"
    );
    connection.type_bytes(Some(shell), b"hello\r").unwrap();
    wait_until(|| {
        let (_, snapshot) = Connection::open(&sandbox.paths, id)
            .unwrap()
            .peek()
            .unwrap();
        String::from_utf8_lossy(&snapshot).contains("got:hello")
    });
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .kill()
        .unwrap();
}

fn spawn_typing(sandbox: &Sandbox, script: &str, typed: &str) -> SessionId {
    let mut options = SpawnOptions::new(WinSize::cells(80, 24));
    options.command = ["/bin/sh", "-c", script].iter().map(Into::into).collect();
    options.login = false;
    options.cwd = Some(PathBuf::from("/"));
    options.typed_command = Some(typed.into());
    options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
    let id = spawn_host(&sandbox.paths, &options).unwrap();
    sandbox.spawned.borrow_mut().push(id);
    id
}

#[test]
fn a_startup_command_is_typed_at_the_first_prompt() {
    let sandbox = Sandbox::new();
    let script = "printf '\\033]133;A\\033\\\\'; read line; echo \"got:$line\"; sleep 30";
    let id = spawn_typing(&sandbox, script, "make -j4");
    // Timed from when the host reports the shell running, so a slow start does not count.
    let started = Instant::now();
    let (_sender, messages) = sandbox.attach(id);
    read_until(&messages, "got:make -j4");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "typed at the prompt, not after the wait for shells without markers"
    );
}

#[test]
fn a_shell_without_prompt_markers_gets_the_command_after_a_wait() {
    let sandbox = Sandbox::new();
    let script = "read line; echo \"got:$line ${PERILUNE_TYPED_COMMAND:-hidden}\"; sleep 30";
    let id = spawn_typing(&sandbox, script, "ls -la");
    let (_sender, messages) = sandbox.attach(id);
    read_until(&messages, "got:ls -la hidden");
}

#[test]
fn last_output_is_captured_between_shell_markers() {
    let sandbox = Sandbox::new();
    let script = "printf '\\033]133;C;cmdline_url=ls\\033\\\\'; echo first; printf 'loading\\r\\033[Kdone\\n'; printf '\\033]133;D;0\\033\\\\'; sleep 30";
    let id = sandbox.spawn(&["/bin/sh", "-c", script]);
    let mut output = None;
    wait_until(|| {
        output = Connection::open(&sandbox.paths, id)
            .unwrap()
            .last_output()
            .unwrap();
        output.is_some()
    });
    assert_eq!(output.unwrap(), "first\ndone");
    Connection::open(&sandbox.paths, id)
        .unwrap()
        .kill()
        .unwrap();
}

#[test]
fn stale_sockets_are_listed_and_pruned() {
    let sandbox = Sandbox::new();
    let run = sandbox.paths.private_run_dir().unwrap().to_path_buf();
    drop(UnixListener::bind(run.join("abcdefgh.sock")).unwrap());
    let stale = vec![SessionEntry::Stale("abcdefgh".parse().unwrap())];
    wait_until(|| list_sessions(&sandbox.paths).unwrap() == stale);
    assert_eq!(prune_stale(&sandbox.paths).unwrap().len(), 1);
    assert!(list_sessions(&sandbox.paths).unwrap().is_empty());
}

#[test]
fn detached_sessions_end_after_the_configured_timeout() {
    let sandbox = Sandbox::new();
    let config = &sandbox.paths.config_file;
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, "[session]\ndetached_timeout = \"1s\"\n").unwrap();
    let id = sandbox.spawn(&["/bin/sh", "-c", "sleep 600"]);
    assert!(Connection::open(&sandbox.paths, id).is_ok());
    wait_until(|| live_sessions(&sandbox.paths).unwrap().is_empty());
}

#[test]
fn sockets_that_answer_badly_are_never_pruned() {
    let sandbox = Sandbox::new();
    let run = sandbox.paths.private_run_dir().unwrap().to_path_buf();
    let socket = run.join("bbbbbbbb.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            std::io::Write::write_all(&mut stream, &[0, 0, 0, 1, 0xff]).ok();
        }
    });
    let entries = list_sessions(&sandbox.paths).unwrap();
    assert!(
        matches!(entries.as_slice(), [SessionEntry::Unreachable { .. }]),
        "{entries:?}"
    );
    assert!(prune_stale(&sandbox.paths).unwrap().is_empty());
    assert!(socket.exists());
}

/// Output too soon after the last look at the foreground job is looked at again once the
/// gap has passed, so an agent that prints as it starts and then waits is still found.
#[test]
fn an_agent_that_starts_and_goes_quiet_is_found() {
    let sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/bash", "--norc", "--noprofile"]);
    let (sender, messages) = sandbox.attach(id);
    sender.input(b"echo answer=$((6*7))\n").unwrap();
    read_until(&messages, "answer=42");
    // Named claude by its argv[0], as a copy of bash would be killed on macOS.
    let agent = "(exec -a claude /bin/bash -c 'echo agent=$((6*7)); read -r line')\n";
    sender.input(agent.as_bytes()).unwrap();
    read_until(&messages, "agent=42");
    let status = sandbox.paths.agent_status_path(id.as_str());
    wait_until(|| {
        std::fs::read(&status)
            .ok()
            .and_then(|json| serde_json::from_slice::<AgentStatus>(&json).ok())
            .is_some_and(|status| status.program == "claude")
    });
}
