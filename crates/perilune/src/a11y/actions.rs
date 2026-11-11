//! What a screen reader asks done, turned into what a click would have done: focusing a
//! pane, picking or closing a tab, folding a group, or opening a tab's menu or a group's
//! panel. Nodes are found by the ids they were sent with, so a tab that moved since is
//! still the one meant. A tab's menu opens at the pointer, as menus do.

use iced::widget::pane_grid;
use iced::{Task, window};
use perilune_a11y::accesskit::{Action, ActionRequest};
use perilune_a11y::ids::{self, Target};

use crate::app::{App, Message};
use crate::groups::GroupId;
use crate::tab_edit::TabMessage;
use crate::workspace::WindowState;

/// What a request comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// As a click on the pane.
    FocusPane(pane_grid::Pane),
    SelectTab(usize),
    TabMenu(usize),
    CloseTab(usize),
    ToggleGroup(GroupId),
    GroupPanel(GroupId),
}

/// What `request` asks of the window shown as `state`, if it still makes sense.
pub fn decide(state: &WindowState, request: &ActionRequest) -> Option<Act> {
    let tab = |id: u64| state.tabs.iter().position(|tab| tab.id.get() == id);
    let group = |id: u64| {
        state
            .groups
            .iter()
            .map(|group| group.id)
            .find(|group| group.get() == id)
    };
    match (ids::target(request.target_node)?, request.action) {
        (Target::Terminal(pane), Action::Focus) => state
            .active_tab()
            .and_then(|tab| tab.handle_of(pane))
            .map(Act::FocusPane),
        (Target::Tab(id), Action::Click) => tab(id).map(Act::SelectTab),
        (Target::Tab(id), Action::ShowContextMenu) => tab(id).map(Act::TabMenu),
        (Target::CloseTab(id), Action::Click) => tab(id).map(Act::CloseTab),
        (Target::Chip(id), Action::Click) => group(id).map(Act::ToggleGroup),
        (Target::Chip(id), Action::ShowContextMenu) => group(id).map(Act::GroupPanel),
        _ => None,
    }
}

/// Does what a screen reader asked of `window` at once, as the click it stands for
/// would, so nothing handled in between can make the tab or pane it found stale.
pub fn perform(app: &mut App, window: window::Id, request: &ActionRequest) -> Task<Message> {
    let Some(act) = app
        .windows
        .get(&window)
        .and_then(|state| decide(state, request))
    else {
        return Task::none();
    };
    match act {
        Act::FocusPane(handle) => {
            if let Some(tab) = app
                .windows
                .get_mut(&window)
                .and_then(WindowState::active_tab_mut)
                .filter(|tab| tab.grid.get(handle).is_some())
            {
                tab.focus = handle;
            }
            app.unfocus_files(window);
            Task::none()
        }
        Act::SelectTab(index) => {
            if let Some(state) = app.windows.get_mut(&window) {
                state.select(index);
            }
            Task::none()
        }
        Act::TabMenu(index) => app.on_tabs(window, TabMessage::Menu(index)),
        Act::CloseTab(index) => app.close_tab(window, index),
        Act::ToggleGroup(id) => app.on_tabs(window, TabMessage::ToggleGroup(id)),
        Act::GroupPanel(id) => app.on_tabs(window, TabMessage::OpenPanel(id)),
    }
}
