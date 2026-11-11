//! A pane's text as a screen reader reads it, worked out again only when what it comes
//! from changed.

use perilune_a11y::lines::{self, Screenful};
use perilune_a11y::text::{self, Caret, Drawn, Grid, Runs};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::term::TermMode;

use crate::blocks::Shown;
use crate::folds::Row;
use crate::pane::Pane;

/// A pane's runs, and what they were worked out from.
#[derive(Debug, Clone, Default)]
pub struct PaneText {
    key: Option<Key>,
    pub runs: Runs,
    /// The pane is in copy mode.
    pub copying: bool,
    /// The screen as text, where new lines are said as they come.
    pub screen: Option<Screenful>,
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    generation: u64,
    rows: Vec<Row>,
    grid: Grid,
    caret: Option<Caret>,
    lines: bool,
}

impl PaneText {
    /// Brings the runs up to date with `pane`. The caret moves to the cursor only when
    /// `follow` says so, or the first time, so it stays put while output streams past.
    /// With `lines`, the screen is kept as text too, where new lines would be said: on the
    /// main screen, nothing scrolled back, not in copy mode, and not while a command the
    /// shell's plugin vouched for runs.
    /// Returns whether the screen changed since the last read.
    pub fn refresh(&mut self, pane: &Pane, grid: Grid, follow: bool, lines: bool) -> bool {
        // The screen before the marks, as the reader locks them.
        let screen = pane.screen();
        let term = screen.term();
        let (shown, marked) = {
            let marks = pane.marks();
            let marked = marks
                .last_command()
                .is_some_and(|last| last.trusted_and_running());
            (Shown::of(term, &marks), marked)
        };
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
        self.runs = text::runs(term, &rows, pane.id, grid, caret);
        self.key = Some(key);
        changed
    }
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
