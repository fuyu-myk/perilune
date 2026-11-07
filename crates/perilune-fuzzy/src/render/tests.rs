use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::matcher::Row;

fn row(text: &str, highlights: &[usize]) -> Row {
    Row {
        text: text.to_owned(),
        highlights: highlights.to_vec(),
    }
}

fn state(width: u16, height: u16, header: Option<&str>, preview: bool) -> State {
    let mut state = State::new("history> ", header, preview, "al");
    state.resize(width, height);
    state.set_counts(2, 10);
    state.rows = vec![row("alpha", &[0, 1]), row("salad", &[1, 2])];
    state
}

struct Screen {
    lines: Vec<String>,
    buffer: Buffer,
    cursor: (u16, u16),
}

fn screen(state: &State) -> Screen {
    let backend = TestBackend::new(state.width, state.height);
    let mut terminal = Terminal::new(backend).expect("a test terminal");
    terminal
        .draw(|frame| draw(frame, state))
        .expect("drawing into memory");
    let cursor = terminal.get_cursor_position().expect("a test cursor");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..buffer.area.height)
        .map(|y| line_text(&buffer, y))
        .collect();
    Screen {
        lines,
        buffer,
        cursor: (cursor.x, cursor.y),
    }
}

/// A row as it reads on screen: the cells a wide character covers count once.
fn line_text(buffer: &Buffer, y: u16) -> String {
    let mut text = String::new();
    let mut skip = 0;
    for x in 0..buffer.area.width {
        let symbol = buffer[(x, y)].symbol();
        if skip == 0 {
            text.push_str(symbol);
        }
        skip = symbol.width().max(skip).saturating_sub(1);
    }
    text
}

type Look = (Color, Color, Modifier);

fn look(style: Style) -> Look {
    (
        style.fg.unwrap_or(Color::Reset),
        style.bg.unwrap_or(Color::Reset),
        style.add_modifier,
    )
}

/// Runs of same-looking text in a row, trimmed, without the blank ones.
fn styled(screen: &Screen, y: u16) -> Vec<(String, Look)> {
    let mut runs: Vec<(String, Look)> = Vec::new();
    for x in 0..screen.buffer.area.width {
        let cell = &screen.buffer[(x, y)];
        let cell_look = (cell.fg, cell.bg, cell.modifier);
        match runs.last_mut() {
            Some((text, last)) if *last == cell_look => text.push_str(cell.symbol()),
            _ => runs.push((cell.symbol().to_owned(), cell_look)),
        }
    }
    runs.into_iter()
        .map(|(text, look)| (text.trim().to_owned(), look))
        .filter(|(text, _)| !text.is_empty())
        .collect()
}

fn run(text: &str, style: Style) -> (String, Look) {
    (text.to_owned(), look(style))
}

#[test]
fn any_size_draws_without_trouble() {
    [
        (40, 8, false),
        (60, 12, true),
        (120, 20, true),
        (1, 1, true),
        (5, 2, true),
    ]
    .into_iter()
    .for_each(|(width, height, preview)| {
        let screen = screen(&state(width, height, Some("hint"), preview));
        assert_eq!(screen.lines.len(), usize::from(height));
    });
}

#[test]
fn query_line_shows_prompt_query_counter_and_cursor() {
    let screen = screen(&state(40, 6, None, false));
    let top = &screen.lines[0];
    assert!(top.starts_with("history> al "));
    assert!(top.ends_with(" 2/10"));
    assert_eq!(
        styled(&screen, 0),
        [
            run("history>", PROMPT),
            run("al", Style::new()),
            run("2/10", COUNTER)
        ]
    );
    assert_eq!(screen.cursor, (11, 0));
}

#[test]
fn selection_and_matches_are_styled() {
    let screen = screen(&state(40, 6, None, false));
    assert_eq!(
        styled(&screen, 1),
        [
            run(">", SELECTED.patch(MARKER_STYLE)),
            run("al", SELECTED.patch(MATCH)),
            run("pha", SELECTED)
        ]
    );
    assert_eq!(
        styled(&screen, 2),
        [
            run("s", Style::new()),
            run("al", MATCH),
            run("ad", Style::new())
        ]
    );
    assert_eq!(
        screen.buffer[(39, 1)].bg,
        Color::DarkGray,
        "the selection spans the row"
    );
}

#[test]
fn selection_follows_the_state() {
    let mut state = state(40, 6, None, false);
    state.selected = 1;
    let lines = screen(&state).lines;
    assert!(lines[1].starts_with("  alpha"));
    assert!(lines[2].starts_with("> salad"));
}

#[test]
fn header_sits_under_the_query() {
    let lines = screen(&state(40, 6, Some("ctrl-r: \x1b[2Jhistory"), false)).lines;
    assert!(lines[1].starts_with("ctrl-r: ␛[2Jhistory"));
    assert!(lines[2].starts_with("> alpha"));
}

#[test]
fn hidden_characters_in_prompt_and_query_are_revealed() {
    let mut state = state(40, 4, None, false);
    state.prompt = "\u{202e}> ".to_owned();
    state.query = "a\x07".to_owned();
    assert!(screen(&state).lines[0].starts_with("⟨U+202E⟩> a␇"));
}

#[test]
fn narrow_screens_put_the_preview_below() {
    let mut state = state(60, 12, None, true);
    state.preview = vec!["fn main() {}".to_owned()];
    let lines = screen(&state).lines;
    assert!(lines[1].starts_with("> alpha"));
    assert_eq!(lines[6], "─".repeat(60));
    assert!(lines[7].starts_with("fn main() {}"));
    assert!(lines.iter().all(|line| !line.contains('│')));
    assert_eq!(state.page_size(), 5);
}

#[test]
fn wide_screens_put_the_preview_beside() {
    let mut state = state(120, 10, None, true);
    state.preview = vec!["fn main() {}".to_owned()];
    let lines = screen(&state).lines;
    let list_width = 120 - 60 - 1;
    lines[1..].iter().for_each(|line| {
        assert_eq!(line.chars().nth(list_width), Some('│'), "{line:?}");
    });
    assert!(lines[1].starts_with("> alpha"));
    assert!(lines[1].contains("│fn main() {}"));
    assert_eq!(state.page_size(), 9);
}

#[test]
fn tiny_narrow_screens_drop_the_preview() {
    assert_eq!(layout(Rect::new(0, 0, 60, 4), false, true).preview, None);
    assert_eq!(screen(&state(60, 4, None, true)).lines.len(), 4);
}

#[test]
fn long_rows_are_cut_with_an_ellipsis() {
    let mut state = state(12, 3, None, false);
    state.rows = vec![row("a/very/long/path.rs", &[])];
    assert_eq!(screen(&state).lines[1], "> a/very/lo…");
}

#[test]
fn wide_characters_never_overflow() {
    let mut state = state(9, 3, None, false);
    state.rows = vec![row("中文中文中文", &[])];
    let line = &screen(&state).lines[1];
    assert_eq!(line.width(), 9);
    assert!(line.contains('…'));
}
