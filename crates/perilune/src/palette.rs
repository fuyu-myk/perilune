//! The fuzzy command palette: actions, tabs, sessions, recent directories and hosts.

use iced::widget::{Column, button, column, container, opaque, row, text, text_input};
use iced::{Element, Fill, Task, window};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher};
use perilune_client::live_sessions;
use perilune_config::AppAction;
use perilune_proto::{HostAlias, InvalidHost, SessionId};

use crate::app::{App, Message};
use crate::chrome::{card_style, truncate};
use crate::overlay::{Overlay, OverlayMessage};
use crate::pane::Pane;

const INPUT_ID: &str = "perilune-palette-input";
const VISIBLE_ROWS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    Sessions,
    /// A host to open a remote tab on, as typed.
    Hosts,
    /// A running session to watch, shown in this app or not.
    Watch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Action(AppAction),
    Tab(usize),
    NewSession,
    Attach(SessionId),
    NewTabIn(String),
    OpenLayout(String),
    Remote(HostAlias),
    Watch(SessionId),
    Viewers(crate::pane::PaneId, crate::viewers::ViewerOp),
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub label: String,
    pub detail: String,
    pub choice: Choice,
}

pub struct PaletteState {
    mode: PaletteMode,
    /// For a remote tab, the hosts `~/.ssh/config` names.
    hosts: Vec<HostAlias>,
    query: String,
    items: Vec<PaletteItem>,
    visible: Vec<usize>,
    selected: usize,
}

#[derive(Debug, Clone)]
pub enum PaletteMessage {
    Query(String),
    /// The hosts `~/.ssh/config` names, read off the UI thread.
    Hosts(Vec<HostAlias>),
    Move(i32),
    Pick(usize),
    Submit,
}

pub fn focus_input() -> Task<Message> {
    iced::widget::operation::focus(INPUT_ID)
}

impl PaletteState {
    pub fn open(app: &App, window: window::Id, mode: PaletteMode) -> Self {
        let items = match mode {
            PaletteMode::Commands => command_items(app, window),
            PaletteMode::Sessions => session_items(app, true),
            PaletteMode::Hosts => Vec::new(),
            PaletteMode::Watch => crate::viewers::watch_items(app),
        };
        let mut state = Self {
            mode,
            hosts: Vec::new(),
            query: String::new(),
            visible: Vec::new(),
            items,
            selected: 0,
        };
        state.refilter();
        state
    }

    fn refilter(&mut self) {
        if self.mode == PaletteMode::Hosts {
            self.items = host_items(&self.hosts, &self.query);
        }
        let pattern = Pattern::parse(&self.query, CaseMatching::Ignore, Normalization::Smart);
        let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
        let haystacks: Vec<(usize, String)> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| (index, format!("{} {}", item.label, item.detail)))
            .collect();
        self.visible = pattern
            .match_list(
                haystacks.iter().map(|(index, text)| Haystack(*index, text)),
                &mut matcher,
            )
            .into_iter()
            .map(|(haystack, _)| haystack.0)
            .collect();
        self.selected = 0;
    }

    /// What its field says while empty.
    pub fn placeholder(&self) -> &'static str {
        match self.mode {
            PaletteMode::Commands => "Type a command, tab, session or directory",
            PaletteMode::Sessions => "Pick a session to attach",
            PaletteMode::Hosts => "Type a host to open a tab on, as you would after ssh",
            PaletteMode::Watch => "Pick a session to watch",
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The options listed, as `view` lists them, and which of them is selected.
    pub fn options(&self) -> impl Iterator<Item = &PaletteItem> {
        self.visible
            .iter()
            .take(VISIBLE_ROWS * 4)
            .filter_map(|index| self.items.get(*index))
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn chosen(&self) -> Option<&Choice> {
        self.visible
            .get(self.selected)
            .and_then(|index| self.items.get(*index))
            .map(|item| &item.choice)
    }
}

/// The host typed so far as an item to pick, or why it cannot be one.
fn typed_host(query: &str) -> Result<PaletteItem, InvalidHost> {
    let host: HostAlias = query.trim().parse()?;
    Ok(PaletteItem {
        label: format!("Open a tab on {host}"),
        detail: "over ssh".into(),
        choice: Choice::Remote(host),
    })
}

/// The hosts `~/.ssh/config` names, then the host typed when it is not one of them, so
/// Return on a partly typed name opens the listed host it begins.
fn host_items(hosts: &[HostAlias], query: &str) -> Vec<PaletteItem> {
    let typed = typed_host(query)
        .ok()
        .filter(|item| !matches!(&item.choice, Choice::Remote(host) if hosts.contains(host)));
    let listed = hosts.iter().map(|host| PaletteItem {
        label: format!("Open a tab on {host}"),
        detail: "~/.ssh/config".into(),
        choice: Choice::Remote(host.clone()),
    });
    listed.chain(typed).collect()
}

struct Haystack<'a>(usize, &'a String);

impl AsRef<str> for Haystack<'_> {
    fn as_ref(&self) -> &str {
        self.1
    }
}

fn humanize(action: AppAction) -> String {
    let id = action.id().replace('-', " ");
    let mut chars = id.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The actions the palette lists. Tabs are listed by title instead of number, and Update
/// only once a check found a newer version to install.
fn listed_actions(can_install: bool) -> impl Iterator<Item = AppAction> {
    const HIDDEN: [AppAction; 11] = [
        AppAction::Unbound,
        AppAction::Palette,
        AppAction::Tab1,
        AppAction::Tab2,
        AppAction::Tab3,
        AppAction::Tab4,
        AppAction::Tab5,
        AppAction::Tab6,
        AppAction::Tab7,
        AppAction::Tab8,
        AppAction::Tab9,
    ];
    AppAction::ALL.iter().copied().filter(move |action| {
        !HIDDEN.contains(action) && (can_install || *action != AppAction::InstallUpdate)
    })
}

fn command_items(app: &App, window: window::Id) -> Vec<PaletteItem> {
    let mut items: Vec<PaletteItem> = listed_actions(app.updates.can_install())
        .map(|action| PaletteItem {
            label: humanize(action),
            detail: shortcut_of(app, action),
            choice: Choice::Action(action),
        })
        .collect();
    if let Some(state) = app.windows.get(&window) {
        items.extend(
            state
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| PaletteItem {
                    label: format!("Go to tab {}", index + 1),
                    detail: crate::tab_bar::title(app, tab),
                    choice: Choice::Tab(index),
                }),
        );
    }
    items.extend(session_items(app, false));
    items.extend(crate::viewers::viewer_items(app, window));
    let layouts = perilune_config::layouts::layout_names(&app.paths).unwrap_or_default();
    items.extend(layouts.into_iter().map(|name| PaletteItem {
        label: format!("Open layout: {name}"),
        detail: String::new(),
        choice: Choice::OpenLayout(name),
    }));
    let mut directories: Vec<String> = app
        .panes
        .values()
        .filter(|pane| !pane.is_remote())
        .filter_map(|pane| pane.cwd.clone())
        .collect();
    directories.sort();
    directories.dedup();
    items.extend(directories.into_iter().map(|dir| PaletteItem {
        label: format!(
            "New tab in {}",
            crate::chrome::truncate(&shorten_home(&dir), 48)
        ),
        detail: String::new(),
        choice: Choice::NewTabIn(dir),
    }));
    items
}

fn session_items(app: &App, include_new: bool) -> Vec<PaletteItem> {
    let open: Vec<SessionId> = app.panes.values().filter_map(Pane::session_id).collect();
    let mut items = Vec::new();
    if include_new {
        items.push(PaletteItem {
            label: "New session".into(),
            detail: "in a new tab".into(),
            choice: Choice::NewSession,
        });
    }
    let sessions = live_sessions(&app.paths).unwrap_or_default();
    items.extend(
        sessions
            .into_iter()
            .filter(|info| !open.contains(&info.id))
            .map(|info| {
                let state = if info.attached {
                    "attached elsewhere"
                } else {
                    "detached"
                };
                let place = info.cwd.as_deref().map(shorten_home).unwrap_or_default();
                PaletteItem {
                    label: format!("Attach {}", info.label()),
                    detail: [state, &place, info.foreground.as_deref().unwrap_or("")]
                        .iter()
                        .filter(|part| !part.is_empty())
                        .copied()
                        .collect::<Vec<_>>()
                        .join(" · "),
                    choice: Choice::Attach(info.id),
                }
            }),
    );
    items
}

fn shortcut_of(app: &App, action: AppAction) -> String {
    app.bindings
        .iter()
        .find(|(_, bound)| **bound == action)
        .map(|(chord, _)| chord.to_string())
        .unwrap_or_default()
}

pub(crate) fn shorten_home(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

impl App {
    /// Asks for the hosts `~/.ssh/config` names for the palette in `window`. One read, off
    /// the UI thread so a slow disk never holds a window, answers every palette that asks
    /// while it runs.
    pub fn load_hosts(&mut self, window: window::Id) -> Task<Message> {
        if !self.remote.want_hosts(window) {
            return Task::none();
        }
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| {
                    std::env::var_os("HOME")
                        .map(|home| perilune_client::ssh_hosts(std::path::Path::new(&home)))
                        .unwrap_or_default()
                })
                .await
                .inspect_err(|err| eprintln!("perilune: reading ~/.ssh/config failed: {err}"))
                .unwrap_or_default()
            },
            Message::HostsLoaded,
        )
    }

    pub fn on_hosts_loaded(&mut self, hosts: Vec<HostAlias>) -> Task<Message> {
        let windows = self.remote.hosts_read();
        Task::batch(
            windows
                .into_iter()
                .map(|window| self.on_palette(window, PaletteMessage::Hosts(hosts.clone())))
                .collect::<Vec<_>>(),
        )
    }

    pub fn on_palette(&mut self, window: window::Id, message: PaletteMessage) -> Task<Message> {
        let Some(Overlay::Palette(state)) = self.overlays.get_mut(&window) else {
            return Task::none();
        };
        match message {
            PaletteMessage::Query(query) => {
                state.query = query;
                state.refilter();
            }
            PaletteMessage::Hosts(hosts) => {
                state.hosts = hosts;
                state.refilter();
            }
            PaletteMessage::Move(step) => {
                let count = state.visible.len();
                if count > 0 {
                    state.selected =
                        (state.selected as i64 + i64::from(step)).rem_euclid(count as i64) as usize;
                }
            }
            PaletteMessage::Pick(row) => {
                state.selected = row;
                return self.on_overlay(window, OverlayMessage::Confirm);
            }
            PaletteMessage::Submit => return self.on_overlay(window, OverlayMessage::Confirm),
        }
        Task::none()
    }

    pub fn run_palette_choice(&mut self, window: window::Id, state: PaletteState) -> Task<Message> {
        let Some(choice) = state.chosen().cloned() else {
            return Task::none();
        };
        match choice {
            Choice::Action(action) => self.perform(window, action),
            Choice::Tab(index) => {
                if let Some(window) = self.windows.get_mut(&window) {
                    window.select(index);
                }
                Task::none()
            }
            Choice::NewSession => self.perform(window, AppAction::NewTab),
            Choice::Attach(session) => {
                let pane = self.attach_pane(window, session);
                if let Some(state) = self.windows.get_mut(&window) {
                    state.add_tab(pane);
                }
                self.save_layout();
                Task::none()
            }
            Choice::OpenLayout(name) => self.open_named_layout(window, &name),
            Choice::Remote(host) => {
                self.open_remote_tab(window, host);
                Task::none()
            }
            Choice::Watch(session) => self.watch_session(window, session),
            Choice::Viewers(pane, op) => {
                self.viewer_op(pane, op);
                Task::none()
            }
            Choice::NewTabIn(dir) => {
                let pane = self.new_session_pane(window, Some(dir));
                if let Some(state) = self.windows.get_mut(&window) {
                    state.add_tab(pane);
                }
                self.save_layout();
                Task::none()
            }
        }
    }
}

pub fn view<'a>(app: &'a App, window: window::Id, state: &'a PaletteState) -> Element<'a, Message> {
    let input = text_input(state.placeholder(), &state.query)
        .id(INPUT_ID)
        .on_input(move |query| {
            Message::Overlay(
                window,
                OverlayMessage::Palette(PaletteMessage::Query(query)),
            )
        })
        .on_submit(Message::Overlay(
            window,
            OverlayMessage::Palette(PaletteMessage::Submit),
        ))
        .padding(10)
        .size(15);
    let mut rows = Column::new().spacing(2);
    for (row_index, item_index) in state.visible.iter().enumerate().take(VISIBLE_ROWS * 4) {
        let item = &state.items[*item_index];
        let selected = row_index == state.selected;
        let line = row![
            text(truncate(&item.label, 60)).size(13).width(Fill),
            text(truncate(&item.detail, 48))
                .size(12)
                .style(text::secondary),
        ]
        .spacing(12);
        rows = rows.push(
            button(line)
                .width(Fill)
                .padding([6, 10])
                .on_press(Message::Overlay(
                    window,
                    OverlayMessage::Palette(PaletteMessage::Pick(row_index)),
                ))
                .style(move |theme, status| {
                    let base = if selected {
                        button::primary(theme, status)
                    } else {
                        button::text(theme, status)
                    };
                    button::Style {
                        border: iced::Border {
                            radius: 6.0.into(),
                            ..base.border
                        },
                        ..base
                    }
                }),
        );
    }
    if state.visible.is_empty() {
        let why = match state.mode {
            PaletteMode::Hosts => typed_host(&state.query)
                .err()
                .map_or_else(String::new, |err| err.to_string()),
            PaletteMode::Commands | PaletteMode::Sessions | PaletteMode::Watch => {
                "Nothing matches.".to_owned()
            }
        };
        rows = rows.push(container(text(why).size(13)).padding(10));
    }
    let list = crate::chrome::quiet_scroll(rows).height(iced::Length::Shrink);
    opaque(
        container(column![input, list].spacing(8).width(620))
            .max_height(460.0)
            .padding(12)
            .style(card_style(app)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_typed_host_is_listed_after_those_from_ssh_config() {
        let hosts: Vec<HostAlias> = ["devbox", "build"].map(|host| host.parse().unwrap()).into();
        let labels = |query: &str| -> Vec<String> {
            host_items(&hosts, query)
                .into_iter()
                .map(|item| item.label)
                .collect()
        };
        assert_eq!(labels(""), ["Open a tab on devbox", "Open a tab on build"]);
        assert_eq!(
            labels("me@db"),
            [
                "Open a tab on devbox",
                "Open a tab on build",
                "Open a tab on me@db"
            ]
        );
        assert_eq!(
            labels("devbox").len(),
            2,
            "a listed host is not offered twice"
        );
        assert_eq!(labels("a;b").len(), 2, "a hostile host is not offered");
    }

    #[test]
    fn update_is_listed_only_once_a_check_found_one_to_install() {
        let lists_update =
            |can_install| listed_actions(can_install).any(|a| a == AppAction::InstallUpdate);
        assert!(!lists_update(false));
        assert!(lists_update(true));
        assert!(listed_actions(false).any(|a| a == AppAction::CheckForUpdates));
    }

    #[test]
    fn a_typed_host_becomes_a_remote_tab_to_pick() {
        let item = typed_host("  me@devbox ").unwrap();
        assert_eq!(item.label, "Open a tab on me@devbox");
        assert_eq!(item.choice, Choice::Remote("me@devbox".parse().unwrap()));
    }

    #[test]
    fn a_host_ssh_would_misread_is_refused_with_the_reason() {
        assert_eq!(typed_host("").unwrap_err(), InvalidHost::Empty);
        assert_eq!(
            typed_host("-oProxyCommand=sh").unwrap_err(),
            InvalidHost::LeadingDash
        );
        assert_eq!(typed_host("a;b").unwrap_err(), InvalidHost::Character);
    }
}
