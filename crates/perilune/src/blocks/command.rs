//! What a block's toolbar offers: its command as the screen shows it, its output, and
//! the keys that type its command again.

use perilune_safety::paste::bracketed_payload;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Column;
use perilune_term::alacritty_terminal::term::cell::Flags;

use super::text::{last_column, point};
use crate::marks::text::{cursor_point, row};
use crate::marks::{Block, BlockState};

/// The longest continuation prompt a line of a longer command may start with.
const CONTINUATION_PROMPT_CHARS: usize = 16;

/// The command the shell reported, only when the screen shows it where typing began.
/// Any output can claim a command was run, so one the screen does not show is never
/// copied or typed.
pub fn shown_command<T>(term: &Term<T>, block: &Block) -> Option<String> {
    let command = block.command.as_deref()?;
    let (line, column) = block.input?;
    let (_, last) = block.head();
    let last = last.max(line);
    let visible = term.bounds_to_string(
        point(term, line, column),
        point(term, last, last_column(term)),
    );
    (shows(command, &visible) && !concealed(term, (line, column), last)).then(|| command.to_owned())
}

/// Whether text from `from` to the end of line `last` has characters drawn invisibly:
/// concealed, or in the colour of their background.
fn concealed<T>(term: &Term<T>, from: (i64, usize), last: i64) -> bool {
    (from.0..=last).any(|line| {
        let first = if line == from.0 { from.1 } else { 0 };
        row(term, line).is_none_or(|row| {
            (first..term.columns()).any(|column| {
                let cell = &row[Column(column)];
                let blank = cell.c == ' ' || cell.c == '\0';
                !blank && (cell.flags.contains(Flags::HIDDEN) || cell.fg == cell.bg)
            })
        })
    })
}

/// Whether `visible`, the text from where typing began, shows `command`: its first line
/// exactly, and each later line exactly or after a short continuation prompt ending in
/// `>`, such as zsh's `for> `.
pub fn shows(command: &str, visible: &str) -> bool {
    let hidden = command
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t');
    let mut lines = command.lines();
    let mut shown = visible.lines();
    let (Some(first), Some(first_shown)) = (lines.next(), shown.next()) else {
        return false;
    };
    !hidden
        && first_shown.trim_end() == first.trim_end()
        && lines.all(|line| {
            shown
                .next()
                .is_some_and(|shown| continues(shown.trim_end(), line.trim_end()))
        })
}

fn continues(shown: &str, line: &str) -> bool {
    shown.strip_suffix(line).is_some_and(|prompt| {
        prompt.is_empty()
            || (prompt.trim_end().ends_with('>')
                && prompt.chars().count() <= CONTINUATION_PROMPT_CHARS)
    })
}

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
