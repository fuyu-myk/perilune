//! Reading the grid by logical line: rows the terminal wrapped, joined. Hidden text reads
//! as blanks, so a trigger never passes it on.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line, Point};
use perilune_term::alacritty_terminal::term::cell::{Flags, LineLength};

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
    start_within(term, line, (MAX_LINE_CHARS - 1) / term.columns().max(1))
}

/// The row the logical line holding `line` starts on, looking back at most `rows` rows.
pub fn start_within<T>(term: &Term<T>, line: Line, rows: usize) -> Line {
    let top = term.grid().topmost_line();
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

/// Where a read stopped, and what it cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Read {
    /// The last row read.
    pub last: Line,
    /// Cells looked at, for budgets.
    pub cost: usize,
}

/// Where the characters of a read go.
trait Sink {
    fn push(&mut self, c: char, point: Point);
    fn chars(&self) -> usize;
}

impl Sink for LineText {
    fn push(&mut self, c: char, point: Point) {
        self.cells.push((self.text.len(), point));
        self.text.push(c);
    }

    fn chars(&self) -> usize {
        self.cells.len()
    }
}

/// Text alone, and how many characters it holds.
struct TextSink<'a>(&'a mut String, usize);

impl Sink for TextSink<'_> {
    fn push(&mut self, c: char, _point: Point) {
        self.0.push(c);
        self.1 += 1;
    }

    fn chars(&self) -> usize {
        self.1
    }
}

/// The logical line from row `start`, up to [`MAX_LINE_CHARS`] characters, without
/// trailing blanks, with the cell each character is drawn in.
pub fn read<T>(term: &Term<T>, start: Line) -> LineText {
    let mut line = LineText::default();
    let read = read_into(term, start, None, &mut line);
    line.last = read.last;
    line.cost = read.cost;
    let kept = line.text.trim_end().len();
    line.text.truncate(kept);
    let chars = line.cells.partition_point(|(byte, _)| *byte < kept);
    line.cells.truncate(chars);
    line
}

/// Reads as [`read`] does, into `text`, which is cleared first, without the cells.
/// `extent`, when known, is a column every character on the cursor's row lies before,
/// and the row is read no further.
pub fn read_text<T>(term: &Term<T>, start: Line, extent: Option<usize>, text: &mut String) -> Read {
    text.clear();
    let read = read_into(term, start, extent, &mut TextSink(text, 0));
    let kept = text.trim_end().len();
    text.truncate(kept);
    read
}

fn read_into<T>(term: &Term<T>, start: Line, extent: Option<usize>, sink: &mut impl Sink) -> Read {
    let grid = term.grid();
    let cursor = grid.cursor.point.line;
    let mut read = Read {
        last: start,
        cost: 0,
    };
    let mut at = start;
    while (grid.topmost_line()..=grid.bottommost_line()).contains(&at) {
        let row = &grid[at];
        let wrapped = wraps(term, at);
        // A row the line ends on is read only up to its last character: the blanks after
        // it would cost as much as text in a wide pane, and are trimmed anyway. Finding
        // that character means looking from the row's end, so the cursor's row is read
        // only as far as it was written, when that is known.
        let bound = extent.filter(|_| !wrapped && at == cursor);
        let end = match bound {
            Some(extent) => extent.min(grid.columns()),
            None if wrapped => grid.columns(),
            None => row.line_length().0,
        };
        // Blanks read past the text are not charged, as finding where it ends never was.
        let mut text_end = 0;
        read.cost += 1;
        for column in 0..end {
            let cell = &row[Column(column)];
            read.cost += 1;
            if cell.c != ' ' || cell.zerowidth().is_some_and(|marks| !marks.is_empty()) {
                text_end = column + 1;
            }
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let point = Point::new(at, Column(column));
            if cell.flags.contains(Flags::HIDDEN) {
                sink.push(' ', point);
                continue;
            }
            sink.push(if cell.c == '\0' { ' ' } else { cell.c }, point);
            for mark in cell.zerowidth().unwrap_or_default().iter().take(MAX_MARKS) {
                read.cost += 1;
                sink.push(*mark, point);
            }
        }
        if bound.is_some() {
            read.cost -= end - text_end;
        }
        read.last = at;
        // Whole rows are read, so the next piece of a longer line starts on a row.
        if sink.chars() >= MAX_LINE_CHARS || !wrapped {
            break;
        }
        at += 1;
    }
    read
}

#[cfg(test)]
pub(crate) mod tests {
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{LineFeeds, Screen, TermSize};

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
        assert_eq!(line.cost, 1 + 2 + MAX_MARKS, "marks count towards the cost");
    }

    #[test]
    fn a_short_line_in_a_wide_pane_costs_only_its_characters() {
        let screen = screen(250, 3, b"ok 12\r\n");
        let line = read(screen.term(), Line(0));
        assert_eq!((line.text.as_str(), line.cost), ("ok 12", 1 + 5));
        let mut text = String::from("left over");
        let read = read_text(screen.term(), Line(0), None, &mut text);
        assert_eq!((text.as_str(), read.cost), ("ok 12", 1 + 5));
    }

    #[test]
    fn the_cursors_row_is_read_only_as_far_as_it_was_written() {
        let screen = screen(250, 3, b"ok 12\r\nnext");
        let mut text = String::new();
        read_text(screen.term(), Line(1), Some(2), &mut text);
        assert_eq!(text, "ne");
        let read = read_text(screen.term(), Line(0), Some(1), &mut text);
        assert_eq!((text.as_str(), read.cost), ("ok 12", 1 + 5), "another row");
    }

    #[test]
    fn blanks_read_past_a_rows_text_cost_nothing() {
        // Moved on without writing, as a program padding a line does.
        let screen = screen(250, 3, b"next\x1b[200C");
        let mut text = String::new();
        let read = read_text(screen.term(), Line(0), Some(205), &mut text);
        assert_eq!((text.as_str(), read.cost), ("next", 1 + 4));
    }

    /// Each line a line feed finishes, read as far as its row was written and in full.
    #[derive(Default)]
    struct BothWays {
        known: usize,
        differ: Vec<(String, String)>,
    }

    impl<L> LineFeeds<L> for BothWays {
        fn before(&mut self, term: &Term<L>, extent: Option<usize>) {
            let start = start_of(term, term.grid().cursor.point.line);
            let (mut bounded, mut full) = (String::new(), String::new());
            read_text(term, start, extent, &mut bounded);
            read_text(term, start, None, &mut full);
            self.known += usize::from(extent.is_some());
            if bounded != full {
                self.differ.push((bounded, full));
            }
        }
    }

    #[test]
    fn a_line_read_as_far_as_it_was_written_reads_the_same() {
        let outputs: [&[u8]; 14] = [
            b"plain\r\nlines\r\nthat\r\nscroll\r\naway\r\n",
            b"\x1b[8mhidden\x1b[0m text\r\nafter\r\n",
            "e\u{301}\u{302} marks\r\n\u{301}\r\n".as_bytes(),
            "wide 中文 text running past the edge\r\n中中中中中中\r\n".as_bytes(),
            b"abcdefgh\rxy\r\nab\rabcdefgh\r\n",
            b"\r[#    ] 10%\r[###  ] 50%\r[#####]100%\r\ndone\r\n",
            b"abcdefgh\r\x1b[3@\r\nabcdefgh\r\x1b[2P\r\nabcdefgh\r\x1b[2X\r\n",
            b"abcdef\r\x1b[4hxy\x1b[4l\r\n",
            b"old text\x1b[Anew\r\n\r\n\x1b[Hx\r\ny\r\n",
            b"\x1b[2;3r\x1b[3Hin a region\r\nmore\r\n\x1b[r",
            b"\x1b[30;40r\x1b[c\x1b[4Hx\r\ny\r\n\x1b[r",
            b"\x1b[?1049halt\r\n\x1b[?1049lmain\r\n",
            b"abcdefgh\x1b[3J\rx\r\n\x1b#8y\r\n",
            b"text\x1b[2Jx\r\n\x1bcy\r\n",
        ];
        let mut known = 0;
        for output in outputs {
            let mut screen = screen(12, 4, &b"############\r\n".repeat(5));
            let mut both = BothWays::default();
            for bytes in [output, b"after\r\n".as_slice()] {
                screen.feed_watching(bytes, |_, _, _| {}, &mut both);
            }
            screen.resize(TermSize::new(7, 4));
            screen.feed_watching(output, |_, _, _| {}, &mut both);
            let output = String::from_utf8_lossy(output);
            assert!(both.differ.is_empty(), "{output:?}: {:?}", both.differ);
            known += both.known;
        }
        assert!(known > 20, "read as far as written only {known} times");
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
