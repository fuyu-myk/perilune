//! What a screen reader asks done, turned into what a click would have done: focusing a
//! pane, picking or closing a tab, folding a group, or opening a tab's menu or a group's
//! panel. Nodes are found by the ids they were sent with, so a tab that moved since is
//! still the one meant.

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

/// Does what a screen reader asked of `window`, through the messages a click sends.
pub fn perform(app: &mut App, window: window::Id, request: &ActionRequest) -> Task<Message> {
    let Some(state) = app.windows.get_mut(&window) else {
        return Task::none();
    };
    let Some(act) = decide(state, request) else {
        return Task::none();
    };
    let message = match act {
        Act::FocusPane(handle) => Message::PaneClicked(window, handle),
        // A click on a tab selects it in place, with nothing to send.
        Act::SelectTab(index) => {
            state.select(index);
            return Task::none();
        }
        Act::TabMenu(index) => Message::Tabs(window, TabMessage::Menu(index)),
        Act::CloseTab(index) => Message::CloseTab(window, index),
        Act::ToggleGroup(id) => Message::Tabs(window, TabMessage::ToggleGroup(id)),
        Act::GroupPanel(id) => Message::Tabs(window, TabMessage::OpenPanel(id)),
    };
    Task::done(message)
}
