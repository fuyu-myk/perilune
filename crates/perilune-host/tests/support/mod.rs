//! A virtual terminal for driving real shells through sessions, rendering their output
//! with the same core the app uses.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use perilune_client::{Connection, SessionReceiver, SessionSender, SpawnOptions, spawn_host};
use perilune_config::Paths;
use perilune_proto::{AttachRequest, HostMessage, RemoteSpawn, SessionId, WinSize};
use perilune_term::alacritty_terminal::event::{Event, EventListener, WindowSize};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line};
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{Marker, Screen, TermSize};

pub const COLUMNS: u16 = 100;
pub const ROWS: u16 = 30;
pub const CELL_WIDTH: u16 = 10;
pub const CELL_HEIGHT: u16 = 20;
const WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<Event>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

pub struct VirtualTerminal {
    screen: Screen<Replies>,
    replies: Replies,
    markers: Vec<Marker>,
    /// The commands the host said finished, in order.
    records: Vec<perilune_proto::CommandRecord>,
    sender: SessionSender,
    incoming: mpsc::Receiver<HostMessage>,
    paths: Paths,
    id: SessionId,
    detached: bool,
    /// Every byte of output since `record_output`, for tests that look at the sequences.
    recorded: Option<Vec<u8>>,
}

/// Sessions outlive their clients by design, so a failing test must end its own.
impl Drop for VirtualTerminal {
    fn drop(&mut self) {
        if self.detached {
            return;
        }
        if let Ok(connection) = Connection::open(&self.paths, self.id) {
            connection.kill().ok();
        }
    }
}

/// The key the session's shell plugin marks its commands with.
pub fn mark_key(paths: &Paths, id: SessionId) -> String {
    let mut connection = Connection::open(paths, id).unwrap();
    let key = connection
        .mark_key()
        .unwrap()
        .expect("the host has a mark key");
    key.as_str().to_owned()
}

impl VirtualTerminal {
    pub fn attach(paths: &Paths, id: SessionId) -> Self {
        let request = AttachRequest {
            size: WinSize {
                cols: COLUMNS,
                rows: ROWS,
                pixel_width: COLUMNS * CELL_WIDTH,
                pixel_height: ROWS * CELL_HEIGHT,
            },
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) = Connection::open(paths, id)
            .unwrap()
            .attach(request)
            .unwrap();
        Self::over(paths, id, sender, receiver)
    }

    /// A terminal for halves already attached, as over a remote link; `paths` are where
    /// the session's socket is, for ending it afterwards.
    pub fn over(
        paths: &Paths,
        id: SessionId,
        sender: SessionSender,
        mut receiver: SessionReceiver,
    ) -> Self {
        let (tx, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(message)) = receiver.recv() {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let replies = Replies::default();
        let config = Config {
            kitty_keyboard: true,
            ..Config::default()
        };
        let mut screen = Screen::new(
            TermSize::new(COLUMNS.into(), ROWS.into()),
            config,
            replies.clone(),
        );
        screen.set_cell_size(CELL_WIDTH.into(), CELL_HEIGHT.into());
        Self {
            screen,
            replies,
            markers: Vec::new(),
            records: Vec::new(),
            sender,
            incoming,
            paths: paths.clone(),
            id,
            detached: false,
            recorded: None,
        }
    }

    /// Handles the next message within `timeout`; true when it was output.
    pub fn pump(&mut self, timeout: Duration) -> bool {
        self.incoming
            .recv_timeout(timeout)
            .is_ok_and(|message| self.handle(message))
    }

    /// Feeds output until `quiet` passes without any, and says when the last of it came.
    pub fn last_output_before(&mut self, quiet: Duration) -> Option<Instant> {
        let deadline = Instant::now() + WAIT;
        let mut last = None;
        while let Ok(message) = self.incoming.recv_timeout(quiet) {
            assert!(
                Instant::now() < deadline,
                "never went quiet; screen:\n{}",
                self.text()
            );
            if self.handle(message) {
                last = Some(Instant::now());
            }
        }
        last
    }

    /// Feeds output to the screen and answers the queries in it; true when it was output.
    fn handle(&mut self, message: HostMessage) -> bool {
        if std::env::var_os("PERILUNE_TEST_TRACE").is_some() {
            eprintln!("received {message:?}");
        }
        let bytes = match message {
            HostMessage::Output(bytes) | HostMessage::Snapshot(bytes) => bytes,
            HostMessage::CommandFinished(record) => {
                self.records.push(record);
                return false;
            }
            _ => return false,
        };
        if let Some(recorded) = &mut self.recorded {
            recorded.extend_from_slice(&bytes);
        }
        let markers = &mut self.markers;
        self.screen
            .feed(&bytes, |_, _, marker| markers.extend(marker.cloned()));
        let (num_lines, num_cols) = {
            let term = self.screen.term();
            (term.screen_lines() as u16, term.columns() as u16)
        };
        let events = std::mem::take(&mut *self.replies.0.lock().unwrap());
        for event in events {
            let reply = match event {
                Event::PtyWrite(text) => text,
                Event::TextAreaSizeRequest(format) => format(WindowSize {
                    num_lines,
                    num_cols,
                    cell_width: CELL_WIDTH,
                    cell_height: CELL_HEIGHT,
                }),
                Event::ColorRequest(_, format) => format(Rgb {
                    r: 0x14,
                    g: 0x15,
                    b: 0x1f,
                }),
                Event::ColorSchemeRequest => perilune_term::color_scheme::report(true),
                _ => continue,
            };
            self.sender.input(reply.as_bytes()).unwrap();
        }
        true
    }

    pub fn text(&self) -> String {
        self.lines_from(0)
    }

    /// The terminal as this client drew it, for tests that look past the text.
    pub fn term(&self) -> &perilune_term::alacritty_terminal::Term<impl EventListener> {
        self.screen.term()
    }

    /// The screen and all the scrollback above it.
    pub fn all_text(&self) -> String {
        let history = self.screen.term().grid().history_size() as i32;
        self.lines_from(-history)
    }

    fn lines_from(&self, top: i32) -> String {
        let term = self.screen.term();
        (top..term.screen_lines() as i32)
            .map(|line| {
                let row = &term.grid()[Line(line)];
                (0..term.columns())
                    .map(|column| row[Column(column)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The shell integration marks seen so far, in order.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// Waits for the marks to pass `done`, which `what` names should they never.
    pub fn wait_for_markers(&mut self, what: &str, done: impl Fn(&[Marker]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(&self.markers) {
            assert!(
                Instant::now() < deadline,
                "never saw {what}; marks: {:?}\nscreen:\n{}",
                self.markers,
                self.text()
            );
            self.pump(Duration::from_millis(50));
        }
    }

    pub fn wait_for(&mut self, needle: &str) -> String {
        self.wait_until(&format!("{needle:?}"), |text| text.contains(needle))
    }

    /// Waits for the screen to pass `done`, which `what` names should it never.
    pub fn wait_until(&mut self, what: &str, done: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = self.text();
            if done(&text) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {what}; screen:\n{text}"
            );
            self.pump(Duration::from_millis(50));
        }
    }

    /// Images the screen holds, with how many cells show each.
    pub fn images(&self) -> Vec<(u32, usize)> {
        let term = self.screen.term();
        self.screen
            .images()
            .iter()
            .map(|(id, _)| {
                let shown = (0..term.screen_lines() as i32)
                    .map(|line| {
                        let row = &term.grid()[Line(line)];
                        let mut previous = None;
                        (0..term.columns())
                            .filter(|column| {
                                previous = perilune_term::placeholder::read(
                                    &row[Column(*column)],
                                    previous,
                                );
                                previous.is_some_and(|slot| slot.image == id)
                            })
                            .count()
                    })
                    .sum();
                (id, shown)
            })
            .collect()
    }

    /// Detaches as closing a pane does, leaving the session running.
    pub fn detach(mut self) {
        self.sender.detach().unwrap();
        self.detached = true;
    }

    /// Goes as a link that drops does, without detaching, leaving the session running.
    pub fn lose(mut self) {
        self.detached = true;
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.sender.input(bytes).unwrap();
    }

    /// Resizes the way the app does: the local screen first, then the session.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        self.screen
            .resize(TermSize::new(columns.into(), rows.into()));
        self.sender.resize(WinSize::cells(columns, rows)).unwrap();
    }

    pub fn settle(&mut self, quiet: Duration) {
        let deadline = Instant::now() + quiet;
        while Instant::now() < deadline {
            self.pump(Duration::from_millis(20));
        }
    }

    /// The commands the host said finished so far, as the app hears of them.
    pub fn records(&self) -> &[perilune_proto::CommandRecord] {
        &self.records
    }

    /// The command lines the host has said finished, with their status, once `count` have.
    pub fn records_once(&mut self, count: usize) -> Vec<(String, Option<i32>)> {
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.records.len() < count && Instant::now() < deadline {
            self.pump(Duration::from_millis(50));
        }
        self.settle(Duration::from_millis(500));
        self.records
            .iter()
            .map(|record| (record.command.clone().unwrap_or_default(), record.exit_code))
            .collect()
    }

    /// The key every command marker carried, all of which must agree.
    pub fn command_keys(&self) -> Vec<Option<String>> {
        self.markers
            .iter()
            .filter_map(|marker| match marker {
                Marker::CommandStart { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    /// Fails unless nothing the shell runs can see the session's mark key.
    /// Fails should the screen or its scrollback ever have shown the session's key, `key`.
    pub fn assert_never_shown(&mut self, key: &str) {
        self.type_line("printf 'shown-%s\\n' 42");
        // Traced, the next prompt can scroll the line off the screen before it is looked at.
        let deadline = Instant::now() + WAIT;
        while !self.all_text().contains("shown-42") {
            assert!(
                Instant::now() < deadline,
                "never saw shown-42:\n{}",
                self.all_text()
            );
            self.pump(Duration::from_millis(50));
        }
        let shown = self.all_text();
        assert!(!shown.contains(key), "{shown}");
    }

    pub fn assert_mark_key_hidden(&mut self) {
        self.type_line("echo mark-key-$(env | grep -c PERILUNE_MARK_KEY)");
        self.wait_for("mark-key-0\n");
    }

    /// Keeps every byte of output from now on.
    pub fn record_output(&mut self) {
        self.recorded = Some(Vec::new());
    }

    /// The output since `record_output`.
    pub fn recorded(&self) -> &[u8] {
        self.recorded.as_deref().unwrap_or_default()
    }

    pub fn type_line(&mut self, line: &str) {
        self.sender.input(format!("{line}\r").as_bytes()).unwrap();
    }
}

pub fn fish() -> Option<PathBuf> {
    [
        "/opt/homebrew/bin/fish",
        "/usr/local/bin/fish",
        "/usr/bin/fish",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
}

/// Each bash on this machine once, with whether it is 4.4 or newer, the first to run key
/// bindings in place.
pub fn bashes() -> Vec<(PathBuf, bool)> {
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    for path in [
        "/bin/bash",
        "/usr/bin/bash",
        "/opt/homebrew/bin/bash",
        "/usr/local/bin/bash",
    ] {
        let Ok(real) = std::fs::canonicalize(path) else {
            continue;
        };
        if found.iter().any(|(seen, _)| *seen == real) {
            continue;
        }
        let version = std::process::Command::new(&real)
            .args([
                "-c",
                "echo $(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] ))",
            ])
            .output()
            .unwrap();
        let version: u32 = String::from_utf8_lossy(&version.stdout)
            .trim()
            .parse()
            .unwrap();
        found.push((real, version >= 404));
    }
    found
}

pub fn peri_next_to_host() -> bool {
    Path::new(env!("CARGO_BIN_EXE_perilune-host"))
        .with_file_name("peri")
        .is_file()
}

/// Whether peri is built, for tests that cannot run without it. Without it they fail in
/// CI, where it is always built first, and elsewhere say they skipped where it shows even
/// as tests capture what they print.
#[expect(
    clippy::explicit_write,
    reason = "the test harness captures eprintln, which would hide the notice"
)]
pub fn peri_built(test: &str) -> bool {
    if peri_next_to_host() {
        return true;
    }
    let missing = "peri is not built (cargo build -p perilune-cli)";
    assert!(std::env::var_os("CI").is_none(), "{test}: {missing}");
    writeln!(std::io::stderr(), "skipping {test}: {missing}").unwrap();
    false
}

/// The size a remote pane asks for.
pub fn size() -> WinSize {
    WinSize {
        cols: COLUMNS,
        rows: ROWS,
        pixel_width: COLUMNS * CELL_WIDTH,
        pixel_height: ROWS * CELL_HEIGHT,
    }
}

pub fn spawn() -> RemoteSpawn {
    RemoteSpawn {
        cwd: None,
        name: None,
        typed_command: None,
        size: size(),
        scrollback: 1000,
        colors: None,
    }
}

pub fn wait_for_prompt(terminal: &mut VirtualTerminal) {
    terminal.wait_until("the shell to start", |screen| !screen.trim().is_empty());
}

pub fn sandbox() -> (tempfile::TempDir, Paths) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().to_path_buf();
    let paths = Paths::from_lookup(|key| match key {
        "HOME" => std::env::var_os("HOME").map(PathBuf::from),
        "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
        "PERILUNE_DATA_DIR" => Some(base.join("data")),
        "PERILUNE_CACHE_DIR" => Some(base.join("cache")),
        "PERILUNE_CONFIG" => Some(base.join("config.toml")),
        _ => None,
    })
    .unwrap();
    (root, paths)
}

pub fn start_shell(paths: &Paths, cwd: &Path, shell: PathBuf) -> Option<SessionId> {
    start_shell_with(
        paths,
        cwd,
        shell,
        env!("CARGO_BIN_EXE_perilune-host").into(),
    )
}

/// Starts `shell` from `host`, whose sessions use the `peri` beside it.
pub fn start_shell_with(
    paths: &Paths,
    cwd: &Path,
    shell: PathBuf,
    host: PathBuf,
) -> Option<SessionId> {
    start(paths, cwd, shell, host, false)
}

/// Starts `shell` as a login shell, as the app does.
pub fn start_login_shell(paths: &Paths, cwd: &Path, shell: PathBuf) -> Option<SessionId> {
    let host = env!("CARGO_BIN_EXE_perilune-host").into();
    start(paths, cwd, shell, host, true)
}

fn start(
    paths: &Paths,
    cwd: &Path,
    shell: PathBuf,
    host: PathBuf,
    login: bool,
) -> Option<SessionId> {
    if !peri_next_to_host() {
        eprintln!("skipping: build peri first (cargo build -p perilune-cli)");
        return None;
    }
    let mut options = SpawnOptions::new(WinSize::cells(COLUMNS, ROWS));
    options.command = vec![shell.into_os_string()];
    options.login = login;
    options.cwd = Some(cwd.to_path_buf());
    options.host_binary = Some(host);
    Some(spawn_host(paths, &options).unwrap())
}

pub fn start_fish(paths: &Paths, cwd: &Path) -> Option<SessionId> {
    start_shell(paths, cwd, fish()?)
}
