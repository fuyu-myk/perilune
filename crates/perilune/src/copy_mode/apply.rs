//! Copy mode on the terminal itself: alacritty's vi mode, its cursor and selections.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::{Dimensions, Scroll};
use perilune_term::alacritty_terminal::index::Point;
use perilune_term::alacritty_terminal::term::TermMode;

/// Whether the terminal is in copy mode, which is alacritty's vi mode.
pub fn is_on<T>(term: &Term<T>) -> bool {
    term.mode().contains(TermMode::VI)
}

/// Copy mode starts at the shell's cursor, or the top of the view when that is out of
/// sight, with no selection.
pub fn enter<T: EventListener>(term: &mut Term<T>) {
    term.selection = None;
    if !is_on(term) {
        term.toggle_vi_mode();
    }
}

/// Back to the program: no selection, and the view at the bottom with its cursor.
pub fn leave<T: EventListener>(term: &mut Term<T>) {
    term.selection = None;
    if is_on(term) {
        term.toggle_vi_mode();
    }
    term.scroll_display(Scroll::Bottom);
}

/// Output can take away the line the cursor is on, as a program switching to the
/// alternate screen takes the history; the cursor moves to the nearest line left.
pub fn clamp<T>(term: &mut Term<T>) {
    if !is_on(term) {
        return;
    }
    let point = term.vi_mode_cursor.point;
    let line = point
        .line
        .clamp(term.topmost_line(), term.bottommost_line());
    let column = point.column.min(term.last_column());
    term.vi_mode_cursor.point = Point::new(line, column);
}

#[cfg(test)]
mod tests {
    use perilune_term::alacritty_terminal::index::{Column, Line, Side};
    use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::alacritty_terminal::vi_mode::ViMotion;
    use perilune_term::{Screen, TermSize};

    use super::*;
    use crate::pane::{PaneListener, PaneScreen};

    pub(super) fn screen_with(columns: usize, lines: usize, bytes: &[u8]) -> PaneScreen {
        let mut screen = Screen::new(
            TermSize::new(columns, lines),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(bytes, |_, _, _| {});
        screen
    }

    /// Twenty numbered lines on a five line screen, with the prompt on the last.
    pub(super) fn scrollback() -> PaneScreen {
        let lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        screen_with(20, 5, format!("{}\r\n$ ", lines.join("\r\n")).as_bytes())
    }

    fn at(line: i32, column: usize) -> Point {
        Point::new(Line(line), Column(column))
    }

    #[test]
    fn entering_starts_at_the_shells_cursor_without_a_selection() {
        let mut screen = screen_with(10, 3, b"one\r\ntwo");
        let term = screen.term_mut();
        term.selection = Some(Selection::new(SelectionType::Simple, at(0, 0), Side::Left));
        enter(term);
        assert!(is_on(term));
        assert_eq!(term.vi_mode_cursor.point, at(1, 3));
        assert!(term.selection.is_none());
        enter(term);
        assert!(is_on(term), "entering twice keeps it on");
    }

    #[test]
    fn leaving_restores_the_shell_cursor_and_the_bottom_of_the_scrollback() {
        let mut screen = scrollback();
        let term = screen.term_mut();
        let shell = term.grid().cursor.point;
        enter(term);
        term.scroll_display(Scroll::Delta(6));
        term.vi_motion(ViMotion::High);
        term.selection = Some(Selection::new(SelectionType::Lines, at(-6, 0), Side::Left));
        leave(term);
        assert!(!is_on(term));
        assert!(!term.mode().contains(TermMode::VI));
        assert_eq!(term.grid().display_offset(), 0);
        assert!(term.selection.is_none());
        assert_eq!(term.renderable_content().cursor.point, shell);
        assert!(term.history_size() > 0);
    }

    #[test]
    fn a_cursor_whose_line_output_took_away_moves_to_the_nearest_left() {
        let mut screen = scrollback();
        enter(screen.term_mut());
        screen.term_mut().vi_goto_point(at(-10, 7));
        screen.feed(b"\x1b[?1049h", |_, _, _| {});
        clamp(screen.term_mut());
        let term = screen.term();
        assert_eq!(
            term.history_size(),
            0,
            "the alternate screen has no history"
        );
        assert_eq!(term.vi_mode_cursor.point, at(0, 7));
        assert_eq!(term.renderable_content().cursor.point, at(0, 7));
    }
}
