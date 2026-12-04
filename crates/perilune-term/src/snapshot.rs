//! Re-serializes a terminal's state as escape sequences so a freshly attached
//! client can reproduce it exactly.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Charsets, Cursor, Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Color, CursorShape, CursorStyle, NamedColor, StandardCharset,
};
use unicode_width::UnicodeWidthChar;

/// Mode 2027, which cells are written with only while they need it: each joined cluster
/// reads back the same with it, and each cell written without it reads back the same
/// without.
const CLUSTERS_ON: &str = "\x1b[?2027h";
const CLUSTERS_OFF: &str = "\x1b[?2027l";

/// Mode 69, off while the screen is written so rows run to the edge. Turning it off leaves
/// margins that span the line.
const MARGINS_ON: &str = "\x1b[?69h";
const MARGINS_OFF: &str = "\x1b[?69l";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SnapshotOptions {
    pub scrollback: bool,
}

/// The rows a program limited scrolling to, 1-based and inclusive, as `CSI top ; bottom r`
/// writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollRegion {
    pub top: usize,
    pub bottom: usize,
}

/// Escape sequences that recreate `term` on a blank terminal of the same size.
///
/// While an alternate screen is active the primary screen is serialized first, read
/// without switching to it.
pub fn snapshot<L: EventListener>(
    term: &Term<L>,
    options: SnapshotOptions,
    region: Option<ScrollRegion>,
) -> Vec<u8> {
    let mut out = format!("\x1b[0m{MARGINS_OFF}\x1b[H\x1b[J");
    out.push_str(CLUSTERS_OFF);
    if term.mode().contains(TermMode::ALT_SCREEN) {
        let primary = term.inactive_grid();
        flowing_lines(&mut out, primary, options.scrollback);
        keep_saved_cursor(&mut out, primary);
        // Mode 1047 takes the cursor along and saves none, so each screen keeps its own.
        keep_cursor(&mut out, primary, &primary.cursor, false, "\x1b[?1047h");
        out.push_str(&positioned_screen(term.grid()));
        out.push_str(&state_tail(term, region));
    } else {
        flowing_lines(&mut out, term.grid(), options.scrollback);
        out.push_str(&state_tail(term, region));
    }
    out.into_bytes()
}

/// Lines written top to bottom with natural wrapping, so history scrolls into scrollback.
fn flowing_lines(out: &mut String, grid: &Grid<Cell>, scrollback: bool) {
    let first = if scrollback { grid.topmost_line().0 } else { 0 };
    let last = grid.bottommost_line().0;
    let mut pen = Pen::default();
    for line in first..=last {
        let wraps = row_wraps(grid, Line(line));
        write_row(out, grid, Line(line), &mut pen, !wraps);
        if !wraps && line != last {
            finish(out, &mut pen);
            out.push_str("\r\n");
        }
    }
    finish(out, &mut pen);
}

/// Ends a run of styled cells, closing any open hyperlink so it cannot spill onto
/// whatever is written next.
fn finish(out: &mut String, pen: &mut Pen) {
    if pen.link.is_some() {
        out.push_str("\x1b]8;;\x1b\\");
    }
    out.push_str("\x1b[0m");
    *pen = Pen::default();
}

fn positioned_screen(grid: &Grid<Cell>) -> String {
    let mut out = String::new();
    for line in 0..grid.screen_lines() as i32 {
        out.push_str(&format!("\x1b[0m\x1b[{};1H\x1b[2K", line + 1));
        let mut pen = Pen::default();
        write_row(&mut out, grid, Line(line), &mut pen, true);
        finish(&mut out, &mut pen);
    }
    out
}

/// The visible screen drawn row by row on a terminal of `columns` by `rows`: cut off where
/// that terminal is smaller, blank beyond the screen where it is larger. The cursor shows
/// only where the program shows it and it falls inside.
pub fn viewport<L>(term: &Term<L>, columns: usize, rows: usize) -> Vec<u8> {
    let grid = term.grid();
    let mut out = format!("\x1b[?25l\x1b[0m{MARGINS_OFF}");
    out.push_str(CLUSTERS_OFF);
    for line in 0..rows {
        out.push_str(&format!("\x1b[{};1H\x1b[2K", line + 1));
        if line < grid.screen_lines() {
            let mut pen = Pen::default();
            write_clipped_row(&mut out, grid, Line(line as i32), &mut pen, columns);
            finish(&mut out, &mut pen);
        }
    }
    // The viewer follows the program's own mode 2027 once the cells are written.
    if term.mode().contains(TermMode::GRAPHEME_CLUSTERS) {
        out.push_str(CLUSTERS_ON);
    }
    // And its margins, which send the cursor home, so before it is placed.
    restore_margins(&mut out, term);
    let point = grid.cursor.point;
    let inside =
        usize::try_from(point.line.0).is_ok_and(|line| line < rows) && point.column.0 < columns;
    if inside && term.mode().contains(TermMode::SHOW_CURSOR) {
        place(&mut out, point.line.0, point.column.0, Origin::default());
        out.push_str("\x1b[?25h");
    }
    out.into_bytes()
}

/// A row's cells up to `columns`, leaving out a wide character that would cross the edge.
fn write_clipped_row(
    out: &mut String,
    grid: &Grid<Cell>,
    line: Line,
    pen: &mut Pen,
    columns: usize,
) {
    let row = &grid[line];
    let end = (0..grid.columns())
        .rev()
        .find(|&col| !is_blank(&row[Column(col)]))
        .map_or(0, |col| col + 1)
        .min(columns);
    for col in 0..end {
        let cell = &row[Column(col)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        if cell.flags.contains(Flags::WIDE_CHAR) && col + 1 >= columns {
            break;
        }
        write_cell(out, cell, pen);
    }
}

fn row_wraps(grid: &Grid<Cell>, line: Line) -> bool {
    let last = Column(grid.columns() - 1);
    grid[line][last].flags.contains(Flags::WRAPLINE)
}

fn write_row(out: &mut String, grid: &Grid<Cell>, line: Line, pen: &mut Pen, trim: bool) {
    let row = &grid[line];
    let columns = grid.columns();
    let end = if trim {
        (0..columns)
            .rev()
            .find(|&col| !is_blank(&row[Column(col)]))
            .map_or(0, |col| col + 1)
    } else {
        columns
    };
    for col in 0..end {
        let cell = &row[Column(col)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        // At the last column of a row that wraps, a tab would cancel the wrap the next
        // line relies on; a row written trimmed ends there anyway.
        if cell.c == '\t' && (col + 1 < columns || trim) {
            write_tab(out, cell, pen, col);
            continue;
        }
        write_cell(out, cell, pen);
    }
}

/// A tab leaves `\t` in the cell it starts from, which copying turns back into a tab. The
/// cell is drawn as the space it shows, then a tab is written over it and the cursor put
/// on the next column, so the row lines up wherever the tab stops are.
fn write_tab(out: &mut String, cell: &Cell, pen: &mut Pen, col: usize) {
    write_cell(out, cell, pen);
    out.push_str(&format!("\x1b[{}G\t\x1b[{}G", col + 1, col + 2));
}

fn write_cell(out: &mut String, cell: &Cell, pen: &mut Pen) {
    let wanted = Pen::of(cell);
    if wanted != *pen {
        wanted.write_transition(out, pen);
        *pen = wanted;
    }
    let clustered = is_clustered(cell);
    if clustered {
        out.push_str(CLUSTERS_ON);
    }
    out.push(if cell.c == '\0' || cell.c.is_control() {
        ' '
    } else {
        cell.c
    });
    if let Some(extra) = cell.zerowidth() {
        out.extend(extra.iter());
    }
    if clustered {
        out.push_str(CLUSTERS_OFF);
    }
}

/// Whether mode 2027 joined this cell's cluster in a way writing it without the mode would
/// not: it holds a character that takes up space, or is wider than its first character.
fn is_clustered(cell: &Cell) -> bool {
    let Some(extra) = cell.zerowidth() else {
        return false;
    };
    let width = if cell.flags.contains(Flags::WIDE_CHAR) {
        2
    } else {
        1
    };
    extra
        .iter()
        .any(|c| c.width().is_some_and(|width| width > 0))
        || cell.c.width().is_some_and(|first| first != width)
}

fn is_blank(cell: &Cell) -> bool {
    cell.c == ' '
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell
            .flags
            .intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::OVERLINE)
        && cell.hyperlink().is_none()
        && cell.zerowidth().is_none()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pen {
    sgr: String,
    link: Option<(String, String)>,
}

impl Pen {
    fn of(cell: &Cell) -> Self {
        Self {
            sgr: sgr_params(cell),
            link: cell
                .hyperlink()
                .map(|link| (link.id().to_owned(), link.uri().to_owned())),
        }
    }

    fn write_transition(&self, out: &mut String, from: &Pen) {
        if self.sgr != from.sgr {
            out.push_str(&format!("\x1b[0{}m", self.sgr));
        }
        if self.link != from.link {
            match &self.link {
                Some((id, uri)) => {
                    out.push_str(&format!("\x1b]8;id={id};{uri}\x1b\\"));
                }
                None => out.push_str("\x1b]8;;\x1b\\"),
            }
        }
    }
}

pub(crate) fn sgr_params(cell: &Cell) -> String {
    let mut params = String::new();
    let flags = cell.flags;
    for (flag, code) in [
        (Flags::BOLD, ";1"),
        (Flags::DIM, ";2"),
        (Flags::ITALIC, ";3"),
        (Flags::UNDERLINE, ";4"),
        (Flags::DOUBLE_UNDERLINE, ";4:2"),
        (Flags::UNDERCURL, ";4:3"),
        (Flags::DOTTED_UNDERLINE, ";4:4"),
        (Flags::DASHED_UNDERLINE, ";4:5"),
        (Flags::INVERSE, ";7"),
        (Flags::HIDDEN, ";8"),
        (Flags::STRIKEOUT, ";9"),
        (Flags::OVERLINE, ";53"),
    ] {
        if flags.contains(flag) {
            params.push_str(code);
        }
    }
    color_param(&mut params, cell.fg, 30, 90, "38");
    color_param(&mut params, cell.bg, 40, 100, "48");
    if let Some(color) = cell.underline_color() {
        match color {
            Color::Spec(rgb) => {
                params.push_str(&format!(";58:2::{}:{}:{}", rgb.r, rgb.g, rgb.b));
            }
            Color::Indexed(index) => {
                params.push_str(&format!(";58:5:{index}"));
            }
            Color::Named(named) => {
                if let Some(index) = palette_index(named) {
                    params.push_str(&format!(";58:5:{index}"));
                }
            }
        }
    }
    params
}

fn color_param(params: &mut String, color: Color, base: u8, bright_base: u8, extended: &str) {
    match color {
        Color::Named(named) => {
            if let Some(index) = palette_index(named) {
                let code = if index < 8 {
                    base + index
                } else {
                    bright_base + index - 8
                };
                params.push_str(&format!(";{code}"));
            }
        }
        Color::Indexed(index) => {
            params.push_str(&format!(";{extended};5;{index}"));
        }
        Color::Spec(rgb) => {
            params.push_str(&format!(";{extended};2;{};{};{}", rgb.r, rgb.g, rgb.b));
        }
    }
}

/// Palette slot for the 16 ANSI colors, folding dim variants onto their base color.
fn palette_index(named: NamedColor) -> Option<u8> {
    let raw = named as usize;
    if raw < 16 {
        return Some(raw as u8);
    }
    let dim_black = NamedColor::DimBlack as usize;
    (dim_black..dim_black + 8)
        .contains(&raw)
        .then(|| (raw - dim_black) as u8)
}

/// Where the cursor's addressing starts: below the top of the screen and right of its left
/// edge by as much as origin mode puts it.
#[derive(Debug, Clone, Copy, Default)]
struct Origin {
    rows: usize,
    columns: usize,
}

/// Places `cursor`; where it waits to wrap, writes the cell under it again so it waits.
fn place_cursor(out: &mut String, grid: &Grid<Cell>, cursor: &Cursor<Cell>, origin: Origin) {
    if !cursor.input_needs_wrap {
        place(out, cursor.point.line.0, cursor.point.column.0, origin);
        return;
    }
    let mut point = cursor.point;
    if grid[point.line][point.column]
        .flags
        .contains(Flags::WIDE_CHAR_SPACER)
        && point.column.0 > 0
    {
        point.column -= 1;
    }
    place(out, point.line.0, point.column.0, origin);
    let mut pen = Pen::default();
    write_cell(out, &grid[point.line][point.column], &mut pen);
    finish(out, &mut pen);
}

/// Whether the cursor is inside the scroll region and the margins, where origin mode can
/// address it.
fn addressable<L>(term: &Term<L>, region: Option<ScrollRegion>) -> bool {
    let point = term.grid().cursor.point;
    let rows = region.is_none_or(|region| {
        usize::try_from(point.line.0)
            .is_ok_and(|line| (region.top - 1..region.bottom).contains(&line))
    });
    let columns = term
        .margins()
        .is_none_or(|margins| (margins.left..=margins.right).contains(&point.column));
    rows && columns
}

fn place(out: &mut String, line: i32, column: usize, origin: Origin) {
    let row = (line + 1 - origin.rows as i32).max(1);
    let column = (column + 1).saturating_sub(origin.columns).max(1);
    out.push_str(&format!("\x1b[{row};{column}H"));
}

/// Mode 69 and the margins set while it is on.
fn restore_margins<L>(out: &mut String, term: &Term<L>) {
    if !term.mode().contains(TermMode::LEFT_RIGHT_MARGINS) {
        return;
    }
    out.push_str(MARGINS_ON);
    if let Some(margins) = term.margins() {
        out.push_str(&format!(
            "\x1b[{};{}s",
            margins.left.0 + 1,
            margins.right.0 + 1
        ));
    }
}

fn state_tail<L>(term: &Term<L>, region: Option<ScrollRegion>) -> String {
    let mut out = String::new();
    let mode = *term.mode();
    let origin = mode.contains(TermMode::ORIGIN);
    // Origin mode keeps the cursor between the region and margins, so one a program restored
    // outside them is placed and saved before they are set, then restored. On the primary
    // screen it is saved on the alternate one, whose saved cursor a snapshot leaves empty, so
    // the program's own stays; on the alternate screen it takes the program's place.
    let outside = origin && !addressable(term, region);
    let (aside, back) = if mode.contains(TermMode::ALT_SCREEN) {
        ("", "")
    } else {
        ("\x1b[?47h", "\x1b[?47l")
    };
    // First, while autowrap is on and insert mode off for writing the cell under it again.
    if !outside || !aside.is_empty() {
        keep_saved_cursor(&mut out, term.grid());
    }
    let toggles: [(TermMode, &str, &str); 19] = [
        (TermMode::APP_CURSOR, "\x1b[?1h", ""),
        (TermMode::REVERSE_VIDEO, "\x1b[?5h", ""),
        (TermMode::APP_KEYPAD, "\x1b=", ""),
        (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h", ""),
        (TermMode::MOUSE_DRAG, "\x1b[?1002h", ""),
        (TermMode::MOUSE_MOTION, "\x1b[?1003h", ""),
        (TermMode::UTF8_MOUSE, "\x1b[?1005h", ""),
        (TermMode::SGR_MOUSE, "\x1b[?1006h", ""),
        (TermMode::BRACKETED_PASTE, "\x1b[?2004h", ""),
        (TermMode::FOCUS_IN_OUT, "\x1b[?1004h", ""),
        (TermMode::COLOR_SCHEME_UPDATES, "\x1b[?2031h", ""),
        (TermMode::IN_BAND_RESIZE, "\x1b[?2048h", ""),
        (TermMode::MODIFY_OTHER_KEYS, "\x1b[>4;1m", ""),
        (TermMode::MODIFY_ALL_OTHER_KEYS, "\x1b[>4;2m", ""),
        (TermMode::INSERT, "\x1b[4h", ""),
        (TermMode::LINE_FEED_NEW_LINE, "\x1b[20h", ""),
        (TermMode::ALTERNATE_SCROLL, "", "\x1b[?1007l"),
        (TermMode::LINE_WRAP, "", "\x1b[?7l"),
        (TermMode::SHOW_CURSOR, "", "\x1b[?25l"),
    ];
    for (flag, when_set, when_clear) in toggles {
        out.push_str(if mode.contains(flag) {
            when_set
        } else {
            when_clear
        });
    }
    let kitty = kitty_flags(mode);
    if kitty != 0 {
        out.push_str(&format!("\x1b[>{kitty}u"));
    }
    write_cursor_style(&mut out, term.cursor_style());

    if outside {
        out.push_str(aside);
        out.push_str("\x1b[r\x1b[?6h");
        place_cursor(
            &mut out,
            term.grid(),
            &term.grid().cursor,
            Origin::default(),
        );
        out.push_str("\x1b7");
        out.push_str(back);
    }
    // These and the margins move the cursor home, so they come before it is placed.
    match region {
        Some(ScrollRegion { top, bottom }) => out.push_str(&format!("\x1b[{top};{bottom}r")),
        None => out.push_str("\x1b[r"),
    }
    out.push_str(if origin { "\x1b[?6h" } else { "\x1b[?6l" });
    restore_margins(&mut out, term);
    if outside {
        out.push_str(&format!("{aside}\x1b8{back}"));
    } else {
        // In origin mode the cursor is addressed from the top of the region and the left
        // margin.
        let offsets = Origin {
            rows: match region {
                Some(region) if origin => region.top - 1,
                _ => 0,
            },
            columns: match term.margins() {
                Some(margins) if origin => margins.left.0,
                _ => 0,
            },
        };
        place_cursor(&mut out, term.grid(), &term.grid().cursor, offsets);
    }
    let template = Pen::of(&term.grid().cursor.template);
    out.push_str(&format!("\x1b[0{}m", template.sgr));
    designate(&mut out, &Charsets::default(), &term.grid().cursor.charsets);
    // Last, as the cell under a cursor waiting to wrap is written above without it.
    if mode.contains(TermMode::GRAPHEME_CLUSTERS) {
        out.push_str(CLUSTERS_ON);
    }
    out
}

/// The cursor a program saved with ESC 7, unless it saved none.
fn keep_saved_cursor(out: &mut String, grid: &Grid<Cell>) {
    let saved = &grid.saved_cursor;
    if *saved != Cursor::default() {
        keep_cursor(out, grid, saved, saved.origin, "\x1b7");
    }
}

/// Recreates `cursor` for `keep`, ESC 7 or a switch of screens, to keep: at its place, in
/// its colours and character sets, and in origin mode as `origin` says. Pen, character sets
/// and origin mode are reset after. Needs a region and margins that span the screen.
fn keep_cursor(
    out: &mut String,
    grid: &Grid<Cell>,
    cursor: &Cursor<Cell>,
    origin: bool,
    keep: &str,
) {
    if origin {
        out.push_str("\x1b[?6h");
    }
    // It waits to wrap again only at the edge, as no right margin is set yet.
    let at_edge = cursor.point.column == grid.last_column();
    let placed = Cursor {
        input_needs_wrap: cursor.input_needs_wrap && at_edge,
        ..cursor.clone()
    };
    place_cursor(out, grid, &placed, Origin::default());
    let mut pen = Pen::of(&cursor.template);
    pen.write_transition(out, &Pen::default());
    let ascii = Charsets::default();
    designate(out, &ascii, &cursor.charsets);
    out.push_str(keep);
    designate(out, &cursor.charsets, &ascii);
    finish(out, &mut pen);
    if origin {
        out.push_str("\x1b[?6l");
    }
}

/// Designates as in `to` each of G0 to G3 that differs from `from`.
fn designate(out: &mut String, from: &Charsets, to: &Charsets) {
    let slots = [
        (CharsetIndex::G0, '('),
        (CharsetIndex::G1, ')'),
        (CharsetIndex::G2, '*'),
        (CharsetIndex::G3, '+'),
    ];
    for (index, slot) in slots {
        if from[index] != to[index] {
            let charset = match to[index] {
                StandardCharset::Ascii => 'B',
                StandardCharset::SpecialCharacterAndLineDrawing => '0',
            };
            out.push_str(&format!("\x1b{slot}{charset}"));
        }
    }
}

fn kitty_flags(mode: TermMode) -> u8 {
    [
        TermMode::DISAMBIGUATE_ESC_CODES,
        TermMode::REPORT_EVENT_TYPES,
        TermMode::REPORT_ALTERNATE_KEYS,
        TermMode::REPORT_ALL_KEYS_AS_ESC,
        TermMode::REPORT_ASSOCIATED_TEXT,
    ]
    .iter()
    .enumerate()
    .filter(|(_, flag)| mode.contains(**flag))
    .fold(0, |bits, (bit, _)| bits | (1 << bit))
}

fn write_cursor_style(out: &mut String, style: CursorStyle) {
    if style == CursorStyle::default() {
        out.push_str("\x1b[0 q");
        return;
    }
    let steady = match style.shape {
        CursorShape::Underline => 4,
        CursorShape::Beam => 6,
        CursorShape::Block | CursorShape::HollowBlock | CursorShape::Hidden => 2,
    };
    out.push_str(&format!(
        "\x1b[{} q",
        if style.blinking { steady - 1 } else { steady }
    ));
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::{Event, EventListener};
    use alacritty_terminal::term::Config;

    use super::*;
    use crate::{Screen, TermSize};

    #[derive(Clone)]
    struct Quiet;

    impl EventListener for Quiet {
        fn send_event(&self, _: Event) {}
    }

    fn screen(columns: usize, rows: usize) -> Screen<Quiet> {
        Screen::new(TermSize::new(columns, rows), Config::default(), Quiet)
    }

    fn lines(screen: &Screen<Quiet>) -> Vec<String> {
        screen.visible_lines()
    }

    #[test]
    fn a_smaller_terminal_sees_the_top_left_of_the_screen() {
        let mut owner = screen(8, 3);
        owner.feed(
            b"abcdefgh\r\n\x1b[31mred\x1b[0m\r\n\xe4\xb8\xad\xe6\x96\x87x",
            |_, _, _| {},
        );
        let mut viewer = screen(5, 2);
        viewer.feed(&viewport(owner.term(), 5, 2), |_, _, _| {});
        assert_eq!(lines(&viewer), ["abcde", "red"]);
        let mut narrow = screen(3, 3);
        narrow.feed(&viewport(owner.term(), 3, 3), |_, _, _| {});
        assert_eq!(
            lines(&narrow),
            ["abc", "red", "中"],
            "a wide character never crosses the edge"
        );
    }

    #[test]
    fn a_larger_terminal_sees_blank_margins_and_the_cursor_in_place() {
        let mut owner = screen(4, 2);
        owner.feed(b"ab\r\ncd", |_, _, _| {});
        let mut viewer = screen(6, 4);
        viewer.feed(b"stale\r\nstale\r\nstale\r\nstale", |_, _, _| {});
        viewer.feed(&viewport(owner.term(), 6, 4), |_, _, _| {});
        assert_eq!(lines(&viewer), ["ab", "cd", "", ""]);
        assert_eq!(
            viewer.term().grid().cursor.point,
            owner.term().grid().cursor.point
        );
        assert!(viewer.term().mode().contains(TermMode::SHOW_CURSOR));
    }

    #[test]
    fn a_cursor_outside_the_terminal_stays_hidden() {
        let mut owner = screen(10, 4);
        owner.feed(b"\r\n\r\n\r\n      x", |_, _, _| {});
        let mut viewer = screen(4, 2);
        viewer.feed(&viewport(owner.term(), 4, 2), |_, _, _| {});
        assert!(!viewer.term().mode().contains(TermMode::SHOW_CURSOR));
    }

    #[test]
    fn a_viewer_sees_flags_joined_only_where_the_program_joined_them() {
        let flag = "\u{1F1FA}\u{1F1F8}";
        let mut owner = screen(10, 2);
        owner.feed(format!("{flag} \x1b[?2027h{flag}").as_bytes(), |_, _, _| {});
        let mut viewer = screen(5, 2);
        viewer.feed(b"\x1b[?2027h", |_, _, _| {});
        viewer.feed(&viewport(owner.term(), 5, 2), |_, _, _| {});
        let row = &viewer.term().grid()[Line(0)];
        let cells: Vec<_> = (0..4).map(|column| &row[Column(column)]).collect();
        assert_eq!(cells[0].c, '\u{1F1FA}');
        assert_eq!(cells[1].c, '\u{1F1F8}');
        assert_eq!(cells[3].zerowidth(), Some(&['\u{1F1F8}'][..]));
        assert!(cells[3].flags.contains(Flags::WIDE_CHAR));
        assert!(viewer.term().mode().contains(TermMode::GRAPHEME_CLUSTERS));
    }

    #[test]
    fn a_viewer_left_joining_clusters_stops_when_the_program_has() {
        let mut owner = screen(10, 2);
        owner.feed("\u{2764}\u{FE0F}x".as_bytes(), |_, _, _| {});
        let mut viewer = screen(10, 2);
        viewer.feed(b"\x1b[?2027h", |_, _, _| {});
        viewer.feed(&viewport(owner.term(), 10, 2), |_, _, _| {});
        assert_eq!(viewer.term().grid()[Line(0)][Column(1)].c, 'x');
        assert!(!viewer.term().mode().contains(TermMode::GRAPHEME_CLUSTERS));
    }

    #[test]
    fn a_viewer_writes_the_screen_whole_then_keeps_the_programs_margins() {
        let mut owner = screen(6, 2);
        owner.feed(b"abcdef\r\n\x1b[?69h\x1b[2;4s", |_, _, _| {});
        let mut viewer = screen(6, 2);
        viewer.feed(b"\x1b[?69h\x1b[3;5s", |_, _, _| {});
        viewer.feed(&viewport(owner.term(), 6, 2), |_, _, _| {});
        assert_eq!(lines(&viewer), ["abcdef", ""]);
        assert_eq!(viewer.term().margins(), owner.term().margins());

        let mut plain = screen(6, 2);
        plain.feed(b"abcdef", |_, _, _| {});
        viewer.feed(&viewport(plain.term(), 6, 2), |_, _, _| {});
        assert!(!viewer.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
    }
}
