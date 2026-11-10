//! Renaming tabs and working with tab groups, from the tab bar, the tab menu, the group
//! panel, the palette and the menu bar.

use iced::widget::operation;
use iced::{Task, window};
use perilune_config::AppAction;

use crate::app::{App, Message};
use crate::groups::{GroupColor, GroupId};
use crate::lifecycle::{Adopted, Closing};
use crate::overlay::{Overlay, OverlayMessage};
use crate::pane::PaneId;
use crate::workspace::{Tab, WindowState};

pub const RENAME_INPUT: &str = "perilune-rename-tab";
pub const GROUP_NAME_INPUT: &str = "perilune-group-name";

/// A tab being renamed, found by a pane in it, and the name typed so far.
pub struct Renaming {
    pub pane: PaneId,
    pub draft: String,
    /// What the box opened with; saved unchanged, the tab keeps its automatic title.
    original: String,
}

#[derive(Debug, Clone)]
pub enum TabMessage {
    /// A tab was right-clicked.
    Menu(usize),
    ToggleGroup(GroupId),
    OpenPanel(GroupId),
    RenameInput(String),
    /// Return in a popover's name field.
    Submit,
    GroupName(GroupId, String),
    GroupColor(GroupId, GroupColor),
    NewTabInGroup(GroupId),
    Ungroup(GroupId),
    CloseGroup(GroupId),
    MoveGroup(GroupId),
    /// A click outside the popover.
    Outside,
}

impl App {
    pub fn on_tabs(&mut self, window: window::Id, message: TabMessage) -> Task<Message> {
        match message {
            TabMessage::Menu(index) => return self.tab_menu(window, index),
            TabMessage::ToggleGroup(id) => self.edit_groups(window, |state| {
                state.toggle_collapsed(id);
            }),
            TabMessage::OpenPanel(id) => return self.open_group_panel(window, id),
            TabMessage::RenameInput(text) => {
                if let Some(Overlay::RenameTab(renaming)) = self.overlays.get_mut(&window) {
                    renaming.draft = text;
                }
            }
            TabMessage::Submit | TabMessage::Outside => return self.close_popover(window),
            // Saved once the panel closes, rather than at every key.
            TabMessage::GroupName(id, name) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.rename_group(id, &name);
                }
            }
            TabMessage::GroupColor(id, color) => self.edit_groups(window, |state| {
                state.recolor_group(id, color);
            }),
            TabMessage::NewTabInGroup(id) => {
                self.dismiss_overlay(window);
                self.new_tab_in_group(window, id);
            }
            TabMessage::Ungroup(id) => {
                self.dismiss_overlay(window);
                self.edit_groups(window, |state| state.ungroup(id));
            }
            TabMessage::CloseGroup(id) => {
                self.dismiss_overlay(window);
                return self.close_group(window, id, false);
            }
            TabMessage::MoveGroup(id) => {
                self.dismiss_overlay(window);
                return self.move_group_to_window(window, id);
            }
        }
        Task::none()
    }

    /// Closes a rename box or group panel whose tab or group has gone, which would hold
    /// the keyboard unseen, and a question about a group that has gone.
    pub(crate) fn drop_stale_popovers(&mut self) {
        let windows = &self.windows;
        self.overlays.retain(|window, overlay| {
            let Some(state) = windows.get(window) else {
                return true;
            };
            match overlay {
                Overlay::RenameTab(renaming) => state.locate(renaming.pane).is_some(),
                Overlay::GroupPanel(id) | Overlay::CloseGroup { group: id, .. } => {
                    state.group(*id).is_some()
                }
                _ => true,
            }
        });
    }

    /// The palette and menu bar actions, on the tab in front.
    pub(crate) fn tab_action(&mut self, window: window::Id, action: AppAction) -> Task<Message> {
        let Some(active) = self.windows.get(&window).map(|state| state.active) else {
            return Task::none();
        };
        match action {
            AppAction::RenameTab => self.rename_tab(window, active),
            AppAction::AddTabToNewGroup => self.add_tab_to_new_group(window, active),
            AppAction::RemoveTabFromGroup => {
                self.remove_tab_from_group(window, active);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Changes a window's tabs or groups and saves the layout.
    fn edit_groups(&mut self, window: window::Id, edit: impl FnOnce(&mut WindowState)) {
        if let Some(state) = self.windows.get_mut(&window) {
            edit(state);
            self.save_layout();
        }
    }

    /// A rename box or group panel closes as Return or a click outside closes it.
    fn close_popover(&mut self, window: window::Id) -> Task<Message> {
        match self.overlays.get(&window) {
            Some(Overlay::RenameTab(_) | Overlay::GroupPanel(_)) => {
                self.on_overlay(window, OverlayMessage::Confirm)
            }
            _ => Task::none(),
        }
    }

    /// Opens the rename box under tab `index`, its title chosen.
    pub fn rename_tab(&mut self, window: window::Id, index: usize) -> Task<Message> {
        let Some(tab) = self
            .windows
            .get(&window)
            .and_then(|state| state.tabs.get(index))
        else {
            return Task::none();
        };
        let Some(pane) = tab.focused_pane() else {
            return Task::none();
        };
        let title = crate::tab_bar::title(self, tab);
        self.dismiss_overlay(window);
        self.overlays.insert(
            window,
            Overlay::RenameTab(Renaming {
                pane,
                draft: title.clone(),
                original: title,
            }),
        );
        operation::focus(RENAME_INPUT).chain(operation::select_all(RENAME_INPUT))
    }

    /// Names the tab after what was typed; an empty name brings back its automatic title.
    pub(crate) fn finish_rename(&mut self, window: window::Id, renaming: Renaming) {
        if renaming.draft == renaming.original {
            return;
        }
        let Some(state) = self.windows.get_mut(&window) else {
            return;
        };
        let Some(tab) = state
            .locate(renaming.pane)
            .and_then(|index| state.tabs.get_mut(index))
        else {
            return;
        };
        tab.rename(&renaming.draft);
        self.save_layout();
    }

    /// Puts a tab in a new group and opens its panel, ready for a name.
    pub fn add_tab_to_new_group(&mut self, window: window::Id, index: usize) -> Task<Message> {
        let created = self
            .windows
            .get_mut(&window)
            .and_then(|state| state.new_group(index));
        let Some(id) = created else {
            return Task::none();
        };
        self.save_layout();
        self.open_group_panel(window, id)
    }

    pub fn add_tab_to_group(&mut self, window: window::Id, index: usize, id: GroupId) {
        self.edit_groups(window, |state| {
            state.add_to_group(index, id);
        });
    }

    pub fn remove_tab_from_group(&mut self, window: window::Id, index: usize) {
        self.edit_groups(window, |state| {
            state.remove_from_group(index);
        });
    }

    fn open_group_panel(&mut self, window: window::Id, id: GroupId) -> Task<Message> {
        if !self.has_group(window, id) {
            return Task::none();
        }
        self.dismiss_overlay(window);
        self.overlays.insert(window, Overlay::GroupPanel(id));
        operation::focus(GROUP_NAME_INPUT)
    }

    fn has_group(&self, window: window::Id, id: GroupId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|state| state.group(id).is_some())
    }

    /// A new session at the end of a group, starting where Cmd-T's would.
    fn new_tab_in_group(&mut self, window: window::Id, id: GroupId) {
        if !self.has_group(window, id) {
            return;
        }
        let cwd =
            crate::actions::start_dir(self.config.session.start_in, || self.focused_cwd(window));
        let pane = self.new_session_pane(window, cwd);
        let added = self
            .windows
            .get_mut(&window)
            .and_then(|state| state.insert_in_group(Tab::new(pane), id));
        if added.is_none() {
            self.drop_pane(pane, Closing::End);
        }
        self.save_layout();
    }

    /// Closes a group's tabs as closing a tab does, asking first when it has several.
    pub(crate) fn close_group(
        &mut self,
        window: window::Id,
        id: GroupId,
        confirmed: bool,
    ) -> Task<Message> {
        let Some(order) = self
            .windows
            .get(&window)
            .map(|state| state.closing_order(id))
        else {
            return Task::none();
        };
        if order.len() > 1 && !confirmed {
            self.overlays.insert(
                window,
                Overlay::CloseGroup {
                    group: id,
                    count: order.len(),
                },
            );
            return Task::none();
        }
        let closed: Vec<Task<Message>> = order
            .into_iter()
            .map(|index| self.close_tab(window, index))
            .collect();
        Task::batch(closed)
    }

    /// Moves a group and its tabs, still attached, into a window of their own.
    fn move_group_to_window(&mut self, window: window::Id, id: GroupId) -> Task<Message> {
        let Some(state) = self.windows.get_mut(&window) else {
            return Task::none();
        };
        let Some((group, tabs)) = state.take_group(id) else {
            return Task::none();
        };
        let emptied = state.tabs.is_empty();
        self.pending_adopt.push_back(Adopted::Group(group, tabs));
        let opened = self.open_window();
        if emptied {
            return Task::batch([opened, self.close_window(window)]);
        }
        self.save_layout();
        opened
    }
}
