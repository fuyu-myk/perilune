//! Keyboard shortcuts and typing, pointer selection and reporting, and paste protection.

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Location, Modifiers};
use iced::{Task, window};
use perilune_config::{Chord, OptionAsAlt};
use perilune_term::alacritty_terminal::grid::Scroll;
use perilune_term::alacritty_terminal::index::{Column, Line, Point, Side};
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::TermMode;

use crate::app::{App, Message};
use crate::keys::{KeyPress, encode};
use crate::mouse;
use crate::overlay::Overlay;
use crate::pane::PaneId;
use crate::terminal_view::{Pointer, PointerButton, PointerKind};

const OPENABLE_SCHEMES: &[&str] = &["http://", "https://", "file://"];

impl App {
    pub fn on_keyboard(&mut self, window: window::Id, event: keyboard::Event) -> Task<Message> {
        match event {
            keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                repeat,
                location,
                ..
            } => {
                if key == Key::Named(Named::Alt) {
                    self.track_option(location, true);
                    return Task::none();
                }
                if let Some(action) =
                    chord_of(&key, modifiers).and_then(|chord| self.bindings.get(&chord).copied())
                {
                    return self.perform(window, action);
                }
                if self.overlays.contains_key(&window) {
                    return self.overlay_key(window, &key);
                }
                self.type_key(window, &key, text.as_deref(), modifiers, repeat);
            }
            keyboard::Event::KeyReleased {
                key: Key::Named(Named::Alt),
                location,
                ..
            } => self.track_option(location, false),
            keyboard::Event::ModifiersChanged(modifiers) if !modifiers.alt() => {
                self.option_held = (false, false)
            }
            _ => {}
        }
        Task::none()
    }

    fn track_option(&mut self, location: Location, held: bool) {
        match location {
            Location::Right => self.option_held.1 = held,
            _ => self.option_held.0 = held,
        }
    }

    fn alt_is_meta(&self) -> bool {
        match self.config.app.option_as_alt {
            OptionAsAlt::None => false,
            OptionAsAlt::Both => true,
            OptionAsAlt::Left => self.option_held.0 || !self.option_held.1,
            OptionAsAlt::Right => self.option_held.1,
        }
    }

    fn type_key(
        &mut self,
        window: window::Id,
        key: &Key,
        text: Option<&str>,
        modifiers: Modifiers,
        repeat: bool,
    ) {
        let Some(pane_id) = self
            .windows
            .get(&window)
            .and_then(|state| state.focused_pane())
        else {
            return;
        };
        if self.composing == Some(pane_id) {
            return;
        }
        let alt_is_meta = self.alt_is_meta();
        let Some(pane) = self.panes.get(&pane_id) else {
            return;
        };
        let bytes = {
            let mut screen = pane.screen();
            let mode = *screen.term().mode();
            let bytes = encode(
                &KeyPress {
                    key,
                    text,
                    modifiers,
                    alt_is_meta,
                    repeat,
                },
                mode,
            );
            if bytes.is_some() {
                let term = screen.term_mut();
                term.scroll_display(Scroll::Bottom);
                term.selection = None;
            }
            bytes
        };
        if let Some(bytes) = bytes {
            pane.send(&bytes);
            self.blink_on = true;
        }
    }

    pub fn type_text(&mut self, pane: PaneId, text: &str) {
        if let Some(pane) = self.panes.get(&pane) {
            pane.screen().term_mut().scroll_display(Scroll::Bottom);
            pane.send(text.as_bytes());
            self.blink_on = true;
        }
    }

    pub fn on_pointer(&mut self, pane_id: PaneId, pointer: Pointer) -> Task<Message> {
        if matches!(pointer.kind, PointerKind::Press(_)) {
            self.focus_pane(pane_id);
        }
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return Task::none();
        };
        let scroll_steps = match pointer.kind {
            PointerKind::Scroll { lines } => {
                pane.scroll_remainder += lines;
                let whole = pane.scroll_remainder.trunc();
                pane.scroll_remainder -= whole;
                if whole == 0.0 {
                    return Task::none();
                }
                whole
            }
            _ => 0.0,
        };
        let mods = mouse::Mods {
            shift: pointer.modifiers.shift(),
            alt: pointer.modifiers.alt(),
            ctrl: pointer.modifiers.control(),
        };
        let mut screen = pane.screen();
        let mode = *screen.term().mode();
        let reporting = mouse::wants_reports(mode) && !pointer.modifiers.shift();
        let offset = screen.term().grid().display_offset() as i32;
        let point = Point::new(Line(pointer.row as i32 - offset), Column(pointer.column));
        let side = if pointer.right_half {
            Side::Right
        } else {
            Side::Left
        };
        let mut outgoing = Vec::new();
        let mut task = Task::none();

        match pointer.kind {
            PointerKind::Scroll { .. } => {
                let whole = scroll_steps;
                let steps = whole.abs() as usize;
                let up = whole > 0.0;
                if reporting {
                    let button = if up {
                        mouse::Button::WheelUp
                    } else {
                        mouse::Button::WheelDown
                    };
                    for _ in 0..steps {
                        outgoing.extend(
                            mouse::encode(
                                button,
                                mouse::Action::Press,
                                pointer.column,
                                pointer.row,
                                mods,
                                mode,
                            )
                            .unwrap_or_default(),
                        );
                    }
                } else if mode.contains(TermMode::ALT_SCREEN)
                    && mode.contains(TermMode::ALTERNATE_SCROLL)
                {
                    let arrow: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    outgoing.extend(arrow.repeat(steps));
                } else {
                    screen
                        .term_mut()
                        .scroll_display(Scroll::Delta(whole as i32));
                }
            }
            kind if reporting => {
                let (button, action) = match kind {
                    PointerKind::Press(button) => (report_button(button), mouse::Action::Press),
                    PointerKind::Release(button) => (report_button(button), mouse::Action::Release),
                    PointerKind::Drag => (mouse::Button::Left, mouse::Action::Motion),
                    _ => (mouse::Button::Hover, mouse::Action::Motion),
                };
                outgoing.extend(
                    mouse::encode(button, action, pointer.column, pointer.row, mods, mode)
                        .unwrap_or_default(),
                );
            }
            PointerKind::Press(PointerButton::Left) if pointer.modifiers.logo() => {
                let link = screen.term().grid()[point]
                    .hyperlink()
                    .map(|link| link.uri().to_owned());
                if let Some(uri) = link {
                    open_link(&uri);
                }
            }
            PointerKind::Press(PointerButton::Left) => {
                let term = screen.term_mut();
                match (&mut term.selection, pointer.modifiers.shift()) {
                    (Some(selection), true) => selection.update(point, side),
                    _ => {
                        let kind = match pointer.clicks {
                            2 => SelectionType::Semantic,
                            3 => SelectionType::Lines,
                            _ if pointer.modifiers.alt() => SelectionType::Block,
                            _ => SelectionType::Simple,
                        };
                        term.selection = Some(Selection::new(kind, point, side));
                    }
                }
            }
            PointerKind::Drag => {
                if let Some(selection) = screen.term_mut().selection.as_mut() {
                    selection.update(point, side);
                }
            }
            PointerKind::Release(PointerButton::Left) => {
                let term = screen.term_mut();
                if term.selection.as_ref().is_some_and(Selection::is_empty) {
                    term.selection = None;
                } else if self.config.app.copy_on_select
                    && let Some(text) = term.selection_to_string()
                {
                    task = iced::clipboard::write(text);
                }
            }
            _ => {}
        }
        drop(screen);
        if !outgoing.is_empty() {
            pane.send(&outgoing);
        }
        task
    }

    fn focus_pane(&mut self, pane: PaneId) {
        for state in self.windows.values_mut() {
            if let Some(tab) = state.active_tab_mut()
                && let Some(handle) = tab.handle_of(pane)
            {
                tab.focus = handle;
            }
        }
    }

    pub fn copy_selection(&self, window: window::Id) -> Task<Message> {
        let text = self
            .windows
            .get(&window)
            .and_then(|state| state.focused_pane())
            .and_then(|pane| self.panes.get(&pane))
            .and_then(|pane| pane.screen().term().selection_to_string());
        text.map_or_else(Task::none, iced::clipboard::write)
    }

    pub fn on_paste(&mut self, pane: PaneId, text: Option<String>) -> Task<Message> {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return Task::none();
        };
        let report = perilune_safety::text::find_hidden(&text);
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        let multiline = lines > 1 && self.config.paste.confirm_multiline;
        let hidden = !report.is_empty() && self.config.paste.confirm_hidden_characters;
        if (multiline || hidden)
            && let Some((window, _)) = crate::workspace::find_window(self.windows.iter(), pane)
        {
            self.overlays.insert(
                window,
                Overlay::Paste {
                    pane,
                    text,
                    lines,
                    hidden: report.len(),
                },
            );
            return Task::none();
        }
        self.send_paste(pane, &text);
        Task::none()
    }

    /// Bracketed when the program asked for it; the payload can never end the bracket early.
    pub fn send_paste(&self, pane: PaneId, text: &str) {
        let Some(pane) = self.panes.get(&pane) else {
            return;
        };
        let payload = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
        let bracketed = pane
            .screen()
            .term()
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        let bytes = if bracketed {
            format!("\x1b[200~{payload}\x1b[201~")
        } else {
            payload.replace("\r\n", "\r").replace('\n', "\r")
        };
        pane.screen().term_mut().scroll_display(Scroll::Bottom);
        pane.send(bytes.as_bytes());
    }
}

fn report_button(button: PointerButton) -> mouse::Button {
    match button {
        PointerButton::Left => mouse::Button::Left,
        PointerButton::Middle => mouse::Button::Middle,
        PointerButton::Right => mouse::Button::Right,
    }
}

fn open_link(uri: &str) {
    if !OPENABLE_SCHEMES
        .iter()
        .any(|scheme| uri.to_ascii_lowercase().starts_with(scheme))
    {
        eprintln!("perilune: refusing to open a link with an unsupported scheme");
        return;
    }
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    if let Err(err) = std::process::Command::new(opener).arg(uri).spawn() {
        eprintln!("perilune: could not open link: {err}");
    }
}

pub fn chord_of(key: &Key, modifiers: Modifiers) -> Option<Chord> {
    let name = match key {
        Key::Character(text) => text.to_lowercase(),
        Key::Named(named) => named_key(*named)?.to_owned(),
        Key::Unidentified => return None,
    };
    Some(Chord {
        modifiers: perilune_config::Modifiers {
            cmd: modifiers.logo(),
            ctrl: modifiers.control(),
            alt: modifiers.alt(),
            shift: modifiers.shift(),
        },
        key: name,
    })
}

fn named_key(named: Named) -> Option<&'static str> {
    Some(match named {
        Named::Enter => "enter",
        Named::Tab => "tab",
        Named::Space => "space",
        Named::Backspace => "backspace",
        Named::Delete => "delete",
        Named::Escape => "escape",
        Named::ArrowUp => "up",
        Named::ArrowDown => "down",
        Named::ArrowLeft => "left",
        Named::ArrowRight => "right",
        Named::Home => "home",
        Named::End => "end",
        Named::PageUp => "pageup",
        Named::PageDown => "pagedown",
        Named::Insert => "insert",
        Named::F1 => "f1",
        Named::F2 => "f2",
        Named::F3 => "f3",
        Named::F4 => "f4",
        Named::F5 => "f5",
        Named::F6 => "f6",
        Named::F7 => "f7",
        Named::F8 => "f8",
        Named::F9 => "f9",
        Named::F10 => "f10",
        Named::F11 => "f11",
        Named::F12 => "f12",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_events_map_to_config_chords() {
        let chord = chord_of(
            &Key::Character("D".into()),
            Modifiers::LOGO | Modifiers::SHIFT,
        )
        .unwrap();
        assert_eq!(chord, "cmd-shift-d".parse().unwrap());
        let chord = chord_of(
            &Key::Named(Named::ArrowLeft),
            Modifiers::LOGO | Modifiers::ALT,
        )
        .unwrap();
        assert_eq!(chord, "cmd-alt-left".parse().unwrap());
        assert!(chord_of(&Key::Named(Named::Shift), Modifiers::SHIFT).is_none());
    }
}
