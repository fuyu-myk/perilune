//! Copy mode: a keyboard cursor that moves through a pane's scrollback to select and
//! copy text, while nothing typed reaches the pane's program.

pub mod apply;
pub mod keys;

use iced::keyboard::{Key, Modifiers};
use iced::{Task, window};
use perilune_term::alacritty_terminal::index::Direction;

pub use apply::is_on;
use apply::{LastSearch, Outcome};
use keys::Command;

use crate::app::{App, Message};
use crate::overlay::Overlay;
use crate::pane::{Pane, PaneId};

/// What copy mode remembers between keys in a pane.
#[derive(Debug, Default)]
pub struct CopyState {
    /// The key before was a lone `g`.
    after_g: bool,
    search: Option<LastSearch>,
}

/// Searches from the copy cursor of a pane in copy mode, and remembers the search for
/// `n` and `N`; false when nothing matches.
pub fn search(pane: &mut Pane, query: &str, direction: Direction) -> bool {
    pane.copy.search = Some(LastSearch {
        query: query.to_owned(),
        direction,
    });
    let mut screen = pane.screen();
    let term = screen.term_mut();
    is_on(term) && apply::jump(term, query, direction)
}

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

    /// Leaves copy mode in `pane`, closing its search input if that is open.
    pub fn leave_copy_mode(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.copy.after_g = false;
            apply::leave(pane.screen().term_mut());
        }
        self.overlays.retain(|_, overlay| {
            !matches!(overlay, Overlay::Search(search) if search.pane == id && search.copy.is_some())
        });
    }

    /// Takes a key for the focused pane while it is in copy mode, so the key never
    /// reaches its program; None when that pane is not in copy mode. `key` has Shift
    /// applied, as `G` and `$` need.
    pub fn copy_key(
        &mut self,
        window: window::Id,
        key: &Key,
        modifiers: Modifiers,
    ) -> Option<Task<Message>> {
        let id = self.windows.get(&window)?.focused_pane()?;
        let pane = self.panes.get_mut(&id)?;
        let after_g = pane.copy.after_g;
        let mut screen = pane.screen();
        let term = screen.term_mut();
        if !is_on(term) {
            return None;
        }
        let command = keys::command(key, modifiers, after_g, apply::selecting(term));
        let outcome = apply::apply(term, command, pane.copy.search.as_ref());
        drop(screen);
        pane.copy.after_g = command == Command::G;
        Some(match outcome {
            Outcome::Stay => Task::none(),
            Outcome::Search(direction) => self.open_copy_search(window, id, direction),
            Outcome::Copy(text) => {
                self.leave_copy_mode(id);
                iced::clipboard::write(text)
            }
            Outcome::Leave => {
                self.leave_copy_mode(id);
                Task::none()
            }
        })
    }
}
