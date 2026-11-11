//! Commands ending, spoken. The focused pane's always are; other panes in view in the
//! focused window's front tab say which pane they are first. Background tabs and other
//! windows stay quiet, as notifications cover those.

use iced::Rectangle;
use perilune_a11y::speech;
use perilune_proto::CommandRecord;

use super::scene;
use crate::pane::PaneId;
use crate::workspace::WindowState;

/// Whose command ended, as a listener hears of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// The pane with the keyboard.
    Focused,
    /// Another pane in view, numbered in reading order from 1.
    Beside(usize),
}

/// How a command ending in `pane` is heard in the window shown as `state`, if at all.
/// Panes behind a floating one are out of view.
pub fn heard(state: &WindowState, body: Rectangle, pane: PaneId) -> Option<Heard> {
    if !state.focused {
        return None;
    }
    if state.focused_pane() == Some(pane) {
        return Some(Heard::Focused);
    }
    if state.floating.is_some() {
        return None;
    }
    let panes = scene::regions(state.active_tab()?, body);
    let index = panes.iter().position(|(id, _)| *id == pane)?;
    Some(Heard::Beside(index + 1))
}

/// What is said of a command ending, which comes only from the session's record of it.
pub fn words(heard: Heard, record: &CommandRecord) -> String {
    let said = speech::finished(record.command.as_deref(), record.exit_code);
    match heard {
        Heard::Focused => said,
        Heard::Beside(number) => format!("pane {number}: {said}"),
    }
}
