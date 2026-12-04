//! Mode 2027: characters that make one grapheme cluster share one cell, as wide as the
//! cluster's first character, or two cells for an emoji presentation or a flag.

use super::*;

const SET: &str = "\x1b[?2027h";
const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
const FLAG: &str = "\u{1F1FA}\u{1F1F8}";
const HEART: &str = "\u{2764}\u{FE0F}";

/// Each cell of the line with what it holds and how many columns it takes, trailing
/// blanks left out.
fn cells(screen: &Screen<VoidListener>, line: i32) -> Vec<(String, usize)> {
    let row = &screen.term().grid()[Line(line)];
    let mut cells: Vec<(String, usize)> = (0..screen.term().columns())
        .map(|column| &row[Column(column)])
        .filter(|cell| {
            !cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        })
        .map(|cell| {
            let mut text = String::from(cell.c);
            text.extend(cell.zerowidth().unwrap_or_default());
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            (text, width)
        })
        .collect();
    while cells.last().is_some_and(|(text, _)| text == " ") {
        cells.pop();
    }
    cells
}

fn fed(columns: usize, text: &str) -> Screen<VoidListener> {
    let mut screen = screen(columns, 3);
    screen.feed(text.as_bytes(), |_, _, _| {});
    screen
}

fn cell(text: &str, width: usize) -> (String, usize) {
    (text.to_owned(), width)
}

fn cursor(screen: &Screen<VoidListener>) -> (i32, usize, bool) {
    let cursor = &screen.term().grid().cursor;
    (
        cursor.point.line.0,
        cursor.point.column.0,
        cursor.input_needs_wrap,
    )
}

#[test]
fn a_family_joined_by_zero_width_joiners_is_one_wide_cell() {
    let screen = fed(10, &format!("{SET}{FAMILY}x"));
    assert_eq!(cells(&screen, 0), [cell(FAMILY, 2), cell("x", 1)]);
    assert_eq!(cursor(&screen), (0, 3, false));
}

#[test]
fn without_the_mode_each_wide_character_keeps_its_own_cell() {
    let screen = fed(10, &format!("{FAMILY}{FLAG}"));
    assert_eq!(
        cells(&screen, 0),
        [
            cell("\u{1F468}\u{200D}", 2),
            cell("\u{1F469}\u{200D}", 2),
            cell("\u{1F467}", 2),
            cell("\u{1F1FA}", 1),
            cell("\u{1F1F8}", 1),
        ]
    );
    let off = fed(10, &format!("{SET}\x1b[?2027l{FLAG}{HEART}"));
    assert_eq!(
        cells(&off, 0),
        [cell("\u{1F1FA}", 1), cell("\u{1F1F8}", 1), cell(HEART, 1)]
    );
}

#[test]
fn a_flag_is_one_wide_cell_and_a_third_indicator_starts_another() {
    let screen = fed(10, &format!("{SET}{FLAG}\u{1F1EA}x"));
    assert_eq!(
        cells(&screen, 0),
        [cell(FLAG, 2), cell("\u{1F1EA}", 1), cell("x", 1)]
    );
    assert_eq!(cursor(&screen), (0, 4, false));
}

#[test]
fn an_emoji_presentation_widens_a_narrow_character_and_moves_the_cursor_on() {
    let screen = fed(10, &format!("{SET}{HEART}x"));
    assert_eq!(cells(&screen, 0), [cell(HEART, 2), cell("x", 1)]);
    assert_eq!(cursor(&screen), (0, 3, false));

    let over = fed(10, &format!("{SET}abcd\r{HEART}"));
    assert_eq!(
        cells(&over, 0),
        [cell(HEART, 2), cell("c", 1), cell("d", 1)]
    );
    assert_eq!(cursor(&over), (0, 2, false));
}

#[test]
fn a_text_presentation_leaves_a_wide_character_wide() {
    let screen = fed(10, &format!("{SET}\u{1F468}\u{FE0E}x"));
    assert_eq!(
        cells(&screen, 0),
        [cell("\u{1F468}\u{FE0E}", 2), cell("x", 1)]
    );
}

#[test]
fn a_character_widened_at_the_margin_moves_to_the_next_line() {
    let screen = fed(4, &format!("{SET}abc{HEART}"));
    assert_eq!(
        cells(&screen, 0),
        [cell("a", 1), cell("b", 1), cell("c", 1)]
    );
    assert!(
        screen.term().grid()[Line(0)][Column(3)]
            .flags
            .contains(Flags::LEADING_WIDE_CHAR_SPACER | Flags::WRAPLINE)
    );
    assert_eq!(cells(&screen, 1), [cell(HEART, 2)]);
    assert_eq!(cursor(&screen), (1, 2, false));

    let unwrapped = fed(4, &format!("{SET}\x1b[?7labc{HEART}"));
    assert_eq!(
        cells(&unwrapped, 0),
        [cell("a", 1), cell("b", 1), cell("c", 1), cell(HEART, 1)],
        "with nowhere to go it stays narrow"
    );
}

#[test]
fn a_character_widened_into_the_last_column_waits_to_wrap() {
    let mut screen = fed(4, &format!("{SET}ab{HEART}"));
    assert_eq!(
        cells(&screen, 0),
        [cell("a", 1), cell("b", 1), cell(HEART, 2)]
    );
    assert_eq!(cursor(&screen), (0, 3, true));
    screen.feed(b"x", |_, _, _| {});
    assert_eq!(cells(&screen, 1), [cell("x", 1)]);
}

#[test]
fn a_cursor_move_ends_the_cluster() {
    let screen = fed(10, &format!("{SET}\u{1F468}\u{200D}\x1b[C\u{1F469}"));
    assert_eq!(
        cells(&screen, 0),
        [
            cell("\u{1F468}\u{200D}", 2),
            cell(" ", 1),
            cell("\u{1F469}", 2)
        ]
    );
}

#[test]
fn mode_2027_is_reported_and_reset_with_the_terminal() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(10, 2), Config::default(), listener.clone());
    screen.feed(
        b"\x1b[?2027$p\x1b[?2027h\x1b[?2027$p\x1bc\x1b[?2027$p",
        |_, _, _| {},
    );
    assert_eq!(
        *listener.0.lock().unwrap(),
        ["\x1b[?2027;2$y", "\x1b[?2027;1$y", "\x1b[?2027;2$y"]
    );
}

#[test]
fn clusters_and_the_mode_come_back_on_reattach() {
    let text = format!("{FLAG}{HEART}{SET}{FLAG}{HEART}{FAMILY}");
    let mut on = fed(20, &text);
    let again = round_trip(&mut on, SnapshotOptions { scrollback: false });
    assert_eq!(cells(&again, 0), cells(&on, 0));
    assert!(again.term().mode().contains(TermMode::GRAPHEME_CLUSTERS));

    let mut off = fed(20, &format!("{text}\x1b[?2027l"));
    let again = round_trip(&mut off, SnapshotOptions { scrollback: false });
    assert_eq!(cells(&again, 0), cells(&off, 0));
    assert!(!again.term().mode().contains(TermMode::GRAPHEME_CLUSTERS));
}

#[test]
fn a_cluster_waiting_to_wrap_comes_back_waiting() {
    let mut original = fed(4, &format!("{SET}ab{HEART}"));
    let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    assert_eq!(cursor(&copy), cursor(&original));
    both([&mut original, &mut copy], b"x");
    assert_eq!(cells(&copy, 0), cells(&original, 0));
    assert_eq!(cells(&copy, 1), cells(&original, 1));
}

#[test]
fn a_long_run_of_marks_stays_on_its_cell_past_the_cluster_limit() {
    let marks = "\u{301}".repeat(100);
    let screen = fed(10, &format!("{SET}a{marks}b"));
    assert_eq!(
        cells(&screen, 0),
        [cell(&format!("a{marks}"), 1), cell("b", 1)]
    );
}

#[test]
fn a_snapshot_reads_back_the_same_where_the_mode_was_left_on() {
    let mut original = fed(10, &format!("{HEART}x"));
    let bytes = original.snapshot(SnapshotOptions { scrollback: false });
    let mut reused = fed(10, SET);
    reused.feed(&bytes, |_, _, _| {});
    assert_eq!(cells(&reused, 0), cells(&original, 0));
    assert!(!reused.term().mode().contains(TermMode::GRAPHEME_CLUSTERS));
}
