//! What is spoken. Commands ending: the focused pane's always are; other panes in view in
//! the focused window's front tab say which pane they are first. Background tabs and
//! other windows stay quiet, as notifications cover those. In a shell without marks, the
//! focused pane's new lines are said as they come instead.

use std::collections::HashMap;
use std::time::Instant;

use crate::marks::LastCommand;
use perilune_a11y::accesskit::{Live, Node, NodeId};
use perilune_a11y::ids;
use perilune_a11y::lines::{self, Screenful, Seen};
use perilune_a11y::speech;
use perilune_a11y::throttle::Talk;

use super::scene::Scene;
use crate::pane::PaneId;

/// Whose command ended, as a listener hears of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// The pane with the keyboard.
    Focused,
    /// Another pane in view, numbered in reading order from 1.
    Beside(usize),
}

/// How a command ending in `pane` is heard in the window shown as `scene`, if at all.
/// Panes behind a floating one are out of view.
pub fn heard(scene: &Scene, pane: PaneId) -> Option<Heard> {
    if !scene.keyboard {
        return None;
    }
    if scene.focused == Some(pane) {
        return Some(Heard::Focused);
    }
    if scene.floating.is_some() {
        return None;
    }
    let index = scene
        .panel
        .panes
        .iter()
        .position(|placed| placed.pane == pane)?;
    Some(Heard::Beside(index + 1))
}

/// Something waiting to be said, as announcement number `sequence`.
#[derive(Debug, Clone)]
pub struct Pending {
    pub sequence: u64,
    pub saying: Saying,
    /// Said once already and cut short by focus moving, so not said a third time.
    pub again: bool,
}

#[derive(Debug, Clone)]
pub enum Saying {
    /// Commands that ended, each in its pane, worded for where focus is as they are said.
    Endings(Vec<(PaneId, LastCommand)>),
    /// New lines and news, said politely as worded.
    Words(String),
}

impl Pending {
    pub fn is_ending(&self) -> bool {
        matches!(self.saying, Saying::Endings(_))
    }

    /// The announcement to send in `scene`, unless nothing in it is heard there now.
    pub fn node(&self, scene: &Scene) -> Option<(NodeId, Node)> {
        let (said, live) = match &self.saying {
            Saying::Endings(ended) => {
                let said: Vec<String> = ended
                    .iter()
                    .filter_map(|(pane, command)| {
                        heard(scene, *pane).map(|heard| words(heard, command))
                    })
                    .collect();
                if said.is_empty() {
                    return None;
                }
                (said.join("\n"), Live::Assertive)
            }
            Saying::Words(words) => (words.clone(), Live::Polite),
        };
        Some((
            ids::announcement(self.sequence),
            speech::announcement(&said, live),
        ))
    }
}

/// Which commands' endings are news, per pane. A command the shell's plugin named has
/// ended at the plugin's keyed end, which output printing an end of its own cannot fake.
/// What had ended when a pane was first seen is not news.
#[derive(Debug, Default)]
pub struct Endings {
    ended: HashMap<PaneId, Option<u64>>,
}

impl Endings {
    /// The command whose ending `pane` should say now, given the latest named command to
    /// have ended there.
    pub fn take(&mut self, pane: PaneId, last: Option<LastCommand>) -> Option<LastCommand> {
        let block = last.as_ref().map(|last| last.block);
        match self.ended.insert(pane, block) {
            Some(before) if before != block => last,
            _ => None,
        }
    }

    /// Forgets panes out of view, so coming back into view is a first sight.
    pub fn retain(&mut self, shown: impl Fn(PaneId) -> bool) {
        self.ended.retain(|pane, _| shown(*pane));
    }
}

/// What is said of a command ending.
pub fn words(heard: Heard, command: &LastCommand) -> String {
    let said = speech::finished(command.name.as_deref(), command.exit);
    match heard {
        Heard::Focused => said,
        Heard::Beside(number) => format!("pane {number}: {said}"),
    }
}

/// New lines in the focused pane of a shell without marks, said as they come.
#[derive(Debug, Default)]
pub struct Lines {
    pane: Option<PaneId>,
    /// The latest command the plugin named at the last look.
    block: Option<u64>,
    before: Option<Screenful>,
    talk: Talk,
    /// Return was pressed since the screen last changed.
    pub returned: bool,
}

impl Lines {
    /// Looks at `pane`'s screen, returning what to say now. A screen of none is one where
    /// lines are not said, which also starts the next look afresh; so does another pane.
    /// `limit` is the scrollback's size.
    /// A command the plugin named starting since the last look starts afresh too, so
    /// what it prints is never said as lines, however the looks fall.
    pub fn look(
        &mut self,
        pane: Option<PaneId>,
        block: Option<u64>,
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
        if std::mem::replace(&mut self.block, block) != block {
            self.before = None;
        }
        let Some(screen) = screen else {
            self.before = None;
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
