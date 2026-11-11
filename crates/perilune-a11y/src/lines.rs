//! New lines in a terminal without shell integration: what finished since the last look,
//! found by how far the screen scrolled in between.

use std::cmp::Ordering;

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Line;

use crate::text;

/// Without room in the scrollback to tell how far the screen scrolled, this many rows
/// above the cursor with no match among them means more went by than was seen.
const ENOUGH_TO_MATCH: usize = 3;

/// A screen's rows as text at one look, on the main screen with nothing scrolled back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screenful {
    /// Each row's text, trimmed, and whether it wraps into the next.
    pub rows: Vec<(String, bool)>,
    /// The cursor's row.
    pub cursor: usize,
    /// Lines scrolled off the top into the scrollback so far.
    pub history: usize,
}

/// What finished since the last look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub lines: Vec<String>,
    /// Lines that scrolled past between looks and were never on screen at one, at least.
    pub unseen: usize,
}

/// `term`'s screen as text, read as its runs are.
pub fn screenful<L>(term: &Term<L>) -> Screenful {
    let rows = (0..term.screen_lines())
        .map(|line| text::line_text(term, Line(i32::try_from(line).unwrap_or(i32::MAX))))
        .collect();
    Screenful {
        rows,
        cursor: usize::try_from(term.grid().cursor.point.line.0).unwrap_or(0),
        history: term.history_size(),
    }
}

/// The lines that finished between `before` and `now`: the rows from the one the cursor
/// was on down to the one it is on now. `returned` leaves out the row the cursor was on,
/// where Return was pressed, as the user typed it. `limit` is the scrollback's size, short
/// of which its growth says exactly how far the screen scrolled; past it, the largest
/// overlap of the rows above the cursor does.
pub fn finished(before: &Screenful, now: &Screenful, limit: usize, returned: bool) -> Seen {
    if before.rows.len() != now.rows.len() {
        return Seen::default();
    }
    let Some((scrolled, lost)) = scrolled(before, now, limit) else {
        return Seen::default();
    };
    // Where the row the cursor was on is now, and how many after it scrolled past unseen.
    let (first, unseen) = match before.cursor.checked_sub(scrolled) {
        Some(row) => (row, 0),
        None => (0, scrolled - before.cursor - 1),
    };
    let skip = (returned && before.cursor >= scrolled).then_some(first);
    let end = now.cursor.min(now.rows.len());
    let mut lines = Vec::new();
    let mut line = String::new();
    for (index, (row, wraps)) in now.rows.iter().enumerate().take(end).skip(first) {
        if Some(index) == skip {
            continue;
        }
        line.push_str(row);
        if !wraps {
            push_line(&mut lines, &mut line);
        }
    }
    push_line(&mut lines, &mut line);
    Seen {
        lines,
        unseen: if lost { unseen.max(1) } else { unseen },
    }
}

fn push_line(lines: &mut Vec<String>, line: &mut String) {
    let taken = std::mem::take(line);
    if !taken.trim().is_empty() {
        lines.push(taken.trim_end().to_owned());
    }
}

/// How many rows the screen scrolled between looks, and whether that is only a guess
/// with more gone by than seen; nothing when the scrollback was cleared.
fn scrolled(before: &Screenful, now: &Screenful, limit: usize) -> Option<(usize, bool)> {
    let grown = match now.history.cmp(&before.history) {
        Ordering::Less => return None,
        Ordering::Equal => 0,
        Ordering::Greater => now.history - before.history,
    };
    if now.history < limit {
        return Some((grown, false));
    }
    let above = before.cursor;
    let overlaps =
        |shift: usize| (0..above - shift).all(|row| now.rows[row].0 == before.rows[row + shift].0);
    match (grown..above).find(|shift| overlaps(*shift)) {
        Some(shift) => Some((shift, false)),
        None => Some((grown.max(above), above >= ENOUGH_TO_MATCH)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 100;

    fn screen(rows: &[&str], cursor: usize, history: usize) -> Screenful {
        Screenful {
            rows: rows.iter().map(|row| ((*row).to_owned(), false)).collect(),
            cursor,
            history,
        }
    }

    fn lines(seen: &Seen) -> Vec<&str> {
        seen.lines.iter().map(String::as_str).collect()
    }

    #[test]
    fn rows_finished_below_the_old_cursor_are_heard_but_not_the_typed_command() {
        let before = screen(&["$ ls", "", "", "", "", ""], 0, 0);
        let now = screen(&["$ ls", "a.txt", "b.txt", "$ ", "", ""], 3, 0);
        assert_eq!(
            lines(&finished(&before, &now, LIMIT, true)),
            ["a.txt", "b.txt"]
        );
        assert_eq!(
            lines(&finished(&before, &now, LIMIT, false)),
            ["$ ls", "a.txt", "b.txt"],
            "without Return, the row the cursor left finished too"
        );
    }

    #[test]
    fn scrolling_is_measured_by_the_scrollback_while_it_has_room() {
        let before = screen(&["r0", "r1", "r2", "r3", "r4", "r5"], 5, 10);
        let now = screen(&["r2", "r3", "r4", "r5", "r6", ""], 5, 12);
        assert_eq!(lines(&finished(&before, &now, LIMIT, false)), ["r5", "r6"]);
        let same = screen(&["y", "y", "y", "y", "y", ""], 5, 10);
        let scrolled = screen(&["y", "y", "y", "y", "y", ""], 5, 13);
        assert_eq!(
            finished(&same, &scrolled, LIMIT, false).lines.len(),
            3,
            "repeated lines are counted however alike they look"
        );
    }

    #[test]
    fn a_full_scrollback_is_followed_by_the_largest_overlap() {
        let before = screen(&["r0", "r1", "r2", "r3", "r4", "r5"], 5, LIMIT);
        let now = screen(&["r2", "r3", "r4", "r5", "r6", ""], 5, LIMIT);
        assert_eq!(lines(&finished(&before, &now, LIMIT, false)), ["r5", "r6"]);
        let lost = screen(&["x0", "x1", "x2", "x3", "x4", ""], 5, LIMIT);
        let seen = finished(&before, &lost, LIMIT, false);
        assert!(seen.unseen > 0, "no overlap: more went by than was seen");
    }

    #[test]
    fn more_than_a_screen_at_once_is_counted_as_unseen() {
        let before = screen(&["r0", "r1", "r2", "r3", "r4", "r5"], 5, 10);
        let now = screen(&["n0", "n1", "n2", "n3", "n4", ""], 5, 30);
        let seen = finished(&before, &now, LIMIT, false);
        assert_eq!(
            seen.unseen, 14,
            "past the row the cursor was on, seen before"
        );
        assert_eq!(lines(&seen), ["n0", "n1", "n2", "n3", "n4"]);
    }

    #[test]
    fn a_progress_bar_rewriting_its_line_says_nothing_until_it_ends() {
        let start = screen(&["$ fetch", "50%", "", ""], 1, 0);
        let more = screen(&["$ fetch", "60%", "", ""], 1, 0);
        assert!(finished(&start, &more, LIMIT, false).lines.is_empty());
        let done = screen(&["$ fetch", "100%", "$ ", ""], 2, 0);
        assert_eq!(lines(&finished(&more, &done, LIMIT, false)), ["100%"]);
    }

    #[test]
    fn a_wrapped_line_is_heard_whole_and_blank_rows_not_at_all() {
        let before = screen(&["$ ", "", "", "", ""], 0, 0);
        let mut now = screen(&["$ ", "abcde", "fgh", "", "$ "], 4, 0);
        now.rows[1].1 = true;
        assert_eq!(lines(&finished(&before, &now, LIMIT, true)), ["abcdefgh"]);
    }

    #[test]
    fn a_cleared_screen_or_a_cursor_moved_up_has_nothing_new() {
        let before = screen(&["a", "b", "c", "$ "], 3, 0);
        let cleared = screen(&["$ ", "", "", ""], 0, 0);
        assert_eq!(finished(&before, &cleared, LIMIT, true), Seen::default());
        let emptied = screen(&["$ ", "", "", ""], 0, 4);
        assert_eq!(finished(&before, &emptied, LIMIT, false).lines.len(), 0);
    }
}
