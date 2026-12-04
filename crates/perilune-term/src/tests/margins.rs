//! Mode 69, DECLRMM: left and right margins, set by `CSI left ; right s` while the mode is
//! on, which confine writing, cursor moves and scrolling to the columns between them.

use alacritty_terminal::term::Margins;

use super::*;

const ON: &str = "\x1b[?69h";
const FILLED: &str = "aaaaaa\r\nbbbbbb\r\ncccccc";

fn fed(columns: usize, lines: usize, text: &str) -> Screen<VoidListener> {
    let mut screen = screen(columns, lines);
    screen.feed(text.as_bytes(), |_, _, _| {});
    screen
}

fn margins(left: usize, right: usize) -> Option<Margins> {
    Some(Margins {
        left: Column(left),
        right: Column(right),
    })
}

fn cursor(screen: &Screen<VoidListener>) -> (i32, usize) {
    let point = screen.term().grid().cursor.point;
    (point.line.0, point.column.0)
}

fn replies(text: &str) -> Vec<String> {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(10, 5), Config::default(), listener.clone());
    screen.feed(text.as_bytes(), |_, _, _| {});
    listener.0.lock().unwrap().clone()
}

#[test]
fn margins_are_set_only_while_mode_69_is_on_and_otherwise_the_cursor_is_saved() {
    let off = fed(10, 3, "\x1b[2;5H\x1b[3;6s\x1b[H\x1b[u");
    assert_eq!(off.term().margins(), None);
    assert_eq!(cursor(&off), (1, 4), "CSI s saved the cursor");

    let mut on = fed(10, 3, &format!("\x1b[2;5H{ON}\x1b[3;6s"));
    assert_eq!(on.term().margins(), margins(2, 5));
    assert_eq!(cursor(&on), (0, 0), "setting margins sends the cursor home");

    on.feed(b"\x1b[s", |_, _, _| {});
    assert_eq!(on.term().margins(), None, "no values span the line");
    on.feed(b"\x1b[3;6s\x1b[?69l", |_, _, _| {});
    assert_eq!(on.term().margins(), None, "leaving the mode clears them");
}

#[test]
fn margins_that_do_not_span_two_columns_are_ignored() {
    let screen = fed(10, 3, &format!("{ON}\x1b[3;6s\x1b[6;6s\x1b[7;3s"));
    assert_eq!(screen.term().margins(), margins(2, 5));
    let wide = fed(10, 3, &format!("{ON}\x1b[3;99s"));
    assert_eq!(
        wide.term().margins(),
        margins(2, 9),
        "the right one stops at the edge"
    );
}

#[test]
fn text_wraps_from_the_right_margin_to_the_left_one() {
    let screen = fed(10, 3, &format!("{ON}\x1b[3;6sabcdefgh"));
    assert_eq!(text_of(&screen), ["abcdef", "  gh", ""]);
    assert!(
        !screen.term().grid()[Line(0)][Column(9)]
            .flags
            .contains(Flags::WRAPLINE),
        "the row did not run to the edge, so it does not wrap"
    );

    let outside = fed(10, 3, &format!("{ON}\x1b[3;6s\x1b[1;8Habcde"));
    assert_eq!(
        text_of(&outside),
        ["       abc", "  de", ""],
        "right of the margin, text runs to the edge"
    );
}

#[test]
fn a_wide_character_that_does_not_fit_before_the_right_margin_goes_on() {
    let screen = fed(10, 3, &format!("{ON}\x1b[3;6s\x1b[1;6H中"));
    assert_eq!(text_of(&screen), ["", "  中", ""]);
}

#[test]
fn inserting_pushes_text_only_as_far_as_the_right_margin() {
    let screen = fed(8, 1, &format!("abcdefgh{ON}\x1b[3;6s\x1b[4h\x1b[1;3HXY"));
    assert_eq!(text_of(&screen), ["abXYcdgh"]);
}

#[test]
fn the_cursor_stops_at_the_margins_it_is_between() {
    let mut screen = fed(10, 3, &format!("{ON}\x1b[3;6s"));
    let mut after = |text: &str| {
        screen.feed(text.as_bytes(), |_, _, _| {});
        cursor(&screen).1
    };
    assert_eq!(after("\x1b[1;4H\x1b[9D"), 2);
    assert_eq!(after("\x1b[9C"), 5);
    assert_eq!(after("\r"), 2);
    assert_eq!(after("\x08"), 2);
    assert_eq!(after("\t"), 5, "a tab stops at the right margin");
    assert_eq!(
        after("\x1b[1;1H\r"),
        0,
        "left of the margin, CR goes to the edge"
    );
    assert_eq!(after("\x1b[1;8H\x1b[9C"), 9);
    assert_eq!(after("\x1b[9D"), 2);
    assert_eq!(after("\x1b[1;4H\x1b[3I"), 5, "CHT");
    assert_eq!(after("\x1b[2E"), 2, "CNL goes to the left margin");
}

#[test]
fn origin_mode_addresses_columns_from_the_left_margin() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(10, 5), Config::default(), listener.clone());
    let mut at = |text: &str| {
        screen.feed(text.as_bytes(), |_, _, _| {});
        cursor(&screen)
    };
    assert_eq!(at(&format!("\x1b[2;4r\x1b[?6h{ON}\x1b[3;6s")), (1, 2));
    assert_eq!(at("\x1b[2;9H"), (2, 5), "clamped to the right margin");
    assert_eq!(at("\x1b[2G"), (2, 3));
    assert_eq!(at("\x1b[3d"), (3, 3), "VPA keeps the column");
    assert_eq!(at("\r"), (3, 2));
    at("\x1b[1;2H\x1b[6n\x1b[?6n");
    assert_eq!(
        *listener.0.lock().unwrap(),
        ["\x1b[1;2R", "\x1b[?1;2;1R"],
        "reports count from the margins"
    );
}

#[test]
fn a_line_feed_at_the_bottom_scrolls_only_between_the_margins() {
    let mut screen = fed(6, 3, &format!("{FILLED}{ON}\x1b[2;4s\x1b[3;2H\n"));
    assert_eq!(text_of(&screen), ["abbbaa", "bcccbb", "c   cc"]);
    assert_eq!(cursor(&screen), (2, 1));
    assert_eq!(screen.term().grid().history_size(), 0);

    screen.feed(b"\x1b[3;6H\n", |_, _, _| {});
    assert_eq!(
        text_of(&screen),
        ["abbbaa", "bcccbb", "c   cc"],
        "outside the margins nothing scrolls"
    );
    assert_eq!(cursor(&screen), (2, 5));
}

#[test]
fn a_reverse_index_at_the_top_scrolls_only_between_the_margins() {
    let screen = fed(6, 3, &format!("{FILLED}{ON}\x1b[2;4s\x1b[1;2H\x1bM"));
    assert_eq!(text_of(&screen), ["a   aa", "baaabb", "cbbbcc"]);
    let outside = fed(6, 3, &format!("{FILLED}{ON}\x1b[2;4s\x1b[1;6H\x1bM"));
    assert_eq!(text_of(&outside), ["aaaaaa", "bbbbbb", "cccccc"]);
}

#[test]
fn scrolling_moves_the_text_between_the_margins_and_leaves_the_cursor() {
    let mut screen = fed(6, 3, &format!("{FILLED}{ON}\x1b[2;4s\x1b[2;6H\x1b[S"));
    assert_eq!(text_of(&screen), ["abbbaa", "bcccbb", "c   cc"]);
    assert_eq!(cursor(&screen), (1, 5));
    screen.feed(b"\x1b[2T", |_, _, _| {});
    assert_eq!(text_of(&screen), ["a   aa", "b   bb", "cbbbcc"]);
}

#[test]
fn lines_are_inserted_and_deleted_between_the_margins() {
    let mut screen = fed(6, 3, &format!("{FILLED}{ON}\x1b[2;4s\x1b[2;3H\x1b[L"));
    assert_eq!(text_of(&screen), ["aaaaaa", "b   bb", "cbbbcc"]);
    assert_eq!(
        cursor(&screen),
        (1, 1),
        "the cursor goes to the left margin"
    );
    screen.feed(b"\x1b[M", |_, _, _| {});
    assert_eq!(text_of(&screen), ["aaaaaa", "bbbbbb", "c   cc"]);
    screen.feed(b"\x1b[2;6H\x1b[L\x1b[M", |_, _, _| {});
    assert_eq!(
        text_of(&screen),
        ["aaaaaa", "bbbbbb", "c   cc"],
        "outside the margins nothing moves"
    );
}

#[test]
fn characters_are_inserted_and_deleted_between_the_margins() {
    let mut screen = fed(8, 1, &format!("abcdefgh{ON}\x1b[3;6s\x1b[1;3H\x1b[2@"));
    assert_eq!(text_of(&screen), ["ab  cdgh"]);
    screen.feed(b"\x1b[3P", |_, _, _| {});
    assert_eq!(text_of(&screen), ["abd   gh"]);
    screen.feed(b"\x1b[1;8H\x1b[@\x1b[P", |_, _, _| {});
    assert_eq!(
        text_of(&screen),
        ["abd   gh"],
        "outside the margins nothing moves"
    );
}

#[test]
fn deleting_more_characters_than_are_left_blanks_only_from_the_cursor() {
    let screen = fed(10, 1, "abcdefghij\x1b[1;9H\x1b[5P");
    assert_eq!(text_of(&screen), ["abcdefgh"]);
}

#[test]
fn a_wide_character_cut_by_a_margin_is_cleared_as_the_text_between_scrolls() {
    let screen = fed(6, 2, &format!("中文中\r\nabcdef{ON}\x1b[2;3s\x1b[2;2H\n"));
    assert_eq!(text_of(&screen), [" bc 中", "a  def"]);
}

#[test]
fn a_wide_character_cut_by_inserting_or_deleting_characters_is_cleared() {
    // Deleting pulls its first half away from the second, past the right margin.
    let deleted = fed(10, 1, &format!("abcde中gh{ON}\x1b[3;6s\x1b[1;3H\x1b[P"));
    assert_eq!(text_of(&deleted), ["abde   gh"]);
    let from_second_half = fed(10, 1, &format!("a中defgh{ON}\x1b[3;6s\x1b[1;3H\x1b[P"));
    assert_eq!(text_of(&from_second_half), ["a def gh"]);
    // Inserting pushes its second half out past the right margin.
    let inserted = fed(10, 1, &format!("abc中fgh{ON}\x1b[3;6s\x1b[1;3H\x1b[2@"));
    assert_eq!(text_of(&inserted), ["ab  c gh"]);
}

#[test]
fn writing_outside_the_margins_in_insert_mode_pushes_nothing() {
    let screen = fed(10, 1, &format!("abcdefghij{ON}\x1b[4;7s\x1b[4h\x1b[1;2HX"));
    assert_eq!(text_of(&screen), ["aXcdefghij"]);
}

#[test]
fn a_back_tab_with_no_stop_before_it_goes_to_the_left_margin_or_the_edge() {
    let origin = fed(20, 1, &format!("\x1b[?6h{ON}\x1b[3;20s\x1b[3G\x1b[Z"));
    assert_eq!(cursor(&origin), (0, 2));
    let cleared = fed(20, 1, "\x1b[3g\x1b[1;6H\x1b[Z");
    assert_eq!(cursor(&cleared), (0, 0));
}

#[test]
fn text_wrapping_to_a_left_margin_past_the_first_column_reads_back_the_same() {
    let mut original = fed(6, 2, &format!("{ON}\x1b[2;6sabc中文"));
    assert_eq!(text_of(&original), ["abc中", " 文"]);
    let copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn screen_alignment_or_a_column_mode_change_clears_the_margins() {
    for clear in ["\x1b#8", "\x1b[?3h"] {
        let screen = fed(10, 3, &format!("{ON}\x1b[3;6s{clear}"));
        assert_eq!(screen.term().margins(), None, "{clear:?}");
        assert!(screen.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
    }
}

#[test]
fn mode_69_and_the_margins_are_reported() {
    assert_eq!(
        replies(&format!(
            "\x1b[?69$p\x1bP$qs\x1b\\{ON}\x1b[?69$p\x1b[3;6s\x1bP$qs\x1b\\"
        )),
        [
            "\x1b[?69;2$y",
            "\x1bP1$r1;10s\x1b\\",
            "\x1b[?69;1$y",
            "\x1bP1$r3;6s\x1b\\",
        ]
    );
}

#[test]
fn a_reset_or_a_resize_clears_the_margins() {
    let mut screen = fed(10, 3, &format!("{ON}\x1b[3;6s"));
    screen.resize(TermSize::new(12, 3));
    assert_eq!(screen.term().margins(), None);
    assert!(screen.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
    screen.feed(b"\x1b[3;6s\x1bc", |_, _, _| {});
    assert_eq!(screen.term().margins(), None);
    assert!(!screen.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
}

#[test]
fn margins_set_inside_a_synchronized_update_land_in_order() {
    let mut screen = fed(10, 3, &format!("\x1b[?2026h{ON}\x1b[3;6sabcdefgh"));
    assert!(screen.sync_deadline().is_some(), "the update is still held");
    assert_eq!(text_of(&screen), ["", "", ""]);
    screen.feed(b"\x1b[?2026l", |_, _, _| {});
    assert_eq!(text_of(&screen), ["abcdef", "  gh", ""]);
}

#[test]
fn margins_come_back_on_reattach() {
    let text = format!("{FILLED}\x1b[2;3r\x1b[?6h{ON}\x1b[2;4s\x1b[2;3Hx");
    let mut original = fed(6, 3, &text);
    let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    assert_eq!(copy.term().margins(), original.term().margins());
    assert!(copy.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
    let grid = |screen: &Screen<VoidListener>| {
        let cursor = &screen.term().grid().cursor;
        (cursor.point, cursor.input_needs_wrap)
    };
    assert_eq!(
        grid(&copy),
        grid(&original),
        "waiting to wrap at the margin"
    );
    both([&mut original, &mut copy], b"z\n\x1b[1;1Hw");
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn a_cursor_restored_outside_the_region_in_origin_mode_comes_back_there() {
    // Saved in origin mode before the region and margins were set around it.
    let saved = format!("{FILLED}\x1b[?6h\x1b[3;6H\x1b7{ON}\x1b[2;4s\x1b[1;2r\x1b8");
    for written in ["", "z"] {
        let mut original = fed(6, 3, &format!("{saved}{written}"));
        assert_eq!(cursor(&original), (2, 5));
        let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
        let state = |screen: &Screen<VoidListener>| {
            let cursor = &screen.term().grid().cursor;
            let mode = *screen.term().mode();
            (
                cursor.point,
                cursor.input_needs_wrap,
                mode.contains(TermMode::ORIGIN),
            )
        };
        assert_eq!(state(&copy), state(&original), "{written:?}");
        both([&mut original, &mut copy], b"w\x1b[1;1Hy");
        assert_eq!(text_of(&copy), text_of(&original), "{written:?}");
    }
}

#[test]
fn a_snapshot_reads_back_the_same_where_margins_were_left_on() {
    let mut original = fed(6, 3, FILLED);
    let bytes = original.snapshot(SnapshotOptions { scrollback: false });
    let mut reused = fed(6, 3, &format!("{ON}\x1b[2;4s"));
    reused.feed(&bytes, |_, _, _| {});
    assert_eq!(text_of(&reused), text_of(&original));
    assert_eq!(reused.term().margins(), None);
    assert!(!reused.term().mode().contains(TermMode::LEFT_RIGHT_MARGINS));
}

#[test]
fn a_window_beside_another_scrolls_as_neovim_scrolls_it() {
    // The region and margins around the window, its top left corner, a deleted line, then
    // both back to the whole screen.
    let text = format!("{FILLED}\x1b[1;3r{ON}\x1b[1;3s\x1b[1;1H\x1b[M\x1b[r\x1b[1;6s\x1b[?69l");
    let screen = fed(6, 3, &text);
    assert_eq!(text_of(&screen), ["bbbaaa", "cccbbb", "   ccc"]);
    assert_eq!(screen.term().margins(), None);
    assert_eq!(screen.term().grid().history_size(), 0);
}
