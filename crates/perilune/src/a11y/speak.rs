//! What is spoken. Commands ending: the focused pane's always are; other panes in view in
//! the focused window's front tab say which pane they are first. Background tabs and
//! other windows stay quiet, as notifications cover those. In a shell without marks, the
//! focused pane's new lines are said as they come instead.

use std::time::Instant;

use iced::Rectangle;
use perilune_a11y::lines::{self, Screenful, Seen};
use perilune_a11y::speech;
use perilune_a11y::throttle::Talk;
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

/// The block whose command ending is to be said, if any. Anything printed can claim a
/// command started or ended, and the session's record believes it, so the record must
/// name the command the pane's own marks last trusted, which only the shell's plugin can
/// key. Each block is said once, however often its end is claimed.
pub fn trusted(
    record: &CommandRecord,
    last: Option<(u64, Option<&str>)>,
    said: Option<u64>,
) -> Option<u64> {
    let (block, name) = last?;
    (name.is_some() && record.command.as_deref() == name && said != Some(block)).then_some(block)
}

/// What is said of a command ending, which comes only from the session's record of it.
pub fn words(heard: Heard, record: &CommandRecord) -> String {
    let said = speech::finished(record.command.as_deref(), record.exit_code);
    match heard {
        Heard::Focused => said,
        Heard::Beside(number) => format!("pane {number}: {said}"),
    }
}

/// New lines in the focused pane of a shell without marks, said as they come.
#[derive(Debug, Default)]
pub struct Lines {
    pane: Option<PaneId>,
    before: Option<Screenful>,
    talk: Talk,
    /// Return was pressed since the screen last changed.
    pub returned: bool,
}

impl Lines {
    /// Looks at `pane`'s screen, returning what to say now. A screen of none is one where
    /// lines are not said, which also starts the next look afresh; so does another pane.
    /// `limit` is the scrollback's size.
    pub fn look(
        &mut self,
        pane: Option<PaneId>,
        screen: Option<&Screenful>,
        limit: usize,
        now: Instant,
    ) -> Option<String> {
        if self.pane != pane {
            *self = Self {
                pane,
                ..Self::default()
            };
        }
        let Some(screen) = screen else {
            self.before = None;
            self.talk = Talk::default();
            self.returned = false;
            return None;
        };
        if self.returned {
            self.talk.calm();
        }
        let seen = match &self.before {
            Some(before) if before != screen => {
                let seen = lines::finished(before, screen, limit, self.returned);
                // An echo of the last key typed may come before the line ends.
                if seen.passed {
                    self.returned = false;
                }
                seen
            }
            _ => Seen::default(),
        };
        self.before = Some(screen.clone());
        self.talk.hear(now, seen)
    }

    /// Whether lines wait for their turn, for which the trees keep catching up.
    pub fn waiting(&self) -> bool {
        self.talk.waiting()
    }
}
