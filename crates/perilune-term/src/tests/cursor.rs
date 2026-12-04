//! The cursor as a VT100 and xterm move and report it, which vttest checks.

use super::*;

/// A 80x24 screen fed `input`, with what it wrote back.
fn fed(input: &[u8]) -> (Screen<VoidListener>, Vec<String>) {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(80, 24), Config::default(), listener.clone());
    screen.feed(input, |_, _, _| {});
    let replies = std::mem::take(&mut *listener.0.lock().unwrap());
    (screen, replies)
}

/// The cursor's line and column, from 0.
fn cursor_after(input: &[u8]) -> (i32, usize) {
    let (screen, _) = fed(input);
    let point = screen.term().grid().cursor.point;
    (point.line.0, point.column.0)
}

#[test]
fn in_origin_mode_moving_up_and_down_stops_at_the_margins() {
    // Rows 12 and 13 are the region; the cursor starts on its last row.
    let region = b"\x1b[?6h\x1b[12;13r\x1b[24B";
    assert_eq!(cursor_after(region), (12, 0));
    assert_eq!(cursor_after(&[&region[..], b"\x1b[24A"].concat()), (11, 0));
    assert_eq!(cursor_after(&[&region[..], b"\x1b[1A"].concat()), (11, 0));
    assert_eq!(cursor_after(&[&region[..], b"\x1b[1F"].concat()), (11, 0));
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[2A\x1b[1E"].concat()),
        (12, 0)
    );
}

#[test]
fn moving_up_or_down_from_inside_a_region_stops_at_its_margins_without_origin_mode() {
    let region = b"\x1b[5;10r";
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[7;3H\x1b[20A"].concat()),
        (4, 2)
    );
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[7;3H\x1b[20B"].concat()),
        (9, 2)
    );
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[7;3H\x1b[20F"].concat()),
        (4, 0)
    );
    // From above the region, up goes to the top of the screen and down to its last row.
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[2;3H\x1b[20A"].concat()),
        (0, 2)
    );
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[2;3H\x1b[20B"].concat()),
        (9, 2)
    );
    // From below it, down goes to the bottom of the screen and up to its first row.
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[15;3H\x1b[20B"].concat()),
        (23, 2)
    );
    assert_eq!(
        cursor_after(&[&region[..], b"\x1b[15;3H\x1b[20A"].concat()),
        (4, 2)
    );
}

#[test]
fn in_origin_mode_moving_along_the_line_keeps_the_cursor_on_it() {
    assert_eq!(cursor_after(b"\x1b[?6h\x1b[12;13r\x1b[5G"), (11, 4));
    assert_eq!(cursor_after(b"\x1b[?6h\x1b[12;13r\x1b[5`"), (11, 4));
}

#[test]
fn in_origin_mode_the_cursor_is_reported_from_the_top_of_the_region() {
    let (_, replies) = fed(b"\x1b[?6h\x1b[4;18r\x1b[2;5H\x1b[6n");
    assert_eq!(replies, ["\x1b[2;5R"]);
    let (_, replies) = fed(b"\x1b[4;18r\x1b[2;5H\x1b[6n");
    assert_eq!(replies, ["\x1b[2;5R"]);
}

#[test]
fn inserting_or_deleting_lines_puts_the_cursor_at_the_start_of_its_line() {
    assert_eq!(cursor_after(b"\x1b[7;8H\x1b[1L"), (6, 0));
    assert_eq!(cursor_after(b"\x1b[7;8H\x1b[1M"), (6, 0));
    // Outside the scrolling region nothing happens, so the cursor stays.
    assert_eq!(cursor_after(b"\x1b[5;10r\x1b[15;8H\x1b[1L"), (14, 7));
    assert_eq!(cursor_after(b"\x1b[5;10r\x1b[15;8H\x1b[1M"), (14, 7));
}

#[test]
fn the_extended_cursor_report_adds_the_page() {
    let (_, replies) = fed(b"\x1b[3;5H\x1b[?6n");
    assert_eq!(replies, ["\x1b[?3;5;1R"]);
    let (_, replies) = fed(b"\x1b[?6h\x1b[4;18r\x1b[2;5H\x1b[?6n");
    assert_eq!(replies, ["\x1b[?2;5;1R"], "counted from the region's top");
}

#[test]
fn status_requests_are_answered_as_xterm_words_them() {
    let (_, replies) = fed(b"\x1b[1;4;31m\x1bP$qm\x1b\\");
    assert_eq!(replies, ["\x1bP1$r0;1;4;31m\x1b\\"]);
    let (_, replies) = fed(b"\x1bP$qm\x1b\\\x1b[3;10r\x1bP$qr\x1b\\\x1b[r\x1bP$qr\x1b\\");
    assert_eq!(
        replies,
        [
            "\x1bP1$r0m\x1b\\",
            "\x1bP1$r3;10r\x1b\\",
            "\x1bP1$r1;24r\x1b\\"
        ]
    );
    let (_, replies) = fed(b"\x1b[5 q\x1bP$q q\x1b\\\x1b[2 q\x1bP$q q\x1b\\");
    assert_eq!(replies, ["\x1bP1$r5 q\x1b\\", "\x1bP1$r2 q\x1b\\"]);
    let (_, replies) = fed(b"\x1bP$qx\x1b\\");
    assert_eq!(replies, ["\x1bP0$r\x1b\\"], "anything else is refused");
}

#[test]
fn a_region_off_the_screen_is_ignored_as_xterm_ignores_it() {
    let (screen, replies) = fed(b"\x1b[5;10r\x1b[7;3H\x1b[30;40r\x1bP$qr\x1b\\");
    assert_eq!(replies, ["\x1bP1$r5;10r\x1b\\"]);
    let point = screen.term().grid().cursor.point;
    assert_eq!(
        (point.line.0, point.column.0),
        (6, 2),
        "nor is the cursor sent home"
    );
}

#[test]
fn a_cursor_above_the_region_in_origin_mode_is_reported_on_its_first_row() {
    // Saved at the top with origin mode on, then restored after a lower region was set.
    let (screen, replies) = fed(b"\x1b[?6h\x1b7\x1b[5;10r\x1b8\x1b[6n\x1b[?6n");
    assert!(screen.term().mode().contains(TermMode::ORIGIN));
    assert_eq!(replies, ["\x1b[1;1R", "\x1b[?1;1;1R"]);
}

#[test]
fn saving_the_cursor_saves_origin_mode_with_it() {
    let (screen, replies) = fed(b"\x1b[3;4H\x1b7\x1b[5;10r\x1b[?6h\x1b8\x1b[6n");
    assert!(!screen.term().mode().contains(TermMode::ORIGIN));
    assert_eq!(
        replies,
        ["\x1b[3;4R"],
        "counted from the top of the screen again"
    );
    let (screen, _) = fed(b"\x1b[5;10r\x1b[?6h\x1b7\x1b[?6l\x1b8");
    assert!(screen.term().mode().contains(TermMode::ORIGIN));
}

#[test]
fn a_request_too_long_is_refused_and_ends_what_came_before_it() {
    let input = [&b"\x1b]2;title\x1bP$q"[..], &[b'x'; 40], b"\x1b\\hello"].concat();
    let (screen, replies) = fed(&input);
    assert_eq!(replies, ["\x1bP0$r\x1b\\"]);
    assert_eq!(screen.visible_lines()[0], "hello");
}

#[test]
fn the_alternate_screen_saves_origin_mode_as_decsc_does() {
    let origin = |input: &[u8]| {
        let (screen, _) = fed(input);
        screen.term().mode().contains(TermMode::ORIGIN)
    };
    assert!(!origin(
        b"\x1b[5;10r\x1b[?6h\x1b7\x1b8\x1b[?6l\x1b[?1049h\x1b[?1049l\x1b8"
    ));
    assert!(origin(b"\x1b[5;10r\x1b[?6h\x1b[?1049h\x1b[?1049l\x1b8"));
}

#[test]
fn leaving_the_alternate_screen_brings_back_origin_mode_as_decrc_does() {
    let origin = |input: &[u8]| {
        let (screen, _) = fed(input);
        screen.term().mode().contains(TermMode::ORIGIN)
    };
    assert!(
        !origin(b"\x1b[?1049h\x1b[5;10r\x1b[?6h\x1b[?1049l"),
        "turned on only by the full-screen program"
    );
    assert!(
        origin(b"\x1b[5;10r\x1b[?6h\x1b[?1049h\x1b[?6l\x1b[?1049l"),
        "on when it started"
    );
}
