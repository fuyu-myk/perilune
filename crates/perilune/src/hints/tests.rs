use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::{Screen, TermSize};

use super::*;
use crate::pane::PaneListener;

fn hints(columns: usize, text: &str) -> Vec<Hint> {
    let mut screen = Screen::new(
        TermSize::new(columns, 6),
        Config::default(),
        PaneListener::default(),
    );
    screen.feed(text.as_bytes(), |_, _, _| {});
    find(screen.term(), &crate::blocks::Shown::plain(screen.term()))
}

fn texts(hints: &[Hint]) -> Vec<(&str, Kind)> {
    hints
        .iter()
        .map(|hint| (hint.text.as_str(), hint.kind))
        .collect()
}

#[test]
fn links_paths_and_hashes_are_found_without_the_punctuation_after_them() {
    let found = hints(
        60,
        "See https://example.com/a/b. Edit src/lib.rs:12, then\r\nrevert 9e17aa3 and 1234567 (in ~/work/perilune).",
    );
    let mut shown = texts(&found);
    shown.sort_by_key(|(text, _)| *text);
    assert_eq!(
        shown,
        [
            ("9e17aa3", Kind::Hash),
            ("https://example.com/a/b", Kind::Url),
            ("src/lib.rs:12", Kind::Path),
            ("~/work/perilune", Kind::Path),
        ],
        "a link's own path is not a second hint, and a plain number is no hash"
    );
}

#[test]
fn a_link_wrapped_onto_the_next_line_is_one_hint() {
    let found = hints(20, "https://example.com/a/long/path");
    assert_eq!(
        texts(&found),
        [("https://example.com/a/long/path", Kind::Url)]
    );
    assert_eq!(found[0].end.line, Line(1));
}

#[test]
fn the_nearest_get_the_first_labels() {
    let found = hints(40, "one/a\r\ntwo/b\r\nthree/c");
    let labelled: Vec<(&str, &str)> = found
        .iter()
        .map(|hint| (hint.text.as_str(), hint.label.as_str()))
        .collect();
    assert_eq!(labelled, [("three/c", "a"), ("two/b", "s"), ("one/a", "d")]);
}

#[test]
fn labels_grow_to_two_letters_when_there_are_many() {
    assert_eq!(labels(3), ["a", "s", "d"]);
    let many = labels(30);
    assert!(many.iter().all(|label| label.len() == 2));
    let unique: std::collections::HashSet<_> = many.iter().collect();
    assert_eq!(unique.len(), 30);
}

#[test]
fn typing_narrows_the_labels_shown() {
    let state = HintsState {
        pane: PaneId::default(),
        hints: vec![
            Hint {
                start: Point::new(Line(0), Column(0)),
                end: Point::new(Line(0), Column(3)),
                text: "a/bc".into(),
                kind: Kind::Path,
                label: "as".into(),
            },
            Hint {
                start: Point::new(Line(1), Column(0)),
                end: Point::new(Line(1), Column(3)),
                text: "d/ef".into(),
                kind: Kind::Path,
                label: "da".into(),
            },
        ],
        typed: "a".into(),
    };
    assert_eq!(
        state.labels(),
        [(Point::new(Line(0), Column(0)), "s".to_owned())]
    );
    assert_eq!(state.ranges().len(), 1);
}
