//! Copy mode: a keyboard cursor that moves through a pane's scrollback to select and
//! copy text, while nothing typed reaches the pane's program.

pub mod apply;

use iced::window;

pub use apply::is_on;

use crate::app::App;
use crate::pane::PaneId;

impl App {
    /// Enters copy mode in the focused pane, taking the keyboard from the files sidebar,
    /// or leaves it. Nothing happens while a pane floats.
    pub fn toggle_copy_mode(&mut self, window: window::Id) {
        let Some(id) = self
            .windows
            .get(&window)
            .filter(|state| state.floating.is_none())
            .and_then(|state| state.focused_pane())
        else {
            return;
        };
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.in_copy_mode() {
            self.leave_copy_mode(id);
        } else {
            apply::enter(pane.screen().term_mut());
            self.unfocus_files(window);
        }
    }

    pub fn leave_copy_mode(&mut self, pane: PaneId) {
        if let Some(pane) = self.panes.get(&pane) {
            apply::leave(pane.screen().term_mut());
        }
    }
}
