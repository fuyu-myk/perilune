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
    let copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    let slots = placeholder_slots(&copy);
    assert_eq!(slots.len(), 6);
    let sent = original.images().get(placeholder_slots(&original)[0].image);
    let received = copy
        .images()
        .get(slots[0].image)
        .expect("the image came along");
    assert_eq!((received.columns, received.rows), (3, 2));
    assert_eq!(
        received.data.pixels().map(|pixels| &pixels[..]),
        sent.and_then(|image| image.data.pixels())
            .map(|pixels| &pixels[..])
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
