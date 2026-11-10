//! Line feeds as the parser runs them, so a watcher can read each line as it is finished:
//! after a synchronized update ends, never inside an escape sequence's string, and before
//! any later output scrolls the line away. Every other action goes straight to the terminal.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode, Rgb,
    ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
};

/// Hears each line feed the terminal runs.
pub trait LineFeeds<L> {
    /// Just before the line feed, while the line it finishes is still under the cursor.
    fn before(&mut self, term: &Term<L>);
    /// Just after it, with the cursor a line down or the lines moved up past it.
    fn after(&mut self, term: &Term<L>);
    /// After lines on screen moved or were wiped other than by a line feed: a scroll, an
    /// inserted or deleted line, the whole screen cleared or a reset.
    fn rearranged(&mut self, _term: &Term<L>) {}
}

/// The terminal as the parser drives it, with line feeds reported on the way.
pub(crate) struct Watched<'a, L> {
    pub term: &'a mut Term<L>,
    pub feeds: &'a mut dyn LineFeeds<L>,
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
        self.feeds.before(self.term);
        self.term.linefeed();
        self.feeds.after(self.term);
    }

    fn newline(&mut self) {
        self.feeds.before(self.term);
        self.term.newline();
        self.feeds.after(self.term);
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
        self.feeds.rearranged(self.term);
    }

    delegate! {
        set_title(title: Option<String>);
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        input(c: char);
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
        set_scrolling_region(top: usize, bottom: Option<usize>);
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

    /// The lines finished, and how many line feeds scrolled rather than moved down.
    #[derive(Default)]
    struct Seen {
        finished: Vec<String>,
        row: i32,
        scrolled: usize,
    }

    impl<L> LineFeeds<L> for Seen {
        fn before(&mut self, term: &Term<L>) {
            let cursor = term.grid().cursor.point.line;
            let row = &term.grid()[cursor];
            let text: String = (0..term.columns()).map(|at| row[Column(at)].c).collect();
            self.finished.push(text.trim_end().to_owned());
            self.row = cursor.0;
        }

        fn after(&mut self, term: &Term<L>) {
            if term.grid().cursor.point.line.0 == self.row {
                self.scrolled += 1;
            }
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
