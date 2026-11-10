//! Command blocks: each prompt, the command typed at it and its output. Hovering a block
//! shows its toolbar, clicking its prompt selects it, and a finished block's output can
//! fold to one row. Every drawn row goes through [`Shown`], which knows the folds.

mod actions;
mod buttons;
mod command;
mod pointer;
mod text;
pub mod toolbar;

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::{Dimensions, Scroll};
use perilune_term::alacritty_terminal::index::{Column, Line, Point};
use perilune_term::alacritty_terminal::term::TermMode;

pub use buttons::BlockMessage;
pub use pointer::{open_lines, open_selected};

use crate::folds::{Placement, Row, Space, View};
use crate::marks::text::{cursor_point, history, total};
use crate::marks::{Block, PromptMarks};

/// A pane's blocks and the rows it draws, at one moment.
pub struct Shown {
    pub space: Space,
    pub view: View,
    pub blocks: Vec<Block>,
    pub history: i64,
    /// Blocks can be hovered and folds drawn: the main screen, outside copy mode.
    pub active: bool,
}

impl Shown {
    pub fn of<T>(term: &Term<T>, marks: &PromptMarks) -> Self {
        let mode = term.mode();
        let main = !mode.contains(TermMode::ALT_SCREEN);
        let active = main && !mode.contains(TermMode::VI);
        let cursor = cursor_point(term).0;
        let blocks = if main {
            marks.blocks(cursor)
        } else {
            Vec::new()
        };
        // Whatever the marks say, the line being written to is never hidden.
        let folds = blocks
            .iter()
            .filter_map(Block::fold)
            .filter(|fold| active && !fold.contains(cursor));
        let space = Space::new(folds, term.total_lines(), term.screen_lines());
        let view = space.view(terminal_bottom(term));
        Self {
            space,
            view,
            blocks,
            history: history(term),
            active,
        }
    }

    /// Every line in the terminal's viewport, as drawn without blocks.
    pub fn plain<T>(term: &Term<T>) -> Self {
        Self::of(term, &PromptMarks::default())
    }

    /// The terminal line a drawn row shows, or a fold's first line; blank rows past
    /// the end point at the last line.
    pub fn line_at(&self, row: usize) -> Line {
        let line = self
            .view
            .row(row)
            .line()
            .or_else(|| self.view.last_line())
            .unwrap_or(self.history);
        Line(i32::try_from(line - self.history).unwrap_or(0))
    }

    pub fn point_at(&self, row: usize, column: usize) -> Point {
        Point::new(self.line_at(row), Column(column))
    }

    /// Where a terminal point is drawn; a folded line draws on its fold's row.
    pub fn place(&self, line: Line) -> Placement {
        self.view.place(self.history + i64::from(line.0))
    }

    pub fn row_of(&self, line: Line) -> Option<usize> {
        match self.place(line) {
            Placement::Row(row) => Some(row),
            Placement::Folded(_) | Placement::Off => None,
        }
    }

    /// The block a drawn row belongs to; a fold's row belongs to the folded block.
    pub fn block_at(&self, row: usize) -> Option<&Block> {
        let line = match self.view.row(row) {
            Row::Line(line) => line,
            Row::Fold(fold) => fold.start,
            Row::Blank => return None,
        };
        self.blocks.iter().find(|block| block.contains(line))
    }

    pub fn block(&self, id: u64) -> Option<&Block> {
        self.blocks.iter().find(|block| block.id == id)
    }

    /// The drawn rows a block covers, first and last, when any are in view.
    pub fn rows_of(&self, block: &Block) -> Option<(usize, usize)> {
        let mut rows = self
            .view
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                Row::Line(line) => block.contains(*line),
                Row::Fold(fold) => block.contains(fold.start),
                Row::Blank => false,
            })
            .map(|(index, _)| index);
        let first = rows.next()?;
        Some((first, rows.next_back().unwrap_or(first)))
    }
}

/// The last line the terminal's own viewport shows.
fn terminal_bottom<T>(term: &Term<T>) -> i64 {
    total(term) - 1 - i64::try_from(term.grid().display_offset()).unwrap_or(0)
}

/// Scrolls so the terminal's own viewport ends at `bottom`.
pub fn scroll_to<T: EventListener>(term: &mut Term<T>, bottom: i64) {
    let offset = (total(term) - 1 - bottom).clamp(0, history(term));
    let current = i64::try_from(term.grid().display_offset()).unwrap_or(0);
    term.scroll_display(Scroll::Delta(i32::try_from(offset - current).unwrap_or(0)));
}

/// Scrolls by drawn rows, back into history when positive.
pub fn scroll_rows<T: EventListener>(term: &mut Term<T>, marks: &PromptMarks, rows: i32) {
    let shown = Shown::of(term, marks);
    let bottom = shown.space.scrolled(terminal_bottom(term), i64::from(rows));
    scroll_to(term, bottom);
}

/// Scrolls so the previous (or next) prompt sits on the top row, opening its fold.
pub fn jump<T: EventListener>(term: &mut Term<T>, marks: &mut PromptMarks, earlier: bool) {
    let shown = Shown::of(term, marks);
    let top = shown.view.first_line().unwrap_or(0);
    let target = if earlier {
        shown.blocks.iter().rev().find(|block| block.prompt < top)
    } else {
        shown.blocks.iter().find(|block| block.prompt > top)
    };
    match target {
        Some(block) => {
            let (id, prompt) = (block.id, block.prompt);
            marks.set_folded(id, false);
            let bottom = Shown::of(term, marks).space.with_top(prompt);
            scroll_to(term, bottom);
        }
        None if !earlier => term.scroll_display(Scroll::Bottom),
        None => {}
    }
}

#[cfg(test)]
mod tests;
