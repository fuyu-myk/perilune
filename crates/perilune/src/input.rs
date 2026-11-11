//! Keyboard shortcuts and typing, pointer selection and reporting, and paste protection.

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Location, Modifiers};
use iced::{Task, window};
use perilune_config::{AppAction, Chord, OptionAsAlt};
use perilune_safety::paste::{analyze_paste, bracketed_payload};
use perilune_safety::text::reveal_line;
use perilune_term::alacritty_terminal::grid::{Dimensions, Scroll};
use perilune_term::alacritty_terminal::index::{Point, Side};
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::{Term, TermMode};

use crate::app::{App, Message};
use crate::blocks::Shown;
use crate::keys::{KeyPress, encode};
use crate::mouse;
use crate::overlay::Overlay;
use crate::pane::{Pane, PaneId, PaneScreen, SelectionAnchor};
use crate::terminal_view::{Pointer, PointerButton, PointerKind};
use crate::workspace::input_targets;

const WEB_SCHEMES: &[&str] = &["http://", "https://"];
const FILE_SCHEME: &str = "file://";
/// Input frames stay well under the protocol limit however large the paste.
const PASTE_CHUNK: usize = 256 * 1024;

impl App {
    pub fn on_keyboard(&mut self, window: window::Id, event: keyboard::Event) -> Task<Message> {
        match event {
            keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                repeat,
                location,
                ..
            } => {
                self.modifiers = modifiers;
                if key == Key::Named(Named::Alt) {
                    self.track_option(location, true);
                    return Task::none();
                }
                if key == Key::Named(Named::Escape) && self.cancel_tab_drag() {
                    return Task::none();
                }
                if self.is_settings_window(window) {
                    return self.settings_key(&key, modifiers);
                }
                if let Some(action) =
                    chord_of(&key, modifiers).and_then(|chord| self.bindings.get(&chord).copied())
                {
                    return self.perform(window, action);
                }
                if self.overlays.contains_key(&window) {
                    return self.overlay_key(window, &key, modifiers.shift());
                }
                if self.files_focused(window) {
                    return self.files_key(window, &key, text.as_deref());
                }
                if let Some(task) = self.copy_key(window, &modified_key, modifiers) {
                    return task;
                }
                self.type_key(window, &key, text.as_deref(), modifiers, repeat);
            }
            keyboard::Event::KeyReleased {
                key: Key::Named(Named::Alt),
                location,
                ..
            } => self.track_option(location, false),
            keyboard::Event::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                if !modifiers.alt() {
                    self.option_held = (false, false);
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// The settings window keeps its keys for its own fields, Escape included, which
    /// leaves a text field; only closing and quitting shortcuts apply there.
    fn settings_key(&mut self, key: &Key, modifiers: Modifiers) -> Task<Message> {
        let action = chord_of(key, modifiers).and_then(|chord| self.bindings.get(&chord).copied());
        match action {
            Some(AppAction::ClosePane | AppAction::CloseTab | AppAction::Settings) => {
                self.close_settings()
            }
            Some(AppAction::Quit) => self.quit(),
            _ => Task::none(),
        }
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
        let press = KeyPress {
            key,
            text,
            modifiers,
            alt_is_meta: self.alt_is_meta(),
            repeat,
        };
        let mut typed = false;
        for target in input_targets(self.windows.iter(), pane_id) {
            if let Some(pane) = self.panes.get(&target) {
                typed |= type_into(pane, &press);
            }
        }
        if typed {
            self.blink_on = true;
        }
    }

    pub fn type_text(&mut self, pane: PaneId, text: &str) {
        for target in input_targets(self.windows.iter(), pane) {
            if let Some(pane) = self.panes.get(&target)
                && takes_input(&mut pane.screen())
            {
                pane.send(text.as_bytes());
                self.blink_on = true;
            }
        }
    }

    /// The panes input meant for `pane` reaches: every pane of a broadcasting tab or
    /// `pane` alone, less those in copy mode.
    pub fn receivers(&self, pane: PaneId) -> Vec<PaneId> {
        input_targets(self.windows.iter(), pane)
            .into_iter()
            .filter(|target| {
                self.panes
                    .get(target)
                    .is_some_and(|pane| !pane.in_copy_mode())
            })
            .collect()
    }

    pub fn on_pointer(&mut self, pane_id: PaneId, pointer: Pointer) -> Task<Message> {
        if matches!(pointer.kind, PointerKind::Press(_)) {
            self.focus_pane(pane_id);
        }
        if let Some(task) = self.block_pointer(pane_id, &pointer) {
            return task;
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
        let anchor = pane.selection_anchor.clone();
        let mut new_anchor: Option<Option<SelectionAnchor>> = None;
        let mut screen = pane.screen();
        let mode = *screen.term().mode();
        // Copy mode keeps the mouse for selecting and scrolling, as it keeps the keys.
        let copying = mode.contains(TermMode::VI);
        let reporting = mouse::wants_reports(mode) && !pointer.modifiers.shift() && !copying;
        let offset = screen.term().grid().display_offset() as i32;
        let point = Shown::of(screen.term(), &pane.marks()).point_at(pointer.row, pointer.column);
        // Programs hear the row the terminal itself would show the line on.
        let report_row = usize::try_from(point.line.0 + offset)
            .unwrap_or(0)
            .min(screen.term().screen_lines().saturating_sub(1));
        let hovered = matches!(pointer.kind, PointerKind::Move)
            .then(|| link_at(screen.term(), point))
            .flatten();
        let side = if pointer.right_half {
            Side::Right
        } else {
            Side::Left
        };
        let mut outgoing = Vec::new();
        let mut task = Task::none();
        let mut link_problem = None;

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
                                report_row,
                                mods,
                                mode,
                            )
                            .unwrap_or_default(),
                        );
                    }
                } else if mode.contains(TermMode::ALT_SCREEN)
                    && mode.contains(TermMode::ALTERNATE_SCROLL)
                    && !copying
                {
                    let arrow: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    outgoing.extend(arrow.repeat(steps));
                } else {
                    crate::blocks::scroll_rows(screen.term_mut(), &pane.marks(), whole as i32);
                }
            }
            kind if reporting => {
                let (button, action) = match kind {
                    PointerKind::Press(button) => (report_button(button), mouse::Action::Press),
                    PointerKind::Release(button) => (report_button(button), mouse::Action::Release),
                    PointerKind::Drag(button) => (report_button(button), mouse::Action::Motion),
                    _ => (mouse::Button::Hover, mouse::Action::Motion),
                };
                outgoing.extend(
                    mouse::encode(button, action, pointer.column, report_row, mods, mode)
                        .unwrap_or_default(),
                );
            }
            PointerKind::Press(PointerButton::Left) if pointer.modifiers.logo() => {
                if let Some(uri) = link_at(screen.term(), point) {
                    link_problem = open_link(&uri, pane.is_remote()).err();
                }
            }
            PointerKind::Press(PointerButton::Left) => {
                let term = screen.term_mut();
                match (&mut term.selection, pointer.modifiers.shift()) {
                    (Some(selection), true) => {
                        selection.update(point, side);
                        new_anchor = Some(None);
                    }
                    _ => {
                        let kind = match pointer.clicks {
                            2 => SelectionType::Semantic,
                            3 => SelectionType::Lines,
                            _ if pointer.modifiers.alt() => SelectionType::Block,
                            _ => SelectionType::Simple,
                        };
                        let selection = Selection::new(kind, point, side);
                        term.selection = Some(selection.clone());
                        new_anchor = Some(Some(SelectionAnchor {
                            start: point,
                            kind,
                            last: selection,
                        }));
                    }
                }
            }
            PointerKind::Drag(PointerButton::Left) => {
                let term = screen.term_mut();
                match anchor {
                    Some(anchor)
                        if matches!(anchor.kind, SelectionType::Simple | SelectionType::Block)
                            && term.selection.as_ref() == Some(&anchor.last) =>
                    {
                        let selection = drag_selection(anchor.kind, anchor.start, point, side);
                        term.selection = Some(selection.clone());
                        new_anchor = Some(Some(SelectionAnchor {
                            last: selection,
                            ..anchor
                        }));
                    }
                    _ => {
                        if let Some(selection) = term.selection.as_mut() {
                            selection.update(point, side);
                        }
                        new_anchor = Some(None);
                    }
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
        if !reporting && moves_selection(pointer.kind) {
            crate::blocks::open_selected(screen.term(), &mut pane.marks());
        }
        drop(screen);
        if let Some(anchor) = new_anchor {
            pane.selection_anchor = anchor;
        }
        if !outgoing.is_empty() {
            pane.send(&outgoing);
        }
        if matches!(pointer.kind, PointerKind::Move) {
            self.hovered_link = hovered.map(|uri| (pane_id, uri));
        }
        if link_problem.is_some() {
            self.notice = link_problem.map(Into::into);
        }
        task
    }

    fn focus_pane(&mut self, pane: PaneId) {
        for state in self.windows.values_mut() {
            if let Some(tab) = state.active_tab_mut()
                && let Some(handle) = tab.handle_of(pane)
            {
                tab.focus = handle;
                if let Some(files) = state.files.as_mut() {
                    files.focused = false;
                }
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
        if self.receivers(pane).is_empty() || !self.remote_paste_fits(pane, &text) {
            return Task::none();
        }
        let window = crate::workspace::window_of(self.windows.iter(), pane);
        if window.is_some_and(|window| self.overlays.contains_key(&window)) {
            return Task::none();
        }
        let report = analyze_paste(&text);
        if report.needs_confirmation(&self.config.paste)
            && let Some(window) = window
        {
            let summary = report.summary();
            self.overlays.insert(
                window,
                Overlay::Paste {
                    pane,
                    text,
                    summary,
                },
            );
            return Task::none();
        }
        self.send_paste(pane, &text);
        Task::none()
    }

    /// Pastes into `pane`, or every pane of its tab while that tab broadcasts.
    pub fn send_paste(&self, pane: PaneId, text: &str) {
        let payload = bracketed_payload(text);
        for target in input_targets(self.windows.iter(), pane) {
            if let Some(pane) = self.panes.get(&target) {
                paste_into(pane, &payload);
            }
        }
    }
}

/// Scrolls a pane to the bottom for typed or pasted input; false while it is in copy
/// mode, which keeps all input from its program.
fn takes_input(screen: &mut PaneScreen) -> bool {
    let term = screen.term_mut();
    if crate::copy_mode::is_on(term) {
        return false;
    }
    term.scroll_display(Scroll::Bottom);
    true
}

/// Encodes a key press for this pane's own modes and sends it; false when the press
/// means nothing to the pane or the pane is in copy mode.
fn type_into(pane: &Pane, press: &KeyPress<'_>) -> bool {
    let mut screen = pane.screen();
    let Some(bytes) = encode(press, *screen.term().mode()) else {
        return false;
    };
    if !takes_input(&mut screen) {
        return false;
    }
    screen.term_mut().selection = None;
    drop(screen);
    pane.send(&bytes);
    true
}

/// Bracketed when the program asked for it; the payload can never end the bracket early.
fn paste_into(pane: &Pane, payload: &str) {
    let mut screen = pane.screen();
    let bracketed = screen.term().mode().contains(TermMode::BRACKETED_PASTE);
    if !takes_input(&mut screen) {
        return;
    }
    drop(screen);
    let bytes = if bracketed {
        format!("\x1b[200~{payload}\x1b[201~")
    } else {
        payload.replace("\r\n", "\r").replace('\n', "\r")
    };
    for chunk in bytes.as_bytes().chunks(PASTE_CHUNK) {
        pane.send(chunk);
    }
}

/// A left press or drag, the only pointer events that start or extend a selection.
fn moves_selection(kind: PointerKind) -> bool {
    matches!(
        kind,
        PointerKind::Press(PointerButton::Left) | PointerKind::Drag(PointerButton::Left)
    )
}

fn report_button(button: PointerButton) -> mouse::Button {
    match button {
        PointerButton::Left => mouse::Button::Left,
        PointerButton::Middle => mouse::Button::Middle,
        PointerButton::Right => mouse::Button::Right,
    }
}

/// The cell a drag started on is always part of the selection, whichever half of it was
/// pressed and whichever way the drag goes.
fn drag_selection(kind: SelectionType, start: Point, end: Point, end_side: Side) -> Selection {
    let forwards = match kind {
        SelectionType::Block => end.column >= start.column,
        _ => end >= start,
    };
    let start_side = if forwards { Side::Left } else { Side::Right };
    let mut selection = Selection::new(kind, start, start_side);
    selection.update(end, end_side);
    selection
}

fn link_at<T>(term: &Term<T>, point: Point) -> Option<String> {
    let inside = point.column.0 < term.columns()
        && point.line.0 < term.screen_lines() as i32
        && point.line.0 >= -(term.history_size() as i32);
    inside
        .then(|| term.grid()[point].hyperlink())
        .flatten()
        .map(|link| link.uri().to_owned())
}

/// Web links open in the browser. Local files are only revealed, so a link can never launch
/// one, and never from a pane on another machine, whose files are not here.
pub(crate) fn open_link(uri: &str, remote: bool) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    let mut command = std::process::Command::new(opener);
    match link_target(uri) {
        Some(LinkTarget::Web) => command.arg(uri),
        Some(LinkTarget::LocalFile(_)) if remote => {
            return Err("The file is on the remote machine, not this one.".to_owned());
        }
        Some(LinkTarget::LocalFile(path)) if !path.exists() => {
            return Err(format!(
                "The link points to {}, which does not exist.",
                reveal_line(&path.to_string_lossy())
            ));
        }
        Some(LinkTarget::LocalFile(path)) if cfg!(target_os = "macos") => {
            command.arg("-R").arg(path)
        }
        Some(LinkTarget::LocalFile(path)) => command.arg(path.parent().unwrap_or(&path)),
        None => return Err("Perilune only opens web links and reveals local files.".to_owned()),
    };
    let mut opener = command
        .spawn()
        .map_err(|err| format!("Could not open the link: {err}"))?;
    std::thread::spawn(move || opener.wait());
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum LinkTarget {
    Web,
    LocalFile(std::path::PathBuf),
}

fn link_target(uri: &str) -> Option<LinkTarget> {
    let lower = uri.to_ascii_lowercase();
    if WEB_SCHEMES.iter().any(|scheme| lower.starts_with(scheme)) {
        return Some(LinkTarget::Web);
    }
    let rest = uri
        .get(FILE_SCHEME.len()..)
        .filter(|_| lower.starts_with(FILE_SCHEME))?;
    let (host, path) = rest.split_at(rest.find('/')?);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    Some(LinkTarget::LocalFile(decoded.into_owned().into()))
}

pub fn chord_of(key: &Key, modifiers: Modifiers) -> Option<Chord> {
    let name = match key {
        Key::Character(text) if text.as_str() == "-" => "minus".to_owned(),
        Key::Character(text) if text.as_str() == "+" => "plus".to_owned(),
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
    use perilune_term::alacritty_terminal::index::{Column, Line};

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

    #[test]
    fn symbol_keys_match_their_named_bindings() {
        let minus = chord_of(&Key::Character("-".into()), Modifiers::LOGO).unwrap();
        assert_eq!(minus, "cmd-minus".parse().unwrap());
        let plus = chord_of(&Key::Character("+".into()), Modifiers::LOGO).unwrap();
        assert_eq!(plus, "cmd-plus".parse().unwrap());
    }

    fn selected_columns(selection: &Selection, columns: usize) -> Vec<usize> {
        let screen = perilune_term::Screen::new(
            perilune_term::TermSize::new(columns, 1),
            Default::default(),
            crate::pane::PaneListener::default(),
        );
        let range = selection.to_range(screen.term()).unwrap();
        (0..columns)
            .filter(|column| range.contains(Point::new(Line(0), Column(*column))))
            .collect()
    }

    #[test]
    fn the_cell_a_drag_starts_on_is_always_selected() {
        let at = |column| Point::new(Line(0), Column(column));
        let rightwards = drag_selection(SelectionType::Simple, at(0), at(3), Side::Right);
        assert_eq!(selected_columns(&rightwards, 10), [0, 1, 2, 3]);
        let leftwards = drag_selection(SelectionType::Simple, at(5), at(2), Side::Left);
        assert_eq!(selected_columns(&leftwards, 10), [2, 3, 4, 5]);
    }

    #[test]
    fn block_drags_keep_their_starting_column_whichever_way_they_go() {
        let point = |line, column| Point::new(Line(line), Column(column));
        let screen = perilune_term::Screen::new(
            perilune_term::TermSize::new(10, 4),
            Default::default(),
            crate::pane::PaneListener::default(),
        );
        let columns = |selection: Selection| {
            let range = selection.to_range(screen.term()).unwrap();
            (range.start.column.0, range.end.column.0)
        };
        let down_left = drag_selection(SelectionType::Block, point(0, 5), point(3, 2), Side::Left);
        assert_eq!(columns(down_left), (2, 5));
        let up_right = drag_selection(SelectionType::Block, point(3, 2), point(0, 5), Side::Right);
        assert_eq!(columns(up_right), (2, 5));
    }

    #[test]
    fn nothing_reaches_a_pane_in_copy_mode_and_its_view_stays() {
        let lines: String = (0..20).map(|n| format!("{n}\r\n")).collect();
        let mut screen = perilune_term::Screen::new(
            perilune_term::TermSize::new(10, 4),
            Default::default(),
            crate::pane::PaneListener::default(),
        );
        screen.feed(lines.as_bytes(), |_, _, _| {});
        crate::copy_mode::apply::enter(screen.term_mut());
        screen.term_mut().scroll_display(Scroll::Delta(5));
        assert!(!takes_input(&mut screen));
        assert_eq!(screen.term().grid().display_offset(), 5, "the view stays");
        crate::copy_mode::apply::leave(screen.term_mut());
        screen.term_mut().scroll_display(Scroll::Delta(5));
        assert!(takes_input(&mut screen));
        assert_eq!(
            screen.term().grid().display_offset(),
            0,
            "typing shows the end"
        );
    }

    #[test]
    fn only_the_left_button_moves_the_selection() {
        assert!(moves_selection(PointerKind::Press(PointerButton::Left)));
        assert!(moves_selection(PointerKind::Drag(PointerButton::Left)));
        for other in [
            PointerKind::Press(PointerButton::Right),
            PointerKind::Press(PointerButton::Middle),
            PointerKind::Drag(PointerButton::Right),
            PointerKind::Release(PointerButton::Left),
            PointerKind::Move,
        ] {
            assert!(!moves_selection(other), "{other:?}");
        }
    }

    #[test]
    fn a_remote_pane_s_file_links_are_refused() {
        let refused = open_link("file:///etc/hosts", true).unwrap_err();
        assert_eq!(refused, "The file is on the remote machine, not this one.");
    }

    #[test]
    fn links_open_the_web_and_only_reveal_local_files() {
        assert_eq!(link_target("HTTPS://example.com/a"), Some(LinkTarget::Web));
        assert_eq!(
            link_target("file:///Users/me/My%20App.app"),
            Some(LinkTarget::LocalFile("/Users/me/My App.app".into()))
        );
        assert_eq!(
            link_target("file://localhost/tmp/x"),
            Some(LinkTarget::LocalFile("/tmp/x".into()))
        );
        for refused in [
            "file://evil.example/share/run.command",
            "file:relative",
            "javascript:alert(1)",
            "x-apple.systempreferences:",
            "file:///%FF",
        ] {
            assert_eq!(link_target(refused), None, "{refused}");
        }
    }
}
