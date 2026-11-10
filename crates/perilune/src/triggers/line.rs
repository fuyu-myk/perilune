//! Reading the grid by logical line: rows the terminal wrapped, joined. Hidden text reads
//! as blanks, so a trigger never passes it on.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line, Point};
use perilune_term::alacritty_terminal::term::cell::Flags;

/// The most of one line a trigger reads; a longer line is read in pieces of whole rows.
pub const MAX_LINE_CHARS: usize = 4096;

/// Combining marks read from one cell. A program can stack any number on a cell, and
/// past a few they only pile on what is already drawn.
const MAX_MARKS: usize = 8;

/// A logical line's text and where each of its characters is drawn.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LineText {
    pub text: String,
    /// The byte each character starts at in `text`, and its cell.
    pub cells: Vec<(usize, Point)>,
    /// The last row read.
    pub last: Line,
    /// Cells looked at, for budgets.
    pub cost: usize,
}

/// The row the logical line holding `line` starts on, looking back no further than one
/// read reaches, so reading from there gets to `line`.
pub fn start_of<T>(term: &Term<T>, line: Line) -> Line {
    let top = term.grid().topmost_line();
    let rows = (MAX_LINE_CHARS - 1) / term.columns().max(1);
    let mut at = line;
    for _ in 0..rows {
        if at <= top || !wraps(term, at - 1) {
            break;
        }
        at -= 1;
    }
    at
}

/// Whether the terminal wrapped row `line` onto the next.
fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    let grid = term.grid();
    let last = Column(grid.columns().saturating_sub(1));
    (grid.topmost_line()..=grid.bottommost_line()).contains(&line)
        && grid[line][last].flags.contains(Flags::WRAPLINE)
}

/// The logical line from row `start`, up to [`MAX_LINE_CHARS`] characters, without
/// trailing blanks.
pub fn read<T>(term: &Term<T>, start: Line) -> LineText {
    let grid = term.grid();
    let mut line = LineText {
        last: start,
        ..LineText::default()
    };
    let mut at = start;
    while (grid.topmost_line()..=grid.bottommost_line()).contains(&at) {
        let row = &grid[at];
        for column in 0..grid.columns() {
            let cell = &row[Column(column)];
            line.cost += 1;
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let point = Point::new(at, Column(column));
            if cell.flags.contains(Flags::HIDDEN) {
                line.push(' ', point);
                continue;
            }
            line.push(if cell.c == '\0' { ' ' } else { cell.c }, point);
            for mark in cell.zerowidth().unwrap_or_default().iter().take(MAX_MARKS) {
                line.cost += 1;
                line.push(*mark, point);
            }
        }
        line.last = at;
        // Whole rows are read, so the next piece of a longer line starts on a row.
        if line.cells.len() >= MAX_LINE_CHARS || !wraps(term, at) {
            break;
        }
        at += 1;
    }
    line.trim_end();
    line
}

impl LineText {
    fn push(&mut self, c: char, point: Point) {
        self.cells.push((self.text.len(), point));
        self.text.push(c);
    }

    fn trim_end(&mut self) {
        let kept = self.text.trim_end().len();
        self.text.truncate(kept);
        let chars = self.cells.partition_point(|(byte, _)| *byte < kept);
        self.cells.truncate(chars);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;
    use crate::pane::PaneListener;

    pub fn screen(columns: usize, lines: usize, bytes: &[u8]) -> Screen<PaneListener> {
        let mut screen = Screen::new(
            TermSize::new(columns, lines),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(bytes, |_, _, _| {});
        screen
    }

    #[test]
    fn wrapped_rows_read_as_one_line_without_trailing_blanks() {
        let screen = screen(6, 4, b"abcdefghij\r\nxy  ");
        let term = screen.term();
        let first = read(term, Line(0));
        assert_eq!(first.text, "abcdefghij");
        assert_eq!(first.last, Line(1));
        assert_eq!(first.cells[7], (7, Point::new(Line(1), Column(1))));
        assert_eq!(start_of(term, Line(1)), Line(0));
        let second = read(term, Line(2));
        assert_eq!((second.text.as_str(), second.cells.len()), ("xy", 2));
    }

    #[test]
    fn hidden_text_reads_as_blanks() {
        let screen = screen(20, 2, b"\x1b[8msecret\x1b[0m ok");
        let line = read(screen.term(), Line(0));
        assert_eq!(line.text, "       ok");
    }

    #[test]
    fn a_cell_gives_only_so_many_combining_marks() {
        let marks = "\u{301}".repeat(1000);
        let screen = screen(4, 2, format!("e{marks}x").as_bytes());
        let line = read(screen.term(), Line(0));
        assert_eq!(line.text.chars().count(), 2 + MAX_MARKS);
        assert_eq!(line.cost, 4 + MAX_MARKS, "marks count towards the cost");
    }

    #[test]
    fn a_wide_character_is_drawn_from_its_first_cell() {
        let screen = screen(10, 2, "中a".as_bytes());
        let line = read(screen.term(), Line(0));
        assert_eq!(line.text, "中a");
        assert_eq!(
            line.cells,
            [
                (0, Point::new(Line(0), Column(0))),
                (3, Point::new(Line(0), Column(2)))
            ]
        );
    }

    #[test]
    fn a_very_long_line_is_read_in_pieces_of_whole_rows() {
        let long = "x".repeat(3 * MAX_LINE_CHARS);
        let screen = screen(100, 3, long.as_bytes());
        let term = screen.term();
        let top = term.grid().topmost_line();
        let first = read(term, top);
        assert_eq!(
            first.text.len(),
            4100,
            "up to the end of the row the limit falls in"
        );
        let next = read(term, first.last + 1);
        assert_eq!(next.text.len(), 4100);
        assert!(start_of(term, Line(2)) > top, "the look back is bounded");
    }
}
