//! A sandbox of sessions and clients for the viewer tests.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use perilune_client::{Connection, SessionReceiver, SessionSender, SpawnOptions, spawn_host};
use perilune_config::Paths;
use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, SessionId, ViewerId, Viewers, WinSize,
};

pub const WAIT: Duration = Duration::from_secs(10);
/// Long enough for anything the host would send to have arrived.
pub const QUIET: Duration = Duration::from_millis(400);

pub struct Sandbox {
    _root: tempfile::TempDir,
    pub paths: Paths,
    pub spawned: Vec<SessionId>,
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
    pub fn new() -> Self {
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

    pub fn spawn(&mut self, command: &[&str]) -> SessionId {
        self.spawn_with(command, |_| {})
    }

    /// As `spawn`, with `adjust` changing the options first.
    pub fn spawn_with(
        &mut self,
        command: &[&str],
        adjust: impl FnOnce(&mut SpawnOptions),
    ) -> SessionId {
        let mut options = SpawnOptions::new(WinSize::cells(80, 24));
        options.command = command.iter().map(Into::into).collect();
        options.login = false;
        options.cwd = Some(PathBuf::from("/"));
        options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
        adjust(&mut options);
        let id = spawn_host(&self.paths, &options).unwrap();
        self.spawned.push(id);
        id
    }

    pub fn owner(&self, id: SessionId) -> Client {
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

    /// Attaches as `owner`, the way the app's panes do; `Taken` when turned down.
    pub fn owner_as(
        &self,
        id: SessionId,
        owner: perilune_proto::OwnerToken,
        take: bool,
    ) -> perilune_client::Result<Client> {
        let request = AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(AttachRole::Owner),
        };
        let (sender, receiver) = Connection::open(&self.paths, id)
            .unwrap()
            .attach_as(request, owner, take)?;
        Ok(Client::new(sender, receiver))
    }

    pub fn viewer(&self, id: SessionId, label: &str) -> Client {
        self.viewer_with(id, label, rand_token())
    }

    pub fn viewer_with(&self, id: SessionId, label: &str, token: u64) -> Client {
        let (sender, receiver) = Connection::open(&self.paths, id)
            .unwrap()
            .view(label, token, false)
            .unwrap();
        Client::new(sender, receiver)
    }

    /// A session whose `[session]` settings are `settings`.
    pub fn configure(&self, settings: &str) {
        let config = &self.paths.config_file;
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(config, format!("[session]\n{settings}\n")).unwrap();
    }

    pub fn alive(&self, id: SessionId) -> bool {
        perilune_client::live_sessions(&self.paths)
            .unwrap()
            .iter()
            .any(|info| info.id == id)
    }

    pub fn size_of(&self, id: SessionId) -> WinSize {
        Connection::open(&self.paths, id).unwrap().peek().unwrap().0
    }

    /// Types into the session from a connection that is neither owner nor viewer.
    pub fn type_in(&self, id: SessionId, bytes: &[u8]) {
        Connection::open(&self.paths, id)
            .unwrap()
            .type_bytes(None, bytes)
            .unwrap();
    }
}

pub struct Client {
    pub sender: SessionSender,
    pub messages: mpsc::Receiver<HostMessage>,
}

impl Client {
    pub fn new(sender: SessionSender, mut receiver: SessionReceiver) -> Self {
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

    pub fn send(&self, message: &ClientMessage) {
        self.sender.send(message).unwrap();
    }

    /// Everything up to `needle`, with what else came on the way.
    pub fn read_until(&self, needle: &str) -> (String, Vec<HostMessage>) {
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
    pub fn wait_for<T>(&self, what: &str, wanted: impl Fn(HostMessage) -> Option<T>) -> T {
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

    pub fn viewers(&self, wanted: impl Fn(&Viewers) -> bool) -> Viewers {
        self.wait_for("the viewers", |message| match message {
            HostMessage::Viewers(viewers) if wanted(&viewers) => Some(viewers),
            _ => None,
        })
    }

    pub fn control(&self) -> bool {
        self.wait_for("control", |message| match message {
            HostMessage::Control(held) => Some(held),
            _ => None,
        })
    }

    /// Whatever arrives until things go quiet.
    pub fn drain(&self) -> Vec<HostMessage> {
        let mut got = Vec::new();
        while let Ok(message) = self.messages.recv_timeout(QUIET) {
            got.push(message);
        }
        got
    }
}

/// A token no other viewer in the test has.
pub fn rand_token() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(Instant::now())
}

pub fn only_viewer(viewers: &Viewers) -> ViewerId {
    assert_eq!(viewers.count(), 1, "{viewers:?}");
    viewers.list[0].id
}

/// A session that asks the terminal for its attributes each time a line is typed, and
/// prints how many answers came back within a second.
pub const COUNTS_REPLIES: &str = r#"stty -icanon -echo; n=0
while IFS= read -r line; do
  printf '\033[c'; got=''
  while IFS= read -r -t 1 -d c part; do got="$got+"; done
  n=$((n+1)); printf 'round%s=%s;\n' "$n" "${#got}"
done"#;

/// Answers each attribute query in what it reads, as the app does once it has heard of
/// viewers: as a reply, which counts even while a viewer types.
pub fn answering(client: &Client, round: u32) {
    let needle = format!("round{round}=");
    let deadline = Instant::now() + WAIT;
    let mut seen = String::new();
    while !seen.contains(&needle) {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.messages.recv_timeout(left) {
            Ok(HostMessage::Output(bytes)) => {
                if bytes.windows(3).any(|window| window == b"\x1b[c") {
                    client.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
                }
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(_) => {}
            Err(_) => panic!("never saw {needle:?}; got {seen:?}"),
        }
    }
}

pub fn replies_in(viewer: &Client, round: u32) -> String {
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
