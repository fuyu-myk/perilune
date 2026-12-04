//! A program's saved cursor (DECSC) through a snapshot: ESC 8 after a reattach brings back
//! what it would have brought back before.

use super::*;

/// The screen fed `input`, and its copy from a snapshot.
fn copied(input: &[u8]) -> [Screen<VoidListener>; 2] {
    let mut original = screen(20, 6);
    original.feed(input, |_, _, _| {});
    let copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    [original, copy]
}

fn assert_same_cursors(original: &Screen<VoidListener>, copy: &Screen<VoidListener>) {
    let (original, copy) = (original.term(), copy.term());
    assert_eq!(copy.grid().saved_cursor, original.grid().saved_cursor);
    assert_eq!(copy.grid().cursor, original.grid().cursor);
    assert_eq!(*copy.mode(), *original.mode());
}

#[test]
fn the_saved_cursor_comes_back_where_it_was_saved() {
    let [mut original, mut copy] = copied(b"\x1b[3;5H\x1b7\x1b[6;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8");
    let point = copy.term().grid().cursor.point;
    assert_eq!((point.line.0, point.column.0), (2, 4));
}

#[test]
fn it_comes_back_in_the_colours_it_was_saved_in() {
    let [mut original, mut copy] = copied(b"\x1b[1;31m\x1b[3;5H\x1b7\x1b[0;32m\x1b[6;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8x");
    let cell = |screen: &Screen<VoidListener>| screen.term().grid()[Line(2)][Column(4)].clone();
    assert_eq!(cell(&copy), cell(&original));
}

#[test]
fn it_comes_back_waiting_to_wrap() {
    let [mut original, mut copy] = copied(b"\x1b[1;20Hx\x1b7\x1b[6;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8y");
    assert_eq!(text_of(&copy), text_of(&original));
    assert!(text_of(&copy)[1].starts_with('y'));
}

#[test]
fn it_comes_back_with_its_character_sets() {
    let [mut original, mut copy] = copied(b"\x1b(0\x1b7\x1b(B\x1b[6;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"q\x1b8q");
    assert_eq!(text_of(&copy), text_of(&original));
    assert!(text_of(&copy)[0].starts_with('─'));
    assert!(text_of(&copy)[5].starts_with('q'));
}

#[test]
fn it_comes_back_with_origin_mode() {
    let [mut original, mut copy] = copied(b"\x1b[?6h\x1b7\x1b[?6l\x1b[3;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8");
    assert!(copy.term().mode().contains(TermMode::ORIGIN));
}

#[test]
fn a_full_screen_program_keeps_the_cursor_it_saved() {
    let [mut original, mut copy] = copied(b"\x1b[?1049h\x1b[2;3H\x1b7\x1b[5;1H");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8");
    let point = copy.term().grid().cursor.point;
    assert_eq!((point.line.0, point.column.0), (1, 2));
}

#[test]
fn the_screen_under_a_full_screen_program_gets_its_cursor_back_in_its_colours() {
    let [mut original, mut copy] = copied(b"\x1b[1;31m\x1b[4;6H\x1b[?1049h\x1b[0m\x1b[1;1H");
    assert_eq!(
        copy.term().inactive_grid().saved_cursor,
        original.term().inactive_grid().saved_cursor
    );
    assert_eq!(
        copy.term().inactive_grid().cursor,
        original.term().inactive_grid().cursor
    );
    both([&mut original, &mut copy], b"\x1b[?1049lx");
    assert_same_cursors(&original, &copy);
    let cell = |screen: &Screen<VoidListener>| screen.term().grid()[Line(3)][Column(5)].clone();
    assert_eq!(cell(&copy), cell(&original));
}

#[test]
fn a_snapshot_saves_no_cursor_when_none_was_saved() {
    let mut screen = screen(20, 6);
    screen.feed(b"\x1b[3;5Hhello", |_, _, _| {});
    let snapshot = screen.snapshot(SnapshotOptions { scrollback: false });
    let text = String::from_utf8_lossy(&snapshot);
    assert!(!text.contains("\x1b7"), "{text:?}");
}

#[test]
fn line_drawing_still_on_stays_on() {
    let [mut original, mut copy] = copied(b"\x1b(0");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"q");
    assert!(text_of(&copy)[0].starts_with('─'));
}

#[test]
fn the_screen_under_mode_47_keeps_the_cursor_saved_on_it() {
    let [mut original, mut copy] = copied(b"\x1b[2;2H\x1b7\x1b[5;5H\x1b[?47h");
    assert_eq!(
        copy.term().inactive_grid().saved_cursor,
        original.term().inactive_grid().saved_cursor
    );
    both([&mut original, &mut copy], b"\x1b[?47l\x1b8");
    assert_same_cursors(&original, &copy);
    let point = copy.term().grid().cursor.point;
    assert_eq!((point.line.0, point.column.0), (1, 1));
}

#[test]
fn it_survives_a_cursor_origin_mode_holds_outside_the_region() {
    // Saved above the region in origin mode, brought back, then moved down a row.
    let [mut original, mut copy] = copied(b"\x1b[?6h\x1b[2;3H\x1b7\x1b[4;6r\x1b8\x1b[B");
    assert_same_cursors(&original, &copy);
    both([&mut original, &mut copy], b"\x1b8");
    let point = copy.term().grid().cursor.point;
    assert_eq!((point.line.0, point.column.0), (1, 2));
}
