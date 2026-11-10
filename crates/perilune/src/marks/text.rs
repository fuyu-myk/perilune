//! Reading the main grid by logical line: rows the terminal wrapped joined back up, which
//! a reflow leaves the same. Lines are counted from the top of scrollback.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::{Dimensions, Row};
use perilune_term::alacritty_terminal::index::{Column, Line};
use perilune_term::alacritty_terminal::term::cell::{Cell, Flags};

pub fn total<T>(term: &Term<T>) -> i64 {
    i64::try_from(term.total_lines()).unwrap_or(i64::MAX)
}

pub fn cursor_point<T>(term: &Term<T>) -> (i64, usize) {
    let point = term.grid().cursor.point;
    (history(term) + i64::from(point.line.0), point.column.0)
}

pub fn history<T>(term: &Term<T>) -> i64 {
    i64::try_from(term.history_size()).unwrap_or(i64::MAX)
}

/// The main grid's row at `line`, when the scrollback holds it.
pub fn row<T>(term: &Term<T>, line: i64) -> Option<&Row<Cell>> {
    if !(0..total(term)).contains(&line) {
        return None;
    }
    let line = i32::try_from(line - history(term)).ok()?;
    Some(&term.grid()[Line(line)])
}

fn wrapped<T>(term: &Term<T>, line: i64) -> bool {
    let last = Column(term.columns().saturating_sub(1));
    row(term, line).is_some_and(|row| row[last].flags.contains(Flags::WRAPLINE))
}

/// Whether a logical line starts on this row.
pub fn starts_line<T>(term: &Term<T>, line: i64) -> bool {
    row(term, line).is_some() && (line == 0 || !wrapped(term, line - 1))
}

/// The characters of a row, without wide character spacers.
fn chars(row: &Row<Cell>, columns: usize) -> impl Iterator<Item = (usize, char)> + '_ {
    (0..columns).filter_map(move |column| {
        let cell = &row[Column(column)];
        let spacer = cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
        (!spacer).then_some((column, cell.c))
    })
}

/// The logical line starting at `line`, up to `limit` characters, without trailing blanks.
pub fn logical_text<T>(term: &Term<T>, line: i64, limit: usize) -> Option<String> {
    let mut text = String::new();
    let mut at = line;
    let mut taken = 0;
    loop {
        let row = row(term, at)?;
        for (_, c) in chars(row, term.columns()) {
            if taken == limit {
                return Some(text.trim_end().to_owned());
            }
            text.push(c);
            taken += 1;
        }
        if !wrapped(term, at) {
            return Some(text.trim_end().to_owned());
        }
        at += 1;
    }
}

/// Whether the logical line starting at `line`, cut to `limit` characters and without
/// trailing blanks, is `expected`; most lines differ in their first character, so this
/// reads no further.
pub fn logical_equals<T>(term: &Term<T>, line: i64, expected: &str, limit: usize) -> bool {
    let mut wanted = expected.chars();
    let mut at = line;
    let mut taken = 0;
    loop {
        let Some(row) = row(term, at) else {
            return false;
        };
        for (_, c) in chars(row, term.columns()) {
            if taken == limit {
                return wanted.next().is_none();
            }
            taken += 1;
            match wanted.next() {
                Some(want) if want == c => {}
                Some(_) => return false,
                None if c.is_whitespace() => {}
                None => return false,
            }
        }
        if !wrapped(term, at) {
            return wanted.next().is_none();
        }
        at += 1;
    }
}

/// The row the logical line `count` lines after the one starting at `line` starts on.
pub fn advance<T>(term: &Term<T>, line: i64, count: usize) -> Option<i64> {
    let mut at = line;
    for _ in 0..count {
        while wrapped(term, at) {
            at += 1;
        }
        at += 1;
        row(term, at)?;
    }
    Some(at)
}

/// The row the logical line holding `line` starts on.
pub fn line_start<T>(term: &Term<T>, line: i64) -> i64 {
    let mut at = line;
    while at > 0 && wrapped(term, at - 1) {
        at -= 1;
    }
    at
}

/// How many logical lines start in `from + 1..=to`.
pub fn starts_between<T>(term: &Term<T>, from: i64, to: i64) -> usize {
    (from + 1..=to)
        .filter(|line| starts_line(term, *line))
        .count()
}

/// Characters from the start of the logical line holding `point` up to it.
pub fn chars_before<T>(term: &Term<T>, point: (i64, usize)) -> usize {
    let (line, column) = point;
    (line_start(term, line)..=line)
        .filter_map(|at| row(term, at).map(|row| (at, row)))
        .map(|(at, row)| {
            chars(row, term.columns())
                .filter(|(cell, _)| at < line || *cell < column)
                .count()
        })
        .sum()
}

/// The point `count` characters into the logical line starting at `line`.
pub fn point_after<T>(term: &Term<T>, line: i64, count: usize) -> Option<(i64, usize)> {
    let mut at = line;
    let mut left = count;
    loop {
        let row = row(term, at)?;
        for (column, _) in chars(row, term.columns()) {
            if left == 0 {
                return Some((at, column));
            }
            left -= 1;
        }
        if !wrapped(term, at) {
            return Some((at, term.columns().saturating_sub(1)));
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use crate::pane::PaneListener;
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;

    fn screen(bytes: &[u8]) -> Screen<PaneListener> {
        let mut screen = Screen::new(
            TermSize::new(6, 6),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(bytes, |_, _, _| {});
        screen
    }

    #[test]
    fn wrapped_rows_read_as_one_line() {
        let screen = screen(b"abcdefghij\r\nxy");
        let term = screen.term();
        assert_eq!(logical_text(term, 0, 100).as_deref(), Some("abcdefghij"));
        assert_eq!(logical_text(term, 0, 4).as_deref(), Some("abcd"));
        assert!(starts_line(term, 0) && !starts_line(term, 1) && starts_line(term, 2));
        assert_eq!(advance(term, 0, 1), Some(2));
        assert_eq!(line_start(term, 1), 0);
        assert_eq!(starts_between(term, 0, 2), 1);
        assert_eq!(logical_text(term, 99, 10), None);
        assert!(logical_equals(term, 0, "abcdefghij", 100));
        assert!(logical_equals(term, 0, "abcd", 4));
        assert!(!logical_equals(term, 0, "abcdefghi", 100));
        assert!(!logical_equals(term, 0, "abcdefghijk", 100));
        assert!(logical_equals(term, 2, "xy", 100));
        assert!(!logical_equals(term, 99, "", 100));
    }

    #[test]
    fn points_count_characters_across_wrapped_rows() {
        let screen = screen(b"abcdefghij");
        let term = screen.term();
        assert_eq!(chars_before(term, (1, 2)), 8);
        assert_eq!(point_after(term, 0, 8), Some((1, 2)));
        assert_eq!(point_after(term, 0, 0), Some((0, 0)));
    }
}
