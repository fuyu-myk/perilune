//! Modal prompts drawn over a window: paste and clipboard confirmations, ending
//! a busy session, the files sidebar's trash and open, the command palette,
//! scrollback search, renaming a tab, the group panel, closing a group and a drawn menu.

use iced::keyboard::Key;
use iced::keyboard::key::Named;
use iced::{Point, Task, window};

use crate::app::{App, Message};
use crate::groups::GroupId;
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
    /// A program asks to read the clipboard.
    ClipboardRead {
        pane: PaneId,
        answer: crate::clipboard_read::ClipboardAnswer,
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
        outside_home: bool,
    },
    /// Files chosen in the sidebar to open, some of which run as programs.
    Open {
        paths: Vec<std::path::PathBuf>,
        programs: Vec<std::path::PathBuf>,
    },
    /// The rename box under a tab.
    RenameTab(crate::tab_edit::Renaming),
    /// A group's name, colour and actions, under its chip.
    GroupPanel(GroupId),
    /// Closing a group's tabs, once confirmed.
    CloseGroup {
        group: GroupId,
        count: usize,
    },
    /// A right-click menu, where the platform shows none of its own.
    Menu(crate::drawn_menu::DrawnMenu),
}

impl Overlay {
    /// Whether Return confirms. Search takes Return itself; the clipboard and trashing
    /// outside the home folder want a click.
    pub fn enter_confirms(&self) -> bool {
        match self {
            Overlay::Menu(menu) => menu.selected.is_some(),
            other => !matches!(
                other,
                Overlay::Search(_)
                    | Overlay::Clipboard { .. }
                    | Overlay::ClipboardRead { .. }
                    | Overlay::Trash {
                        outside_home: true,
                        ..
                    }
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub enum OverlayMessage {
    Confirm,
    Cancel,
    Palette(PaletteMessage),
    Search(SearchMessage),
    /// A drawn menu's line was chosen.
    MenuChoose(usize),
    /// Where the pointer was as a drawn menu opened.
    MenuAt(Point),
}

/// Shows `menu` over `window` unless a prompt or bar shows there, closing any drawn menu
/// in another window.
fn open_menu(
    overlays: &mut std::collections::HashMap<window::Id, Overlay>,
    window: window::Id,
    menu: crate::drawn_menu::DrawnMenu,
) {
    if overlays
        .get(&window)
        .is_some_and(|shown| !matches!(shown, Overlay::Menu(_)))
    {
        return;
    }
    overlays.retain(|_, overlay| !matches!(overlay, Overlay::Menu(_)));
    overlays.insert(window, Overlay::Menu(menu));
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
            OverlayMessage::MenuChoose(line) => match self.overlays.remove(&window) {
                Some(Overlay::Menu(menu)) => self.choose_from_menu(&menu, line),
                Some(other) => {
                    self.overlays.insert(window, other);
                    Task::none()
                }
                None => Task::none(),
            },
            OverlayMessage::MenuAt(at) => {
                if let Some(Overlay::Menu(menu)) = self.overlays.get_mut(&window) {
                    menu.at.get_or_insert(at);
                }
                Task::none()
            }
        }
    }

    /// Opens `menu` over `window`, unless a prompt or bar shows there, which it would
    /// take the place of. One drawn menu shows at a time, as the app keeps one menu's
    /// target, so any in another window closes.
    pub fn open_drawn_menu(
        &mut self,
        window: window::Id,
        menu: crate::drawn_menu::DrawnMenu,
    ) -> Task<Message> {
        open_menu(&mut self.overlays, window, menu);
        Task::none()
    }

    /// Does what line `line` of `menu` offers, as the same choice from a native menu would.
    fn choose_from_menu(
        &mut self,
        menu: &crate::drawn_menu::DrawnMenu,
        line: usize,
    ) -> Task<Message> {
        match menu.id(line) {
            Some(id) => self.on_menu(id),
            None => Task::none(),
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
            Some(Overlay::ClipboardRead { pane, answer }) => {
                self.allow_clipboard_read(pane, answer)
            }
            Some(Overlay::ConfirmEnd { pane, .. }) => self.close_pane(pane, Closing::End),
            Some(Overlay::Trash { paths, .. }) => self.trash_paths(window, paths),
            Some(Overlay::Open { paths, .. }) => {
                self.open_paths(&paths, false);
                Task::none()
            }
            Some(Overlay::Palette(state)) => self.run_palette_choice(window, state),
            Some(Overlay::RenameTab(renaming)) => {
                self.finish_rename(window, renaming);
                Task::none()
            }
            Some(Overlay::GroupPanel(_)) => {
                self.save_layout();
                Task::none()
            }
            Some(Overlay::CloseGroup { group, .. }) => self.close_group(window, group, true),
            Some(Overlay::Menu(menu)) => match menu.selected {
                Some(line) => self.choose_from_menu(&menu, line),
                None => Task::none(),
            },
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
        if let Some(Overlay::Menu(menu)) = self.overlays.get_mut(&window) {
            match key {
                Key::Named(Named::ArrowDown) => menu.step(1),
                Key::Named(Named::ArrowUp) => menu.step(-1),
                Key::Named(Named::Home) => {
                    menu.selected = None;
                    menu.step(1);
                }
                Key::Named(Named::End) => {
                    menu.selected = None;
                    menu.step(-1);
                }
                _ => {}
            }
        }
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
                if self
                    .overlays
                    .get(&window)
                    .is_some_and(Overlay::enter_confirms) =>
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
            Some(Overlay::ClipboardRead { pane, answer }) => {
                self.refuse_clipboard_read(pane, answer)
            }
            // The group's name is saved once its panel closes.
            Some(Overlay::GroupPanel(_)) => self.save_layout(),
            // Copy mode's selection outlives its search bar.
            Some(Overlay::Search(state)) if state.copy.is_none() => {
                if let Some(pane) = self.panes.get(&state.pane) {
                    pane.screen().term_mut().selection = None;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use iced::window;

    use super::{Overlay, open_menu};
    use crate::drawn_menu::{DrawnMenu, Line};

    fn menu(id: &str) -> DrawnMenu {
        DrawnMenu::new(vec![Line::choice(id, id)])
    }

    fn menu_id(overlays: &HashMap<window::Id, Overlay>, window: window::Id) -> Option<&str> {
        match overlays.get(&window) {
            Some(Overlay::Menu(menu)) => menu.id(0),
            _ => None,
        }
    }

    #[test]
    fn one_drawn_menu_shows_at_a_time_and_never_over_a_prompt() {
        let (one, two) = (window::Id::unique(), window::Id::unique());
        let mut overlays = HashMap::new();
        open_menu(&mut overlays, one, menu("tab:close"));
        open_menu(&mut overlays, two, menu("tab:rename"));
        assert_eq!(menu_id(&overlays, one), None, "the other window's closes");
        assert_eq!(menu_id(&overlays, two), Some("tab:rename"));
        open_menu(&mut overlays, two, menu("files:open"));
        assert_eq!(
            menu_id(&overlays, two),
            Some("files:open"),
            "replaced in place"
        );

        let paths = vec![PathBuf::from("/tmp/a")];
        overlays.insert(
            one,
            Overlay::Trash {
                paths,
                outside_home: false,
            },
        );
        open_menu(&mut overlays, one, menu("tab:close"));
        assert!(
            matches!(overlays.get(&one), Some(Overlay::Trash { .. })),
            "the prompt stays"
        );
        assert_eq!(
            menu_id(&overlays, two),
            Some("files:open"),
            "and so does this"
        );
    }

    #[test]
    fn return_does_not_trash_outside_the_home_folder() {
        let paths = vec![PathBuf::from("/opt/thing")];
        let inside = Overlay::Trash {
            paths: paths.clone(),
            outside_home: false,
        };
        let outside = Overlay::Trash {
            paths: paths.clone(),
            outside_home: true,
        };
        let open = Overlay::Open {
            programs: paths.clone(),
            paths,
        };
        assert!(inside.enter_confirms());
        assert!(!outside.enter_confirms());
        assert!(open.enter_confirms());
    }
}
