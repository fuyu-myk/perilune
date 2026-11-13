//! The menu a right-click on a tab opens: rename it, group it, deal with who watches its
//! pane's session, close it.

use iced::{Task, window};

use crate::app::{App, Message};
use crate::drawn_menu::{DrawnMenu, Line};
use crate::groups::{Group, GroupId};
use crate::pane::PaneId;
use crate::viewers::ViewerOp;
use crate::workspace::{Tab, WindowState};

/// The tab a menu was opened for, which its choice acts on.
pub struct MenuFor {
    window: window::Id,
    pane: PaneId,
}

/// Something chosen from the tab menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabMenuOp {
    Rename,
    NewGroup,
    AddTo(GroupId),
    RemoveFromGroup,
    Close,
    Viewer(ViewerOp),
}

impl TabMenuOp {
    fn id(self) -> String {
        match self {
            TabMenuOp::Rename => "tab:rename".to_owned(),
            TabMenuOp::NewGroup => "tab:new-group".to_owned(),
            TabMenuOp::AddTo(group) => format!("tab:add-to:{group}"),
            TabMenuOp::RemoveFromGroup => "tab:remove-from-group".to_owned(),
            TabMenuOp::Close => "tab:close".to_owned(),
            TabMenuOp::Viewer(op) => format!("tab:viewer:{}", op.id()),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Some(match id.strip_prefix("tab:")? {
            "rename" => TabMenuOp::Rename,
            "new-group" => TabMenuOp::NewGroup,
            "remove-from-group" => TabMenuOp::RemoveFromGroup,
            "close" => TabMenuOp::Close,
            other => match other.strip_prefix("viewer:") {
                Some(op) => TabMenuOp::Viewer(ViewerOp::from_id(op)?),
                None => TabMenuOp::AddTo(other.strip_prefix("add-to:")?.parse().ok()?),
            },
        })
    }
}

/// A line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item(TabMenuOp, &'static str),
    /// An item named for what it acts on, such as a viewer.
    Named(TabMenuOp, String),
    /// Add Tab to Group, with the groups to add it to.
    Groups(Vec<(TabMenuOp, String)>),
    Separator,
}

/// What the menu offers for tab `index`.
pub fn entries(state: &WindowState, index: usize) -> Vec<Entry> {
    let own = state.tabs.get(index).and_then(|tab| tab.group);
    let mut others: Vec<(TabMenuOp, String)> = Vec::new();
    for tab in &state.tabs {
        let Some(group) = tab.group.and_then(|id| state.group(id)) else {
            continue;
        };
        let op = TabMenuOp::AddTo(group.id);
        if Some(group.id) != own && !others.iter().any(|(seen, _)| *seen == op) {
            others.push((op, group_label(group)));
        }
    }
    let mut entries = vec![
        Entry::Item(TabMenuOp::Rename, "Rename Tab…"),
        Entry::Separator,
        Entry::Item(TabMenuOp::NewGroup, "Add Tab to New Group"),
    ];
    if !others.is_empty() {
        entries.push(Entry::Groups(others));
    }
    if own.is_some() {
        entries.push(Entry::Item(TabMenuOp::RemoveFromGroup, "Remove from Group"));
    }
    entries.extend([Entry::Separator, Entry::Item(TabMenuOp::Close, "Close Tab")]);
    entries
}

/// `entries` with what can be done about the pane's viewers, before Close Tab.
pub fn with_viewers(mut entries: Vec<Entry>, ops: Vec<(ViewerOp, String)>) -> Vec<Entry> {
    if ops.is_empty() {
        return entries;
    }
    let at = entries.len().saturating_sub(2);
    let named = ops
        .into_iter()
        .map(|(op, label)| Entry::Named(TabMenuOp::Viewer(op), label));
    entries.splice(at..at, std::iter::once(Entry::Separator).chain(named));
    entries
}

/// `entries` as a drawn menu shows them, Add Tab to Group's choices under its heading.
fn lines(entries: &[Entry]) -> Vec<Line> {
    let mut lines = Vec::new();
    for entry in entries {
        match entry {
            Entry::Item(op, label) => lines.push(Line::choice(op.id(), *label)),
            Entry::Named(op, label) => lines.push(Line::choice(op.id(), label.as_str())),
            Entry::Separator => lines.push(Line::Separator),
            Entry::Groups(groups) => {
                lines.push(Line::Heading("Add Tab to Group".to_owned()));
                lines.extend(groups.iter().map(|(op, label)| Line::Choice {
                    id: op.id(),
                    label: label.clone(),
                    indented: true,
                }));
            }
        }
    }
    lines
}

/// A group by its name, or its colour when it has none.
fn group_label(group: &Group) -> String {
    group
        .label()
        .map_or_else(|| format!("{} group", group.color.name()), str::to_owned)
}

impl App {
    /// Pops up the menu for tab `index`.
    pub fn tab_menu(&mut self, window: window::Id, index: usize) -> Task<Message> {
        let Some(state) = self.windows.get(&window) else {
            return Task::none();
        };
        let Some(pane) = state.tabs.get(index).and_then(Tab::focused_pane) else {
            return Task::none();
        };
        let viewers = self
            .panes
            .get(&pane)
            .map(|state| crate::viewers::ops(&state.viewers))
            .unwrap_or_default();
        let entries = with_viewers(entries(state, index), viewers);
        self.tab_menu_for = Some(MenuFor { window, pane });
        match show_menu(window, &entries) {
            Some(shown) => shown,
            None => self.open_drawn_menu(window, DrawnMenu::new(lines(&entries))),
        }
    }

    pub fn on_tab_menu(&mut self, op: TabMenuOp) -> Task<Message> {
        let Some(MenuFor { window, pane }) = self.tab_menu_for.take() else {
            return Task::none();
        };
        let Some(index) = self
            .windows
            .get(&window)
            .and_then(|state| state.locate(pane))
        else {
            return Task::none();
        };
        match op {
            TabMenuOp::Rename => return self.rename_tab(window, index),
            TabMenuOp::NewGroup => return self.add_tab_to_new_group(window, index),
            TabMenuOp::AddTo(group) => self.add_tab_to_group(window, index, group),
            TabMenuOp::RemoveFromGroup => self.remove_tab_from_group(window, index),
            TabMenuOp::Close => return self.close_tab(window, index),
            TabMenuOp::Viewer(op) => self.viewer_op(pane, op),
        }
        Task::none()
    }
}

/// Shows `entries` as the platform's own menu, where there is one.
#[cfg(target_os = "macos")]
fn show_menu(window: window::Id, entries: &[Entry]) -> Option<Task<Message>> {
    if crate::drawn_menu::forced() {
        return None;
    }
    let entries = entries.to_vec();
    // AppKit menus live on the main thread, so the menu is built where it shows.
    let shown = window::run(window, move |handle| {
        let menu = muda::Menu::new();
        let shown = entries
            .iter()
            .try_for_each(|entry| append(&menu, entry))
            .map_err(|err| err.to_string())
            .and_then(|()| {
                perilune_macos::show_context_menu(&handle, &menu).map_err(|err| err.to_string())
            });
        if let Err(err) = shown {
            eprintln!("perilune: could not show the tab menu: {err}");
        }
    });
    Some(shown.discard())
}

#[cfg(target_os = "macos")]
fn append(menu: &muda::Menu, entry: &Entry) -> Result<(), muda::Error> {
    use muda::{MenuItem, PredefinedMenuItem, Submenu};
    match entry {
        Entry::Item(op, label) => menu.append(&MenuItem::with_id(op.id(), label, true, None)),
        Entry::Named(op, label) => menu.append(&MenuItem::with_id(op.id(), label, true, None)),
        Entry::Separator => menu.append(&PredefinedMenuItem::separator()),
        Entry::Groups(groups) => {
            let submenu = Submenu::new("Add Tab to Group", true);
            for (op, label) in groups {
                submenu.append(&MenuItem::with_id(op.id(), label, true, None))?;
            }
            menu.append(&submenu)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn show_menu(_window: window::Id, _entries: &[Entry]) -> Option<Task<Message>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(count: PaneId) -> WindowState {
        let mut state = WindowState::new();
        state.tabs = (1..=count).map(Tab::new).collect();
        state
    }

    #[test]
    fn menu_ids_round_trip() {
        let mut state = window(1);
        let group = state.new_group(0).unwrap();
        for op in [
            TabMenuOp::Rename,
            TabMenuOp::NewGroup,
            TabMenuOp::AddTo(group),
            TabMenuOp::RemoveFromGroup,
            TabMenuOp::Close,
            TabMenuOp::Viewer(ViewerOp::GiveControl(perilune_proto::ViewerId(4))),
            TabMenuOp::Viewer(ViewerOp::DisconnectAll),
        ] {
            assert_eq!(TabMenuOp::from_id(&op.id()), Some(op));
        }
        for stray in ["files:open", "tab:add-to:x", "tab:", "rename-tab"] {
            assert_eq!(TabMenuOp::from_id(stray), None, "{stray}");
        }
    }

    #[test]
    fn a_drawn_menu_offers_the_same_choices_with_groups_under_a_heading() {
        let mut state = window(2);
        let group = state.new_group(1).unwrap();
        state.rename_group(group, "Reading");
        let menu = lines(&entries(&state, 0));
        assert_eq!(
            menu,
            [
                Line::choice("tab:rename", "Rename Tab…"),
                Line::Separator,
                Line::choice("tab:new-group", "Add Tab to New Group"),
                Line::Heading("Add Tab to Group".into()),
                Line::Choice {
                    id: format!("tab:add-to:{group}"),
                    label: "Reading".into(),
                    indented: true,
                },
                Line::Separator,
                Line::choice("tab:close", "Close Tab"),
            ]
        );
        for line in &menu {
            if let Line::Choice { id, .. } = line {
                assert!(TabMenuOp::from_id(id).is_some(), "{id} goes nowhere");
            }
        }
    }

    #[test]
    fn viewers_come_before_closing_the_tab() {
        let state = window(1);
        let plain = entries(&state, 0);
        assert_eq!(with_viewers(plain.clone(), Vec::new()), plain);
        let op = ViewerOp::TakeBackControl;
        let menu = with_viewers(plain, vec![(op, "Take Back Control".into())]);
        assert_eq!(
            menu[menu.len() - 4..],
            [
                Entry::Separator,
                Entry::Named(TabMenuOp::Viewer(op), "Take Back Control".into()),
                Entry::Separator,
                Entry::Item(TabMenuOp::Close, "Close Tab"),
            ]
        );
    }

    #[test]
    fn the_menu_offers_other_groups_and_leaving_its_own() {
        let mut state = window(3);
        assert_eq!(
            entries(&state, 0),
            [
                Entry::Item(TabMenuOp::Rename, "Rename Tab…"),
                Entry::Separator,
                Entry::Item(TabMenuOp::NewGroup, "Add Tab to New Group"),
                Entry::Separator,
                Entry::Item(TabMenuOp::Close, "Close Tab"),
            ],
            "no groups yet"
        );
        let reading = state.new_group(0).unwrap();
        state.rename_group(reading, "Reading");
        let unnamed = state.new_group(1).unwrap();
        let menu = entries(&state, 0);
        assert!(menu.contains(&Entry::Groups(vec![(
            TabMenuOp::AddTo(unnamed),
            "Blue group".to_owned()
        )])));
        assert!(menu.contains(&Entry::Item(
            TabMenuOp::RemoveFromGroup,
            "Remove from Group"
        )));
        let menu = entries(&state, 2);
        assert!(menu.contains(&Entry::Groups(vec![
            (TabMenuOp::AddTo(reading), "Reading".to_owned()),
            (TabMenuOp::AddTo(unnamed), "Blue group".to_owned()),
        ])));
        assert!(
            !menu
                .iter()
                .any(|entry| matches!(entry, Entry::Item(TabMenuOp::RemoveFromGroup, _)))
        );
    }
}
