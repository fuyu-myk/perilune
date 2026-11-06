//! A pane is a client of one session host plus a local copy of its screen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use perilune_client::{
    Connection, SessionReceiver, SessionSender, SpawnOptions, refreshable_env, spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{AttachRequest, HostMessage, SessionId, SessionInfo, WinSize};
use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use perilune_term::alacritty_terminal::term::Config as TermConfig;
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{Marker, Screen, TermSize, sanitize_title};

use crate::colors::RenderPalette;
use crate::events::{self, AppEvent};
use crate::marks::PromptMarks;

pub type PaneId = u64;

#[derive(Clone, Default)]
pub struct PaneListener(Arc<Mutex<Vec<TermEvent>>>);

impl PaneListener {
    fn drain(&self) -> Vec<TermEvent> {
        self.0
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }
}

impl EventListener for PaneListener {
    fn send_event(&self, event: TermEvent) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

pub type PaneScreen = Screen<PaneListener>;

pub enum Origin {
    New(SpawnOptions),
    Attach(SessionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneState {
    Connecting,
    Running,
    Failed(String),
    Elsewhere,
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardPermission {
    Ask,
    Allowed,
    Denied,
}

pub struct Pane {
    pub id: PaneId,
    screen: Arc<Mutex<PaneScreen>>,
    marks: Arc<Mutex<PromptMarks>>,
    pub dirty: Arc<AtomicBool>,
    pub sender: Option<SessionSender>,
    pub info: Option<SessionInfo>,
    pub state: PaneState,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub size: WinSize,
    pub clipboard: ClipboardPermission,
    pub scroll_remainder: f32,
}

pub struct StartOptions<'a> {
    pub paths: &'a Paths,
    pub size: WinSize,
    pub term_config: TermConfig,
    pub palette: Arc<RwLock<RenderPalette>>,
    pub replay_scrollback: bool,
}

impl Pane {
    pub fn start(id: PaneId, origin: Origin, options: StartOptions<'_>) -> Self {
        let size = options.size.clamped();
        let listener = PaneListener::default();
        let screen = Arc::new(Mutex::new(Screen::new(
            TermSize::new(size.cols.into(), size.rows.into()),
            options.term_config,
            listener.clone(),
        )));
        let dirty = Arc::new(AtomicBool::new(false));
        let marks = Arc::new(Mutex::new(PromptMarks::default()));
        let reader = Reader {
            id,
            screen: Arc::clone(&screen),
            marks: Arc::clone(&marks),
            listener,
            dirty: Arc::clone(&dirty),
            palette: options.palette,
            size,
        };
        let paths = options.paths.clone();
        let replay = options.replay_scrollback;
        std::thread::spawn(move || reader.run(&paths, origin, replay));
        Self {
            id,
            screen,
            marks,
            dirty,
            sender: None,
            info: None,
            state: PaneState::Connecting,
            title: None,
            cwd: None,
            size,
            clipboard: ClipboardPermission::Ask,
            scroll_remainder: 0.0,
        }
    }

    pub fn screen(&self) -> MutexGuard<'_, PaneScreen> {
        self.screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn jump_to_prompt(&self, earlier: bool) {
        let mut screen = self.screen();
        let mut marks = self
            .marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        marks.jump(screen.term_mut(), earlier);
    }

    pub fn send(&self, bytes: &[u8]) {
        if let Some(sender) = &self.sender
            && sender.input(bytes).is_err()
        {
            eprintln!("perilune: could not write to session");
        }
    }

    pub fn resize(&mut self, size: WinSize) {
        let size = size.clamped();
        if size == self.size {
            return;
        }
        self.size = size;
        self.screen()
            .resize(TermSize::new(size.cols.into(), size.rows.into()));
        if let Some(sender) = &self.sender
            && sender.resize(size).is_err()
        {
            eprintln!("perilune: could not resize session");
        }
    }

    pub fn detach(&mut self) {
        if let Some(sender) = self.sender.take()
            && sender.detach().is_err()
        {
            eprintln!("perilune: the session was already gone when detaching");
        }
    }

    pub fn session_id(&self) -> Option<SessionId> {
        self.info.as_ref().map(|info| info.id)
    }

    pub fn label(&self) -> String {
        if let Some(title) = self.title.as_deref().filter(|title| !title.is_empty()) {
            return title.to_owned();
        }
        if let Some(name) = self.info.as_ref().and_then(|info| info.name.as_ref()) {
            return name.to_string();
        }
        self.cwd
            .as_deref()
            .and_then(|cwd| std::path::Path::new(cwd).file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "shell".to_owned())
    }
}

struct Reader {
    id: PaneId,
    screen: Arc<Mutex<PaneScreen>>,
    marks: Arc<Mutex<PromptMarks>>,
    listener: PaneListener,
    dirty: Arc<AtomicBool>,
    palette: Arc<RwLock<RenderPalette>>,
    size: WinSize,
}

impl Reader {
    fn run(self, paths: &Paths, origin: Origin, replay_scrollback: bool) {
        let connected = match origin {
            Origin::New(spawn) => {
                spawn_host(paths, &spawn).and_then(|id| Connection::open(paths, id))
            }
            Origin::Attach(id) => Connection::open(paths, id),
        };
        let request = AttachRequest {
            size: self.size,
            env: refreshable_env(),
            replay_scrollback,
        };
        let attached = connected.and_then(|connection| {
            let info = connection.info().clone();
            connection.attach(request).map(|halves| (info, halves))
        });
        let (info, (sender, receiver)) = match attached {
            Ok(parts) => parts,
            Err(err) => {
                events::send(AppEvent::Failed {
                    pane: self.id,
                    error: err.to_string(),
                });
                return;
            }
        };
        events::send(AppEvent::Connected {
            pane: self.id,
            sender: sender.clone(),
            info: Box::new(info),
        });
        self.pump(sender, receiver);
    }

    fn pump(self, sender: SessionSender, mut receiver: SessionReceiver) {
        loop {
            match receiver.recv() {
                Ok(Some(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes))) => {
                    self.feed(&bytes);
                    self.answer_terminal_events(&sender);
                    if !self.dirty.swap(true, Ordering::AcqRel) {
                        events::send(AppEvent::Dirty(self.id));
                    }
                }
                Ok(Some(HostMessage::CommandFinished(record))) => {
                    events::send(AppEvent::CommandFinished {
                        pane: self.id,
                        record,
                    });
                }
                Ok(Some(HostMessage::Exited(status))) => {
                    events::send(AppEvent::Exited {
                        pane: self.id,
                        status,
                    });
                    return;
                }
                Ok(Some(HostMessage::AttachedElsewhere)) => {
                    events::send(AppEvent::AttachedElsewhere(self.id));
                    return;
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => {
                    events::send(AppEvent::Disconnected(self.id));
                    return;
                }
            }
        }
    }

    fn feed(&self, bytes: &[u8]) {
        let mut cwd = None;
        let mut screen = self
            .screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut marks = self
            .marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        screen.feed(bytes, |term, _, marker| match marker {
            Some(Marker::WorkingDirectory { path, .. }) => cwd = Some(path.clone()),
            Some(Marker::PromptStart) => marks.prompt_started(term),
            Some(Marker::InputStart) => marks.input_started(term),
            _ => {}
        });
        drop(marks);
        screen.flush_expired_sync();
        drop(screen);
        if let Some(path) = cwd {
            events::send(AppEvent::WorkingDirectory {
                pane: self.id,
                path,
            });
        }
    }

    fn answer_terminal_events(&self, sender: &SessionSender) {
        for event in self.listener.drain() {
            let reply = match event {
                TermEvent::PtyWrite(text) => Some(text),
                TermEvent::ColorRequest(index, format) => {
                    let screen = self
                        .screen
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let palette = self
                        .palette
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let [r, g, b] = palette.query(index, screen.term().colors());
                    Some(format(Rgb { r, g, b }))
                }
                TermEvent::TextAreaSizeRequest(format) => Some(format(WindowSize {
                    num_lines: self.size.rows,
                    num_cols: self.size.cols,
                    cell_width: 0,
                    cell_height: 0,
                })),
                TermEvent::Title(title) => {
                    events::send(AppEvent::Title {
                        pane: self.id,
                        title: Some(sanitize_title(&title)),
                    });
                    None
                }
                TermEvent::ResetTitle => {
                    events::send(AppEvent::Title {
                        pane: self.id,
                        title: None,
                    });
                    None
                }
                TermEvent::ClipboardStore(_, text) => {
                    events::send(AppEvent::ClipboardWrite {
                        pane: self.id,
                        text,
                    });
                    None
                }
                TermEvent::Bell => {
                    events::send(AppEvent::Bell(self.id));
                    None
                }
                _ => None,
            };
            if let Some(reply) = reply
                && sender.input(reply.as_bytes()).is_err()
            {
                return;
            }
        }
    }
}
