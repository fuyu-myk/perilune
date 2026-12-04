//! Line feeds as the parser runs them, so a watcher can read each line as it is finished:
//! after a synchronized update ends, never inside an escape sequence's string, and before
//! any later output scrolls the line away. Every other action goes straight to the terminal.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::Line;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, NamedPrivateMode,
    PrivateMode, Rgb, ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
};

/// Hears each line feed the terminal runs, and how the rows on screen move.
pub trait LineFeeds<L> {
    /// Just before a line feed, while the line it finishes is still under the cursor.
    /// `extent`, when known, is a column every character on the cursor's row lies before,
    /// so the row need be read no further.
    fn before(&mut self, term: &Term<L>, extent: Option<usize>);
    /// After a line feed, or text wrapping off the last row, moved every row on screen up
    /// one.
    fn scrolled(&mut self, _term: &Term<L>) {}
    /// After rows on screen moved or were wiped some other way: a scroll region scrolled,
    /// a scroll sequence, an inserted or deleted line, the whole screen cleared or a reset.
    fn rearranged(&mut self, _term: &Term<L>) {}
}

/// The terminal as the parser drives it, with line feeds reported on the way.
pub(crate) struct Watched<'a, L> {
    pub term: &'a mut Term<L>,
    pub feeds: &'a mut dyn LineFeeds<L>,
    /// The scroll region's rows, the end excluded, followed as the parser sets it.
    pub region: (i32, i32),
    /// A column every character on the cursor's row lies before, when known, but for
    /// those written since the cursor last moved back. Characters push the cursor on as
    /// they go in, so those lie no further than it, and moving back takes them in.
    pub extent: Option<usize>,
}

/// The cursor's line and the row under it, which is only compared, to tell whether another
/// row took its place.
#[derive(Clone, Copy)]
struct Spot {
    line: Line,
    row: *const Row<Cell>,
}

impl<L: EventListener> Watched<'_, L> {
    fn spot(&self) -> Spot {
        let line = self.term.grid().cursor.point.line;
        Spot {
            line,
            row: &self.term.grid()[line],
        }
    }

    /// Tells the feeds how rows moved as the cursor went on from `from` to a new line: not
    /// at all when it moved down, or sat below the scroll region on the last row. Learns
    /// whether the row it went on to is blank.
    fn went_on_from(&mut self, from: Spot) {
        let now = self.spot();
        // Scrolling rotates a cleared row in under the cursor, while moving down lands on
        // one that may hold anything. Telling them apart by the row holds even where the
        // region followed is wrong. A region below the top scrolls by swapping what rows
        // hold, which looks like a move and only costs reading its rows in full.
        if now.line == from.line && !std::ptr::eq(now.row, from.row) {
            self.blank();
        } else {
            self.extent = None;
        }
        let (top, end) = self.region;
        if now.line != from.line || from.line.0 + 1 != end {
            return;
        }
        let lines = i32::try_from(self.term.screen_lines()).unwrap_or(i32::MAX);
        // Between left and right margins only part of each row scrolls.
        if top == 0 && end == lines && self.term.margins().is_none() {
            self.feeds.scrolled(self.term);
        } else {
            self.feeds.rearranged(self.term);
        }
    }

    /// How far the cursor's row is written: as far as the extent, or up to the cursor.
    /// Its own cell holds a character only while it waits to wrap, or at the start of the
    /// row, where a combining mark lands on it. Reading no further spares a cell that
    /// nothing touched since the row was last used, which costs a trip to memory.
    fn reach(&self) -> Option<usize> {
        let cursor = &self.term.grid().cursor;
        let column = cursor.point.column.0;
        let on_it = cursor.input_needs_wrap || column == 0;
        self.extent
            .map(|extent| extent.max(column + usize::from(on_it)))
    }

    /// After the cursor's row was cleared. Insert mode would push what is written next
    /// along the row, ahead of the cursor.
    fn blank(&mut self) {
        self.extent = (!self.term.mode().contains(TermMode::INSERT)).then_some(0);
    }

    /// After a move or an edit that leaves the row's text within the extent, unless it
    /// took the cursor to another row, as origin mode can.
    fn stayed_on(&mut self, line: Line) {
        if self.term.grid().cursor.point.line != line {
            self.extent = None;
        }
    }
}

/// Whether setting or resetting `mode` can take the cursor to another row or rewrite the
/// screen: switching screens, origin mode, which homes the cursor, and column mode, which
/// clears the screen. Programs toggle the others as they draw, as when hiding the cursor.
fn moves_rows(mode: PrivateMode) -> bool {
    use NamedPrivateMode::*;
    match mode {
        PrivateMode::Named(SwapScreenAndSetRestoreCursor | Origin | ColumnMode) => true,
        // The alternate screens 47 and 1047, and 1048, which restores a saved cursor.
        PrivateMode::Unknown(47 | 1047 | 1048) => true,
        PrivateMode::Named(
            CursorKeys
            | LineWrap
            | BlinkingCursor
            | ShowCursor
            | ReportMouseClicks
            | ReportCellMouseMotion
            | ReportAllMouseMotion
            | ReportFocusInOut
            | Utf8Mouse
            | SgrMouse
            | AlternateScroll
            | UrgencyHints
            | BracketedPaste
            | SyncUpdate,
        )
        | PrivateMode::Unknown(_) => false,
    }
}

/// Passes on methods that touch neither the grid nor where the cursor is.
macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) {
            self.term.$name($($arg),*)
        })*
    };
}

/// Passes on methods that move the cursor along its row, or blank cells on it or shift
/// them left, which all keep the row's text within how far it reached.
macro_rules! along_the_row {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) {
            let line = self.term.grid().cursor.point.line;
            self.extent = self.reach();
            self.term.$name($($arg),*);
            self.stayed_on(line);
        })*
    };
}

/// Passes on methods that may take the cursor to another row, or write past the extent on
/// its own, after which what the row holds is unknown.
macro_rules! anywhere {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) {
            self.term.$name($($arg),*);
            self.extent = None;
        })*
    };
}

// Every method is spelled out, since one left to the trait's default would do nothing.
#[deny(clippy::missing_trait_methods)]
impl<L: EventListener> Handler for Watched<'_, L> {
    fn linefeed(&mut self) {
        let from = self.spot();
        self.feeds.before(self.term, self.reach());
        self.term.linefeed();
        self.went_on_from(from);
    }

    fn newline(&mut self) {
        let from = self.spot();
        self.feeds.before(self.term, self.reach());
        self.term.newline();
        self.went_on_from(from);
    }

    fn input(&mut self, c: char) {
        // Only a character waiting to wrap, or one on the last column or a right margin,
        // which a wide one does not fit, can move rows; others pay just this check.
        let cursor = &self.term.grid().cursor;
        let column = cursor.point.column;
        let margins = self.term.margins();
        let at_margin = margins.is_some_and(|margins| column == margins.right);
        if !cursor.input_needs_wrap && column.0 + 1 < self.term.columns() && !at_margin {
            self.term.input(c);
            return;
        }
        let waited = cursor.input_needs_wrap;
        let from = self.spot();
        self.term.input(c);
        // Wrapping at a margin may leave the cursor on the same row and column, with the
        // text between the margins scrolled, so a character that may have wrapped counts:
        // one waiting to, or one that may be wide.
        if margins.is_some() {
            if waited || !c.is_ascii() {
                self.went_on_from(from);
            }
            return;
        }
        // Wrapping takes the cursor back to the start of a row; a mark that combines with
        // the last character, or wrapping turned off, leaves it where it was.
        if self.term.grid().cursor.point.column < column {
            self.went_on_from(from);
            return;
        }
        // The last column may hold the character now, so the whole row counts. In a pane
        // too narrow for the column to fall, the text may have wrapped all the same: onto
        // another row, which may hold anything, or onto this one again, which then wraps.
        let now = self.spot();
        let stayed = now.line == from.line && std::ptr::eq(now.row, from.row);
        let columns = self.term.columns();
        self.extent = self.extent.filter(|_| stayed).map(|_| columns);
    }

    fn put_tab(&mut self, count: u16) {
        // A tab waiting to wrap goes on to the next row; any other marks the blank cells
        // it passes, and at the last column the one it stays on.
        let wraps = self.term.grid().cursor.input_needs_wrap;
        self.term.put_tab(count);
        if wraps {
            self.extent = None;
        } else {
            let column = self.term.grid().cursor.point.column.0;
            self.extent = self.extent.map(|extent| extent.max(column + 1));
        }
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        // DECSLRM's values come this way too, and leave the rows alone.
        if !self.term.region_sets_margins() {
            // As the terminal does: a region that ends above where it starts is ignored.
            let lines = self.term.screen_lines();
            let bottom = bottom.unwrap_or(lines);
            if top < bottom {
                let row = |at: usize| i32::try_from(at.min(lines)).unwrap_or(i32::MAX);
                self.region = (row(top.saturating_sub(1)), row(bottom));
            }
        }
        self.term.set_scrolling_region(top, bottom);
        // It sends the cursor home.
        self.extent = None;
    }
    fn scroll_up(&mut self, count: usize) {
        self.term.scroll_up(count);
        self.extent = None;
        self.feeds.rearranged(self.term);
    }

    fn scroll_down(&mut self, count: usize) {
        self.term.scroll_down(count);
        self.extent = None;
        self.feeds.rearranged(self.term);
    }

    fn insert_blank_lines(&mut self, count: usize) {
        self.term.insert_blank_lines(count);
        self.extent = None;
        self.feeds.rearranged(self.term);
    }

    fn delete_lines(&mut self, count: usize) {
        self.term.delete_lines(count);
        self.extent = None;
        self.feeds.rearranged(self.term);
    }

    fn reverse_index(&mut self) {
        let row = self.term.grid().cursor.point.line;
        self.term.reverse_index();
        self.extent = None;
        // It scrolls down only when the cursor cannot move up.
        if self.term.grid().cursor.point.line == row {
            self.feeds.rearranged(self.term);
        }
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        // Clearing below or above the cursor is how programs redraw part of the screen.
        let whole = matches!(mode, ClearMode::All | ClearMode::Saved);
        // Clearing it all blanks every row on screen. Clearing part of it only blanks
        // cells, and clearing the scrollback leaves the screen as it was.
        let blank = matches!(mode, ClearMode::All);
        let line = self.term.grid().cursor.point.line;
        self.extent = self.reach();
        self.term.clear_screen(mode);
        if blank {
            self.blank();
        } else {
            self.stayed_on(line);
        }
        if whole {
            self.feeds.rearranged(self.term);
        }
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.term.set_private_mode(mode);
        if moves_rows(mode) {
            self.extent = None;
        }
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.term.unset_private_mode(mode);
        if moves_rows(mode) {
            self.extent = None;
        }
    }

    fn reset_state(&mut self) {
        self.term.reset_state();
        let lines = i32::try_from(self.term.screen_lines()).unwrap_or(i32::MAX);
        self.region = (0, lines);
        // Every row on screen is blank and the cursor home.
        self.blank();
        self.feeds.rearranged(self.term);
    }

    along_the_row! {
        goto_col(col: usize);
        move_forward(col: usize);
        move_backward(col: usize);
        backspace();
        carriage_return();
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        clear_line(mode: LineClearMode);
    }

    // Insert mode pushes text along the row ahead of the cursor.
    anywhere! {
        goto(line: i32, col: usize);
        goto_line(line: i32);
        insert_blank(count: usize);
        move_up(count: usize);
        move_down(count: usize);
        move_down_and_cr(row: usize);
        move_up_and_cr(row: usize);
        restore_cursor_position();
        decaln();
        set_mode(mode: Mode);
    }

    delegate! {
        set_title(title: Option<String>);
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        identify_terminal(intermediate: Option<char>);
        device_status(arg: usize);
        bell();
        substitute();
        set_horizontal_tabstop();
        save_cursor_position();
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        terminal_attribute(attr: Attr);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        report_private_mode(mode: PrivateMode);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        reset_color(index: usize);
        clipboard_store(clipboard: u8, data: &[u8]);
        clipboard_load(clipboard: u8, terminator: &str);
        push_title();
        pop_title();
        text_area_size_pixels();
        text_area_size_chars();
        set_hyperlink(link: Option<Hyperlink>);
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        push_keyboard_mode(mode: KeyboardModes);
        pop_keyboard_modes(count: u16);
        set_keyboard_mode(mode: KeyboardModes, behavior: KeyboardModesApplyBehavior);
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(path: ScpCharPath, update: ScpUpdateMode);
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::Column;
    use alacritty_terminal::term::Config;

    use super::*;
    use crate::{Screen, TermSize};

    #[derive(Clone, Copy)]
    struct Quiet;

    impl EventListener for Quiet {}

    /// The lines finished, and how many times the screen scrolled.
    #[derive(Default)]
    struct Seen {
        finished: Vec<String>,
        scrolled: usize,
        rearranged: usize,
    }

    impl<L> LineFeeds<L> for Seen {
        fn before(&mut self, term: &Term<L>, _extent: Option<usize>) {
            let cursor = term.grid().cursor.point.line;
            let row = &term.grid()[cursor];
            let text: String = (0..term.columns()).map(|at| row[Column(at)].c).collect();
            self.finished.push(text.trim_end().to_owned());
        }

        fn scrolled(&mut self, _term: &Term<L>) {
            self.scrolled += 1;
        }

        fn rearranged(&mut self, _term: &Term<L>) {
            self.rearranged += 1;
        }
    }

    fn watched(columns: usize, lines: usize, chunks: &[&[u8]]) -> Seen {
        let mut screen = Screen::new(TermSize::new(columns, lines), Config::default(), Quiet);
        let mut seen = Seen::default();
        for chunk in chunks {
            screen.feed_watching(chunk, |_, _, _| {}, &mut seen);
        }
        seen
    }

    #[test]
    fn each_line_feed_shows_the_line_it_finishes() {
        let seen = watched(10, 3, &[b"one\r\ntwo\r\nthr", b"ee\r\nfour"]);
        assert_eq!(seen.finished, ["one", "two", "three"]);
        assert_eq!(seen.scrolled, 1, "the third scrolled the screen");
    }

    #[test]
    fn text_wrapping_off_the_last_row_scrolls_the_screen() {
        let seen = watched(10, 3, &[b"a\r\nb\r\n0123456789", b"xy"]);
        assert_eq!(seen.finished, ["a", "b"]);
        assert_eq!(seen.scrolled, 1);
    }

    #[test]
    fn a_wide_character_too_wide_for_the_last_column_scrolls_the_screen() {
        let seen = watched(10, 3, &[b"a\r\nb\r\n012345678", "中".as_bytes()]);
        assert_eq!(seen.scrolled, 1);
    }

    #[test]
    fn only_a_line_feed_at_the_foot_of_the_scroll_region_moves_rows() {
        let below = watched(20, 5, &[b"\x1b[1;2r\x1b[5;1Hx\r\n"]);
        assert_eq!(
            (below.scrolled, below.rearranged),
            (0, 0),
            "below the region"
        );
        let inside = watched(20, 5, &[b"\x1b[2;3r\x1b[3;1Hx\r\n"]);
        assert_eq!(
            (inside.scrolled, inside.rearranged),
            (0, 1),
            "a region scrolled"
        );
        let reset = watched(20, 5, &[b"\x1b[2;3r\x1b[r\x1b[5;1Hx\r\n"]);
        assert_eq!(
            (reset.scrolled, reset.rearranged),
            (1, 0),
            "the whole screen again"
        );
    }

    #[test]
    fn a_line_feed_scrolling_between_margins_rearranges_the_screen() {
        let seen = watched(6, 3, &[b"a\r\nb\r\nc\x1b[?69h\x1b[2;4s\x1b[3;2H\n"]);
        assert_eq!((seen.scrolled, seen.rearranged), (0, 1));
    }

    #[test]
    fn margins_or_a_saved_cursor_leave_the_scroll_region_followed() {
        for text in [&b"\x1b[?69h\x1b[2;3s\x1b[?69l"[..], b"\x1b[2;3s"] {
            let seen = watched(10, 3, &[text, b"\x1b[3;1Hx\n"]);
            assert_eq!((seen.scrolled, seen.rearranged), (1, 0));
        }
    }

    #[test]
    fn a_wide_character_wrapping_at_the_right_margin_rearranges_the_screen() {
        let seen = watched(
            6,
            2,
            &[b"\x1b[?69h\x1b[2;4s\x1b[2;4H", "\u{4E2D}".as_bytes()],
        );
        assert_eq!((seen.scrolled, seen.rearranged), (0, 1));
    }

    #[test]
    fn a_character_at_the_right_margin_rearranges_only_when_it_wraps() {
        let written = watched(6, 3, &[b"\x1b[?69h\x1b[2;4s\x1b[3;4Hx"]);
        assert_eq!((written.scrolled, written.rearranged), (0, 0));
        let wrapped = watched(6, 3, &[b"\x1b[?69h\x1b[2;4s\x1b[3;4Hxy"]);
        assert_eq!((wrapped.scrolled, wrapped.rearranged), (0, 1));
    }

    #[test]
    fn a_line_feed_inside_a_title_finishes_nothing() {
        let seen = watched(10, 3, &[b"\x1b]2;a\nb\x07ok\r\n"]);
        assert_eq!(seen.finished, ["ok"]);
    }

    #[test]
    fn a_synchronized_update_shows_its_lines_when_it_ends() {
        let mut screen = Screen::new(TermSize::new(10, 3), Config::default(), Quiet);
        let mut seen = Seen::default();
        screen.feed_watching(b"\x1b[?2026ha\r\nb\r\n", |_, _, _| {}, &mut seen);
        assert!(seen.finished.is_empty(), "{:?}", seen.finished);
        screen.feed_watching(b"\x1b[?2026l", |_, _, _| {}, &mut seen);
        assert_eq!(seen.finished, ["a", "b"]);
    }

    #[test]
    fn markers_still_end_segments_while_watched() {
        let mut screen = Screen::new(TermSize::new(10, 3), Config::default(), Quiet);
        let mut seen = Seen::default();
        let mut segments = Vec::new();
        screen.feed_watching(
            b"a\r\n\x1b]133;A\x07b",
            |_, segment, marker| segments.push((segment.len(), marker.is_some())),
            &mut seen,
        );
        assert_eq!(segments, [(11, true), (1, false)]);
        assert_eq!(seen.finished, ["a"]);
    }
}
