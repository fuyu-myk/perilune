//! Points and selections for a block: lines are counted from the top of scrollback, and
//! the terminal wants its own points.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line, Point, Side};
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};

use crate::marks::Block;
use crate::marks::text::history;

/// A point on screen, kept inside the scrollback even if a block's lines are stale.
pub fn point<T>(term: &Term<T>, line: i64, column: usize) -> Point {
    let screen = i64::try_from(term.screen_lines()).unwrap_or(1);
    let line = (line - history(term)).clamp(-history(term), screen - 1);
    Point::new(
        Line(i32::try_from(line).unwrap_or(0)),
        Column(column.min(last_column(term))),
    )
}

pub fn last_column<T>(term: &Term<T>) -> usize {
    term.columns().saturating_sub(1)
}

/// The whole block, prompt to last line of output, as whole lines.
pub fn selection<T>(term: &Term<T>, block: &Block) -> Selection {
    let mut selection = Selection::new(
        SelectionType::Lines,
        point(term, block.prompt, 0),
        Side::Left,
    );
    selection.update(point(term, block.end, last_column(term)), Side::Right);
    selection
}

/// The block the terminal's selection covers exactly, as block selection leaves it.
pub fn selected<'a, T>(term: &Term<T>, blocks: &'a [Block]) -> Option<&'a Block> {
    let range = term.selection.as_ref()?.to_range(term)?;
    let (first, last) = (
        history(term) + i64::from(range.start.line.0),
        history(term) + i64::from(range.end.line.0),
    );
    blocks
        .iter()
        .find(|block| block.prompt == first && block.end == last)
}
