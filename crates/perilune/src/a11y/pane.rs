//! A pane's text as a screen reader reads it, worked out again only when what it comes
//! from changed.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use perilune_a11y::lines::{self, Screenful};
use perilune_a11y::text::{self, Caret, Drawn, Grid, Runs};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::term::TermMode;

use crate::blocks::Shown;
use crate::folds::Row;
use crate::pane::{Pane, PaneId};

/// How long after a key, or a command ending, a pane's caret follows its cursor.
const FOLLOWS: Duration = Duration::from_millis(500);

/// A pane's runs, and what they were worked out from.
#[derive(Debug, Clone, Default)]
pub struct PaneText {
    key: Option<Key>,
    pub runs: Runs,
    /// The pane is in copy mode.
    pub copying: bool,
    /// The screen as text, where new lines are said as they come.
    pub screen: Option<Screenful>,
    /// The latest command the shell's plugin named, by its block.
    pub block: Option<u64>,
    /// The command the plugin named that runs now, and when it was first seen running.
    running: Option<(u64, Instant)>,
}

/// How one read of a pane goes.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// The caret moves to the cursor.
    pub follow: bool,
    /// The screen is kept as text, for its new lines to be said.
    pub lines: bool,
    /// When a key was last typed at the pane.
    pub typed: Option<Instant>,
    pub now: Instant,
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    generation: u64,
    rows: Vec<Row>,
    grid: Grid,
    caret: Option<Caret>,
    selected: Option<(Caret, Caret)>,
    lines: bool,
}

impl PaneText {
    /// Brings the runs up to date with `pane`. The caret moves to the cursor only when
    /// the look follows, or the first time, so it stays put while output streams past.
    /// Looking for lines, the screen is kept as text too, where new lines would be said:
    /// on the main screen, nothing scrolled back, not in copy mode, and not while a
    /// command the shell's plugin vouched for runs, whose end is said instead, unless
    /// typing at it since it started shows it to be interactive, as a REPL or ssh is.
    /// Returns whether the screen changed since the last read.
    pub fn refresh(&mut self, pane: &Pane, grid: Grid, look: Look) -> bool {
        let Look {
            follow,
            lines,
            typed,
            now,
        } = look;
        // The screen before the marks, as the reader locks them.
        let screen = pane.screen();
        let term = screen.term();
        let (shown, last) = {
            let marks = pane.marks();
            (Shown::of(term, &marks), marks.last_command())
        };
        self.block = last
            .as_ref()
            .filter(|last| last.name.is_some())
            .map(|last| last.block);
        let running = last
            .filter(|last| last.trusted_and_running())
            .map(|last| last.block);
        self.running = running.map(|block| match self.running {
            Some((seen, since)) if seen == block => (seen, since),
            _ => (block, now),
        });
        let marked = self
            .running
            .is_some_and(|(_, since)| typed.is_none_or(|typed| typed <= since));
        self.copying = term.mode().contains(TermMode::VI);
        let caret = match &self.key {
            Some(key) if !follow => key.caret,
            _ => cursor(term, &shown),
        };
        let key = Key {
            generation: screen.generation(),
            rows: shown.view.rows().to_vec(),
            grid,
            caret,
            selected: selected(term, &shown),
            lines,
        };
        let changed = self
            .key
            .as_ref()
            .is_none_or(|last| last.generation != key.generation);
        if self.key.as_ref() == Some(&key) {
            return changed;
        }
        // A command the shell's plugin vouched for has its end said instead.
        let said = lines
            && !marked
            && !term.mode().intersects(TermMode::ALT_SCREEN | TermMode::VI)
            && term.grid().display_offset() == 0;
        self.screen = said.then(|| lines::screenful(term));
        let rows: Vec<Drawn> = shown
            .view
            .rows()
            .iter()
            .enumerate()
            .map(|(index, row)| match row {
                Row::Line(_) => Drawn::Line(shown.line_at(index)),
                Row::Fold(fold) => Drawn::Fold(fold.lines()),
                Row::Blank => Drawn::Blank,
            })
            .collect();
        self.runs = text::runs(term, &rows, pane.id, grid, caret, key.selected);
        self.key = Some(key);
        changed
    }
}

/// The terminal's selection, from its first cell to the cell after its last, when both
/// are drawn.
fn selected<T>(term: &Term<T>, shown: &Shown) -> Option<(Caret, Caret)> {
    let range = term.selection.as_ref()?.to_range(term)?;
    let at = |line, column| shown.row_of(line).map(|row| Caret { row, column });
    Some((
        at(range.start.line, range.start.column.0)?,
        at(range.end.line, range.end.column.0 + 1)?,
    ))
}

/// Where the cursor is drawn, or copy mode's cursor while that is on; nowhere when it is
/// scrolled out of sight.
fn cursor<T>(term: &Term<T>, shown: &Shown) -> Option<Caret> {
    let point = if term.mode().contains(TermMode::VI) {
        term.vi_mode_cursor.point
    } else {
        term.grid().cursor.point
    };
    shown.row_of(point.line).map(|row| Caret {
        row,
        column: point.column.0,
    })
}

/// Which panes' carets follow their cursors: a pane typed at, or whose command ended,
/// for a moment after, and until its screen next changes however late that comes.
/// Other panes' carets stay put, so nothing they do moves a screen reader along.
#[derive(Debug, Default)]
pub struct Carets {
    moved: HashMap<PaneId, Instant>,
    awaiting: HashSet<PaneId>,
    /// When a key was last typed at each pane.
    typed: HashMap<PaneId, Instant>,
}

impl Carets {
    pub fn moves(&mut self, pane: PaneId, now: Instant) {
        self.moved.insert(pane, now);
        self.awaiting.insert(pane);
    }

    pub fn typed(&mut self, pane: PaneId, now: Instant) {
        self.moves(pane, now);
        self.typed.insert(pane, now);
    }

    pub fn typed_at(&self, pane: PaneId) -> Option<Instant> {
        self.typed.get(&pane).copied()
    }

    pub fn follows(&self, pane: PaneId, now: Instant) -> bool {
        self.awaiting.contains(&pane)
            || self
                .moved
                .get(&pane)
                .is_some_and(|at| now.saturating_duration_since(*at) <= FOLLOWS)
    }

    /// `pane`'s screen changed, so the change awaited came.
    pub fn changed(&mut self, pane: PaneId) {
        self.awaiting.remove(&pane);
    }

    /// Forgets panes no longer open.
    pub fn retain(&mut self, open: impl Fn(PaneId) -> bool) {
        self.moved.retain(|pane, _| open(*pane));
        self.awaiting.retain(|pane| open(*pane));
        self.typed.retain(|pane, _| open(*pane));
    }
}
