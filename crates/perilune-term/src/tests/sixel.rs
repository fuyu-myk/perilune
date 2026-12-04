//! Sixel images placed through a screen.

use super::*;

/// A sixel image `width` by `height` pixels: one red column on a black background.
fn sixel(width: u32, height: u32) -> Vec<u8> {
    format!("\x1bP0;0;0q\"1;1;{width};{height}#1;2;100;0;0~\x1b\\").into_bytes()
}

fn cursor(screen: &Screen<VoidListener>) -> (i32, usize) {
    let point = screen.term().grid().cursor.point;
    (point.line.0, point.column.0)
}

/// Where each image's placeholders start and how many cells they cover.
fn first_slots(screen: &Screen<VoidListener>) -> Vec<(i32, usize)> {
    let grid = screen.term().grid();
    let mut found = Vec::new();
    for line in 0..grid.screen_lines() as i32 {
        if let Some(column) = (0..grid.columns())
            .find(|column| grid[Line(line)][Column(*column)].c == placeholder::PLACEHOLDER)
        {
            found.push((line, column));
        }
    }
    found
}

#[test]
fn an_image_goes_at_the_cursor_which_ends_on_its_last_row_where_it_started() {
    let mut screen = screen(20, 6);
    screen.set_cell_size(10, 20);
    screen.feed(b"> ", |_, _, _| {});
    screen.feed(&sixel(30, 40), |_, _, _| {});
    let slots = placeholder_slots(&screen);
    assert_eq!(slots.len(), 6, "3 columns by 2 rows");
    assert_eq!(first_slots(&screen), [(0, 2), (1, 2)]);
    assert_eq!(
        cursor(&screen),
        (1, 2),
        "as xterm, foot and WezTerm leave it"
    );
    let image = screen.images().get(slots[0].image).unwrap();
    assert_eq!((image.data.width, image.data.height), (30, 40));
    screen.feed(b"\r\nnext", |_, _, _| {});
    assert_eq!(
        text_of(&screen)[2],
        "next",
        "one line feed clears the image"
    );
}

#[test]
fn an_image_in_origin_mode_lines_up_under_its_first_column_between_margins() {
    let mut screen = screen(20, 6);
    screen.set_cell_size(10, 20);
    screen.feed(b"\x1b[?6h\x1b[?69h\x1b[5;15s\x1b[1;1H", |_, _, _| {});
    screen.feed(&sixel(10, 40), |_, _, _| {});
    let slots = first_slots(&screen);
    assert!(slots.len() > 1, "{slots:?}");
    assert!(slots.iter().all(|&(_, column)| column == 4), "{slots:?}");
    assert_eq!(cursor(&screen).1, 4);
}

#[test]
fn an_image_reaching_past_the_last_row_scrolls_the_screen() {
    let mut screen = screen(20, 4);
    screen.set_cell_size(10, 20);
    screen.feed(b"top\x1b[4;5H", |_, _, _| {});
    screen.feed(&sixel(20, 60), |_, _, _| {});
    assert_eq!(first_slots(&screen), [(1, 4), (2, 4), (3, 4)]);
    assert_eq!(cursor(&screen), (3, 4));
    assert_eq!(
        screen.visible_lines()[0],
        "",
        "the first line scrolled away"
    );
}

#[test]
fn an_image_with_no_pixels_places_nothing_and_leaves_the_cursor() {
    let mut screen = screen(20, 4);
    screen.set_cell_size(10, 20);
    screen.feed(b"ab\x1bPq\"1;1;30;40\x1b\\cd", |_, _, _| {});
    assert!(placeholder_slots(&screen).is_empty());
    assert_eq!(text_of(&screen)[0], "abcd");
}

#[test]
fn images_come_back_from_a_snapshot_with_their_pixels() {
    let mut original = screen(20, 6);
    original.set_cell_size(10, 20);
    original.feed(&sixel(30, 40), |_, _, _| {});
    let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    let slots = placeholder_slots(&copy);
    assert_eq!(slots.len(), 6);
    let received = copy
        .images()
        .get(slots[0].image)
        .expect("the image came along");
    assert_eq!((received.columns, received.rows), (3, 2));
    let sent = original.take_unpack_queue();
    let arrived = copy.take_unpack_queue();
    for image in [&sent[0], &arrived[0]] {
        image.unpack();
    }
    let pixels = |image: &std::sync::Arc<ImageData>| image.pixels().map(|pixels| pixels.to_vec());
    assert!(pixels(&arrived[0]) == pixels(&sent[0]), "the same pixels");
    assert_eq!(
        pixels(&arrived[0]).map(|pixels| pixels.len()),
        Some(30 * 40 * 4)
    );
}

#[test]
fn sixel_display_mode_is_not_supported_and_changes_nothing() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.set_cell_size(10, 20);
    screen.feed(b"\x1b[?80h\x1b[3;4H", |_, _, _| {});
    screen.feed(&sixel(10, 20), |_, _, _| {});
    assert_eq!(first_slots(&screen), [(2, 3)]);
    screen.feed(b"\x1b[?80$p", |_, _, _| {});
    assert_eq!(*listener.0.lock().unwrap(), ["\x1b[?80;0$y"]);
}

fn replies(chunks: &[&[u8]]) -> Vec<String> {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.set_cell_size(10, 20);
    for chunk in chunks {
        screen.feed(chunk, |_, _, _| {});
    }
    std::mem::take(&mut *listener.0.lock().unwrap())
}

#[test]
fn device_attributes_report_sixel_once_and_well_formed() {
    let reply = "\x1b[?62;4;22;52c";
    assert_eq!(replies(&[b"\x1b[c"]), [reply]);
    assert_eq!(replies(&[b"\x1b[0c\x1bZ"]), [reply, reply]);
    assert_eq!(
        replies(&[b"\x1b", b"[", b"c"]),
        [reply],
        "split across reads"
    );
    assert_eq!(
        replies(&[b"\x1b[>c"]).len(),
        1,
        "secondary attributes as before"
    );
}

#[test]
fn device_attributes_wait_for_replies_held_in_a_synchronized_update() {
    assert_eq!(
        replies(&[b"\x1b[?2026h\x1b[2;3H\x1b[6n\x1b[c"]),
        ["\x1b[2;3R", "\x1b[?62;4;22;52c"]
    );
}

#[test]
fn graphics_attributes_are_answered_from_the_screen_size() {
    assert_eq!(
        replies(&[b"\x1b[?1;1;0S\x1b[?2;1;0S"]),
        ["\x1b[?1;0;1024S", "\x1b[?2;0;200;120S"]
    );
}

#[test]
fn a_lifted_sequence_ends_an_unterminated_string_as_its_escape_would() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b]0;title\x1b[cafter", |_, _, _| {});
    assert_eq!(screen.visible_lines()[0], "after");
    assert_eq!(*listener.0.lock().unwrap(), ["\x1b[?62;4;22;52c"]);
}

#[test]
fn cell_size_replies_wait_for_replies_held_in_a_synchronized_update() {
    assert_eq!(
        replies(&[b"\x1b[?2026h\x1b[2;3H\x1b[6n\x1b[16t"]),
        ["\x1b[2;3R", "\x1b[6;20;10t"]
    );
}

#[test]
fn snapshots_pass_sixel_images_on_as_sent_without_unpacking_them() {
    let mut original = screen(80, 24);
    original.set_cell_size(10, 20);
    original.feed(b"\x1bPq\"1;1;8192;2048#1~\x1b\\", |_, _, _| {});
    let bytes = original.snapshot(SnapshotOptions { scrollback: false });
    assert!(bytes.len() < 64 * 1024, "{} bytes", bytes.len());
    let queued = original.take_unpack_queue();
    assert!(queued.iter().all(|image| !image.is_unpacked()));
    let mut copy = Screen::new(
        TermSize::new(80, 24),
        Config::default(),
        VoidListener::default(),
    );
    copy.feed(&bytes, |_, _, _| {});
    let slots = placeholder_slots(&copy);
    let image = copy
        .images()
        .get(slots[0].image)
        .expect("the image came along");
    assert_eq!((image.data.width, image.data.height), (8192, 2048));
    assert!(
        !image.data.is_unpacked(),
        "the copy unpacks it only to draw it"
    );
}
