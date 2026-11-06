use unicode_width::UnicodeWidthStr;

use super::*;
use crate::matcher::Row;

fn row(text: &str, highlights: &[usize]) -> Row {
    Row {
        text: text.to_owned(),
        highlights: highlights.to_vec(),
    }
}

fn state(width: usize, height: usize, header: Option<&str>, preview: bool) -> State {
    let mut state = State::new("history> ", header, preview, "al");
    state.resize(width, height);
    state.set_counts(2, 10);
    state.rows = vec![row("alpha", &[0, 1]), row("salad", &[1, 2])];
    state
}

fn screen(frame: &Frame) -> Vec<String> {
    frame.lines.iter().map(Line::text).collect()
}

fn styled(line: &Line) -> Vec<(&str, Style)> {
    line.spans
        .iter()
        .map(|span| (span.text.trim(), span.style))
        .filter(|(text, _)| !text.is_empty())
        .collect()
}

#[test]
fn every_line_fills_the_screen_width() {
    [(40, 8, false), (60, 12, true), (120, 20, true)]
        .into_iter()
        .for_each(|(width, height, preview)| {
            let frame = render(&state(width, height, Some("hint"), preview));
            assert_eq!(frame.lines.len(), height);
            frame.lines.iter().for_each(|line| {
                assert_eq!(line.text().width(), width, "{:?}", line.text());
            });
        });
}

#[test]
fn query_line_shows_prompt_query_counter_and_cursor() {
    let frame = render(&state(40, 6, None, false));
    let top = &frame.lines[0];
    assert!(top.text().starts_with("history> al "));
    assert!(top.text().ends_with(" 2/10"));
    assert_eq!(
        styled(top),
        [
            ("history>", Style::Prompt),
            ("al", Style::Plain),
            ("2/10", Style::Counter)
        ]
    );
    assert_eq!(frame.cursor, (11, 0));
}

#[test]
fn selection_and_matches_are_styled() {
    let frame = render(&state(40, 6, None, false));
    assert_eq!(
        styled(&frame.lines[1]),
        [
            (">", Style::Marker),
            ("al", Style::SelectedMatch),
            ("pha", Style::Selected)
        ]
    );
    assert_eq!(
        styled(&frame.lines[2]),
        [
            ("s", Style::Plain),
            ("al", Style::Match),
            ("ad", Style::Plain)
        ]
    );
    assert!(frame.lines[1].spans.last().unwrap().style == Style::Selected);
}

#[test]
fn selection_follows_the_state() {
    let mut state = state(40, 6, None, false);
    state.selected = 1;
    let lines = screen(&render(&state));
    assert!(lines[1].starts_with("  alpha"));
    assert!(lines[2].starts_with("> salad"));
}

#[test]
fn header_sits_under_the_query() {
    let lines = screen(&render(&state(
        40,
        6,
        Some("ctrl-r: \x1b[2Jhistory"),
        false,
    )));
    assert!(lines[1].starts_with("ctrl-r: ␛[2Jhistory"));
    assert!(lines[2].starts_with("> alpha"));
}

#[test]
fn hidden_characters_in_prompt_and_query_are_revealed() {
    let mut state = state(40, 4, None, false);
    state.prompt = "\u{202e}> ".to_owned();
    state.query = "a\x07".to_owned();
    assert!(screen(&render(&state))[0].starts_with("⟨U+202E⟩> a␇"));
}

#[test]
fn narrow_screens_put_the_preview_below() {
    let mut state = state(60, 12, None, true);
    state.preview = vec!["fn main() {}".to_owned()];
    let lines = screen(&render(&state));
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
    let lines = screen(&render(&state));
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
    let state = state(60, 4, None, true);
    assert_eq!(layout(60, 4, false, true).preview, None);
    assert_eq!(render(&state).lines.len(), 4);
}

#[test]
fn long_rows_are_cut_with_an_ellipsis() {
    let mut state = state(12, 3, None, false);
    state.rows = vec![row("a/very/long/path.rs", &[])];
    let lines = screen(&render(&state));
    assert_eq!(lines[1], "> a/very/lo…");
}

#[test]
fn wide_characters_never_overflow() {
    let mut state = state(9, 3, None, false);
    state.rows = vec![row("中文中文中文", &[])];
    let line = &screen(&render(&state))[1];
    assert_eq!(line.width(), 9);
    assert!(line.contains('…'));
}
