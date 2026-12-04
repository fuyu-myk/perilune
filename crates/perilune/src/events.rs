//! Events from background threads (pane readers, config watcher) into the app.

use std::fmt;
use std::sync::{Mutex, OnceLock};

use iced::Subscription;
use iced::futures::stream::{self, Stream};
use perilune_client::SessionSender;
use perilune_config::Loaded;
use perilune_proto::{CommandRecord, ExitStatus, SessionId, SessionInfo};
use tokio::sync::mpsc;

use crate::pane::PaneId;

#[derive(Clone)]
pub enum AppEvent {
    Connected {
        pane: PaneId,
        sender: SessionSender,
        info: Box<SessionInfo>,
        /// For a remote pane, what its host's proxy said about the machine.
        arrival: Option<crate::pane::Arrival>,
        /// Which of the pane's links this is; news from an earlier one is stale.
        link: u64,
    },
    /// A remote pane's link dropped, and it tries again at `next`.
    Reconnecting {
        pane: PaneId,
        attempt: u32,
        next: std::time::Instant,
        reason: String,
    },
    /// What the session runs, as a remote pane's heartbeat asked.
    Info {
        pane: PaneId,
        info: Box<SessionInfo>,
    },
    Failed {
        pane: PaneId,
        error: String,
    },
    Dirty(PaneId),
    Title {
        pane: PaneId,
        title: Option<String>,
    },
    WorkingDirectory {
        pane: PaneId,
        path: String,
        /// The machine the shell reported, when it is not this one.
        remote: Option<String>,
    },
    ClipboardWrite {
        pane: PaneId,
        text: String,
    },
    /// A program asked for the clipboard (OSC 52); `answer` makes its reply from the text.
    ClipboardRead {
        pane: PaneId,
        answer: crate::clipboard_read::ClipboardAnswer,
    },
    Bell(PaneId),
    CommandFinished {
        pane: PaneId,
        record: CommandRecord,
    },
    /// What a pane's last command printed, which a remote pane is asked over its link.
    LastOutput {
        pane: PaneId,
        text: Option<String>,
    },
    Exited {
        pane: PaneId,
        status: ExitStatus,
        link: u64,
    },
    AttachedElsewhere {
        pane: PaneId,
        link: u64,
    },
    /// A remote pane came back to find its session taken up elsewhere since.
    Taken {
        pane: PaneId,
    },
    Disconnected {
        pane: PaneId,
        /// Why the connection dropped, when that is known.
        reason: Option<String>,
    },
    /// A program in a pane asked to show a session, as `peri agents` does.
    OpenSession {
        pane: PaneId,
        session: SessionId,
    },
    /// `peri ssh` in a pane on this machine asked for a tab on `host`, with the pane's key.
    OpenRemote {
        pane: PaneId,
        host: perilune_proto::HostAlias,
    },
    /// `peri layout` in a pane laid out running sessions as tabs.
    OpenLayout {
        pane: PaneId,
        tabs: Vec<perilune_term::TabTree>,
    },
    /// `peri layout` in a pane on this machine asked for the layout `name`, with the
    /// pane's key, as its panes on other machines are for Perilune to reach.
    OpenNamedLayout {
        pane: PaneId,
        name: String,
    },
    /// `peri agents` opened in a pane.
    AgentsPanel(PaneId),
    /// `peri log` opened in a pane.
    LogPanel(PaneId),
    /// A `peri` panel in a pane closed.
    PanelClosed(PaneId),
    /// A pane switched to or from the alternate screen full-screen programs use.
    Tui(PaneId),
    /// Lines a pane printed matched triggers that notify or mark the tab; the pane holds
    /// them until taken.
    Triggered(PaneId),
    ConfigChanged(Result<Box<Loaded>, String>),
    Menu(String),
    /// A global shortcut, by its id, was pressed.
    Shortcut(u32),
    /// A step from the FIFO that drives debug builds.
    #[cfg(debug_assertions)]
    Drive(crate::drive::Step),
    /// Folders a files sidebar watches, or their entries, changed on disk.
    FilesChanged(Vec<std::path::PathBuf>),
    /// News of who watches a pane's session, or of a viewer pane's standing.
    Watch(PaneId, WatchNews),
    /// News from a window's screen reader.
    Access(crate::a11y::AccessEvent),
}

#[derive(Debug, Clone)]
pub enum WatchNews {
    /// Who watches the session this pane owns.
    Viewers(perilune_proto::Viewers),
    /// Whether this viewer pane may type.
    Control(bool),
    /// The owner stopped this viewer pane watching.
    Dismissed,
    /// The session would not let this viewer pane watch, and why.
    Refused(String),
}

impl fmt::Debug for AppEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connected { pane, info, .. } => write!(f, "Connected({pane}, {})", info.id),
            Self::Failed { pane, error } => write!(f, "Failed({pane}, {error})"),
            Self::Dirty(pane) => write!(f, "Dirty({pane})"),
            Self::Title { pane, .. } => write!(f, "Title({pane})"),
            Self::WorkingDirectory { pane, .. } => write!(f, "WorkingDirectory({pane})"),
            Self::ClipboardWrite { pane, .. } => write!(f, "ClipboardWrite({pane})"),
            Self::ClipboardRead { pane, .. } => write!(f, "ClipboardRead({pane})"),
            Self::Bell(pane) => write!(f, "Bell({pane})"),
            Self::CommandFinished { pane, .. } => write!(f, "CommandFinished({pane})"),
            Self::LastOutput { pane, .. } => write!(f, "LastOutput({pane})"),
            Self::Exited { pane, status, .. } => write!(f, "Exited({pane}, {status:?})"),
            Self::AttachedElsewhere { pane, .. } => write!(f, "AttachedElsewhere({pane})"),
            Self::Taken { pane } => write!(f, "Taken({pane})"),
            Self::Reconnecting { pane, attempt, .. } => {
                write!(f, "Reconnecting({pane}, {attempt})")
            }
            Self::Info { pane, .. } => write!(f, "Info({pane})"),
            Self::Disconnected { pane, .. } => write!(f, "Disconnected({pane})"),
            Self::OpenSession { pane, session } => write!(f, "OpenSession({pane}, {session})"),
            Self::OpenLayout { pane, tabs } => write!(f, "OpenLayout({pane}, {})", tabs.len()),
            Self::OpenRemote { pane, host } => write!(f, "OpenRemote({pane}, {host})"),
            Self::OpenNamedLayout { pane, name } => write!(f, "OpenNamedLayout({pane}, {name})"),
            Self::AgentsPanel(pane) => write!(f, "AgentsPanel({pane})"),
            Self::LogPanel(pane) => write!(f, "LogPanel({pane})"),
            Self::PanelClosed(pane) => write!(f, "PanelClosed({pane})"),
            Self::Tui(pane) => write!(f, "Tui({pane})"),
            Self::Triggered(pane) => write!(f, "Triggered({pane})"),
            Self::ConfigChanged(result) => write!(f, "ConfigChanged(ok: {})", result.is_ok()),
            Self::FilesChanged(paths) => write!(f, "FilesChanged({})", paths.len()),
            Self::Watch(pane, news) => write!(f, "Watch({pane}, {news:?})"),
            Self::Access(event) => write!(f, "Access({event:?})"),
            Self::Menu(id) => write!(f, "Menu({id})"),
            Self::Shortcut(id) => write!(f, "Shortcut({id})"),
            #[cfg(debug_assertions)]
            Self::Drive(step) => write!(f, "Drive({step:?})"),
        }
    }
}

struct Channel {
    sender: mpsc::UnboundedSender<AppEvent>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<AppEvent>>>,
}

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (sender, receiver) = mpsc::unbounded_channel();
        Channel {
            sender,
            receiver: Mutex::new(Some(receiver)),
        }
    })
}

pub fn send(event: AppEvent) {
    if channel().sender.send(event).is_err() {
        eprintln!("perilune: the app stopped listening for events");
    }
}

pub fn subscription() -> Subscription<AppEvent> {
    Subscription::run(event_stream)
}

fn event_stream() -> impl Stream<Item = AppEvent> {
    let receiver = channel()
        .receiver
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    stream::unfold(receiver, |receiver| async move {
        let mut receiver = receiver?;
        let event = receiver.recv().await?;
        Some((event, Some(receiver)))
    })
}
