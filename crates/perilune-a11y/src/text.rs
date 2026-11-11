//! A terminal's drawn rows as text runs, the nodes screen readers read text from: one
//! run per row, linked runs for a row longer than one holds, and each character placed
//! on screen. Blank rows are left out, and a soft-wrapped row runs on into the next.

use accesskit::{Node, NodeId, Rect, Role, TextPosition, TextSelection};
use perilune_safety::text::classify;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line};
use perilune_term::alacritty_terminal::term::cell::{Cell, Flags};
use perilune_term::placeholder::PLACEHOLDER;

use crate::ids;

/// The most characters one run holds, as word starts count them in bytes.
pub const RUN_CHARACTERS: usize = 255;
/// The most bytes one character takes with its combining marks, as lengths are bytes.
const CHARACTER_BYTES: usize = 255;

/// What one drawn row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawn {
    Line(Line),
    /// A folded block's summary, for this many lines.
    Fold(i64),
    Blank,
}

/// The grid's top left corner and one cell's size, in points from the window's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub x: f64,
    pub y: f64,
    pub cell_width: f64,
    pub cell_height: f64,
}

/// The caret's drawn row and grid column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caret {
    pub row: usize,
    pub column: usize,
}

/// A pane's runs in reading order, where the caret falls among them, and the text
/// selected, from its start to past its end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Runs {
    pub nodes: Vec<(NodeId, Node)>,
    pub caret: Option<TextPosition>,
    pub selection: Option<(TextPosition, TextPosition)>,
}

impl Runs {
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.iter().map(|(id, _)| *id)
    }
}

/// The runs of `rows` in pane `pane`, with the caret's row padded out to it, and the
/// selection from its first cell to the cell after its last, when both are shown.
pub fn runs<L>(
    term: &Term<L>,
    rows: &[Drawn],
    pane: u64,
    grid: Grid,
    caret: Option<Caret>,
    selection: Option<(Caret, Caret)>,
) -> Runs {
    let mut start = None;
    let mut end = None;
    let mut out = Runs::default();
    let mut row = Row::default();
    // The last character's class, while a row runs on into the next.
    let mut before = None;
    for (index, drawn) in rows.iter().enumerate() {
        let Ok(id) = u16::try_from(index) else {
            break;
        };
        row.clear();
        let runs_on = match *drawn {
            Drawn::Blank => false,
            Drawn::Fold(lines) => {
                row.write_summary(lines, term.columns());
                false
            }
            Drawn::Line(line) => {
                read_line(term, line, &mut row)
                    && rows.get(index + 1) == Some(&Drawn::Line(Line(line.0 + 1)))
            }
        };
        let caret = caret.filter(|caret| caret.row == index);
        if !runs_on {
            row.trim();
        }
        // A blank row is left out, unless the row above runs on into it and needs it
        // to end its line.
        if row.filled == 0 && caret.is_none() && before.is_none() {
            continue;
        }
        if let Some(caret) = caret {
            row.pad_to(caret.column);
        }
        if !runs_on {
            row.end_line();
        }
        before = row.emit(pane, id, grid, before, &mut out);
        let count = row.lengths.len();
        let at = |point: Caret| position_in(pane, id, count, row.index_at(point.column));
        if let Some(caret) = caret {
            out.caret = at(caret);
        }
        if let Some((first, last)) = selection {
            if first.row == index {
                start = at(first);
            }
            if last.row == index {
                end = at(last);
            }
        }
        if !runs_on {
            before = None;
        }
    }
    out.selection = start.zip(end);
    out
}

/// Where character `index` of a row with `count` characters is, among its runs.
fn position_in(pane: u64, row: u16, count: usize, index: usize) -> Option<TextPosition> {
    let chunks = count.div_ceil(RUN_CHARACTERS);
    let chunk = (index / RUN_CHARACTERS).min(chunks.checked_sub(1)?);
    Some(TextPosition {
        node: ids::run(pane, row, u16::try_from(chunk).ok()?),
        character_index: index - chunk * RUN_CHARACTERS,
    })
}

/// A pane's terminal node, reading its runs, with the text selected as its selection, or
/// else the caret as a collapsed one. On macOS a terminal's value is its whole text,
/// which VoiceOver reads out every time the pane is focused; a read-only multiline text
/// area is the same text area there but valueless, so focus says the pane's name and
/// its text is read through its lines instead.
pub fn terminal(label: &str, bounds: Rect, runs: &Runs) -> Node {
    let mut node = Node::new(Role::MultilineTextInput);
    node.set_read_only();
    node.set_label(label);
    node.set_bounds(bounds);
    node.set_children(runs.ids().collect::<Vec<_>>());
    let selected = runs.selection.or(runs.caret.map(|caret| (caret, caret)));
    if let Some((anchor, focus)) = selected {
        node.set_text_selection(TextSelection { anchor, focus });
    }
    node
}

/// Line `line`'s text as its run reads it, without its line end, and whether it wraps
/// into the next line. A wrapping line keeps its trailing blanks, which part its words.
pub(crate) fn line_text<L>(term: &Term<L>, line: Line) -> (String, bool) {
    let mut row = Row::default();
    let wraps = read_line(term, line, &mut row);
    if !wraps {
        row.trim();
    }
    (row.text, wraps)
}

/// Reads line `line` into `row`, returning whether it wraps into the next line.
fn read_line<L>(term: &Term<L>, line: Line, row: &mut Row) -> bool {
    let cells = &term.grid()[line];
    let columns = term.columns();
    for column in 0..columns {
        let cell = &cells[Column(column)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };
        let start = row.text.len();
        write_cell(cell, &mut row.text);
        row.push(start, column, width);
    }
    columns > 0 && cells[Column(columns - 1)].flags.contains(Flags::WRAPLINE)
}

/// A cell's character and combining marks, or a space where nothing is to be read:
/// hidden text, empty cells, image placeholders and invisible characters.
fn write_cell(cell: &Cell, text: &mut String) {
    let unread = cell.flags.contains(Flags::HIDDEN)
        || cell.c == '\0'
        || cell.c == PLACEHOLDER
        || classify(cell.c).is_some();
    if unread {
        text.push(' ');
        return;
    }
    let start = text.len();
    text.push(cell.c);
    let marks = cell.zerowidth().unwrap_or_default();
    for mark in marks.iter().filter(|mark| classify(**mark).is_none()) {
        if text.len() - start + mark.len_utf8() > CHARACTER_BYTES {
            break;
        }
        text.push(*mark);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punctuation,
}

impl Class {
    fn of(c: char) -> Self {
        if c.is_whitespace() {
            Self::Space
        } else if c.is_alphanumeric() || c == '_' {
            Self::Word
        } else {
            Self::Punctuation
        }
    }

    /// Words start a line, follow spaces, and break where punctuation follows a word.
    fn starts_word(before: Option<Self>, this: Self) -> bool {
        matches!(
            (before, this),
            (None, _)
                | (Some(Self::Space), Self::Word | Self::Punctuation)
                | (Some(Self::Word), Self::Punctuation)
        )
    }
}

/// One drawn row's characters, before they are cut into runs.
#[derive(Debug, Default)]
struct Row {
    text: String,
    /// Each character's length in bytes, first column, and width in cells.
    lengths: Vec<u8>,
    columns: Vec<usize>,
    widths: Vec<usize>,
    /// Characters, and their bytes, up to the last one that is not blank.
    filled: usize,
    filled_bytes: usize,
}

impl Row {
    fn clear(&mut self) {
        self.text.clear();
        self.lengths.clear();
        self.columns.clear();
        self.widths.clear();
        self.filled = 0;
        self.filled_bytes = 0;
    }

    /// Records the character written to `text` from byte `start`.
    fn push(&mut self, start: usize, column: usize, width: usize) {
        // A character is at most CHARACTER_BYTES long, so its length always fits.
        self.lengths
            .push(u8::try_from(self.text.len() - start).unwrap_or(u8::MAX));
        self.columns.push(column);
        self.widths.push(width);
        if self.text[start..].chars().any(|c| c != ' ' && c != '\n') {
            self.filled = self.lengths.len();
            self.filled_bytes = self.text.len();
        }
    }

    fn push_char(&mut self, c: char, column: usize, width: usize) {
        let start = self.text.len();
        self.text.push(c);
        self.push(start, column, width);
    }

    /// The column after the last character.
    fn next_column(&self) -> usize {
        match (self.columns.last(), self.widths.last()) {
            (Some(column), Some(width)) => column + width,
            _ => 0,
        }
    }

    /// The same words grid.rs draws on a fold's row, one cell each.
    fn write_summary(&mut self, lines: i64, columns: usize) {
        let noun = if lines == 1 { "line" } else { "lines" };
        let summary = format!("… {lines} {noun}");
        for (column, c) in summary.chars().take(columns).enumerate() {
            self.push_char(c, column, 1);
        }
    }

    fn trim(&mut self) {
        self.text.truncate(self.filled_bytes);
        self.lengths.truncate(self.filled);
        self.columns.truncate(self.filled);
        self.widths.truncate(self.filled);
    }

    fn pad_to(&mut self, column: usize) {
        while self.next_column() < column {
            let next = self.next_column();
            self.push_char(' ', next, 1);
        }
    }

    /// A hard line end, read as one character taking no room.
    fn end_line(&mut self) {
        let next = self.next_column();
        self.push_char('\n', next, 0);
    }

    /// The character at grid column `column`: either half of a wide character is on it,
    /// and past the last one is the line's end.
    fn index_at(&self, column: usize) -> usize {
        self.columns
            .iter()
            .zip(&self.widths)
            .take_while(|(start, width)| **width > 0 && *start + *width <= column)
            .count()
    }

    /// Adds the row's runs to `out`, word starts following on from `before`, and returns
    /// the last character's class.
    fn emit(
        &self,
        pane: u64,
        row: u16,
        grid: Grid,
        mut before: Option<Class>,
        out: &mut Runs,
    ) -> Option<Class> {
        let count = self.lengths.len();
        if count == 0 {
            return before;
        }
        let chunks = count.div_ceil(RUN_CHARACTERS);
        let id = |chunk: usize| u16::try_from(chunk).map(|chunk| ids::run(pane, row, chunk));
        let mut byte = 0;
        for chunk in 0..chunks {
            let Ok(this) = id(chunk) else {
                break;
            };
            let start = chunk * RUN_CHARACTERS;
            let end = (start + RUN_CHARACTERS).min(count);
            let from = byte;
            let mut word_starts = Vec::new();
            for (index, length) in self.lengths[start..end].iter().enumerate() {
                let class = self.text[byte..]
                    .chars()
                    .next()
                    .map_or(Class::Space, Class::of);
                if Class::starts_word(before, class) {
                    // A run holds at most RUN_CHARACTERS, so its indices fit.
                    word_starts.push(u8::try_from(index).unwrap_or(u8::MAX));
                }
                before = Some(class);
                byte += usize::from(*length);
            }
            let left = self.columns[start];
            let right = self.columns[end - 1] + self.widths[end - 1];
            let x = |column: usize| (column - left) as f64 * grid.cell_width;
            let mut node = Node::new(Role::TextRun);
            node.set_value(&self.text[from..byte]);
            node.set_character_lengths(&self.lengths[start..end]);
            node.set_character_positions(
                self.columns[start..end]
                    .iter()
                    .map(|column| x(*column) as f32)
                    .collect::<Vec<_>>(),
            );
            node.set_character_widths(
                self.widths[start..end]
                    .iter()
                    .map(|width| (*width as f64 * grid.cell_width) as f32)
                    .collect::<Vec<_>>(),
            );
            node.set_word_starts(word_starts);
            let x0 = grid.x + left as f64 * grid.cell_width;
            let y0 = grid.y + f64::from(row) * grid.cell_height;
            node.set_bounds(Rect {
                x0,
                y0,
                x1: x0 + x(right),
                y1: y0 + grid.cell_height,
            });
            if chunk > 0
                && let Ok(previous) = id(chunk - 1)
            {
                node.set_previous_on_line(previous);
            }
            if chunk + 1 < chunks
                && let Ok(next) = id(chunk + 1)
            {
                node.set_next_on_line(next);
            }
            out.nodes.push((this, node));
        }
        before
    }
}

#[cfg(test)]
mod tests;
