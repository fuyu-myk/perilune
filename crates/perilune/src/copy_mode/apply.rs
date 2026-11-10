//! Copy mode on the terminal itself: alacritty's vi mode, its cursor and selections.

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::{Dimensions, Scroll};
use perilune_term::alacritty_terminal::index::{Column, Point, Side};
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::TermMode;

use super::keys::{Command, Page};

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

/// What a command leaves for the app once the terminal has had its part.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    /// Copy the text, then leave copy mode.
    Copy(String),
    Leave,
}

pub fn apply<T: EventListener>(term: &mut Term<T>, command: Command) -> Outcome {
    match command {
        Command::Motion(motion) => term.vi_motion(motion),
        Command::Page(page) => turn_page(term, page),
        Command::Top => term.vi_goto_point(Point::new(term.topmost_line(), Column(0))),
        Command::Bottom => term.vi_goto_point(Point::new(term.bottommost_line(), Column(0))),
        Command::Select(kind) => select(term, kind),
        Command::ClearSelection => term.selection = None,
        Command::Copy => return copied(term).map_or(Outcome::Leave, Outcome::Copy),
        Command::Leave => return Outcome::Leave,
        Command::G | Command::Nothing => {}
    }
    Outcome::Stay
}

/// Whether a selection shows; a click leaves an empty one behind.
pub fn selecting<T>(term: &Term<T>) -> bool {
    term.selection
        .as_ref()
        .is_some_and(|selection| !selection.is_empty())
}

/// The cursor moves with the text, onto the first word of its new line, as in vi.
fn turn_page<T: EventListener>(term: &mut Term<T>, page: Page) {
    let screen = term.screen_lines() as i32;
    let lines = match page {
        Page::HalfUp => screen / 2,
        Page::HalfDown => -(screen / 2),
        Page::Up => screen,
        Page::Down => -screen,
    };
    term.vi_mode_cursor = term.vi_mode_cursor.scroll(term, lines);
    term.scroll_display(Scroll::Delta(lines));
}

/// Selections start and end on whole cells, so a fresh one already holds the cursor's.
fn select<T: EventListener>(term: &mut Term<T>, kind: SelectionType) {
    let cursor = term.vi_mode_cursor.point;
    match term
        .selection
        .take()
        .filter(|selection| !selection.is_empty())
    {
        Some(selection) if selection.ty == kind => {}
        Some(mut selection) => {
            selection.ty = kind;
            selection.include_all();
            term.selection = Some(selection);
        }
        None => {
            let mut selection = Selection::new(kind, cursor, Side::Left);
            selection.include_all();
            term.selection = Some(selection);
        }
    }
}

/// The selection's text or, without one, the line under the cursor across its wraps.
fn copied<T>(term: &Term<T>) -> Option<String> {
    let text = if selecting(term) {
        term.selection_to_string()?
    } else {
        let cursor = term.vi_mode_cursor.point;
        term.bounds_to_string(
            term.line_search_left(cursor),
            term.line_search_right(cursor),
        )
    };
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use perilune_term::alacritty_terminal::index::Line;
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

    fn cursor(screen: &PaneScreen) -> (Point, usize) {
        let term = screen.term();
        (term.vi_mode_cursor.point, term.grid().display_offset())
    }

    #[test]
    fn moving_takes_the_view_along_through_the_scrollback() {
        let mut screen = scrollback();
        let term = screen.term_mut();
        enter(term);
        let top = term.topmost_line();
        assert_eq!(apply(term, Command::Motion(ViMotion::Up)), Outcome::Stay);
        assert_eq!(cursor(&screen), (at(3, 2), 0));
        let term = screen.term_mut();
        apply(term, Command::Top);
        assert_eq!(cursor(&screen), (Point::new(top, Column(0)), 16));
        apply(screen.term_mut(), Command::Bottom);
        assert_eq!(cursor(&screen), (at(4, 0), 0));
        apply(screen.term_mut(), Command::Page(Page::HalfUp));
        assert_eq!(cursor(&screen), (at(2, 0), 2));
        apply(screen.term_mut(), Command::Page(Page::Up));
        assert_eq!(cursor(&screen), (at(-3, 0), 7));
        apply(screen.term_mut(), Command::Page(Page::Down));
        assert_eq!(cursor(&screen), (at(2, 0), 2));
        apply(screen.term_mut(), Command::Page(Page::HalfDown));
        assert_eq!(cursor(&screen), (at(4, 0), 0));
    }

    #[test]
    fn v_selects_from_the_cursor_as_it_moves_and_again_clears() {
        let mut screen = screen_with(20, 3, b"hello world\r\nnext line");
        let term = screen.term_mut();
        enter(term);
        term.vi_goto_point(at(0, 0));
        apply(term, Command::Select(SelectionType::Simple));
        apply(term, Command::Motion(ViMotion::SemanticRightEnd));
        assert_eq!(copied(term).as_deref(), Some("hello"));
        apply(term, Command::Select(SelectionType::Lines));
        assert_eq!(copied(term).as_deref(), Some("hello world\n"), "now lines");
        apply(term, Command::Motion(ViMotion::Down));
        assert_eq!(copied(term).as_deref(), Some("hello world\nnext line\n"));
        apply(term, Command::Select(SelectionType::Lines));
        assert!(term.selection.is_none(), "the same key again clears it");
        term.vi_goto_point(at(1, 1));
        apply(term, Command::Select(SelectionType::Block));
        apply(term, Command::Motion(ViMotion::Up));
        apply(term, Command::Motion(ViMotion::Right));
        assert_eq!(copied(term).as_deref(), Some("el\nex"));
        assert_eq!(apply(term, Command::ClearSelection), Outcome::Stay);
        assert!(term.selection.is_none());
        assert!(is_on(term), "clearing the selection stays in copy mode");
    }

    #[test]
    fn y_copies_the_selection_or_the_whole_line_under_the_cursor_and_leaves() {
        let mut screen = screen_with(10, 4, b"abcdefghijKLM\r\n\r\nlast");
        let term = screen.term_mut();
        enter(term);
        term.vi_goto_point(at(1, 1));
        assert_eq!(
            apply(term, Command::Copy),
            Outcome::Copy("abcdefghijKLM".to_owned()),
            "a wrapped line is one line"
        );
        term.vi_goto_point(at(2, 0));
        assert_eq!(apply(term, Command::Copy), Outcome::Leave, "a blank line");
        term.vi_goto_point(at(3, 0));
        apply(term, Command::Select(SelectionType::Simple));
        apply(term, Command::Motion(ViMotion::Right));
        assert_eq!(apply(term, Command::Copy), Outcome::Copy("la".to_owned()));
        assert_eq!(apply(term, Command::Leave), Outcome::Leave);
        assert_eq!(apply(term, Command::Nothing), Outcome::Stay);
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
