//! The thread that reads a pane's session and keeps its screen up to date.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use perilune_client::{
    ClientError, Connection, SessionReceiver, SessionSender, refreshable_env, spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{
    AttachRequest, ClientMessage, HostMessage, MarkKey, SessionId, SessionInfo, WinSize,
};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::{Event as TermEvent, WindowSize};
use perilune_term::alacritty_terminal::term::TermMode;
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{Marker, color_scheme, host_modes, sanitize_title};

use super::reconnect::{Lost, Nudge, Way};
use super::{Arrival, Origin, PaneId, PaneListener, PaneScreen};
use crate::colors::RenderPalette;
use crate::events::{self, AppEvent, WatchNews};
use crate::login_path::LoginPath;
use crate::marks::PromptMarks;
use crate::triggers::watch::{Source, Watch, WatchState};
use crate::triggers::{Hit, SharedRules};

/// A connection that lasted this long is worth one automatic reattach when it drops.
const STABLE_CONNECTION: Duration = Duration::from_secs(5);

pub(super) struct Reader {
    pub(super) id: PaneId,
    pub(super) screen: Arc<Mutex<PaneScreen>>,
    pub(super) marks: Arc<Mutex<PromptMarks>>,
    pub(super) listener: PaneListener,
    pub(super) dirty: Arc<AtomicBool>,
    pub(super) palette: Arc<RwLock<RenderPalette>>,
    pub(super) size: Arc<Mutex<WinSize>>,
    pub(super) released: Arc<AtomicBool>,
    pub(super) sync_timer: Arc<AtomicBool>,
    pub(super) running: Arc<AtomicBool>,
    pub(super) tui: Arc<AtomicBool>,
    pub(super) triggers: SharedRules,
    /// Whether the lines being finished are output, from the shell's markers.
    pub(super) source: Cell<Source>,
    pub(super) hits: Arc<Mutex<Vec<Hit>>>,
    /// PATH for a new session, from the login shell.
    pub(super) login_path: LoginPath,
    /// Retry Now on a remote pane waiting to reconnect.
    pub(super) nudge: Arc<Nudge>,
    /// The session is on another machine, so the sessions its output names are too.
    pub(super) remote: bool,
    /// The pane watches rather than owns its session, so its output asks nothing of the
    /// app and it answers no queries: the owner's pane does both.
    pub(super) viewer: bool,
    /// The host told this connection about viewers, so it takes answers to queries as
    /// replies, which count even while a viewer types.
    pub(super) replies: Arc<AtomicBool>,
    /// What a viewer pane tells its session, so it is known again when it reconnects.
    pub(super) token: u64,
    /// The names the session's host says its machine went by, which its shell may still
    /// report it by after the network renamed it.
    pub(super) local_names: RefCell<Vec<String>>,
}

/// What a session's host vouches for, asked on a connection of its own: the key its shell
/// plugin marks commands with, then the names its machine went by. Hosts older than
/// either end the connection on the question, and have none.
#[derive(Default)]
struct Vouched {
    mark_key: Option<MarkKey>,
    local_names: Vec<String>,
}

fn vouched(paths: &Paths, id: SessionId) -> Vouched {
    let mut connection = match Connection::open(paths, id) {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("perilune: could not ask session {id} its mark key: {err}");
            return Vouched::default();
        }
    };
    let mark_key = match connection.mark_key() {
        Ok(key) => key,
        // A host older than mark keys hangs up on the question.
        Err(ClientError::Closed) => return Vouched::default(),
        Err(err) => {
            eprintln!("perilune: no mark key from session {id}: {err}");
            return Vouched::default();
        }
    };
    let local_names = connection.local_names().unwrap_or_else(|err| {
        eprintln!("perilune: session {id} named no machine: {err}");
        Vec::new()
    });
    Vouched {
        mark_key,
        local_names,
    }
}

pub(super) struct Attached {
    pub(super) info: SessionInfo,
    pub(super) sender: SessionSender,
    pub(super) receiver: SessionReceiver,
    /// What a remote's proxy said about its machine.
    pub(super) arrival: Option<Arrival>,
    /// The session on this machine to attach again should the connection drop. A remote
    /// session has none: its id names nothing here.
    pub(super) reattach: Option<SessionId>,
}

enum Ending {
    Closed,
    /// Another client attached the session.
    Elsewhere,
    /// The connection dropped, with why, when that is known.
    Dropped(Option<ClientError>),
}

impl Reader {
    pub(super) fn run(self, paths: &Paths, origin: Origin, replay_scrollback: bool) {
        let mut watched = WatchState::default();
        let mut way = None;
        let first = match origin {
            Origin::Remote(remote) => {
                self.connect_remote(way.insert(Way::new(&remote)), replay_scrollback)
            }
            Origin::New(mut spawn) => {
                // Waited for here, off the UI thread, so tabs opened at launch get it too.
                spawn.path = self.login_path.wait();
                spawn_host(paths, &spawn).and_then(|id| self.connect(paths, id, replay_scrollback))
            }
            Origin::Attach(id) => self.connect(paths, id, replay_scrollback),
            Origin::Watch(id) => self.connect_watch(paths, id, replay_scrollback),
        };
        let mut attached = match (first, &mut way) {
            (Ok(attached), _) => attached,
            (Err(err), Some(way)) => match self.first_failure(way, err) {
                Some(attached) => attached,
                None => return,
            },
            (Err(err), None) => {
                events::send(AppEvent::Failed {
                    pane: self.id,
                    error: err.to_string(),
                });
                return;
            }
        };
        // Each link the pane gets, so the app can tell a replaced one's news from the new.
        let mut link = 0;
        loop {
            link += 1;
            let reattach = attached.reattach;
            if let Some(way) = &mut way {
                way.shown(attached.info.id);
                let wakes = perilune_client::wake::global();
                attached
                    .sender
                    .watch(perilune_client::Timings::default(), wakes);
            }
            let since = Instant::now();
            self.replies.store(false, Ordering::Release);
            self.screen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reset_input();
            events::send(AppEvent::Connected {
                pane: self.id,
                sender: attached.sender.clone(),
                info: Box::new(attached.info),
                arrival: attached.arrival,
                link,
            });
            let ending = self.pump(&attached.sender, attached.receiver, &mut watched, link);
            // The dead link holds nothing the next one needs.
            drop(attached.sender);
            if self.released.load(Ordering::Acquire) {
                return;
            }
            let next = match (&mut way, ending) {
                (_, Ending::Closed) | (None, Ending::Elsewhere) => return,
                (Some(way), Ending::Elsewhere) => self.reconnect(way, Lost::Elsewhere),
                (Some(way), Ending::Dropped(cause)) => {
                    if let Some(cause) = &cause {
                        way.learn(cause);
                    }
                    let reason = cause
                        .map_or_else(|| "the link dropped".to_owned(), |cause| cause.to_string());
                    self.reconnect(way, Lost::Link(reason))
                }
                (None, Ending::Dropped(cause)) => self.reattach(paths, reattach, since, cause),
            };
            match next {
                Some(next) => attached = next,
                None => return,
            }
        }
    }

    /// A session on this machine whose connection dropped after lasting a while is
    /// attached once more; otherwise the pane is told it was lost.
    fn reattach(
        &self,
        paths: &Paths,
        id: Option<SessionId>,
        since: Instant,
        cause: Option<ClientError>,
    ) -> Option<Attached> {
        let again = |id| {
            if self.viewer {
                self.connect_watch(paths, id, false)
            } else {
                self.connect(paths, id, false)
            }
        };
        let next = id
            .filter(|_| since.elapsed() >= STABLE_CONNECTION)
            .and_then(|id| again(id).ok());
        if next.is_none() {
            events::send(AppEvent::Disconnected {
                pane: self.id,
                reason: cause.map(|cause| cause.to_string()),
            });
        }
        next
    }

    /// Attaches session `id` on this machine.
    fn connect(
        &self,
        paths: &Paths,
        id: SessionId,
        replay_scrollback: bool,
    ) -> Result<Attached, ClientError> {
        let connection = Connection::open(paths, id)?;
        let info = connection.info().clone();
        self.trust(paths, info.id);
        let (sender, receiver) = connection.attach(AttachRequest {
            size: self.current_size(),
            env: refreshable_env(),
            replay_scrollback,
            role: Some(perilune_proto::AttachRole::Owner),
        })?;
        Ok(Attached {
            reattach: Some(info.id),
            info,
            sender,
            receiver,
            arrival: None,
        })
    }

    /// Asked before attaching, so every command and folder the output reports meets what
    /// the session's host vouches for.
    pub(super) fn trust(&self, paths: &Paths, id: SessionId) {
        let vouched = vouched(paths, id);
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .trust(vouched.mark_key);
        self.local_names.replace(vouched.local_names);
    }

    fn pump(
        &self,
        sender: &SessionSender,
        mut receiver: SessionReceiver,
        watched: &mut WatchState,
        link: u64,
    ) -> Ending {
        let mut sized = false;
        loop {
            match receiver.recv() {
                Ok(Some(HostMessage::Output(bytes))) => self.show(sender, &bytes, Some(watched)),
                // A snapshot repeats what was shown before, or printed while detached.
                Ok(Some(HostMessage::Snapshot(bytes))) => {
                    watched.forget();
                    self.show(sender, &bytes, None)
                }
                Ok(Some(HostMessage::SnapshotDone)) => self.tell_color_scheme(sender),
                Ok(Some(HostMessage::CommandFinished(record))) => {
                    events::send(AppEvent::CommandFinished {
                        pane: self.id,
                        record,
                    });
                }
                // The answer to Copy Last Output, asked over a remote pane's own link.
                Ok(Some(HostMessage::LastOutput(text))) => {
                    events::send(AppEvent::LastOutput {
                        pane: self.id,
                        text,
                    });
                }
                // What a remote pane's heartbeat asked, which also tells what runs there.
                Ok(Some(HostMessage::Info(info))) => {
                    events::send(AppEvent::Info {
                        pane: self.id,
                        info: Box::new(info),
                    });
                }
                Ok(Some(HostMessage::Exited(status))) => {
                    events::send(AppEvent::Exited {
                        pane: self.id,
                        status,
                        link,
                    });
                    return Ending::Closed;
                }
                Ok(Some(HostMessage::AttachedElsewhere)) => {
                    events::send(AppEvent::AttachedElsewhere {
                        pane: self.id,
                        link,
                    });
                    return Ending::Elsewhere;
                }
                Ok(Some(HostMessage::SessionSize(size))) => {
                    sized = true;
                    self.take_size(size);
                }
                Ok(Some(HostMessage::Viewers(viewers))) => {
                    self.replies.store(true, Ordering::Release);
                    events::send(AppEvent::Watch(self.id, WatchNews::Viewers(viewers)));
                }
                Ok(Some(HostMessage::Control(held))) => {
                    events::send(AppEvent::Watch(self.id, WatchNews::Control(held)));
                }
                Ok(Some(HostMessage::Error(reason))) if self.refused(sized) => {
                    events::send(AppEvent::Watch(self.id, WatchNews::Refused(reason)));
                    return Ending::Closed;
                }
                Ok(Some(HostMessage::Dismissed)) => {
                    events::send(AppEvent::Watch(self.id, WatchNews::Dismissed));
                    return Ending::Closed;
                }
                Ok(Some(_)) => {}
                Ok(None) => return Ending::Dropped(None),
                Err(err) => return Ending::Dropped(Some(err)),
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

    pub(super) fn feed(&self, bytes: &[u8], watched: Option<&mut WatchState>) {
        let mut cwd = None;
        let mut opens = Vec::new();
        let mut layouts = Vec::new();
        let mut remotes = Vec::new();
        let mut named_layouts = Vec::new();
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
        let on_segment = |term: &Term<PaneListener>, segment: &[u8], marker: Option<&Marker>| {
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
                // A viewer's output asks nothing of the app; its owner's pane acts on it.
                Some(
                    Marker::OpenSession { .. }
                    | Marker::OpenRemote { .. }
                    | Marker::OpenLayout(_)
                    | Marker::OpenNamedLayout { .. }
                    | Marker::AgentsPanel
                    | Marker::LogPanel
                    | Marker::PanelClosed,
                ) if self.viewer => {}
                // A remote pane's names a session on its host, which the app looks to.
                Some(Marker::OpenSession { id, key }) => {
                    let vouched = key.as_deref().is_some_and(|key| marks.vouches(key));
                    if super::remote::opens_session(self.remote, vouched) {
                        opens.extend(id.parse::<SessionId>().ok());
                    }
                }
                Some(Marker::OpenRemote { key, host }) => {
                    let vouched = marks.vouches(key);
                    remotes.extend(super::remote::asked_host(self.remote, vouched, host));
                }
                Some(Marker::OpenLayout(tabs)) if !self.remote => layouts.push(tabs.clone()),
                Some(Marker::OpenNamedLayout { key, name }) if !self.remote => {
                    if marks.vouches(key) {
                        named_layouts.push(name.clone());
                    }
                }
                Some(Marker::AgentsPanel) => panels.push(AppEvent::AgentsPanel(self.id)),
                Some(Marker::LogPanel) => panels.push(AppEvent::LogPanel(self.id)),
                Some(Marker::PanelClosed) => panels.push(AppEvent::PanelClosed(self.id)),
                _ => {}
            }
        };
        let rules = self.triggers.current();
        let mut hits = Vec::new();
        // A viewer's matches are coloured, but only the owner's pane notifies or marks.
        match watched.filter(|_| rules.reports() && !self.viewer) {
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
        // Reaching into the terminal costs a watcher what it knew of the cursor's row.
        if crate::copy_mode::apply::is_on(screen.term()) {
            crate::copy_mode::apply::clamp(screen.term_mut());
        }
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
        for host in remotes {
            events::send(AppEvent::OpenRemote {
                pane: self.id,
                host,
            });
        }
        for name in named_layouts {
            events::send(AppEvent::OpenNamedLayout {
                pane: self.id,
                name,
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
                remote: self.reported_elsewhere(host),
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

    /// The machine an OSC 7 report names, unless it is this one: by its name now, or one
    /// the session's host says it went by. The name now is kept, for shells started under
    /// it. A remote pane's shell is checked against its own host's names instead.
    pub(super) fn reported_elsewhere(&self, host: String) -> Option<String> {
        if self.remote {
            return Some(host);
        }
        let mut names = self.local_names.borrow_mut();
        perilune_pty::remember(&mut names, perilune_pty::nodename());
        let here = perilune_pty::is_host_among(&host, names.iter().map(String::as_str));
        (!here).then_some(host)
    }

    /// Whether an error refuses this pane: a viewer is refused before the owner's size,
    /// its first word, and later errors only answer something it asked, as for an owner.
    pub(super) fn refused(&self, sized: bool) -> bool {
        self.viewer && !sized
    }

    /// An answer to a query: a reply where the host takes them, which counts even while a
    /// viewer types, and keys otherwise.
    pub(super) fn answer(&self, reply: String) -> ClientMessage {
        if self.replies.load(Ordering::Acquire) {
            ClientMessage::Reply(reply.into_bytes())
        } else {
            ClientMessage::Input(reply.into_bytes())
        }
    }

    pub(super) fn current_size(&self) -> WinSize {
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

    /// Reads the screen with the palette, locked in the order every reader takes them.
    fn with_colors<T>(&self, read: impl FnOnce(&Term<PaneListener>, &RenderPalette) -> T) -> T {
        let screen = self
            .screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let palette = self
            .palette
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        read(screen.term(), &palette)
    }

    /// Tells a program that set mode 2031 whether the colours are light or dark, as they
    /// may have turned while no window was attached.
    fn tell_color_scheme(&self, sender: &SessionSender) {
        if self.viewer {
            return;
        }
        let notice = self.with_colors(|term, palette| {
            crate::colors::color_scheme_on_attach(*term.mode(), term.colors(), palette)
        });
        if let Some(notice) = notice
            && sender.input(notice.as_bytes()).is_err()
        {
            eprintln!("perilune: could not tell a program whether the theme is light or dark");
        }
    }

    fn answer_terminal_events(&self, sender: &SessionSender) {
        for answer in self.answers() {
            // Keys go the way typing does, which a remote link counts.
            let sent = match answer {
                ClientMessage::Input(bytes) => sender.input(&bytes),
                answer => sender.send(&answer),
            };
            if sent.is_err() {
                return;
            }
        }
    }

    /// Acts on what the terminal raised, and returns the answers to what programs asked.
    pub(super) fn answers(&self) -> Vec<ClientMessage> {
        let mut answers = Vec::new();
        for event in self.listener.drain() {
            let answer = match event {
                TermEvent::PtyWrite(text) => Some(self.answer(host_modes::unconfirmed(text))),
                TermEvent::ColorRequest(index, format) => {
                    let [r, g, b] =
                        self.with_colors(|term, palette| palette.query(index, term.colors()));
                    Some(self.answer(format(Rgb { r, g, b })))
                }
                // As keys, never a reply: hosts before this one do not know the question, so
                // would take a reply for the answer to another. While a viewer has control
                // the host answers in its place.
                TermEvent::ColorSchemeRequest => {
                    let dark = self.with_colors(|term, palette| palette.is_dark(term.colors()));
                    Some(ClientMessage::Input(
                        color_scheme::report(dark).into_bytes(),
                    ))
                }
                // The session host owns the size, so it sends mode 2048's reports.
                TermEvent::SizeReportRequest => None,
                TermEvent::TextAreaSizeRequest(format) => {
                    let size = self.current_size();
                    let (cell_width, cell_height) = size.cell_pixels();
                    Some(self.answer(format(WindowSize {
                        num_lines: size.rows,
                        num_cols: size.cols,
                        cell_width: cell_width as u16,
                        cell_height: cell_height as u16,
                    })))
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
                TermEvent::ClipboardLoad(_, answer) if !self.viewer => {
                    events::send(AppEvent::ClipboardRead {
                        pane: self.id,
                        answer,
                    });
                    None
                }
                TermEvent::ClipboardStore(_, text) if !self.viewer => {
                    events::send(AppEvent::ClipboardWrite {
                        pane: self.id,
                        text,
                    });
                    None
                }
                TermEvent::Bell if !self.viewer => {
                    events::send(AppEvent::Bell(self.id));
                    None
                }
                _ => None,
            };
            answers.extend(answer.filter(|_| !self.viewer));
        }
        answers
    }
}
