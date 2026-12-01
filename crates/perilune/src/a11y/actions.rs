//! What a screen reader asks done, turned into what a click would have done: focusing a
//! pane, picking or closing a tab, folding a group, or opening a tab's menu or a group's
//! panel. Nodes are found by the ids they were sent with, so a tab that moved since is
//! still the one meant. A tab's menu opens at the pointer, as menus do.

use iced::widget::pane_grid;
use iced::{Task, window};
use perilune_a11y::accesskit::{Action, ActionData, ActionRequest};
use perilune_a11y::ids::{self, Target};

use crate::app::{App, Message};
use crate::files::FilesMessage;
use crate::groups::GroupId;
use crate::overlay::{Overlay, OverlayMessage};
use crate::palette::PaletteMessage;
use crate::remote_view::ReconnectAction;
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
        // A pane hidden by a zoomed one, or under a floating one, cannot be focused.
        (Target::Terminal(pane), Action::Focus) if state.floating == Some(pane) => None,
        (Target::Terminal(pane), Action::Focus) if state.floating.is_none() => state
            .active_tab()
            .and_then(|tab| {
                let handle = tab.handle_of(pane)?;
                tab.grid
                    .maximized()
                    .is_none_or(|zoomed| zoomed == handle)
                    .then_some(handle)
            })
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
    if let Some(task) = perform_over(app, window, request) {
        return task;
    }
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

/// Requests on what shows over the window and beside its panes: the palette's options,
/// a confirmation's buttons, files and agent rows, the notice and pane cards.
fn perform_over(
    app: &mut App,
    window: window::Id,
    request: &ActionRequest,
) -> Option<Task<Message>> {
    let task = match (ids::target(request.target_node)?, request.action) {
        (Target::Terminal(pane), Action::SetTextSelection) => {
            let Some(ActionData::SetTextSelection(selection)) = request.data.clone() else {
                return None;
            };
            return super::selection::select(app, window, pane, selection);
        }
        // Options are found by what they are, as the list may have filtered since.
        (Target::PaletteOption(key), action @ (Action::Click | Action::Focus)) => {
            let Some(Overlay::Palette(palette)) = app.overlays.get(&window) else {
                return None;
            };
            let row = super::extras::option_keys(palette)
                .iter()
                .position(|each| *each == key)?;
            let step = i64::try_from(row).ok()? - i64::try_from(palette.selected()).ok()?;
            let message = if action == Action::Click {
                PaletteMessage::Pick(row)
            } else {
                PaletteMessage::Move(i32::try_from(step).ok()?)
            };
            app.on_palette(window, message)
        }
        // Buttons of a confirmation, only while one shows, never of whatever replaced it.
        (Target::DialogButton(button @ (0 | 1)), Action::Click) => {
            let overlay = app.overlays.get(&window)?;
            crate::chrome::overlay_dialog(app, window, overlay)?;
            let message = if button == 0 {
                OverlayMessage::Confirm
            } else {
                OverlayMessage::Cancel
            };
            app.on_overlay(window, message)
        }
        // Choices of a drawn menu, only while it shows.
        (Target::MenuItem(line), action @ (Action::Click | Action::Focus)) => {
            let line = usize::try_from(line).ok()?;
            let Some(Overlay::Menu(menu)) = app.overlays.get_mut(&window) else {
                return None;
            };
            menu.id(line)?;
            if action == Action::Focus {
                menu.selected = Some(line);
                Task::none()
            } else {
                app.on_overlay(window, OverlayMessage::MenuChoose(line))
            }
        }
        (Target::FilesRow(hash), Action::Click) => {
            let path = files_path(app, window, hash)?;
            let pressed = app.on_files(window, FilesMessage::Press(path));
            Task::batch([pressed, app.on_files(window, FilesMessage::Released)])
        }
        (Target::FilesRow(hash), Action::ShowContextMenu) => {
            let path = files_path(app, window, hash)?;
            app.on_files(window, FilesMessage::Context(path))
        }
        // Cards are found by what they stand for, as they move between sections.
        (Target::AgentRow(key), Action::Click) => {
            let session = super::extras::agent_rows(crate::agents_sidebar::entries(app, window))
                .into_iter()
                .find(|(_, _, row)| *row == key)?
                .1?;
            app.open_session_in(window, session)
        }
        (Target::NoticeButton(0), Action::Click) => {
            let (_, action) = app.notice.as_ref()?.action?;
            app.perform(window, action)
        }
        (Target::NoticeButton(1), Action::Click) => {
            app.dismiss_notice();
            Task::none()
        }
        (Target::CardButton(pane, 0), Action::Click) => {
            let action = super::extras::card_action(app, pane)?;
            app.on_reconnect(pane, action)
        }
        // Only while the card shows, never once the pane is back.
        (Target::CardButton(pane, 1), Action::Click) => {
            super::extras::card_action(app, pane)?;
            app.on_reconnect(pane, ReconnectAction::Close)
        }
        _ => return None,
    };
    Some(task)
}

/// The path of the files row with this hash, among the rows the sidebar shows.
fn files_path(app: &App, window: window::Id, hash: u64) -> Option<std::path::PathBuf> {
    let panel = app.windows.get(&window)?.files.as_ref()?;
    panel
        .shown()
        .order
        .iter()
        .find(|path| ids::hash_of(path) == hash)
        .cloned()
}
