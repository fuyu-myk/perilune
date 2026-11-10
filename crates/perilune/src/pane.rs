//! A pane is a client of one session host plus a local copy of its screen.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use perilune_client::{
    ClientError, Connection, SessionReceiver, SessionSender, SpawnOptions, refreshable_env,
    spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{AttachRequest, HostMessage, MarkKey, SessionId, SessionInfo, WinSize};
use perilune_safety::text::strip;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Point as GridPoint;
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::{Config as TermConfig, TermMode};
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{Marker, Screen, TermSize, sanitize_title};

use crate::blocks::Shown;
use crate::colors::RenderPalette;
use crate::events::{self, AppEvent};
use crate::marks::PromptMarks;
use crate::triggers::highlight::{HighlightCache, Highlights};
use crate::triggers::watch::{Source, Watch, WatchState};
use crate::triggers::{Hit, SharedRules};

pub type PaneId = u64;

/// A connection that lasted this long is worth one automatic reattach when it drops.
const STABLE_CONNECTION: Duration = Duration::from_secs(5);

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

/// Where a mouse selection started, and the selection the last drag made from it. Drags
/// keep building from the start only while the terminal still holds that selection, so
/// output that scrolls or clears it is respected.
#[derive(Debug, Clone)]
pub struct SelectionAnchor {
    pub start: GridPoint,
    pub kind: SelectionType,
    pub last: Selection,
}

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
    /// The machine `cwd` is on, when the shell reported one other than this.
    pub remote: Option<String>,
    /// The session this pane was started to attach, known before the host answers.
    attaching: Option<SessionId>,
    pub size: WinSize,
    pub clipboard: ClipboardPermission,
    pub scroll_remainder: f32,
    pub selection_anchor: Option<SelectionAnchor>,
    pub copy: crate::copy_mode::CopyState,
    /// The block under the pointer, whose toolbar shows.
    pub hovered_block: Option<u64>,
    pub new_session: bool,
    released: Arc<AtomicBool>,
    /// A command is running: the shell marked one started and no prompt since.
    running: Arc<AtomicBool>,
    /// The alternate screen is up, as full-screen programs use.
    tui: Arc<AtomicBool>,
    reported_size: Arc<Mutex<WinSize>>,
    triggers: SharedRules,
    highlights: Mutex<HighlightCache>,
    /// Lines that matched triggers, until the app takes them.
    hits: Arc<Mutex<Vec<Hit>>>,
    /// A trigger matched out of sight; its tab shows a dot until looked at.
    pub marked: bool,
    /// When each trigger last notified about this pane.
    pub notified: crate::triggers::alert::Notified,
}

pub struct StartOptions<'a> {
    pub paths: &'a Paths,
    pub size: WinSize,
    pub term_config: TermConfig,
    pub palette: Arc<RwLock<RenderPalette>>,
    pub replay_scrollback: bool,
    pub triggers: SharedRules,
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
        let released = Arc::new(AtomicBool::new(false));
        let new_session = matches!(origin, Origin::New(_));
        let attaching = match &origin {
            Origin::Attach(id) => Some(*id),
            Origin::New(_) => None,
        };
        let reported_size = Arc::new(Mutex::new(size));
        let running = Arc::new(AtomicBool::new(false));
        let tui = Arc::new(AtomicBool::new(false));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let reader = Reader {
            running: Arc::clone(&running),
            tui: Arc::clone(&tui),
            id,
            screen: Arc::clone(&screen),
            marks: Arc::clone(&marks),
            listener,
            dirty: Arc::clone(&dirty),
            palette: options.palette,
            size: Arc::clone(&reported_size),
            released: Arc::clone(&released),
            sync_timer: Arc::default(),
            triggers: options.triggers.clone(),
            source: Cell::default(),
            hits: Arc::clone(&hits),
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
            remote: None,
            attaching,
            running,
            tui,
            size,
            clipboard: ClipboardPermission::Ask,
            scroll_remainder: 0.0,
            selection_anchor: None,
            copy: crate::copy_mode::CopyState::default(),
            hovered_block: None,
            new_session,
            released,
            reported_size,
            triggers: options.triggers,
            highlights: Mutex::default(),
            hits,
            marked: false,
            notified: crate::triggers::alert::Notified::default(),
        }
    }

    /// The lines that matched triggers since the last call.
    pub fn take_hits(&self) -> Vec<Hit> {
        std::mem::take(
            &mut *self
                .hits
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// What triggers colour on the rows `shown` draws, from `screen`, this pane's screen.
    pub fn highlights(&self, screen: &PaneScreen, shown: &Shown) -> Arc<Highlights> {
        let rules = self.triggers.current();
        self.highlights
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(screen, shown, &rules)
    }

    pub fn screen(&self) -> MutexGuard<'_, PaneScreen> {
        self.screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The pane's blocks. Lock the screen first, as the reader does.
    pub fn marks(&self) -> MutexGuard<'_, PromptMarks> {
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn jump_to_prompt(&self, earlier: bool) {
        let mut screen = self.screen();
        crate::blocks::jump(screen.term_mut(), &mut self.marks(), earlier);
    }

    /// Types `bytes` only while process group `group` holds the terminal; the host
    /// checks, so a program that has taken over never receives them.
    pub fn type_while_holding(&self, group: i32, bytes: &[u8]) {
        let message = perilune_proto::ClientMessage::Type {
            group: Some(group),
            bytes: bytes.to_vec(),
        };
        if let Some(sender) = &self.sender
            && sender.send(&message).is_err()
        {
            eprintln!("perilune: could not write to session");
        }
    }

    /// Whether a full-screen program has the alternate screen up.
    pub fn in_tui(&self) -> bool {
        self.tui.load(Ordering::Acquire)
    }

    /// Whether copy mode is on, which keeps typing and pastes from the program.
    pub fn in_copy_mode(&self) -> bool {
        crate::copy_mode::is_on(self.screen().term())
    }

    /// Whether a command the shell started is still running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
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
        *self
            .reported_size
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = size;
        let mut screen = self.screen();
        let width_changed = usize::from(size.cols) != screen.term().columns();
        screen.resize(TermSize::new(size.cols.into(), size.rows.into()));
        self.marks().resized(screen.term(), width_changed);
        let (cell_width, cell_height) = size.cell_pixels();
        screen.set_cell_size(cell_width, cell_height);
        drop(screen);
        if let Some(sender) = &self.sender
            && sender.resize(size).is_err()
        {
            eprintln!("perilune: could not resize session");
        }
    }

    pub fn detach(&mut self) {
        self.released.store(true, Ordering::Release);
        if let Some(sender) = self.sender.take()
            && sender.detach().is_err()
        {
            eprintln!("perilune: the session was already gone when detaching");
        }
    }

    pub fn session_id(&self) -> Option<SessionId> {
        self.info.as_ref().map(|info| info.id)
    }

    /// Whether this pane shows `session`, or is still attaching to it.
    pub fn shows(&self, session: SessionId) -> bool {
        self.session_id().or(self.attaching) == Some(session)
    }

    /// Titles, names and directories come from the session, so hidden characters are removed.
    pub fn label(&self) -> String {
        let title = self.title.as_deref().map(strip);
        let name = self
            .info
            .as_ref()
            .and_then(|info| info.name.as_ref())
            .map(|name| strip(name.as_str()));
        let directory = self
            .cwd
            .as_deref()
            .and_then(|cwd| std::path::Path::new(cwd).file_name())
            .map(|name| strip(&name.to_string_lossy()));
        [title, name, directory]
            .into_iter()
            .flatten()
            .find(|label| !label.trim().is_empty())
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
    size: Arc<Mutex<WinSize>>,
    released: Arc<AtomicBool>,
    sync_timer: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    tui: Arc<AtomicBool>,
    triggers: SharedRules,
    /// Whether the lines being finished are output, from the shell's markers.
    source: Cell<Source>,
    hits: Arc<Mutex<Vec<Hit>>>,
}

/// The key the session's shell plugin marks its commands with, asked on a connection of
/// its own: hosts older than keys end the connection on the question, and have none.
fn mark_key(paths: &Paths, id: SessionId) -> Option<MarkKey> {
    Connection::open(paths, id)
        .and_then(|mut connection| connection.mark_key())
        .ok()
        .flatten()
}

struct Attached {
    info: SessionInfo,
    sender: SessionSender,
    receiver: SessionReceiver,
}

#[derive(PartialEq, Eq)]
enum Ending {
    Closed,
    Dropped,
}

impl Reader {
    fn run(self, paths: &Paths, origin: Origin, replay_scrollback: bool) {
        let mut watched = WatchState::default();
        let mut attached = match self.connect(paths, origin, replay_scrollback) {
            Ok(attached) => attached,
            Err(err) => {
                events::send(AppEvent::Failed {
                    pane: self.id,
                    error: err.to_string(),
                });
                return;
            }
        };
        loop {
            let session = attached.info.id;
            let since = Instant::now();
            self.screen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reset_input();
            events::send(AppEvent::Connected {
                pane: self.id,
                sender: attached.sender.clone(),
                info: Box::new(attached.info),
            });
            if self.pump(&attached.sender, attached.receiver, &mut watched) == Ending::Closed {
                return;
            }
            let worth_retrying =
                !self.released.load(Ordering::Acquire) && since.elapsed() >= STABLE_CONNECTION;
            match worth_retrying
                .then(|| self.connect(paths, Origin::Attach(session), false).ok())
                .flatten()
            {
                Some(next) => attached = next,
                None => {
                    events::send(AppEvent::Disconnected(self.id));
                    return;
                }
            }
        }
    }

    fn connect(
        &self,
        paths: &Paths,
        origin: Origin,
        replay_scrollback: bool,
    ) -> Result<Attached, ClientError> {
        let connection = match origin {
            Origin::New(spawn) => Connection::open(paths, spawn_host(paths, &spawn)?)?,
            Origin::Attach(id) => Connection::open(paths, id)?,
        };
        let info = connection.info().clone();
        // Asked before attaching, so every command the output reports meets the key.
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .trust(mark_key(paths, info.id));
        let (sender, receiver) = connection.attach(AttachRequest {
            size: self.current_size(),
            env: refreshable_env(),
            replay_scrollback,
        })?;
        Ok(Attached {
            info,
            sender,
            receiver,
        })
    }

    fn pump(
        &self,
        sender: &SessionSender,
        mut receiver: SessionReceiver,
        watched: &mut WatchState,
    ) -> Ending {
        loop {
            match receiver.recv() {
                Ok(Some(HostMessage::Output(bytes))) => self.show(sender, &bytes, Some(watched)),
                // A snapshot repeats what was shown before, or printed while detached.
                Ok(Some(HostMessage::Snapshot(bytes))) => {
                    watched.forget();
                    self.show(sender, &bytes, None)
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
                    return Ending::Closed;
                }
                Ok(Some(HostMessage::AttachedElsewhere)) => {
                    events::send(AppEvent::AttachedElsewhere(self.id));
                    return Ending::Closed;
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return Ending::Dropped,
            }
        }
    }

    /// Takes output in, watched for triggers when `watched` is given.
    fn show(&self, sender: &SessionSender, bytes: &[u8], watched: Option<&mut WatchState>) {
        self.feed(bytes, watched);
        self.answer_terminal_events(sender);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            events::send(AppEvent::Dirty(self.id));
        }
    }

    fn feed(&self, bytes: &[u8], watched: Option<&mut WatchState>) {
        let mut cwd = None;
        let mut opens = Vec::new();
        let mut layouts = Vec::new();
        let mut panels = Vec::new();
        let mut screen = self
            .screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut marks = self
            .marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        marks.before_output(bytes);
        let source = &self.source;
        let on_segment = |term: &mut Term<PaneListener>,
                          segment: &[u8],
                          marker: Option<&Marker>| {
            marks.observe(term, segment.len(), marker);
            source.set(source.get().after(term, marker));
            match marker {
                Some(Marker::WorkingDirectory { host, path }) => {
                    cwd = Some((host.clone(), path.clone()))
                }
                Some(Marker::PromptStart | Marker::CommandEnd { .. }) => {
                    self.running.store(false, Ordering::Release)
                }
                Some(Marker::CommandStart { .. }) => self.running.store(true, Ordering::Release),
                Some(Marker::OpenSession(id)) => opens.extend(id.parse::<SessionId>().ok()),
                Some(Marker::OpenLayout(tabs)) => layouts.push(tabs.clone()),
                Some(Marker::AgentsPanel) => panels.push(AppEvent::AgentsPanel(self.id)),
                Some(Marker::LogPanel) => panels.push(AppEvent::LogPanel(self.id)),
                Some(Marker::PanelClosed) => panels.push(AppEvent::PanelClosed(self.id)),
                _ => {}
            }
        };
        let rules = self.triggers.current();
        let mut hits = Vec::new();
        match watched.filter(|_| rules.reports()) {
            Some(state) => {
                state.begin(bytes.len(), &rules);
                let mut watch = Watch {
                    state: &mut *state,
                    rules: &rules,
                    source,
                };
                screen.feed_watching(bytes, on_segment, &mut watch);
                screen.flush_expired_sync_watching(&mut watch);
                hits = state.take_hits();
            }
            None => screen.feed(bytes, on_segment),
        }
        drop(marks);
        crate::copy_mode::apply::clamp(screen.term_mut());
        let alternate = screen.term().mode().contains(TermMode::ALT_SCREEN);
        if self.tui.swap(alternate, Ordering::AcqRel) != alternate {
            events::send(AppEvent::Tui(self.id));
        }
        for panel in panels {
            events::send(panel);
        }
        for session in opens {
            events::send(AppEvent::OpenSession {
                pane: self.id,
                session,
            });
        }
        for tabs in layouts {
            events::send(AppEvent::OpenLayout {
                pane: self.id,
                tabs,
            });
        }
        screen.flush_expired_sync();
        if let Some(deadline) = screen.sync_deadline() {
            self.flush_sync_at(deadline);
        }
        let to_unpack = screen.take_unpack_queue();
        drop(screen);
        for image in to_unpack {
            let dirty = Arc::clone(&self.dirty);
            let pane = self.id;
            crate::unpack::unpack(image, move || {
                if !dirty.swap(true, Ordering::AcqRel) {
                    events::send(AppEvent::Dirty(pane));
                }
            });
        }
        if let Some((host, path)) = cwd {
            events::send(AppEvent::WorkingDirectory {
                pane: self.id,
                path,
                remote: (!perilune_pty::is_local_host(&host)).then_some(host),
            });
        }
        if !hits.is_empty() {
            let mut waiting = self
                .hits
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if crate::triggers::add_hits(&mut waiting, hits) {
                events::send(AppEvent::Triggered(self.id));
            }
        }
    }

    fn current_size(&self) -> WinSize {
        *self
            .size
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A synchronized update the program never ends still shows once its deadline passes.
    fn flush_sync_at(&self, deadline: Instant) {
        if self.sync_timer.swap(true, Ordering::AcqRel) {
            return;
        }
        let screen = Arc::clone(&self.screen);
        let timer = Arc::clone(&self.sync_timer);
        let dirty = Arc::clone(&self.dirty);
        let pane = self.id;
        std::thread::spawn(move || {
            let mut deadline = deadline;
            loop {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                let mut screen = screen
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let flushed = screen.flush_expired_sync();
                let next = screen.sync_deadline();
                if next.is_none() {
                    timer.store(false, Ordering::Release);
                }
                drop(screen);
                if flushed && !dirty.swap(true, Ordering::AcqRel) {
                    events::send(AppEvent::Dirty(pane));
                }
                match next {
                    Some(next) => deadline = next,
                    None => break,
                }
            }
        });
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
                TermEvent::TextAreaSizeRequest(format) => {
                    let size = self.current_size();
                    let (cell_width, cell_height) = size.cell_pixels();
                    Some(format(WindowSize {
                        num_lines: size.rows,
                        num_cols: size.cols,
                        cell_width: cell_width as u16,
                        cell_height: cell_height as u16,
                    }))
                }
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
