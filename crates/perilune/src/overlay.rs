//! Modal prompts drawn over a window: paste and clipboard confirmations, ending
//! a busy session, the command palette and scrollback search.

use iced::keyboard::Key;
use iced::keyboard::key::Named;
use iced::{Task, window};

use crate::app::{App, Message};
use crate::lifecycle::Closing;
use crate::palette::{PaletteMessage, PaletteState};
use crate::pane::{ClipboardPermission, PaneId};
use crate::search::{SearchMessage, SearchState};

pub enum Overlay {
    Paste {
        pane: PaneId,
        text: String,
        summary: String,
    },
    Clipboard {
        pane: PaneId,
        text: String,
    },
    ConfirmEnd {
        pane: PaneId,
        job: String,
    },
    Palette(PaletteState),
    Search(SearchState),
    /// Labels over the links, paths and hashes on a pane's screen.
    Hints(crate::hints::HintsState),
    /// Files chosen in the sidebar, to move to the trash once confirmed.
    Trash {
        paths: Vec<std::path::PathBuf>,
    },
}

#[derive(Debug, Clone)]
pub enum OverlayMessage {
    Confirm,
    Cancel,
    Palette(PaletteMessage),
    Search(SearchMessage),
}

impl App {
    pub fn on_overlay(&mut self, window: window::Id, message: OverlayMessage) -> Task<Message> {
        match message {
            OverlayMessage::Confirm => self.confirm_overlay(window),
            OverlayMessage::Cancel => {
                self.dismiss_overlay(window);
                Task::none()
            }
            OverlayMessage::Palette(message) => self.on_palette(window, message),
            OverlayMessage::Search(message) => self.on_search(window, message),
        }
    }

    fn confirm_overlay(&mut self, window: window::Id) -> Task<Message> {
        match self.overlays.remove(&window) {
            Some(Overlay::Paste { pane, text, .. }) => {
                self.send_paste(pane, &text);
                Task::none()
            }
            Some(Overlay::Clipboard { pane, text }) => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.clipboard = ClipboardPermission::Allowed;
                }
                iced::clipboard::write(text)
            }
            Some(Overlay::ConfirmEnd { pane, .. }) => self.close_pane(pane, Closing::End),
            Some(Overlay::Trash { paths }) => self.trash_paths(window, paths),
            Some(Overlay::Palette(state)) => self.run_palette_choice(window, state),
            Some(other @ (Overlay::Search(_) | Overlay::Hints(_))) => {
                self.overlays.insert(window, other);
                Task::none()
            }
            None => Task::none(),
        }
    }

    pub fn overlay_key(&mut self, window: window::Id, key: &Key, shift: bool) -> Task<Message> {
        let is_palette = matches!(self.overlays.get(&window), Some(Overlay::Palette(_)));
        let is_hints = matches!(self.overlays.get(&window), Some(Overlay::Hints(_)));
        match key {
            Key::Named(Named::Escape) if is_hints => {
                self.overlays.remove(&window);
                Task::none()
            }
            _ if is_hints => self.hint_key(window, key, shift),
            Key::Named(Named::Escape) => {
                self.dismiss_overlay(window);
                Task::none()
            }
            Key::Named(Named::Enter)
                if !matches!(
                    self.overlays.get(&window),
                    Some(Overlay::Search(_) | Overlay::Clipboard { .. })
                ) =>
            {
                self.confirm_overlay(window)
            }
            Key::Named(Named::ArrowDown) if is_palette => {
                self.on_palette(window, PaletteMessage::Move(1))
            }
            Key::Named(Named::ArrowUp) if is_palette => {
                self.on_palette(window, PaletteMessage::Move(-1))
            }
            _ => Task::none(),
        }
    }

    pub(crate) fn dismiss_overlay(&mut self, window: window::Id) {
        match self.overlays.remove(&window) {
            Some(Overlay::Clipboard { pane, .. }) => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.clipboard = ClipboardPermission::Denied;
                }
            }
            Some(Overlay::Search(state)) => {
                if let Some(pane) = self.panes.get(&state.pane) {
                    pane.screen().term_mut().selection = None;
                }
            }
            _ => {}
        }
    }
}
