//! Session events, closing panes, tabs and windows, and layout restore.

use std::collections::BTreeMap;

use iced::{Task, window};
use perilune_client::{Connection, SessionSender, live_sessions};
use perilune_config::{ClipboardAccess, CloseBehavior};
use perilune_proto::{ClientMessage, SessionId};

use crate::app::{App, Message};
use crate::events::AppEvent;
use crate::groups::Group;
use crate::layout::{
    PaneSeed, SavedLayout, SavedWindow, capture, into_tab, restore_groups, restored_active,
};
use crate::overlay::Overlay;
use crate::pane::{ClipboardPermission, Pane, PaneId, PaneState};
use crate::workspace::{Tab, WindowState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Detach,
    End,
}

/// A pane closed before its session showed, and what becomes of that session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abandoned {
    closing: Closing,
    /// The session a remote pane coming back asked for, which its host may have replaced.
    asked: Option<SessionId>,
}

impl Abandoned {
    /// Whether the session that turned up ends: when closing ends it, or when it was
    /// started in place of the one asked for, so nobody has seen it.
    fn ends(self, shown: SessionId) -> bool {
        self.closing == Closing::End || self.asked.is_some_and(|asked| asked != shown)
    }
}

/// What a new window takes in, instead of restoring tabs or starting a session.
pub enum Adopted {
    /// A pane moved out of its tab, in a tab of its own.
    Pane(PaneId),
    /// A group moved out of its window, with its tabs.
    Group(Group, Vec<Tab>),
}

impl App {
    pub fn restore_or_start(&mut self, window: window::Id) -> Task<Message> {
        if let Some(adopted) = self.pending_adopt.pop_front() {
            if let Some(state) = self.windows.get_mut(&window) {
                match adopted {
                    Adopted::Pane(pane) => state.tabs = vec![Tab::new(pane)],
                    Adopted::Group(group, tabs) => {
                        state.tabs = tabs;
                        state.groups = vec![group];
                    }
                }
                state.active = 0;
                state.settle_active();
            }
            self.save_layout();
            return Task::none();
        }
        let saved = self.pending_restore.pop_front();
        let live = self.live_at_launch.clone();
        self.fill_window(window, saved, &live);
        if self.pending_restore.is_empty() {
            Task::none()
        } else {
            self.open_window()
        }
    }

    /// Gives a new window the tabs it was saved with, or else a new session. Saved
    /// sessions reattach when they are `attachable`, and start afresh otherwise.
    pub fn fill_window(
        &mut self,
        window: window::Id,
        saved: Option<SavedWindow>,
        attachable: &[SessionId],
    ) {
        let mut tabs = Vec::new();
        // The saved place of each tab rebuilt, for its name and group.
        let mut kept = Vec::new();
        let mut active = 0;
        let mut names = BTreeMap::new();
        let mut groups = Vec::new();
        if let Some(saved) = saved {
            active = saved.active;
            // Open before the panes start, so their first size leaves room for it.
            if saved.files_sidebar
                && let Some(state) = self.windows.get_mut(&window)
            {
                state.files = Some(crate::files::FilesPanel::new(false));
            }
            for (index, node) in saved.tabs.into_iter().enumerate() {
                let mut start = |seed: PaneSeed| self.pane_from_seed(window, seed, attachable);
                let node = crate::layout::without_lost_viewers(node, attachable);
                if let Some(tab) = node.and_then(|node| into_tab(node, &mut start)) {
                    tabs.push(tab);
                    kept.push(index);
                }
            }
            names = saved.tab_names;
            groups = saved.groups;
        }
        if tabs.is_empty() {
            let pane = self.new_session_pane(window, None);
            tabs.push(Tab::new(pane));
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.tabs = tabs;
            state.groups = Vec::new();
            state.active = restored_active(&kept, active);
            restore_groups(state, &kept, &names, &groups);
        }
    }

    fn pane_from_seed(
        &mut self,
        window: window::Id,
        seed: PaneSeed,
        attachable: &[SessionId],
    ) -> PaneId {
        // A remote pane's host says whether its session still runs.
        if let Some(host) = seed.host.clone() {
            return self.remote_pane(window, host, seed);
        }
        if let Some(watched) = seed.watches.filter(|id| attachable.contains(id)) {
            return self.watch_pane(window, watched);
        }
        match seed.session.filter(|id| attachable.contains(id)) {
            Some(session) => self.attach_pane(window, session),
            None => self.new_session_pane(window, seed.cwd),
        }
    }

    /// Reads the saved layout and notes detached sessions that are not part of it.
    pub fn load_layout(&mut self) {
        let live = live_sessions(&self.paths).unwrap_or_default();
        self.live_at_launch = live.iter().map(|info| info.id).collect();
        if let Some(layout) = SavedLayout::load(&self.paths.layout_file()) {
            // The quick terminal's sessions wait for it, unless it is off.
            let restored: Vec<SessionId> = layout
                .sessions(self.config.quick_terminal.enabled)
                .collect();
            let others = live
                .iter()
                .filter(|info| !info.attached && !restored.contains(&info.id))
                .count();
            if others > 0 {
                self.notice = Some(crate::dialog::Notice {
                    text: format!(
                        "{others} detached session{} still running.",
                        if others == 1 { " is" } else { "s are" }
                    ),
                    action: Some(("Show sessions", perilune_config::AppAction::Sessions)),
                });
            }
            self.pending_restore = layout.windows.into();
            self.pending_quick = layout.quick;
        }
    }

    /// What a pane needs to come back after a relaunch.
    pub fn pane_seed(&self, id: PaneId) -> PaneSeed {
        let pane = self.panes.get(&id);
        PaneSeed {
            session: pane.and_then(Pane::saved_session),
            cwd: pane.and_then(|pane| pane.cwd.clone()),
            host: pane.and_then(|pane| pane.host().cloned()),
            owner: pane
                .and_then(|pane| pane.machine.as_ref())
                .and_then(|machine| machine.owner),
            name: pane.and_then(Pane::remote_name),
            watches: pane.and_then(Pane::watched_session),
        }
    }

    pub fn save_layout(&self) {
        let seed = |id: PaneId| self.pane_seed(id);
        let filled = |id: &window::Id| {
            self.windows
                .get(id)
                .filter(|window| !window.tabs.is_empty())
        };
        let windows = self
            .regular_windows()
            .filter_map(|id| filled(&id))
            .map(|window| capture(window, &seed))
            .collect();
        // Kept as it was until the quick terminal first opens.
        let quick = self
            .quick
            .window()
            .and_then(|id| filled(&id))
            .map(|window| capture(window, &seed))
            .or_else(|| self.pending_quick.clone());
        let layout = SavedLayout {
            version: SavedLayout::VERSION,
            windows,
            quick,
        };
        if let Err(err) = self
            .paths
            .private_data_dir()
            .map_err(std::io::Error::other)
            .and_then(|_| layout.save(&self.paths.layout_file()))
        {
            eprintln!("perilune: could not save the window layout: {err}");
        }
    }

    pub fn on_event(&mut self, event: AppEvent) -> Task<Message> {
        match event {
            AppEvent::Connected {
                pane,
                sender,
                info,
                arrival,
                link,
            } => {
                let Some(state) = self.panes.get_mut(&pane) else {
                    if self
                        .abandoned
                        .remove(&pane)
                        .is_some_and(|abandoned| abandoned.ends(info.id))
                    {
                        self.end_unseen(&sender, info.id);
                    }
                    if sender.detach().is_err() {
                        eprintln!("perilune: the session was already gone when detaching");
                    }
                    return Task::none();
                };
                // A viewer keeps its owner's size, and starts each connection without control.
                match state.watching.as_mut() {
                    Some(watching) => watching.control = false,
                    None => {
                        if sender.resize(state.size).is_err() {
                            eprintln!("perilune: could not size the new session");
                        }
                    }
                }
                let asked = state.saved_session();
                let running = state.info.as_ref().map(|info| info.foreground.clone());
                state.cwd = state.cwd.take().or_else(|| info.cwd.clone());
                state.info = Some(*info);
                state.sender = Some(sender);
                state.state = PaneState::Running;
                state.link = link;
                self.save_layout();
                self.send_held(pane, asked, running);
                self.place_pending(pane);
                if let Some(arrival) = arrival {
                    self.remote_arrived(pane, arrival);
                }
            }
            AppEvent::Failed { pane, error } => {
                self.abandoned.remove(&pane);
                if self.failed_pending(pane) {
                    return Task::none();
                }
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.state = PaneState::Failed(error.clone());
                    pane.discard_held();
                }
                self.notice = Some(format!("Could not start a session: {error}").into());
            }
            AppEvent::Dirty(pane) => {
                crate::a11y::dirty(self, pane);
                if let Some(pane) = self.panes.get(&pane) {
                    pane.dirty
                        .store(false, std::sync::atomic::Ordering::Release);
                }
            }
            AppEvent::Title { pane, title } => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.title = title;
                }
            }
            AppEvent::WorkingDirectory { pane, path, remote } => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.cwd = Some(path);
                    // A remote pane stays on its host, whatever its shell says.
                    match &mut pane.machine {
                        Some(machine) => machine.reported = remote,
                        None => pane.remote = remote,
                    }
                }
            }
            AppEvent::ClipboardWrite { pane, text } => return self.on_clipboard_write(pane, text),
            AppEvent::ClipboardRead { pane, answer } => {
                return self.on_clipboard_read(pane, answer);
            }
            AppEvent::Bell(pane) => return self.attention_for(pane),
            // A remote pane's request names a session on its own host.
            AppEvent::OpenSession { pane, session } => {
                if self.panes.get(&pane).is_some_and(Pane::is_remote) {
                    return self.open_remote_session(pane, session);
                }
                return self.open_session(pane, session);
            }
            AppEvent::OpenRemote { pane, host } => return self.open_remote_from(pane, host),
            AppEvent::OpenLayout { pane, tabs } => return self.open_sent_layout(pane, tabs),
            AppEvent::OpenNamedLayout { pane, name } => return self.open_layout_from(pane, &name),
            AppEvent::AgentsPanel(pane) => {
                self.hide_agents_sidebar(pane);
                self.panel_opened(pane);
            }
            AppEvent::LogPanel(pane) => self.panel_opened(pane),
            AppEvent::PanelClosed(pane) => self.panel_closed(pane),
            // Every update looks for full-screen programs coming and going.
            AppEvent::Tui(_) => {}
            AppEvent::Triggered(pane) => self.on_triggered(pane),
            AppEvent::CommandFinished { pane, record } => {
                // Also covers a panel that ended without saying so, as when killed.
                self.panel_closed(pane);
                crate::a11y::finished(self, pane);
                self.maybe_notify(pane, &record);
            }
            AppEvent::LastOutput { pane, text } => return self.remote_last_output(pane, text),
            // News from a link since replaced is stale, and must not end the new one.
            AppEvent::Exited { pane, link, .. } => {
                if self.panes.get(&pane).is_some_and(|pane| pane.link == link) {
                    return self.close_pane(pane, Closing::Detach);
                }
            }
            AppEvent::AttachedElsewhere { pane, link } => {
                if let Some(pane) = self.panes.get_mut(&pane)
                    && pane.link == link
                {
                    pane.sender = None;
                    pane.state = PaneState::Elsewhere;
                    pane.viewers = Default::default();
                }
            }
            AppEvent::Reconnecting {
                pane,
                attempt,
                next,
                reason,
            } => self.remote_reconnecting(pane, attempt, next, reason),
            AppEvent::Info { pane, info } => self.remote_info(pane, &info),
            AppEvent::Taken { pane } => self.remote_taken(pane),
            AppEvent::Disconnected { pane, reason } => {
                self.remote.forget(pane);
                self.abandoned.remove(&pane);
                if let Some(pane) = self.panes.get_mut(&pane)
                    && matches!(
                        pane.state,
                        PaneState::Running | PaneState::Reconnecting { .. }
                    )
                {
                    pane.sender = None;
                    pane.state = PaneState::Lost(reason);
                    // Retrying has stopped, so what was held is not sent.
                    pane.discard_held();
                    pane.viewers = Default::default();
                }
            }
            AppEvent::ConfigChanged(Ok(loaded)) => {
                let notice = loaded.notice();
                let applied = self.apply_config(loaded.config);
                match notice {
                    Some(notice) => self.notice = Some(notice.into()),
                    None => self.dismiss_notice(),
                }
                return applied;
            }
            AppEvent::ConfigChanged(Err(err)) => {
                self.notice = Some(format!("Kept the previous settings: {err}").into())
            }
            AppEvent::Menu(id) => return self.on_menu(&id),
            AppEvent::Shortcut(id) => return self.on_shortcut(id),
            #[cfg(debug_assertions)]
            AppEvent::Drive(crate::drive::Step::Action(action)) => {
                return self.on_menu(action.id());
            }
            #[cfg(debug_assertions)]
            AppEvent::Drive(crate::drive::Step::Page(page)) => {
                return self.on_settings(crate::settings::SettingsMessage::Page(page));
            }
            #[cfg(debug_assertions)]
            AppEvent::Drive(crate::drive::Step::Scroll(y)) => {
                let offset = iced::widget::operation::RelativeOffset { x: 0.0, y };
                return iced::widget::operation::snap_to(crate::settings::PAGE_ID, offset);
            }
            AppEvent::FilesChanged(paths) => return self.files_changed(&paths),
            AppEvent::Watch(pane, news) => return self.on_watch(pane, news),
            AppEvent::Access(event) => return crate::a11y::on_event(self, event),
        }
        Task::none()
    }

    fn on_clipboard_write(&mut self, pane: PaneId, text: String) -> Task<Message> {
        let policy = self.config.clipboard.osc52;
        let Some(state) = self.panes.get(&pane) else {
            return Task::none();
        };
        match (policy, state.clipboard) {
            (ClipboardAccess::Allow, _) | (ClipboardAccess::Ask, ClipboardPermission::Allowed) => {
                iced::clipboard::write(text)
            }
            (ClipboardAccess::Deny, _) | (ClipboardAccess::Ask, ClipboardPermission::Denied) => {
                Task::none()
            }
            (ClipboardAccess::Ask, ClipboardPermission::Ask) => {
                if let Some(window) = self.visible_window_of(pane)
                    && !self.overlays.contains_key(&window)
                {
                    self.overlays
                        .insert(window, Overlay::Clipboard { pane, text });
                }
                Task::none()
            }
        }
    }

    /// The window showing this pane right now, so a prompt is never about something out of view.
    pub(crate) fn visible_window_of(&self, pane: PaneId) -> Option<window::Id> {
        let (window, tab) = crate::workspace::find_window(self.windows.iter(), pane)?;
        (self.windows.get(&window)?.active == tab).then_some(window)
    }

    pub(crate) fn attention_for(&self, pane: PaneId) -> Task<Message> {
        match crate::workspace::find_window(self.windows.iter(), pane) {
            Some((window, _)) if !self.windows.get(&window).is_some_and(|state| state.focused) => {
                window::request_user_attention(window, Some(window::UserAttention::Informational))
            }
            _ => Task::none(),
        }
    }

    /// The terminal window last in front, which menu items act on. A hidden quick terminal
    /// is out of sight, so it is not one.
    pub(crate) fn front_window(&self) -> Option<window::Id> {
        self.last_focused
            .filter(|window| self.windows.contains_key(window) && !self.quick.hidden(*window))
            .or_else(|| self.regular_windows().next())
    }

    /// Menu items act on the terminal window last in front, even while settings has focus.
    pub(crate) fn on_menu(&mut self, id: &str) -> Task<Message> {
        if let Some(op) = crate::files::actions::MenuOp::from_id(id) {
            return self.on_files_menu(op);
        }
        if let Some(op) = crate::tab_menu::TabMenuOp::from_id(id) {
            return self.on_tab_menu(op);
        }
        let Some(action) = crate::menu::action_for(id) else {
            return Task::none();
        };
        let settings_in_front = self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.focused);
        if settings_in_front
            && matches!(
                action,
                perilune_config::AppAction::ClosePane | perilune_config::AppAction::CloseTab
            )
        {
            return self.close_settings();
        }
        match (self.front_window(), action) {
            (Some(window), _) => self.perform(window, action),
            (None, perilune_config::AppAction::Settings) => self.open_settings(),
            // The answer shows once a window opens.
            (None, perilune_config::AppAction::CheckForUpdates) => self.check_for_updates(true),
            (None, perilune_config::AppAction::InstallUpdate) => self.install_update(None),
            (None, perilune_config::AppAction::NewWindow) => self.open_window(),
            (None, perilune_config::AppAction::Quit) => self.quit(),
            (None, _) => Task::none(),
        }
    }

    pub fn on_window_event(&mut self, window: window::Id, event: window::Event) -> Task<Message> {
        if let Some(settings) = self
            .settings
            .as_mut()
            .filter(|settings| settings.id == window)
        {
            return match event {
                window::Event::CloseRequested => self.close_settings(),
                window::Event::Focused | window::Event::Unfocused => {
                    settings.focused = matches!(event, window::Event::Focused);
                    self.sync_secure_input();
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        match event {
            window::Event::CloseRequested => return self.close_window(window),
            window::Event::Focused | window::Event::Unfocused => {
                let focused = matches!(event, window::Event::Focused);
                if focused {
                    self.last_focused = Some(window);
                }
                if let Some(state) = self.windows.get_mut(&window) {
                    state.focused = focused;
                }
                self.sync_secure_input();
                self.blink_on = true;
                crate::a11y::window_focus(self, window, focused);
                self.report_focus(window, focused);
                return self.quick_focus(window, focused);
            }
            window::Event::Resized(size) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.size = size;
                }
                return crate::glass::measure_titlebar(window);
            }
            // Files dragged in from Finder are typed at the focused pane's prompt, unless
            // that would send this machine's paths to another.
            window::Event::FileDropped(path) => {
                if let Some(pane) = self
                    .windows
                    .get(&window)
                    .and_then(crate::workspace::WindowState::focused_pane)
                {
                    return self.insert_paths(pane, &[path]);
                }
            }
            window::Event::Rescaled(scale) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.scale = scale;
                }
                self.refresh_cells();
            }
            window::Event::Opened { size, .. } => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.size = size;
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn report_focus(&self, window: window::Id, focused: bool) {
        use perilune_term::alacritty_terminal::term::TermMode;
        let Some(pane) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|id| self.panes.get(&id))
        else {
            return;
        };
        if pane.screen().term().mode().contains(TermMode::FOCUS_IN_OUT) {
            pane.send(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    pub fn close_pane(&mut self, pane: PaneId, closing: Closing) -> Task<Message> {
        let Some((window, tab_index)) = crate::workspace::find_window(self.windows.iter(), pane)
        else {
            for state in self.windows.values_mut() {
                if state.floating == Some(pane) {
                    state.floating = None;
                }
            }
            self.drop_pane(pane, closing);
            return Task::none();
        };
        let keeps_tab = self
            .windows
            .get_mut(&window)
            .and_then(|state| state.tabs.get_mut(tab_index))
            .is_some_and(|tab| tab.remove(pane));
        self.drop_pane(pane, closing);
        let task = if keeps_tab {
            Task::none()
        } else {
            self.close_tab(window, tab_index)
        };
        self.save_layout();
        task
    }

    pub fn close_focused(&mut self, window: window::Id) -> Task<Message> {
        let Some(pane) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
        else {
            return Task::none();
        };
        let closing = match self.config.app.close {
            CloseBehavior::Detach => Closing::Detach,
            CloseBehavior::End => Closing::End,
        };
        if closing == Closing::End {
            return self.confirm_end(window, pane);
        }
        self.close_pane(pane, closing)
    }

    pub fn confirm_end(&mut self, window: window::Id, pane: PaneId) -> Task<Message> {
        let busy = self
            .panes
            .get(&pane)
            .and_then(|pane| self.running_job(pane));
        match busy {
            Some(job) => {
                self.overlays
                    .insert(window, Overlay::ConfirmEnd { pane, job });
                Task::none()
            }
            None => self.close_pane(pane, Closing::End),
        }
    }

    /// What runs in a pane's session that ending it would stop.
    fn running_job(&self, pane: &Pane) -> Option<String> {
        match pane.session_id() {
            Some(id) => {
                Connection::open(&self.paths, id)
                    .ok()?
                    .query_info()
                    .ok()?
                    .foreground
            }
            // Asking a remote host would wait on the network, so what its heartbeat last
            // heard answers, and else the screen.
            None if pane.is_remote() => pane
                .info
                .as_ref()
                .and_then(|info| info.foreground.clone())
                .or_else(|| (pane.is_running() || pane.in_tui()).then(|| pane.label())),
            None => None,
        }
    }

    pub(crate) fn drop_pane(&mut self, pane: PaneId, closing: Closing) {
        let Some(mut pane) = self.panes.remove(&pane) else {
            return;
        };
        // Closing a viewer pane only stops it watching; the session is its owner's.
        let closing = if pane.watching.is_some() {
            Closing::Detach
        } else {
            closing
        };
        self.remote.forget(pane.id);
        // A remote pane reconnecting may be mid-try, as one connecting is.
        let trying = matches!(
            pane.state,
            PaneState::Connecting | PaneState::Reconnecting { .. }
        );
        if trying {
            let unseen = if pane.new_session && pane.info.is_none() {
                Closing::End
            } else {
                closing
            };
            let asked = pane.is_remote().then(|| pane.saved_session()).flatten();
            let abandoned = Abandoned {
                closing: unseen,
                asked,
            };
            self.abandoned.insert(pane.id, abandoned);
        }
        if closing == Closing::End {
            match (pane.session_id(), pane.host()) {
                (Some(id), _) => self.end_session(id),
                (None, Some(host)) if pane.sender.is_none() && pane.info.is_some() => {
                    let left = if pane.state == PaneState::Elsewhere {
                        format!("The session on {host} is attached elsewhere, so it runs on.")
                    } else {
                        format!("{host} is out of reach, so its session may still run there.")
                    };
                    self.notice = Some(left.into());
                }
                (None, _) => pane.end_remote(),
            }
        }
        pane.detach();
    }

    /// Ends a session whose pane closed before it showed. A remote one's id names nothing
    /// here, so it ends over its own link.
    fn end_unseen(&self, sender: &SessionSender, id: SessionId) {
        if !sender.is_remote() {
            self.end_session(id);
        } else if let Err(err) = sender.send(&ClientMessage::Kill) {
            eprintln!("perilune: could not end the unseen remote session {id}: {err}");
        }
    }

    fn end_session(&self, id: SessionId) {
        let paths = self.paths.clone();
        std::thread::spawn(move || {
            if let Err(err) = Connection::open(&paths, id).and_then(Connection::kill) {
                eprintln!("perilune: could not end session {id}: {err}");
            }
        });
    }

    pub fn close_tab(&mut self, window: window::Id, index: usize) -> Task<Message> {
        let Some(tab) = self
            .windows
            .get_mut(&window)
            .and_then(|state| state.close_tab(index))
        else {
            return Task::none();
        };
        for pane in tab.panes().collect::<Vec<_>>() {
            self.drop_pane(pane, Closing::Detach);
        }
        let empty = self
            .windows
            .get(&window)
            .is_some_and(|state| state.tabs.is_empty());
        self.save_layout();
        if empty {
            self.close_window(window)
        } else {
            Task::none()
        }
    }

    pub fn close_window(&mut self, window: window::Id) -> Task<Message> {
        crate::a11y::closed(self, window);
        self.close_floating(window);
        if let Some(state) = self.windows.remove(&window) {
            for pane in state.panes().collect::<Vec<_>>() {
                self.drop_pane(pane, Closing::Detach);
            }
        }
        self.overlays.remove(&window);
        self.quick_closed(window);
        self.save_layout();
        if self.regular_windows().next().is_none() && !self.runs_without_windows() {
            // Detaches the quick terminal too, keeping it for the next launch.
            return Task::batch([window::close(window), self.quit()]);
        }
        window::close(window)
    }

    /// Quitting keeps the layout so every pane reattaches on the next launch.
    pub fn quit(&mut self) -> Task<Message> {
        let windows: Vec<window::Id> = self.windows.keys().copied().collect();
        for window in windows {
            self.close_floating(window);
        }
        self.save_layout();
        for pane in self.panes.values_mut() {
            pane.detach();
        }
        iced::exit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_started_in_place_of_the_one_asked_for_ends_with_its_pane() {
        let asked: SessionId = "abcdefgh".parse().unwrap();
        let other: SessionId = "zzzzzzzz".parse().unwrap();
        let detached = Abandoned {
            closing: Closing::Detach,
            asked: Some(asked),
        };
        assert!(!detached.ends(asked), "the session asked for is kept");
        assert!(detached.ends(other), "nobody has seen its replacement");
        let ended = Abandoned {
            closing: Closing::End,
            asked: None,
        };
        assert!(ended.ends(other));
        let local = Abandoned {
            closing: Closing::Detach,
            asked: None,
        };
        assert!(!local.ends(other));
    }
}
