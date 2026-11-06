//! Drives fish with the Perilune plugin through a real session and asserts on the
//! screen as the app's terminal core renders it. Skipped when fish or peri is missing.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use perilune_client::{Connection, SessionSender, SpawnOptions, spawn_host};
use perilune_config::Paths;
use perilune_proto::{AttachRequest, HostMessage, SessionId, WinSize};
use perilune_term::alacritty_terminal::event::{Event, EventListener};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line};
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{Screen, TermSize};

const COLUMNS: u16 = 100;
const ROWS: u16 = 30;
const WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<Event>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

struct VirtualTerminal {
    screen: Screen<Replies>,
    replies: Replies,
    sender: SessionSender,
    incoming: mpsc::Receiver<HostMessage>,
}

impl VirtualTerminal {
    fn attach(paths: &Paths, id: SessionId) -> Self {
        let request = AttachRequest {
            size: WinSize::cells(COLUMNS, ROWS),
            env: Vec::new(),
            replay_scrollback: false,
        };
        let (sender, mut receiver) = Connection::open(paths, id)
            .unwrap()
            .attach(request)
            .unwrap();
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
        let screen = Screen::new(
            TermSize::new(COLUMNS.into(), ROWS.into()),
            config,
            replies.clone(),
        );
        Self {
            screen,
            replies,
            sender,
            incoming,
        }
    }

    fn pump(&mut self, timeout: Duration) {
        let Ok(message) = self.incoming.recv_timeout(timeout) else {
            return;
        };
        if std::env::var_os("PERILUNE_TEST_TRACE").is_some() {
            eprintln!("received {message:?}");
        }
        if let HostMessage::Output(bytes) | HostMessage::Snapshot(bytes) = message {
            self.screen.feed(&bytes, |_, _, _| {});
            let events = std::mem::take(&mut *self.replies.0.lock().unwrap());
            for event in events {
                let reply = match event {
                    Event::PtyWrite(text) => text,
                    Event::ColorRequest(_, format) => format(Rgb {
                        r: 0x14,
                        g: 0x15,
                        b: 0x1f,
                    }),
                    _ => continue,
                };
                self.sender.input(reply.as_bytes()).unwrap();
            }
        }
    }

    fn text(&self) -> String {
        let term = self.screen.term();
        (0..term.screen_lines() as i32)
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

    fn wait_for(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = self.text();
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "never saw {needle:?}; screen:\n{text}"
            );
            self.pump(Duration::from_millis(50));
        }
    }

    fn type_line(&mut self, line: &str) {
        self.sender.input(format!("{line}\r").as_bytes()).unwrap();
    }
}

fn fish() -> Option<PathBuf> {
    [
        "/opt/homebrew/bin/fish",
        "/usr/local/bin/fish",
        "/usr/bin/fish",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
}

fn peri_next_to_host() -> bool {
    Path::new(env!("CARGO_BIN_EXE_perilune-host"))
        .with_file_name("peri")
        .is_file()
}

fn sandbox() -> (tempfile::TempDir, Paths) {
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

fn start_fish(paths: &Paths, cwd: &Path) -> Option<SessionId> {
    let fish = fish()?;
    if !peri_next_to_host() {
        eprintln!("skipping: build peri first (cargo build -p perilune-cli)");
        return None;
    }
    let mut options = SpawnOptions::new(WinSize::cells(COLUMNS, ROWS));
    options.command = vec![fish.into_os_string()];
    options.login = false;
    options.cwd = Some(cwd.to_path_buf());
    options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
    Some(spawn_host(paths, &options).unwrap())
}

#[test]
fn the_plugin_draws_the_two_line_prompt_and_collapses_old_ones() {
    let (root, paths) = sandbox();
    let work = root.path().join("project");
    std::fs::create_dir_all(&work).unwrap();
    let Some(id) = start_fish(&paths, &work) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);

    let screen = terminal.wait_for("❯");
    assert!(
        screen.contains("project"),
        "the info line shows the directory:\n{screen}"
    );

    terminal.type_line("false");
    let screen = terminal.wait_for("✘ 1");
    let prompts = screen.lines().filter(|line| line.starts_with('❯')).count();
    assert_eq!(
        prompts, 2,
        "the old prompt collapsed to one line:\n{screen}"
    );
    assert!(screen.lines().any(|line| line == "❯ false"), "{screen}");

    terminal.type_line("exit");
}

#[test]
fn z_jumps_to_a_recently_visited_directory() {
    let (root, paths) = sandbox();
    let target = root.path().join("deep/nested/target-dir");
    std::fs::create_dir_all(&target).unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line(&format!("cd {}; cd /", target.display()));
    terminal.wait_for("❯ cd");
    std::thread::sleep(Duration::from_millis(500));
    terminal.type_line("z target; pwd");
    terminal.wait_for("target-dir\n");
    terminal.type_line("exit");
}
