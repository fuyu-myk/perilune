//! Line feeds as the parser runs them, so a watcher can read each line as it is finished:
//! after a synchronized update ends, never inside an escape sequence's string, and before
//! any later output scrolls the line away. Every other action goes straight to the terminal.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Line;
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode, Rgb,
    ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
};

/// Hears each line feed the terminal runs, and how the rows on screen move.
pub trait LineFeeds<L> {
    /// Just before a line feed, while the line it finishes is still under the cursor.
    fn before(&mut self, term: &Term<L>);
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
}

impl<L: EventListener> Watched<'_, L> {
    /// Tells the feeds how rows moved as the cursor went on from `row` to a new line: not
    /// at all when it moved down, or sat below the scroll region on the last row.
    fn went_on_from(&mut self, row: Line) {
        let (top, end) = self.region;
        if self.term.grid().cursor.point.line != row || row.0 + 1 != end {
            return;
        }
        let lines = i32::try_from(self.term.screen_lines()).unwrap_or(i32::MAX);
        if top == 0 && end == lines {
            self.feeds.scrolled(self.term);
        } else {
            self.feeds.rearranged(self.term);
        }
    }
}

macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) {
            self.term.$name($($arg),*)
        })*
    };
}

// Every method is spelled out, since one left to the trait's default would do nothing.
#[deny(clippy::missing_trait_methods)]
impl<L: EventListener> Handler for Watched<'_, L> {
    fn linefeed(&mut self) {
        let row = self.term.grid().cursor.point.line;
        self.feeds.before(self.term);
        self.term.linefeed();
        self.went_on_from(row);
    }

    fn newline(&mut self) {
        let row = self.term.grid().cursor.point.line;
        self.feeds.before(self.term);
        self.term.newline();
        self.went_on_from(row);
    }

    fn input(&mut self, c: char) {
        // Only a character waiting to wrap, or one on the last column, which a wide one
        // does not fit, can move rows; others pay just this check.
        let cursor = &self.term.grid().cursor;
        if !cursor.input_needs_wrap && cursor.point.column.0 + 1 < self.term.columns() {
            self.term.input(c);
            return;
        }
        let point = cursor.point;
        self.term.input(c);
        // Wrapping takes the cursor back to the start of a row; a mark that combines with
        // the last character, or wrapping turned off, leaves it where it was.
        if self.term.grid().cursor.point.column < point.column {
            self.went_on_from(point.line);
        }
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        // As the terminal does: a region that ends above where it starts is ignored.
        let lines = self.term.screen_lines();
        let bottom = bottom.unwrap_or(lines);
        if top < bottom {
            let row = |at: usize| i32::try_from(at.min(lines)).unwrap_or(i32::MAX);
            self.region = (row(top.saturating_sub(1)), row(bottom));
        }
        self.term.set_scrolling_region(top, Some(bottom));
    }
    fn scroll_up(&mut self, count: usize) {
        self.term.scroll_up(count);
        self.feeds.rearranged(self.term);
    }

    fn scroll_down(&mut self, count: usize) {
        self.term.scroll_down(count);
        self.feeds.rearranged(self.term);
    }

    fn insert_blank_lines(&mut self, count: usize) {
        self.term.insert_blank_lines(count);
        self.feeds.rearranged(self.term);
    }

    fn delete_lines(&mut self, count: usize) {
        self.term.delete_lines(count);
        self.feeds.rearranged(self.term);
    }

    fn reverse_index(&mut self) {
        let row = self.term.grid().cursor.point.line;
        self.term.reverse_index();
        // It scrolls down only when the cursor cannot move up.
        if self.term.grid().cursor.point.line == row {
            self.feeds.rearranged(self.term);
        }
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        // Clearing below or above the cursor is how programs redraw part of the screen.
        let whole = matches!(mode, ClearMode::All | ClearMode::Saved);
        self.term.clear_screen(mode);
        if whole {
            self.feeds.rearranged(self.term);
        }
    }

    fn reset_state(&mut self) {
        self.term.reset_state();
        let lines = i32::try_from(self.term.screen_lines()).unwrap_or(i32::MAX);
        self.region = (0, lines);
        self.feeds.rearranged(self.term);
    }

    delegate! {
        set_title(title: Option<String>);
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        goto(line: i32, col: usize);
        goto_line(line: i32);
        goto_col(col: usize);
        insert_blank(count: usize);
        move_up(count: usize);
        move_down(count: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(arg: usize);
        move_forward(col: usize);
        move_backward(col: usize);
        move_down_and_cr(row: usize);
        move_up_and_cr(row: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        bell();
        substitute();
        set_horizontal_tabstop();
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        terminal_attribute(attr: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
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
        decaln();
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
        fn before(&mut self, term: &Term<L>) {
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
