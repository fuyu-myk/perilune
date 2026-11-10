//! Viewers watch a session without taking it over, and type only while the owner lets them.

use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use perilune_client::{
    ClientError, Connection, SessionReceiver, SessionSender, SpawnOptions, spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, SessionId, ViewerId, Viewers, WinSize,
    read_frame, write_frame,
};
use serde::Serialize;

const WAIT: Duration = Duration::from_secs(10);
/// Long enough for anything the host would send to have arrived.
const QUIET: Duration = Duration::from_millis(400);

struct Sandbox {
    _root: tempfile::TempDir,
    paths: Paths,
    spawned: Vec<SessionId>,
}

/// Sessions outlive their clients by design, so a failing test must end its own.
impl Drop for Sandbox {
    fn drop(&mut self) {
        for id in &self.spawned {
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
            spawned: Vec::new(),
        }
    }

    fn spawn(&mut self, command: &[&str]) -> SessionId {
        let mut options = SpawnOptions::new(WinSize::cells(80, 24));
        options.command = command.iter().map(Into::into).collect();
        options.login = false;
        options.cwd = Some(PathBuf::from("/"));
        options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
        let id = spawn_host(&self.paths, &options).unwrap();
        self.spawned.push(id);
        id
    }

    fn owner(&self, id: SessionId) -> Client {
        let request = AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(AttachRole::Owner),
        };
        let (sender, receiver) = Connection::open(&self.paths, id)
            .unwrap()
            .attach(request)
            .unwrap();
        Client::new(sender, receiver)
    }

    fn viewer(&self, id: SessionId, label: &str) -> Client {
        let (sender, receiver) = Connection::open(&self.paths, id)
            .unwrap()
            .view(label, false)
            .unwrap();
        Client::new(sender, receiver)
    }

    fn size_of(&self, id: SessionId) -> WinSize {
        Connection::open(&self.paths, id).unwrap().peek().unwrap().0
    }

    /// Types into the session from a connection that is neither owner nor viewer.
    fn type_in(&self, id: SessionId, bytes: &[u8]) {
        Connection::open(&self.paths, id)
            .unwrap()
            .type_bytes(None, bytes)
            .unwrap();
    }
}

struct Client {
    sender: SessionSender,
    messages: mpsc::Receiver<HostMessage>,
}

impl Client {
    fn new(sender: SessionSender, mut receiver: SessionReceiver) -> Self {
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(message)) = receiver.recv() {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Self { sender, messages }
    }

    fn send(&self, message: &ClientMessage) {
        self.sender.send(message).unwrap();
    }

    /// Everything up to `needle`, with what else came on the way.
    fn read_until(&self, needle: &str) -> (String, Vec<HostMessage>) {
        let deadline = Instant::now() + WAIT;
        let mut seen = String::new();
        let mut others = Vec::new();
        while !seen.contains(needle) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.messages.recv_timeout(left) {
                Ok(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes)) => {
                    seen.push_str(&String::from_utf8_lossy(&bytes));
                }
                Ok(other) => others.push(other),
                Err(_) => panic!("never saw {needle:?}; got {seen:?} and {others:?}"),
            }
        }
        (seen, others)
    }

    /// The first message `wanted` picks, skipping the rest.
    fn wait_for<T>(&self, what: &str, wanted: impl Fn(HostMessage) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.messages.recv_timeout(left) {
                Ok(message) => {
                    if let Some(found) = wanted(message) {
                        return found;
                    }
                }
                Err(_) => panic!("never got {what}"),
            }
        }
    }

    fn viewers(&self, wanted: impl Fn(&Viewers) -> bool) -> Viewers {
        self.wait_for("the viewers", |message| match message {
            HostMessage::Viewers(viewers) if wanted(&viewers) => Some(viewers),
            _ => None,
        })
    }

    fn control(&self) -> bool {
        self.wait_for("control", |message| match message {
            HostMessage::Control(held) => Some(held),
            _ => None,
        })
    }

    /// Whatever arrives until things go quiet.
    fn drain(&self) -> Vec<HostMessage> {
        let mut got = Vec::new();
        while let Ok(message) = self.messages.recv_timeout(QUIET) {
            got.push(message);
        }
        got
    }
}

fn only_viewer(viewers: &Viewers) -> ViewerId {
    assert_eq!(viewers.count(), 1, "{viewers:?}");
    viewers.list[0].id
}

#[test]
fn a_viewer_gets_the_owners_size_then_the_snapshot_then_output() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    owner.send(&ClientMessage::Input(b"echo before=$((6*7))\n".to_vec()));
    owner.read_until("before=42");

    let viewer = sandbox.viewer(id, "peri view");
    let first = viewer.wait_for("the size", |message| match message {
        HostMessage::SessionSize(size) => Some(size),
        HostMessage::Snapshot(_) | HostMessage::SnapshotDone => {
            panic!("the snapshot came before the size")
        }
        _ => None,
    });
    assert_eq!((first.cols, first.rows), (80, 24));
    viewer.read_until("before=42");
    owner.send(&ClientMessage::Input(b"echo after=$((6*8))\n".to_vec()));
    viewer.read_until("after=48");

    owner.send(&ClientMessage::Resize(WinSize::cells(100, 30)));
    let resized = viewer.wait_for("the new size", |message| match message {
        HostMessage::SessionSize(size) => Some(size),
        _ => None,
    });
    assert_eq!((resized.cols, resized.rows), (100, 30));
}

#[test]
fn a_viewer_cannot_type_resize_rename_or_end_the_session() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    viewer.send(&ClientMessage::Input(b"echo leaked-input\n".to_vec()));
    viewer.send(&ClientMessage::Type {
        group: None,
        bytes: b"echo leaked-type\n".to_vec(),
    });
    viewer.send(&ClientMessage::Resize(WinSize::cells(120, 40)));
    viewer.send(&ClientMessage::Rename(Some("taken".parse().unwrap())));
    viewer.send(&ClientMessage::GrantControl(ViewerId(0)));
    viewer.send(&ClientMessage::Kill);
    let refusals = viewer.drain();
    assert!(
        refusals
            .iter()
            .filter(|message| matches!(message, HostMessage::Error(_)))
            .count()
            == 2,
        "typing and renaming are answered: {refusals:?}"
    );

    owner.send(&ClientMessage::Input(b"echo owner=$((6*7))\n".to_vec()));
    let (seen, _) = owner.read_until("owner=42");
    assert!(!seen.contains("leaked"), "{seen:?}");
    let size = sandbox.size_of(id);
    assert_eq!((size.cols, size.rows), (80, 24));
    let info = Connection::open(&sandbox.paths, id)
        .unwrap()
        .query_info()
        .unwrap();
    assert_eq!(info.name, None);
}

#[test]
fn a_new_owner_displaces_the_last_but_viewers_stay() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let first = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "Perilune window");
    first.viewers(|viewers| viewers.count() == 1);

    let second = sandbox.owner(id);
    first.wait_for("being displaced", |message| {
        matches!(message, HostMessage::AttachedElsewhere).then_some(())
    });
    let viewers = second.viewers(|_| true);
    assert_eq!(viewers.list[0].label, "Perilune window");
    second.send(&ClientMessage::Input(b"echo second=$((6*7))\n".to_vec()));
    viewer.read_until("second=42");
}

#[test]
fn control_passes_to_a_viewer_and_back() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    let joined = owner.viewers(|viewers| viewers.count() == 1);
    let viewer_id = only_viewer(&joined);
    assert_eq!(joined.control, None);

    owner.send(&ClientMessage::GrantControl(viewer_id));
    assert!(viewer.control());
    owner.viewers(|viewers| viewers.control == Some(viewer_id));
    owner.send(&ClientMessage::Input(b"echo dropped-owner\n".to_vec()));
    let elsewhere = Connection::open(&sandbox.paths, id)
        .unwrap()
        .type_bytes(None, b"echo dropped-elsewhere\n");
    assert!(
        matches!(elsewhere, Err(ClientError::Refused(_))),
        "one typist: {elsewhere:?}"
    );
    viewer.send(&ClientMessage::Input(b"echo viewer=$((6*7))\n".to_vec()));
    let (seen, _) = owner.read_until("viewer=42");

    owner.send(&ClientMessage::TakeControl);
    assert!(!viewer.control());
    owner.viewers(|viewers| viewers.control.is_none());
    viewer.send(&ClientMessage::Input(b"echo dropped-viewer\n".to_vec()));
    owner.send(&ClientMessage::Input(b"echo owner=$((6*7))\n".to_vec()));
    let (later, _) = owner.read_until("owner=42");
    let all = seen + &later;
    assert!(!all.contains("dropped"), "{all:?}");
}

#[test]
fn control_returns_to_the_owner_when_its_viewer_leaves() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    owner.send(&ClientMessage::GrantControl(viewer_id));
    assert!(viewer.control());
    viewer.sender.detach().unwrap();
    let left = owner.viewers(|viewers| viewers.count() == 0);
    assert_eq!(left.control, None);
    owner.send(&ClientMessage::Input(b"echo back=$((6*7))\n".to_vec()));
    owner.read_until("back=42");
}

#[test]
fn the_owner_can_disconnect_a_viewer() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    owner.send(&ClientMessage::DisconnectViewer(viewer_id));
    viewer.wait_for("being dismissed", |message| {
        matches!(message, HostMessage::Dismissed).then_some(())
    });
    owner.viewers(|viewers| viewers.count() == 0);
    let deadline = Instant::now() + WAIT;
    loop {
        match viewer.messages.recv_timeout(QUIET) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {
                assert!(Instant::now() < deadline, "the viewer stayed connected")
            }
        }
    }
}

#[test]
fn a_viewer_that_detaches_is_not_heard_again() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let _owner = sandbox.owner(id);
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    let watch = ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(AttachRole::Viewer {
            label: "peri view".into(),
        }),
    });
    write_frame(&mut stream, &watch).unwrap();
    write_frame(&mut stream, &ClientMessage::Detach).unwrap();
    // Sent on a connection the host has let go, so it may not even arrive.
    write_frame(&mut stream, &ClientMessage::Kill).ok();
    write_frame(
        &mut stream,
        &ClientMessage::Rename(Some("taken".parse().unwrap())),
    )
    .ok();
    std::thread::sleep(QUIET);
    let info = Connection::open(&sandbox.paths, id)
        .unwrap()
        .query_info()
        .unwrap();
    assert_eq!(info.name, None, "the session runs on, unrenamed");
}

/// A session that asks the terminal for its attributes each time a line is typed, and
/// prints how many answers came back within a second.
const COUNTS_REPLIES: &str = r#"stty -icanon -echo; n=0
while IFS= read -r line; do
  printf '\033[c'; got=''
  while IFS= read -r -t 1 -d c part; do got="$got+"; done
  n=$((n+1)); printf 'round%s=%s;\n' "$n" "${#got}"
done"#;

/// Answers each attribute query in what it reads, as the app does.
fn answering(client: &Client, round: u32) {
    let needle = format!("round{round}=");
    let deadline = Instant::now() + WAIT;
    let mut seen = String::new();
    while !seen.contains(&needle) {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.messages.recv_timeout(left) {
            Ok(HostMessage::Output(bytes)) => {
                if bytes.windows(3).any(|window| window == b"\x1b[c") {
                    client.sender.input(b"\x1b[?1;2c").unwrap();
                }
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(_) => {}
            Err(_) => panic!("never saw {needle:?}; got {seen:?}"),
        }
    }
}

fn replies_in(viewer: &Client, round: u32) -> String {
    let needle = format!("round{round}=");
    let answered = |text: &str| {
        text.find(&needle)
            .and_then(|at| text[at + needle.len()..].split_once(';'))
            .map(|(count, _)| count.to_owned())
    };
    let (mut seen, _) = viewer.read_until(&needle);
    while answered(&seen).is_none() {
        seen.push_str(&viewer.read_until(";").0);
    }
    answered(&seen).unwrap_or_default()
}

#[test]
fn terminal_queries_are_answered_exactly_once() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/bash", "--norc", "--noprofile", "-c", COUNTS_REPLIES]);
    std::thread::sleep(Duration::from_millis(300));
    let viewer = sandbox.viewer(id, "peri view");

    sandbox.type_in(id, b"go\n");
    assert_eq!(replies_in(&viewer, 1), "1", "the host, with viewers alone");

    let owner = sandbox.owner(id);
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    sandbox.type_in(id, b"go\n");
    let (tx, done) = mpsc::channel();
    let owner = std::thread::spawn(move || {
        answering(&owner, 2);
        tx.send(()).unwrap();
        owner
    });
    assert_eq!(replies_in(&viewer, 2), "1", "the owner");
    done.recv().unwrap();
    let owner = owner.join().unwrap();

    owner.send(&ClientMessage::GrantControl(viewer_id));
    viewer.control();
    viewer.send(&ClientMessage::Input(b"go\n".to_vec()));
    let owner = std::thread::spawn(move || {
        answering(&owner, 3);
        owner
    });
    assert_eq!(
        replies_in(&viewer, 3),
        "1",
        "the host, while a viewer types"
    );
    let owner = owner.join().unwrap();

    owner.send(&ClientMessage::TakeControl);
    assert!(!viewer.control());
    sandbox.type_in(id, b"go\n");
    let owner = std::thread::spawn(move || answering(&owner, 4));
    assert_eq!(replies_in(&viewer, 4), "1", "the owner again");
    owner.join().unwrap();
}

/// What clients from before roles sent to attach.
#[derive(Serialize)]
enum OldClientMessage {
    #[allow(dead_code)]
    Hello { magic: [u8; 4], version: u16 },
    Attach {
        size: WinSize,
        env: Vec<(String, String)>,
        replay_scrollback: bool,
    },
}

/// Reads host messages off a raw socket until `needle` shows, returning everything.
fn raw_until(stream: &mut UnixStream, needle: &str) -> (String, Vec<HostMessage>) {
    let mut seen = String::new();
    let mut others = Vec::new();
    while !seen.contains(needle) {
        match read_frame::<_, HostMessage>(stream) {
            Ok(Some(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes))) => {
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(Some(other)) => others.push(other),
            other => panic!("never saw {needle:?}; got {seen:?}, then {other:?}"),
        }
    }
    (seen, others)
}

#[test]
fn an_attach_without_a_role_behaves_as_before() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    assert!(matches!(
        read_frame::<_, HostMessage>(&mut stream).unwrap(),
        Some(HostMessage::Welcome { .. })
    ));
    let attach = OldClientMessage::Attach {
        size: WinSize::cells(90, 20),
        env: Vec::new(),
        replay_scrollback: false,
    };
    write_frame(&mut stream, &attach).unwrap();
    wait_for_width(&sandbox, id, 90);

    let viewer = sandbox.viewer(id, "peri view");
    write_frame(
        &mut stream,
        &ClientMessage::Input(b"echo old=$((6*7))\n".to_vec()),
    )
    .unwrap();
    let (_, others) = raw_until(&mut stream, "old=42");
    viewer.read_until("old=42");
    viewer.sender.detach().unwrap();
    write_frame(
        &mut stream,
        &ClientMessage::Input(b"echo gone=$((6*7))\n".to_vec()),
    )
    .unwrap();
    let (_, later) = raw_until(&mut stream, "gone=42");
    let news: Vec<_> = others
        .into_iter()
        .chain(later)
        .filter(|message| !matches!(message, HostMessage::SnapshotDone))
        .collect();
    assert!(news.is_empty(), "it hears nothing it cannot read: {news:?}");

    write_frame(&mut stream, &ClientMessage::Resize(WinSize::cells(70, 22))).unwrap();
    wait_for_width(&sandbox, id, 70);
}

fn wait_for_width(sandbox: &Sandbox, id: SessionId, columns: u16) {
    let deadline = Instant::now() + WAIT;
    while sandbox.size_of(id).cols != columns {
        assert!(Instant::now() < deadline, "never {columns} columns wide");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_host_that_predates_viewers_cannot_be_watched() {
    let sandbox = Sandbox::new();
    let run = sandbox.paths.private_run_dir().unwrap().to_path_buf();
    let listener = UnixListener::bind(run.join("cccccccc.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            // Greets, then ends the connection on a message it cannot read.
            if read_frame::<_, ClientMessage>(&mut stream).is_ok() {
                let info = perilune_proto::SessionInfo {
                    id: "cccccccc".parse().unwrap(),
                    name: None,
                    host_pid: 1,
                    shell_pid: 1,
                    cwd: None,
                    title: None,
                    created_unix: 0,
                    attached: true,
                    foreground: None,
                };
                let welcome = HostMessage::Welcome { version: 1, info };
                write_frame(&mut stream, &welcome).ok();
                stream.flush().ok();
                read_frame::<_, ClientMessage>(&mut stream).ok();
            }
        }
    });
    let connection = Connection::open(&sandbox.paths, "cccccccc".parse().unwrap()).unwrap();
    let refused = connection.view("peri view", false);
    assert!(
        matches!(refused, Err(ClientError::CannotWatch)),
        "{:?}",
        refused.err()
    );
}
