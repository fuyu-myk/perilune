//! A selection reaching into a fold opens it, as a search landing in one does.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::index::Line;

use crate::marks::PromptMarks;
use crate::marks::text::{cursor_point, history};

/// Opens any fold the terminal's selection reaches into.
pub fn open_selected<T>(term: &Term<T>, marks: &mut PromptMarks) {
    if let Some(range) = term
        .selection
        .as_ref()
        .and_then(|selection| selection.to_range(term))
    {
        open_lines(term, marks, range.start.line, range.end.line);
    }
}

/// Opens any fold holding a line from `first` to `last`, as when search lands there.
pub fn open_lines<T>(term: &Term<T>, marks: &mut PromptMarks, first: Line, last: Line) {
    let history = history(term);
    marks.unfold_lines(
        history + i64::from(first.0),
        history + i64::from(last.0),
        cursor_point(term).0,
    );
}
