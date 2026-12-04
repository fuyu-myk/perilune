//! Panes whose session runs on another machine, reached over ssh: new tabs, splits from a
//! remote pane, panes coming back after a relaunch, and what their hosts tell the app.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use iced::{Task, window};
use perilune_client::SshSettings;
use perilune_client::layout::RemoteStart;
use perilune_config::{Config, Palette, Rgb};
use perilune_proto::{
    ClientMessage, HostAlias, OwnerToken, ProxyRequest, RemoteSpawn, SessionId, SessionInfo,
    SpawnColors, WinSize,
};

use crate::app::{App, Message};
use crate::layout::PaneSeed;
use crate::pane::{Arrival, Dropped, Origin, Pane, PaneId, PaneState, RemoteOrigin};
use crate::workspace::{WindowState, input_targets};

/// Pastes into a pane on another machine are at most this long. A longer one could fill the
/// link's queue, which ends the link rather than send typing with a gap in it.
const MAX_REMOTE_PASTE: usize = 1024 * 1024;
/// Remote panes one host's programs may have opening at once, so output that asks again
/// and again cannot start ssh after ssh.
const MAX_PENDING: usize = 4;
/// Panes one host's programs may open in `OPEN_WINDOW`.
const MAX_OPENS: usize = 4;
const OPEN_WINDOW: Duration = Duration::from_secs(60);
/// How long a host has to answer Copy Last Output.
const OUTPUT_PATIENCE: Duration = Duration::from_secs(10);
/// Layouts `peri layout` may open in `OPEN_WINDOW`, each perhaps reaching many hosts.
const MAX_LAYOUT_OPENS: usize = 4;

/// What the app remembers about the hosts its remote panes reach.
#[derive(Default)]
pub struct RemoteState {
    /// Hosts already warned that logging out there ends their sessions.
    warned_linger: HashSet<HostAlias>,
    /// Remote panes a program opened, waiting for their session to show.
    pending: HashMap<PaneId, Pending>,
    /// When each host's programs last opened panes, to keep them to a few a minute.
    opened: HashMap<HostAlias, Vec<Instant>>,
    /// When `peri layout` last opened layouts, to keep them to a few a minute.
    layouts_opened: Vec<Instant>,
    /// The palettes waiting on a read of `~/.ssh/config`, while one is under way.
    hosts_waiting: Option<Vec<window::Id>>,
    /// Remote panes asked for their last output: the window that asked last, when, and how
    /// many questions are still unanswered. A link answers in order, so only the answer
    /// that leaves none unanswered is to the latest question. A host drops answers its
    /// client cannot take in time, so questions left over past the patience are given up,
    /// and a late answer to one then counts as the latest, being the same pane's output.
    awaiting_output: HashMap<PaneId, Asked>,
}

struct Asked {
    window: window::Id,
    when: Instant,
    unanswered: u32,
}

impl RemoteState {
    fn expect_output(&mut self, pane: PaneId, window: window::Id, now: Instant) {
        let asked = self.awaiting_output.entry(pane).or_insert(Asked {
            window,
            when: now,
            unanswered: 0,
        });
        // A host drops answers its client cannot take in time, so a question unanswered
        // past the patience never will be.
        if now.saturating_duration_since(asked.when) > OUTPUT_PATIENCE {
            asked.unanswered = 0;
        }
        asked.window = window;
        asked.when = now;
        asked.unanswered += 1;
    }

    /// The window that asked `pane` for its last output, if this answers its latest
    /// question and it asked lately. Output nobody asked for, an answer to an earlier
    /// question, or one that comes long after has none, so a host cannot fill the
    /// clipboard on its own, nor with what was asked before.
    fn asked_output(&mut self, pane: PaneId, now: Instant) -> Option<window::Id> {
        let asked = self.awaiting_output.get_mut(&pane)?;
        asked.unanswered = asked.unanswered.saturating_sub(1);
        if asked.unanswered > 0 {
            return None;
        }
        let asked = self.awaiting_output.remove(&pane)?;
        (now.saturating_duration_since(asked.when) <= OUTPUT_PATIENCE).then_some(asked.window)
    }

    /// Forgets what a pane that went or lost its link was waiting for.
    pub fn forget(&mut self, pane: PaneId) {
        self.awaiting_output.remove(&pane);
        self.pending.remove(&pane);
    }

    /// Notes that `window` wants the hosts; true when a read is to start, as none is
    /// under way.
    pub fn want_hosts(&mut self, window: window::Id) -> bool {
        match &mut self.hosts_waiting {
            Some(waiting) => {
                if !waiting.contains(&window) {
                    waiting.push(window);
                }
                false
            }
            None => {
                self.hosts_waiting = Some(vec![window]);
                true
            }
        }
    }

    /// The palettes the hosts read answers, which ends it.
    pub fn hosts_read(&mut self) -> Vec<window::Id> {
        self.hosts_waiting.take().unwrap_or_default()
    }

    /// Whether `peri layout` may open another layout now, counting it if so.
    pub fn may_open_layout(&mut self, now: Instant) -> bool {
        let recent = &mut self.layouts_opened;
        recent.retain(|when| now.saturating_duration_since(*when) < OPEN_WINDOW);
        if recent.len() >= MAX_LAYOUT_OPENS {
            return false;
        }
        recent.push(now);
        true
    }

    /// Whether `host`'s programs may open another pane now, counting it if so.
    fn may_open(&mut self, host: &HostAlias, now: Instant) -> bool {
        let waiting = self
            .pending
            .values()
            .filter(|pending| pending.host == *host)
            .count();
        let recent = self.opened.entry(host.clone()).or_default();
        recent.retain(|when| now.saturating_duration_since(*when) < OPEN_WINDOW);
        if waiting >= MAX_PENDING || recent.len() >= MAX_OPENS {
            return false;
        }
        recent.push(now);
        true
    }
}

/// A remote pane a program opened: the window it joins, the pane that asked, and its host.
struct Pending {
    window: window::Id,
    from: PaneId,
    host: HostAlias,
}

impl App {
    /// A remote pane's link dropped, and it tries again at `next`, holding what is typed.
    pub fn remote_reconnecting(
        &mut self,
        pane: PaneId,
        attempt: u32,
        next: Instant,
        reason: String,
    ) {
        // A question the old link never answered never will be.
        self.remote.forget(pane);
        if let Some(pane) = self.panes.get_mut(&pane) {
            if let Some(sender) = &pane.sender {
                // Typing the host may not have had leaves what follows it without its start.
                if sender.typed_unheard() {
                    pane.drop_held(Dropped::Unheard);
                }
                // What runs is known only if the screen agrees with what the host last said.
                let busy = pane.is_running() || pane.in_tui();
                let named = pane
                    .info
                    .as_ref()
                    .is_some_and(|info| info.foreground.is_some());
                if busy != named {
                    pane.drop_held(Dropped::Unknown);
                }
            }
            pane.sender = None;
            // Who watches, and who has control, is the old link's news.
            pane.viewers = Default::default();
            pane.state = PaneState::Reconnecting {
                attempt,
                next,
                reason,
            };
        }
    }

    /// A remote pane came back to find another window or terminal took up its session
    /// since, so it waits for Reattach, and what was typed meanwhile goes nowhere.
    pub fn remote_taken(&mut self, pane: PaneId) {
        self.remote.forget(pane);
        let Some(pane) = self.panes.get_mut(&pane) else {
            return;
        };
        pane.sender = None;
        pane.viewers = Default::default();
        pane.state = PaneState::Elsewhere;
        if let Err(why) = pane.take_held(Some(Dropped::Taken)) {
            self.notice = Some(not_sent(why).into());
        }
    }

    /// Sends what was typed while a pane reconnected, if it came back to `asked`, the
    /// session it had, still running `running`, what it ran when last heard from; typing
    /// meant for one program never goes to another. Says why when it is not sent.
    pub fn send_held(
        &mut self,
        pane: PaneId,
        asked: Option<SessionId>,
        running: Option<Option<String>>,
    ) {
        let Some(state) = self.panes.get(&pane) else {
            return;
        };
        let info = state.info.as_ref();
        let mismatch = if info.is_none_or(|info| Some(info.id) != asked) {
            Some(Dropped::NewSession)
        } else if let Some(before) = running {
            info.is_none_or(|info| info.foreground != before)
                .then_some(Dropped::Changed)
        } else {
            Some(Dropped::Unknown)
        };
        match state.take_held(mismatch) {
            Ok(held) if held.is_empty() => {}
            Ok(held) => state.send(&held),
            Err(why) => self.notice = Some(not_sent(why).into()),
        }
    }

    /// What a remote session runs, which ending it asks about without waiting on the link.
    pub fn remote_info(&mut self, pane: PaneId, info: &SessionInfo) {
        if let Some(shown) = self
            .panes
            .get_mut(&pane)
            .and_then(|pane| pane.info.as_mut())
            .filter(|shown| shown.id == info.id)
        {
            shown.foreground.clone_from(&info.foreground);
        }
    }

    /// A remote pane connected. A host whose sessions end at logout says so once a run.
    pub fn remote_arrived(&mut self, pane: PaneId, arrival: Arrival) {
        let Some(machine) = self
            .panes
            .get_mut(&pane)
            .and_then(|pane| pane.machine.as_mut())
        else {
            return;
        };
        machine.hostname = Some(arrival.hostname);
        machine.local_names = arrival.local_names;
        let host = machine.host.clone();
        if arrival.linger_warning && self.remote.warned_linger.insert(host.clone()) {
            self.notice = Some(linger_notice(&host).into());
        }
    }

    /// Whether input for `pane` reaches a pane on another machine, itself or through a tab
    /// that broadcasts.
    pub fn reaches_remote(&self, pane: PaneId) -> bool {
        input_targets(self.windows.iter(), pane)
            .iter()
            .any(|target| self.panes.get(target).is_some_and(Pane::is_remote))
    }

    /// Whether a paste of `text` into `pane` may go; one too long for a remote pane is
    /// refused, saying so.
    pub fn remote_paste_fits(&mut self, pane: PaneId, text: &str) -> bool {
        if text.len() <= MAX_REMOTE_PASTE || !self.reaches_remote(pane) {
            return true;
        }
        self.notice = Some(
            "That paste is over 1 MiB, more than a pane on another machine takes at once, so it \
             was not sent."
                .into(),
        );
        false
    }

    /// `peri ssh` in pane `from` asked for a tab on `host`. Only a pane on this machine may
    /// ask; the reader checked the request carried its key.
    pub fn open_remote_from(&mut self, from: PaneId, host: HostAlias) -> Task<Message> {
        if self.panes.get(&from).is_none_or(Pane::is_remote) {
            return Task::none();
        }
        // Typed in the pane that has the keyboard, and a few a minute at most.
        if let Some(window) = self.typed_at(from)
            && self.remote.may_open(&host, Instant::now())
        {
            self.open_remote_tab(window, host);
        }
        Task::none()
    }

    /// A program in remote pane `from` asked to show `session`, which is on the same host.
    /// It counts only while `from` has the keyboard, so a host cannot move typing meant
    /// for another pane to itself, and focus never leaves for another window. A pane
    /// showing the session comes forward; else one joins a tab once its session shows, and
    /// is dropped without a word if it is not running there. A host opens only a few a
    /// minute.
    pub fn open_remote_session(&mut self, from: PaneId, session: SessionId) -> Task<Message> {
        let Some(host) = self.panes.get(&from).and_then(|pane| pane.host().cloned()) else {
            return Task::none();
        };
        let Some(window) = self.typed_at(from) else {
            return Task::none();
        };
        let shown = self
            .panes
            .values()
            .find(|pane| pane.shows(Some(&host), session))
            .map(|pane| pane.id);
        if let Some(shown) = shown {
            self.bring_forward(shown);
            return Task::none();
        }
        if !self.remote.may_open(&host, Instant::now()) {
            return Task::none();
        }
        let request = ProxyRequest::Attach {
            id: session,
            or_spawn: None,
        };
        let origin = RemoteOrigin {
            ssh: SshSettings::new(&self.config.remote, &host),
            host: host.clone(),
            request,
            owner: new_owner(),
            known_owner: false,
        };
        let pane = self.start_pane(Origin::Remote(Box::new(origin)), Some(window));
        let pending = Pending { window, from, host };
        self.remote.pending.insert(pane, pending);
        Task::none()
    }

    /// A pane a program opened has its session, so it joins a tab, in front only while the
    /// pane that asked still has the keyboard.
    pub fn place_pending(&mut self, pane: PaneId) {
        let Some(pending) = self.remote.pending.remove(&pane) else {
            return;
        };
        let in_front = self.typed_at(pending.from) == Some(pending.window);
        match self.windows.get_mut(&pending.window) {
            Some(state) => {
                let before = state.active;
                let at = state.insert_tab(crate::workspace::Tab::new(pane));
                if !in_front {
                    state.active = if at <= before { before + 1 } else { before };
                }
                self.save_layout();
            }
            None => self.drop_pending(pane),
        }
    }

    /// The window `pane` has the keyboard in, when it is the focused or floating pane of
    /// a focused window.
    pub(crate) fn typed_at(&self, pane: PaneId) -> Option<window::Id> {
        self.windows
            .iter()
            .find(|(_, state)| {
                state.focused
                    && (state.focused_pane() == Some(pane) || state.floating == Some(pane))
            })
            .map(|(id, _)| *id)
    }

    /// Drops a pane a program opened whose session was not there, without a word. True
    /// when `pane` was one.
    pub fn failed_pending(&mut self, pane: PaneId) -> bool {
        if self.remote.pending.remove(&pane).is_none() {
            return false;
        }
        self.drop_pending(pane);
        true
    }

    fn drop_pending(&mut self, pane: PaneId) {
        if let Some(mut pane) = self.panes.remove(&pane) {
            pane.detach();
        }
    }

    /// The tab showing `pane` comes to the front of its window, with `pane` focused; the
    /// window itself is left where it is.
    pub(crate) fn bring_forward(&mut self, pane: PaneId) {
        let Some((window, tab)) = crate::workspace::find_window(self.windows.iter(), pane) else {
            return;
        };
        if let Some(state) = self.windows.get_mut(&window) {
            state.select(tab);
            if let Some(tab) = state.active_tab_mut()
                && let Some(handle) = tab.handle_of(pane)
            {
                tab.focus = handle;
            }
        }
    }

    /// A tab with a new session on `host`, in its own shell and home folder.
    pub fn open_remote_tab(&mut self, window: window::Id, host: HostAlias) {
        let pane = self.remote_pane(window, host, PaneSeed::default());
        if let Some(state) = self.windows.get_mut(&window) {
            state.add_tab(pane);
        }
        self.save_layout();
    }

    /// A pane on `host` showing `session` while it still runs there, or else a new session
    /// in `cwd`, a folder on that host.
    /// A pane on `host`: a new session there, or the one `seed` names, with its token and
    /// its name should it have ended.
    pub fn remote_pane(&mut self, window: window::Id, host: HostAlias, seed: PaneSeed) -> PaneId {
        let size = self
            .estimated_grid(window)
            .unwrap_or(WinSize::cells(80, 24));
        let origin = remote_origin(&self.config, &self.theme.palette, host, size, seed);
        self.start_pane(Origin::Remote(Box::new(origin)), Some(window))
    }

    /// A layout's pane on another machine: the session of its name there, or a new one.
    pub fn layout_remote_pane(&mut self, window: window::Id, start: RemoteStart) -> PaneId {
        let size = self
            .estimated_grid(window)
            .unwrap_or(WinSize::cells(80, 24));
        let spawn = RemoteSpawn {
            typed_command: start.command,
            ..remote_spawn(&self.config, &self.theme.palette, size, start.cwd)
        };
        let request = match start.name {
            Some(name) => ProxyRequest::Open { name, spawn },
            None => ProxyRequest::Spawn(spawn),
        };
        let origin = RemoteOrigin {
            ssh: SshSettings::new(&self.config.remote, &start.host),
            host: start.host,
            request,
            owner: new_owner(),
            known_owner: false,
        };
        self.start_pane(Origin::Remote(Box::new(origin)), Some(window))
    }

    /// The focused pane's host and folder when it is a remote pane, where a split from it
    /// opens.
    pub fn focused_remote(&self, window: window::Id) -> Option<(HostAlias, Option<String>)> {
        let pane = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))?;
        Some((pane.host()?.clone(), pane.cwd.clone()))
    }

    /// Asks the focused remote pane's host for its last output, over the pane's own link;
    /// `None` when the focused pane is not remote.
    pub fn ask_remote_last_output(&mut self, window: window::Id) -> Option<Task<Message>> {
        let id = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)?;
        let pane = self.panes.get(&id).filter(|pane| pane.is_remote())?;
        let asked = pane
            .sender
            .as_ref()
            .is_some_and(|sender| sender.send(&ClientMessage::QueryLastOutput).is_ok());
        if !asked {
            let reason = "the pane is not connected to its host".to_owned();
            return Some(Task::done(Message::LastOutput(window, Err(reason))));
        }
        self.remote.expect_output(id, window, Instant::now());
        Some(Task::none())
    }

    /// A remote pane's last output arrived over its link.
    pub fn remote_last_output(&mut self, pane: PaneId, text: Option<String>) -> Task<Message> {
        match self.remote.asked_output(pane, Instant::now()) {
            Some(window) => Task::done(Message::LastOutput(window, Ok(text))),
            None => Task::none(),
        }
    }
}

fn not_sent(why: Dropped) -> String {
    format!(
        "What was typed while reconnecting was not sent: {}.",
        why.why()
    )
}

fn linger_notice(host: &HostAlias) -> String {
    format!(
        "Sessions on {host} end when you log out of it everywhere. To keep them, run \
         `loginctl enable-linger` there."
    )
}

/// Nothing about this machine goes in the request: only a folder on the host, never a
/// command or variables from here.
pub fn remote_origin(
    config: &Config,
    palette: &Palette,
    host: HostAlias,
    size: WinSize,
    seed: PaneSeed,
) -> RemoteOrigin {
    let spawn = RemoteSpawn {
        name: seed.name,
        ..remote_spawn(config, palette, size, seed.cwd)
    };
    let request = match seed.session {
        Some(id) => ProxyRequest::Attach {
            id,
            or_spawn: Some(spawn),
        },
        None => ProxyRequest::Spawn(spawn),
    };
    RemoteOrigin {
        ssh: SshSettings::new(&config.remote, &host),
        host,
        request,
        known_owner: seed.owner.is_some(),
        owner: seed.owner.or_else(new_owner),
    }
}

/// A new pane's token as its session's owner. Without one it attaches as panes did
/// before owners.
fn new_owner() -> Option<OwnerToken> {
    OwnerToken::random()
        .inspect_err(|err| eprintln!("perilune: attaching without an owner's token: {err}"))
        .ok()
}

/// A new session on another machine, in `cwd` there, with this window's size and colors.
fn remote_spawn(
    config: &Config,
    palette: &Palette,
    size: WinSize,
    cwd: Option<String>,
) -> RemoteSpawn {
    let rgb = |Rgb(r, g, b): Rgb| [r, g, b];
    RemoteSpawn {
        cwd,
        name: None,
        typed_command: None,
        size,
        scrollback: u32::try_from(config.session.scrollback).unwrap_or(u32::MAX),
        colors: Some(SpawnColors {
            foreground: rgb(palette.foreground),
            background: rgb(palette.background),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use perilune_config::Theme;

    use super::*;

    fn origin(session: Option<SessionId>, cwd: Option<&str>) -> (RemoteOrigin, Theme) {
        let config = Config::parse(
            "[remote]\nssh = \"/opt/homebrew/bin/ssh\"\n[session]\nscrollback = 5000\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let host: HostAlias = "me@devbox".parse().unwrap();
        let size = WinSize::cells(90, 30);
        let seed = PaneSeed {
            session,
            cwd: cwd.map(str::to_owned),
            name: session.map(|_| "api".parse().unwrap()),
            ..PaneSeed::default()
        };
        let origin = remote_origin(&config, &theme.palette, host, size, seed);
        (origin, theme)
    }

    #[test]
    fn a_remote_tab_asks_its_host_for_a_shell_in_the_theme_s_colors() {
        let (origin, theme) = origin(None, None);
        assert_eq!(origin.host.as_str(), "me@devbox");
        assert_eq!(origin.ssh.program(), Path::new("/opt/homebrew/bin/ssh"));
        let ProxyRequest::Spawn(spawn) = origin.request else {
            panic!("a new tab starts a session");
        };
        assert_eq!(
            (spawn.cwd, spawn.name, spawn.typed_command),
            (None, None, None)
        );
        assert_eq!(spawn.size, WinSize::cells(90, 30));
        assert_eq!(spawn.scrollback, 5000);
        let Rgb(r, g, b) = theme.palette.foreground;
        assert_eq!(
            spawn.colors.map(|colors| colors.foreground),
            Some([r, g, b])
        );
    }

    #[test]
    fn a_pane_coming_back_attaches_or_starts_again_in_its_folder() {
        let id: SessionId = "abcdefgh".parse().unwrap();
        let (back, _) = origin(Some(id), Some("/home/me/code"));
        let ProxyRequest::Attach {
            id: asked,
            or_spawn: Some(spawn),
        } = back.request
        else {
            panic!("a saved session is attached");
        };
        assert_eq!(asked, id);
        assert_eq!(spawn.cwd.as_deref(), Some("/home/me/code"));
        assert_eq!(
            spawn.name.as_ref().map(|name| name.as_str()),
            Some("api"),
            "one that ended starts again under its name"
        );
        assert!(!back.known_owner, "saved before tokens, it has a new one");
        assert!(back.owner.is_some());

        let (split, _) = origin(None, Some("/srv/app"));
        let ProxyRequest::Spawn(spawn) = split.request else {
            panic!("a split starts a session");
        };
        assert_eq!(spawn.cwd.as_deref(), Some("/srv/app"));
    }

    #[test]
    fn a_host_s_programs_open_only_a_few_panes_a_minute() {
        let mut state = RemoteState::default();
        let host: HostAlias = "devbox".parse().unwrap();
        let other: HostAlias = "other".parse().unwrap();
        let now = Instant::now();
        let allowed = (0..10).filter(|_| state.may_open(&host, now)).count();
        assert_eq!(allowed, MAX_OPENS);
        assert!(state.may_open(&other, now), "each host has its own count");
        assert!(
            state.may_open(&host, now + OPEN_WINDOW),
            "a minute on, it may again"
        );
    }

    #[test]
    fn a_host_s_pending_panes_hold_back_only_that_host() {
        let mut state = RemoteState::default();
        let host: HostAlias = "devbox".parse().unwrap();
        let other: HostAlias = "other".parse().unwrap();
        let window = window::Id::unique();
        for pane in 0..MAX_PENDING {
            let pending = Pending {
                window,
                from: 1,
                host: host.clone(),
            };
            state.pending.insert(100 + pane as PaneId, pending);
        }
        let now = Instant::now();
        assert!(!state.may_open(&host, now), "too many of its own waiting");
        assert!(
            state.may_open(&other, now),
            "another host's are not held back"
        );
    }

    #[test]
    fn one_hosts_read_answers_every_palette_that_asked_meanwhile() {
        let mut state = RemoteState::default();
        let (first, second) = (window::Id::unique(), window::Id::unique());
        assert!(state.want_hosts(first));
        assert!(!state.want_hosts(second), "one read at a time");
        assert!(!state.want_hosts(first));
        assert_eq!(state.hosts_read(), [first, second]);
        assert!(state.want_hosts(second), "the next palette starts another");
    }

    #[test]
    fn peri_layout_opens_only_a_few_layouts_a_minute() {
        let mut state = RemoteState::default();
        let now = Instant::now();
        let allowed = (0..10).filter(|_| state.may_open_layout(now)).count();
        assert_eq!(allowed, MAX_LAYOUT_OPENS);
        assert!(
            state.may_open_layout(now + OPEN_WINDOW),
            "a minute on, it may again"
        );
    }

    #[test]
    fn only_output_that_was_asked_for_lately_is_taken() {
        let mut state = RemoteState::default();
        let window = window::Id::unique();
        let now = Instant::now();
        assert_eq!(state.asked_output(7, now), None);
        state.expect_output(7, window, now);
        assert_eq!(
            state.asked_output(7, now + OUTPUT_PATIENCE / 2),
            Some(window)
        );
        assert_eq!(state.asked_output(7, now), None, "once per question");

        state.expect_output(7, window, now);
        assert_eq!(
            state.asked_output(7, now + OUTPUT_PATIENCE * 2),
            None,
            "too late"
        );
        state.expect_output(8, window, now);
        state.forget(8);
        assert_eq!(state.asked_output(8, now), None, "the pane went");

        // Asked twice in a row: only the answer to the latest counts.
        state.expect_output(9, window, now);
        state.expect_output(9, window, now);
        assert_eq!(state.asked_output(9, now), None, "the answer to the first");
        assert_eq!(
            state.asked_output(9, now),
            Some(window),
            "the answer to the latest"
        );

        // A question whose answer never came is given up once its time is past.
        state.expect_output(10, window, now);
        let again = now + OUTPUT_PATIENCE + Duration::from_secs(1);
        state.expect_output(10, window, again);
        assert_eq!(
            state.asked_output(10, again),
            Some(window),
            "the count recovered"
        );
    }
}
