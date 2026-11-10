//! What a block's toolbar offers besides its command: its output, and the keys that
//! type its command again.

use perilune_safety::paste::bracketed_payload;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Column;

use super::text::{last_column, point};
use crate::marks::text::{cursor_point, row};
use crate::marks::{Block, BlockState};

/// The block's output, without the blank lines after it.
pub fn output<T>(term: &Term<T>, block: &Block) -> Option<String> {
    let (first, last) = block.output_lines()?;
    let text = term.bounds_to_string(point(term, first, 0), point(term, last, last_column(term)));
    let text = text.trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Whether the shell waits at its newest prompt with nothing typed: the cursor is still
/// where typing would begin, with nothing under or just after it (a right prompt sits
/// further off).
pub fn waiting<T>(term: &Term<T>, blocks: &[Block]) -> bool {
    let cursor = cursor_point(term);
    let empty = row(term, cursor.0).is_some_and(|row| {
        (cursor.1..(cursor.1 + 2).min(term.columns())).all(|column| {
            let c = row[Column(column)].c;
            c == ' ' || c == '\0'
        })
    });
    empty
        && blocks
            .last()
            .is_some_and(|block| block.state == BlockState::Prompt && block.input == Some(cursor))
}

/// The keys that type `command` at a prompt and run it: bracketed, when the shell asked,
/// so a line editor takes several lines as one command.
pub fn typed(command: &str, bracketed: bool) -> Vec<u8> {
    let body = if bracketed {
        format!("\x1b[200~{}\x1b[201~", bracketed_payload(command))
    } else {
        command.replace("\r\n", "\r").replace('\n', "\r")
    };
    format!("{body}\r").into_bytes()
}
