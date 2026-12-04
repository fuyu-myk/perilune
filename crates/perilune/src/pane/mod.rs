//! A pane is a client of one session host plus a local copy of its screen.

mod held;
mod reader;
mod reconnect;
mod remote;
mod watch;

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use perilune_client::{SessionSender, SpawnOptions};
use perilune_config::Paths;
use perilune_proto::{
    ClientMessage, HostAlias, ProxyRequest, SessionId, SessionInfo, SessionName, WinSize,
};
use perilune_safety::text::strip;
use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Point as GridPoint;
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::Config as TermConfig;
use perilune_term::{Screen, TermSize};

use crate::blocks::Shown;
use crate::colors::RenderPalette;
use crate::login_path::LoginPath;
use crate::marks::PromptMarks;
use crate::triggers::highlight::{HighlightCache, Highlights};
use crate::triggers::{Hit, SharedRules};
pub use held::Dropped;
use held::{Held, Moment};
use reader::Reader;
use reconnect::Nudge;
pub use remote::{Arrival, Machine, RemoteOrigin};
pub use watch::Watching;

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
    New(Box<SpawnOptions>),
    Attach(SessionId),
    Remote(Box<RemoteOrigin>),
    /// Watches a session without taking it over.
    Watch(SessionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneState {
    Connecting,
    Running,
    Failed(String),
    Elsewhere,
    /// The connection dropped, with why, when that is known.
    Lost(Option<String>),
    /// A remote pane's link dropped, and it tries again at `next`.
    Reconnecting {
        attempt: u32,
        next: std::time::Instant,
        reason: String,
    },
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
    /// Where a remote pane's session runs, over ssh.
    pub machine: Option<Machine>,
    /// The session this pane was started to attach, known before the host answers.
    attaching: Option<SessionId>,
    pub size: WinSize,
    pub clipboard: ClipboardPermission,
    /// Whether programs in this pane may read the clipboard, once asked.
    pub clipboard_read: ClipboardPermission,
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
    /// Whether the host takes answers to queries as replies, as the reader learns it.
    replies: Arc<AtomicBool>,
    triggers: SharedRules,
    highlights: Mutex<HighlightCache>,
    /// Lines that matched triggers, until the app takes them.
    hits: Arc<Mutex<Vec<Hit>>>,
    /// A trigger matched out of sight; its tab shows a dot until looked at.
    pub marked: bool,
    /// When each trigger last notified about this pane.
    pub notified: crate::triggers::alert::Notified,
    /// Which of its links the pane shows, so news from a replaced one is ignored.
    pub link: u64,
    /// What is typed while a remote pane reconnects.
    held: Mutex<Held>,
    nudge: Arc<Nudge>,
    /// Set for a viewer pane, which watches its session at the owner's size.
    pub watching: Option<Watching>,
    /// Who watches this pane's session, while it owns one.
    pub viewers: perilune_proto::Viewers,
    /// The viewers it has announced, so one that reconnects is not news again.
    pub announced: crate::viewers::Announced,
}

pub struct StartOptions<'a> {
    pub paths: &'a Paths,
    pub size: WinSize,
    pub term_config: TermConfig,
    pub palette: Arc<RwLock<RenderPalette>>,
    pub replay_scrollback: bool,
    pub triggers: SharedRules,
    pub login_path: LoginPath,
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
        let new_session = match &origin {
            Origin::New(_) => true,
            Origin::Remote(remote) => matches!(remote.request, ProxyRequest::Spawn(_)),
            Origin::Attach(_) | Origin::Watch(_) => false,
        };
        let attaching = match &origin {
            Origin::Attach(id) => Some(*id),
            Origin::Remote(remote) => match &remote.request {
                ProxyRequest::Attach { id, .. } => Some(*id),
                ProxyRequest::Spawn(_) | ProxyRequest::Open { .. } => None,
            },
            Origin::New(_) | Origin::Watch(_) => None,
        };
        let machine = match &origin {
            Origin::Remote(remote) => Some(Machine {
                host: remote.host.clone(),
                hostname: None,
                local_names: Vec::new(),
                reported: None,
                owner: remote.owner,
                asked: match &remote.request {
                    ProxyRequest::Open { name, .. } => Some(name.clone()),
                    _ => None,
                },
            }),
            Origin::New(_) | Origin::Attach(_) | Origin::Watch(_) => None,
        };
        let watching = match &origin {
            Origin::Watch(session) => Some(Watching::new(*session)),
            Origin::New(_) | Origin::Attach(_) | Origin::Remote(_) => None,
        };
        let reported_size = Arc::new(Mutex::new(size));
        let replies = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(false));
        let tui = Arc::new(AtomicBool::new(false));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let nudge = Arc::new(Nudge::default());
        let reader = Reader {
            running: Arc::clone(&running),
            tui: Arc::clone(&tui),
            remote: machine.is_some(),
            nudge: Arc::clone(&nudge),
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
            login_path: options.login_path,
            viewer: watching.is_some(),
            replies: Arc::clone(&replies),
            token: watching.as_ref().map_or(0, |watching| watching.token),
            local_names: RefCell::default(),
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
            remote: machine.as_ref().map(|machine| machine.host.to_string()),
            machine,
            attaching,
            running,
            tui,
            size,
            clipboard: ClipboardPermission::Ask,
            clipboard_read: ClipboardPermission::Ask,
            scroll_remainder: 0.0,
            selection_anchor: None,
            copy: crate::copy_mode::CopyState::default(),
            hovered_block: None,
            new_session,
            released,
            reported_size,
            replies,
            triggers: options.triggers,
            highlights: Mutex::default(),
            hits,
            marked: false,
            notified: crate::triggers::alert::Notified::default(),
            link: 0,
            held: Mutex::default(),
            nudge,
            watching,
            viewers: perilune_proto::Viewers::default(),
            announced: crate::viewers::Announced::default(),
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
        if self.may_type()
            && let Some(sender) = &self.sender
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

    /// Sends what is typed, or holds it while a remote pane reconnects.
    pub fn send(&self, bytes: &[u8]) {
        if !self.may_type() {
            return;
        }
        match &self.sender {
            Some(sender) => {
                if sender.input(bytes).is_err() {
                    eprintln!("perilune: could not write to session");
                }
            }
            None if matches!(self.state, PaneState::Reconnecting { .. }) => {
                self.held().hold(bytes, Moment::now());
            }
            None => {}
        }
    }

    /// Answers what the pane's program asked, as the screen answers its queries: a reply
    /// once the host takes them, else keys. Nothing goes while reconnecting.
    pub fn answer(&self, bytes: Vec<u8>) {
        (self.answerer())(bytes);
    }

    /// Answers as `answer` does, from wherever it is kept, through the link the pane has
    /// now.
    pub fn answerer(&self) -> impl Fn(Vec<u8>) + 'static {
        let sender = self.sender.clone();
        let replies = Arc::clone(&self.replies);
        move |bytes| {
            let Some(sender) = &sender else {
                return;
            };
            let sent = if replies.load(Ordering::Acquire) {
                sender.send(&ClientMessage::Reply(bytes))
            } else {
                sender.input(&bytes)
            };
            if sent.is_err() {
                eprintln!("perilune: could not answer the session");
            }
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What was typed while reconnecting, to send now the pane is back, or why none is.
    /// `mismatch` says why the session it came back to is not the one typed at.
    pub fn take_held(&self, mismatch: Option<Dropped>) -> Result<Vec<u8>, Dropped> {
        self.held().take(Moment::now(), mismatch)
    }

    /// Forgets what was typed while reconnecting, as retrying has stopped.
    pub fn discard_held(&self) {
        *self.held() = Held::default();
    }

    /// Marks what is typed from now until the pane is back as not to be sent.
    pub fn drop_held(&self, why: Dropped) {
        self.held().drop_all(why);
    }

    /// Why typing while reconnecting will not be sent, if it will not.
    pub fn dropped_typing(&self) -> Option<Dropped> {
        self.held().dropped()
    }

    /// Tries a remote pane's link again now: Retry Now, or Reconnect once retrying stopped.
    pub fn retry_now(&self) {
        self.nudge.retry();
    }

    /// Takes a remote pane's session back from the client that took it up.
    pub fn reattach(&self) {
        self.nudge.reattach();
    }

    /// Sizes the pane's session. A viewer pane keeps its owner's size instead.
    pub fn resize(&mut self, size: WinSize) {
        let size = size.clamped();
        if size == self.size || self.watching.is_some() {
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

    /// The session on this machine the pane shows. A remote pane has none, so nothing
    /// that looks up this machine's sessions by id can reach one through it, and nor does
    /// a viewer pane, which does not own the one it watches.
    pub fn session_id(&self) -> Option<SessionId> {
        self.session_on(None)
    }

    /// The session the pane shows on `host`, or on this machine for `None`. Ids are only
    /// unique on their own machine, so a session is always named with its host.
    pub fn session_on(&self, host: Option<&HostAlias>) -> Option<SessionId> {
        (self.host() == host && self.watching.is_none())
            .then(|| self.info.as_ref().map(|info| info.id))
            .flatten()
    }

    /// The host a remote pane's session runs on.
    pub fn host(&self) -> Option<&HostAlias> {
        self.machine.as_ref().map(|machine| &machine.host)
    }

    /// A remote pane's session name there, as its host told it or a layout asked for it.
    pub fn remote_name(&self) -> Option<SessionName> {
        let machine = self.machine.as_ref()?;
        self.info
            .as_ref()
            .and_then(|info| info.name.clone())
            .or_else(|| machine.asked.clone())
    }

    /// Whether the pane's session runs on another machine, over ssh.
    pub fn is_remote(&self) -> bool {
        self.machine.is_some()
    }

    /// Whether this pane shows `session` on `host`, or is still attaching to it.
    pub fn shows(&self, host: Option<&HostAlias>, session: SessionId) -> bool {
        self.host() == host && self.session_on(host).or(self.attaching) == Some(session)
    }

    /// The session to come back to after a relaunch. A remote pane still attaching keeps
    /// the one it was asked for, as the host answering it may be slow.
    pub fn saved_session(&self) -> Option<SessionId> {
        let shown = self.session_on(self.host());
        if self.is_remote() {
            shown.or(self.attaching)
        } else {
            shown
        }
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
        let label = [title, name, directory]
            .into_iter()
            .flatten()
            .find(|label| !label.trim().is_empty())
            .unwrap_or_else(|| "shell".to_owned());
        match self.host() {
            Some(host) => format!("{host} · {label}"),
            None => label,
        }
    }
}
