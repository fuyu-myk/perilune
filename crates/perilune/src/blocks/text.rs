//! Selections for a block: lines are counted from the top of scrollback, and the
//! terminal counts its own.

use perilune_term::alacritty_terminal::Term;

use crate::marks::Block;
use crate::marks::text::history;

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
