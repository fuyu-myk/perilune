use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;

use super::*;

mod clusters;
mod cursor;
mod extent;
mod margins;
mod modes;
mod overline;
mod saved_cursor;
mod scheme;
mod sixel;

/// Collects what the screen would write back to the program.
#[derive(Clone, Default)]
struct VoidListener(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl EventListener for VoidListener {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            self.0.lock().unwrap().push(text);
        }
    }
}

fn screen(columns: usize, lines: usize) -> Screen<VoidListener> {
    Screen::new(
        TermSize::new(columns, lines),
        Config::default(),
        VoidListener::default(),
    )
}

fn text_of(screen: &Screen<VoidListener>) -> Vec<String> {
    let grid = screen.term().grid();
    (grid.topmost_line().0..=grid.bottommost_line().0)
        .map(|line| {
            let row = &grid[Line(line)];
            (0..grid.columns())
                .map(|col| &row[Column(col)])
                .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(|cell| cell.c)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

#[test]
fn the_version_is_reported_as_xterm_words_it() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    for chunk in [&b"\x1b[>q\x1b["[..], b">", b"0q"] {
        screen.feed(chunk, |_, _, _| {});
    }
    let reply = format!("\x1bP>|Perilune {}\x1b\\", env!("CARGO_PKG_VERSION"));
    assert_eq!(*listener.0.lock().unwrap(), [reply.clone(), reply]);
}

#[test]
fn rep_repeats_the_character_before_it_as_drawn() {
    let after = |input: &[u8]| {
        let mut screen = screen(20, 1);
        screen.feed(input, |_, _, _| {});
        text_of(&screen).remove(0)
    };
    assert_eq!(after(b"ab\x1b[3b"), "abbbb");
    assert_eq!(after(b"\x1b(0q\x1b[2b"), "───", "in line drawing");
    assert_eq!(after("中\x1b[2b".as_bytes()), "中中中", "two cells wide");
}

fn kitty_png(width: u32, height: u32) -> Vec<u8> {
    use base64::Engine as _;
    let png = graphics::encode_test_png(width, height);
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    format!("\x1b_Ga=T,f=100;{data}\x1b\\").into_bytes()
}

fn placeholder_slots(screen: &Screen<VoidListener>) -> Vec<placeholder::Slot> {
    let grid = screen.term().grid();
    let mut slots = Vec::new();
    for line in 0..grid.screen_lines() as i32 {
        let mut previous = None;
        for column in 0..grid.columns() {
            previous = placeholder::read(&grid[Line(line)][Column(column)], previous);
            slots.extend(previous);
        }
    }
    slots
}

#[test]
fn placed_images_become_placeholder_cells_and_text_continues_after_them() {
    let mut screen = screen(20, 6);
    screen.set_cell_size(10, 20);
    screen.feed(b"> ", |_, _, _| {});
    screen.feed(&kitty_png(30, 40), |_, _, _| {});
    screen.feed(b"after", |_, _, _| {});
    let slots = placeholder_slots(&screen);
    assert_eq!(slots.len(), 6, "3 columns by 2 rows");
    assert_eq!((slots[5].row, slots[5].column), (1, 2));
    let text = text_of(&screen);
    assert!(text[1].ends_with("after"), "{text:?}");
    assert!(screen.images().get(slots[0].image).is_some());
}

/// The pattern ratatui-image uses: a virtual placement, then one marked placeholder
/// per row followed by bare ones, with the id's high byte only on the first.
#[test]
fn virtual_placements_draw_where_the_program_puts_placeholders() {
    let mut screen = screen(20, 4);
    screen.set_cell_size(10, 20);
    let id: u32 = 0x3700_0009;
    let white = "/////////////////////w==";
    let transmit = format!("\x1b_Gq=2,i={id},a=T,U=1,f=32,t=d,s=2,v=2;{white}\x1b\\");
    screen.feed(transmit.as_bytes(), |_, _, _| {});
    let marks: String = [0, 0, 0x37]
        .map(|index| placeholder::diacritic(index).unwrap())
        .iter()
        .collect();
    let row = format!(
        "\x1b[38;2;0;0;9m{}{marks}{}\x1b[39m",
        placeholder::PLACEHOLDER,
        placeholder::PLACEHOLDER.to_string().repeat(3)
    );
    screen.feed(row.as_bytes(), |_, _, _| {});
    let slots = placeholder_slots(&screen);
    assert_eq!(slots.len(), 4);
    assert!(slots.iter().all(|slot| slot.image == id));
    assert_eq!(slots[3].column, 3);
    assert!(screen.images().get(id).is_some());
}

#[test]
fn cell_size_queries_are_answered_once_the_size_is_known() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), listener.clone());
    screen.feed(b"\x1b[16t", |_, _, _| {});
    assert!(listener.0.lock().unwrap().is_empty());
    screen.set_cell_size(9, 18);
    screen.feed(b"\x1b[16t", |_, _, _| {});
    assert_eq!(*listener.0.lock().unwrap(), ["\x1b[6;18;9t"]);
}

fn image_ids(screen: &Screen<VoidListener>) -> Vec<u32> {
    let mut ids: Vec<u32> = placeholder_slots(screen)
        .iter()
        .map(|slot| slot.image)
        .collect();
    ids.dedup();
    ids
}

#[test]
fn images_sent_after_a_reattach_never_replace_earlier_ones() {
    let mut host = screen(20, 8);
    host.set_cell_size(10, 20);
    host.feed(&kitty_png(20, 20), |_, _, _| {});
    let mut client = round_trip(&mut host, SnapshotOptions { scrollback: false });
    client.set_cell_size(10, 20);
    client.feed(b"\r\n", |_, _, _| {});
    client.feed(&kitty_png(30, 20), |_, _, _| {});
    let ids = image_ids(&client);
    assert_eq!(ids.len(), 2, "{ids:?}");
    let widths: Vec<u32> = ids
        .iter()
        .map(|id| client.images().get(*id).unwrap().data.width)
        .collect();
    assert_eq!(widths, [20, 30]);
}

#[test]
fn images_inside_a_synchronized_update_use_the_cursor_it_set() {
    let mut screen = screen(30, 6);
    screen.set_cell_size(10, 20);
    let mut bytes = b"\x1b[?2026h\x1b[2;21H\x1b[31m".to_vec();
    bytes.extend(kitty_png(30, 40));
    bytes.extend(b"X\x1b[?2026l");
    screen.feed(&bytes, |_, _, _| {});
    let grid = screen.term().grid();
    let first_column = |line: i32| {
        (0..grid.columns())
            .find(|column| grid[Line(line)][Column(*column)].c == placeholder::PLACEHOLDER)
    };
    assert_eq!(first_column(1), Some(20));
    assert_eq!(first_column(2), Some(20));
    let after = &grid[Line(2)][Column(23)];
    assert_eq!(after.c, 'X');
    assert_eq!(
        after.fg,
        alacritty_terminal::vte::ansi::Color::Named(alacritty_terminal::vte::ansi::NamedColor::Red)
    );
}

#[test]
fn snapshots_carry_images_from_the_screen_under_a_full_screen_program() {
    let mut original = screen(20, 6);
    original.set_cell_size(10, 20);
    original.feed(&kitty_png(20, 20), |_, _, _| {});
    original.feed(b"\x1b[?1049h", |_, _, _| {});
    let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    copy.feed(b"\x1b[?1049l", |_, _, _| {});
    let ids = image_ids(&copy);
    assert_eq!(ids.len(), 1);
    assert!(copy.images().get(ids[0]).is_some());
}

#[test]
fn keeping_the_cursor_leaves_the_programs_saved_cursor_alone() {
    let mut screen = screen(20, 6);
    screen.set_cell_size(10, 20);
    screen.feed(b"\x1b[3;5H\x1b7\x1b[1;1H", |_, _, _| {});
    let png = graphics::encode_test_png(20, 20);
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    screen.feed(
        format!("\x1b_Ga=T,f=100,C=1;{data}\x1b\\").as_bytes(),
        |_, _, _| {},
    );
    assert_eq!(screen.term().grid().cursor.point.line.0, 0);
    screen.feed(b"\x1b8", |_, _, _| {});
    let point = screen.term().grid().cursor.point;
    assert_eq!((point.line.0, point.column.0), (2, 4));
}

#[test]
fn attaching_mid_transfer_does_not_print_the_rest_as_text() {
    let mut host = screen(20, 4);
    host.set_cell_size(10, 20);
    let full = kitty_png(10, 10);
    let (first, rest) = full.split_at(full.len() / 2);
    host.feed(first, |_, _, _| {});
    let mut client = round_trip(&mut host, SnapshotOptions { scrollback: false });
    client.set_cell_size(10, 20);
    host.feed(rest, |_, _, _| {});
    client.feed(rest, |_, _, _| {});
    assert!(
        text_of(&client).iter().all(|line| !line.contains('=')),
        "{:?}",
        text_of(&client)
    );
    assert_eq!(image_ids(&client).len(), 1);
}

#[test]
fn pngs_wait_to_be_unpacked_and_raw_rgba_is_ready_at_once() {
    let mut screen = screen(20, 6);
    screen.set_cell_size(10, 20);
    screen.feed(&kitty_png(20, 20), |_, _, _| {});
    let queued = screen.take_unpack_queue();
    assert_eq!(queued.len(), 1);
    assert!(queued[0].pixels().is_none(), "reading output never unpacks");
    queued[0].unpack();
    assert_eq!(
        queued[0].pixels().map(|pixels| pixels.len()),
        Some(20 * 20 * 4)
    );
    assert!(screen.take_unpack_queue().is_empty());

    let white = "/////////////////////w==";
    screen.feed(
        format!("\x1b_Ga=T,f=32,s=2,v=2;{white}\x1b\\").as_bytes(),
        |_, _, _| {},
    );
    assert!(
        screen.take_unpack_queue().is_empty(),
        "raw RGBA needs no unpacking"
    );
}

#[test]
fn graphics_queries_are_answered_through_the_listener() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), listener.clone());
    screen.feed(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\", |_, _, _| {});
    assert_eq!(*listener.0.lock().unwrap(), ["\x1b_Gi=31;OK\x1b\\"]);
}

#[test]
fn snapshots_carry_the_images_their_placeholders_show() {
    let mut original = screen(20, 6);
    original.set_cell_size(10, 20);
    original.feed(&kitty_png(30, 40), |_, _, _| {});
    let copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
    let slots = placeholder_slots(&copy);
    assert_eq!(slots.len(), 6);
    let image = copy
        .images()
        .get(slots[0].image)
        .expect("the image came along");
    assert_eq!((image.data.width, image.columns, image.rows), (30, 3, 2));
}

/// Draws a two-line prompt the way fish does, with the clock padded to the right edge.
fn draw_prompt(screen: &mut Screen<VoidListener>, columns: usize, redraw: bool) {
    let clock = "12:00";
    let info = format!("~{}{clock}", " ".repeat(columns - 1 - clock.len()));
    let lead = if redraw { "\r\r\x1b[A\x1b[K" } else { "" };
    let bytes = format!("{lead}\x1b]133;A\x1b\\{info}\r\n\u{276f} \x1b]133;B\x1b\\\x1b[J\r\x1b[2C");
    screen.feed(bytes.as_bytes(), |_, _, _| {});
}

#[test]
fn resizing_at_a_prompt_lets_the_shell_redraw_it_cleanly() {
    let mut screen = screen(30, 6);
    screen.feed(b"earlier output\r\n", |_, _, _| {});
    draw_prompt(&mut screen, 30, false);
    for columns in [24, 18, 12, 20] {
        screen.resize(TermSize::new(columns, 6));
        draw_prompt(&mut screen, columns, true);
    }
    let text = text_of(&screen);
    assert_eq!(
        text.iter().filter(|line| line.starts_with('~')).count(),
        1,
        "{text:?}"
    );
    assert!(text.contains(&"earlier output".to_owned()), "{text:?}");
}

#[test]
fn resizing_while_a_command_runs_keeps_its_output() {
    let mut screen = screen(30, 6);
    draw_prompt(&mut screen, 30, false);
    screen.feed(
        b"\x1b]133;C\x1b\\\r\nbuilding the project now\r\n",
        |_, _, _| {},
    );
    screen.resize(TermSize::new(12, 6));
    let text = text_of(&screen).join("\n");
    assert!(text.contains("building th"), "{text}");
}

fn round_trip(
    original: &mut Screen<VoidListener>,
    options: SnapshotOptions,
) -> Screen<VoidListener> {
    let bytes = original.snapshot(options);
    let size = TermSize::new(original.term().columns(), original.term().screen_lines());
    let mut copy = Screen::new(size, Config::default(), VoidListener::default());
    copy.feed(&bytes, |_, _, _| {});
    copy
}

fn both(screens: [&mut Screen<VoidListener>; 2], bytes: &[u8]) {
    for screen in screens {
        screen.feed(bytes, |_, _, _| {});
    }
}

#[test]
fn tabs_survive_a_snapshot_as_tabs_in_their_colours() {
    let mut original = screen(20, 4);
    original.feed(
        b"a\tb\r\n\x1b[44m\tc\x1b[0m\r\none\r\ntwo\tthree\r\nfour",
        |_, _, _| {},
    );
    assert_eq!(original.term().grid()[Line(-1)][Column(1)].c, '\t');
    for scrollback in [false, true] {
        let copy = round_trip(&mut original, SnapshotOptions { scrollback });
        let cells = |screen: &Screen<VoidListener>| {
            let grid = screen.term().grid();
            let top = if scrollback { grid.topmost_line().0 } else { 0 };
            (top..grid.screen_lines() as i32)
                .flat_map(|line| (0..grid.columns()).map(move |col| (line, col)))
                .map(|(line, col)| {
                    let cell = &grid[Line(line)][Column(col)];
                    (line, col, cell.c, cell.bg)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(cells(&copy), cells(&original), "scrollback {scrollback}");
    }
}

#[test]
fn a_tab_in_the_last_column_survives_when_the_row_ends_there() {
    let mut original = screen(20, 4);
    original.feed(b"xxxxxxxxxxxxxxxxxxx\t\r\nnext", |_, _, _| {});
    assert_eq!(original.term().grid()[Line(0)][Column(19)].c, '\t');
    let copy = round_trip(&mut original, SnapshotOptions::default());
    assert_eq!(copy.term().grid()[Line(0)][Column(19)].c, '\t');
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn a_scroll_region_survives_a_snapshot() {
    let mut original = screen(10, 6);
    original.feed(
        b"\x1b[6;1Hstatus\x1b[1;5r\x1b[1;1Hone\r\ntwo\r\nthree\r\nfour\r\nfive",
        |_, _, _| {},
    );
    let mut copy = round_trip(&mut original, SnapshotOptions::default());
    both([&mut original, &mut copy], b"\r\nsix");
    assert_eq!(text_of(&copy), text_of(&original));
    let text = text_of(&copy);
    assert_eq!(text[text.len() - 2..], ["six", "status"], "{text:?}");
}

#[test]
fn the_cursor_returns_inside_the_region_in_origin_mode() {
    let mut original = screen(10, 6);
    original.feed(b"\x1b[2;5r\x1b[?6h\x1b[2;3Hab", |_, _, _| {});
    let mut copy = round_trip(&mut original, SnapshotOptions::default());
    assert_eq!(
        copy.term().grid().cursor.point,
        original.term().grid().cursor.point
    );
    both([&mut original, &mut copy], b"cd\x1b[1;1HX");
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn a_reset_or_resize_clears_the_region() {
    for undo in [&b"\x1bc"[..], b""] {
        let mut original = screen(10, 6);
        original.feed(b"\x1b[1;3r", |_, _, _| {});
        original.feed(undo, |_, _, _| {});
        if undo.is_empty() {
            original.resize(TermSize::new(10, 5));
        }
        original.feed(b"\x1b[5;1Hlast", |_, _, _| {});
        let mut copy = round_trip(&mut original, SnapshotOptions::default());
        both([&mut original, &mut copy], b"\r\nnext");
        assert_eq!(text_of(&copy), text_of(&original));
    }
}

#[test]
fn markers_are_reported_with_grid_state_at_that_point() {
    let mut screen = screen(20, 5);
    let mut lines_at_marker = Vec::new();
    screen.feed(b"one\r\ntwo\x1b]133;D;0\x07\r\nthree", |term, _, marker| {
        if let Some(marker) = marker {
            lines_at_marker.push((marker.clone(), term.grid().cursor.point.line.0));
        }
    });
    assert_eq!(
        lines_at_marker,
        vec![(
            Marker::CommandEnd {
                exit_code: Some(0),
                key: None
            },
            1
        )]
    );
}

#[test]
fn every_byte_is_handed_to_exactly_one_segment() {
    let mut screen = screen(20, 5);
    let input = b"a\x1b]133;C\x07b\x1b]133;D\x07c";
    let mut seen = Vec::new();
    screen.feed(input, |_, segment, _| seen.extend_from_slice(segment));
    assert_eq!(seen, input);
}

#[test]
fn snapshot_reproduces_text_colors_and_cursor() {
    let mut original = screen(20, 4);
    original.feed(
        b"\x1b[1;31mred\x1b[0m plain\r\n\x1b[38;2;1;2;3mrgb\x1b[0m \xe4\xb8\xad\xe6\x96\x87",
        |_, _, _| {},
    );
    let copy = round_trip(&mut original, SnapshotOptions::default());
    assert_eq!(text_of(&copy), text_of(&original));
    let cell = &copy.term().grid()[Line(0)][Column(0)];
    assert!(cell.flags.contains(Flags::BOLD));
    assert_eq!(cell.fg, original.term().grid()[Line(0)][Column(0)].fg);
    assert_eq!(
        copy.term().grid()[Line(1)][Column(0)].fg,
        original.term().grid()[Line(1)][Column(0)].fg
    );
    assert_eq!(
        copy.term().grid().cursor.point,
        original.term().grid().cursor.point
    );
}

#[test]
fn snapshot_preserves_soft_wraps() {
    let mut original = screen(5, 3);
    original.feed(b"abcdefgh", |_, _, _| {});
    let copy = round_trip(&mut original, SnapshotOptions::default());
    assert!(
        copy.term().grid()[Line(0)][Column(4)]
            .flags
            .contains(Flags::WRAPLINE)
    );
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn snapshot_replays_scrollback_when_asked() {
    let mut original = screen(10, 2);
    original.feed(b"1\r\n2\r\n3\r\n4", |_, _, _| {});
    let without = round_trip(&mut original, SnapshotOptions { scrollback: false });
    assert_eq!(text_of(&without), vec!["3", "4"]);
    let with = round_trip(&mut original, SnapshotOptions { scrollback: true });
    assert_eq!(text_of(&with), vec!["1", "2", "3", "4"]);
}

#[test]
fn snapshot_restores_modes() {
    let mut original = screen(10, 3);
    original.feed(
        b"\x1b[?2004h\x1b[?1h\x1b[?1000h\x1b[?1006h\x1b[?25l\x1b[5 q",
        |_, _, _| {},
    );
    let copy = round_trip(&mut original, SnapshotOptions::default());
    let wanted = TermMode::BRACKETED_PASTE
        | TermMode::APP_CURSOR
        | TermMode::MOUSE_REPORT_CLICK
        | TermMode::SGR_MOUSE;
    assert!(copy.term().mode().contains(wanted));
    assert!(!copy.term().mode().contains(TermMode::SHOW_CURSOR));
    assert_eq!(copy.term().cursor_style(), original.term().cursor_style());
}

#[test]
fn alternate_screen_and_primary_beneath_it_survive() {
    let mut original = screen(12, 3);
    original.feed(b"shell$ vim\r\n\x1b[?1049h\x1b[Hediting", |_, _, _| {});
    let mut copy = round_trip(&mut original, SnapshotOptions::default());
    assert!(copy.term().mode().contains(TermMode::ALT_SCREEN));
    assert_eq!(text_of(&copy)[0], "editing");
    assert_eq!(
        text_of(&original)[0],
        "editing",
        "the host keeps its own alternate screen"
    );

    copy.feed(b"\x1b[?1049l", |_, _, _| {});
    original.feed(b"\x1b[?1049l", |_, _, _| {});
    assert_eq!(text_of(&copy)[0], "shell$ vim");
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn hyperlinks_survive() {
    let mut original = screen(20, 2);
    original.feed(
        b"\x1b]8;;https://example.com\x1b\\site\x1b]8;;\x1b\\ x",
        |_, _, _| {},
    );
    let copy = round_trip(&mut original, SnapshotOptions::default());
    let link = copy.term().grid()[Line(0)][Column(0)].hyperlink().unwrap();
    assert_eq!(link.uri(), "https://example.com");
    assert!(copy.term().grid()[Line(0)][Column(5)].hyperlink().is_none());
}

#[test]
fn titles_are_sanitized() {
    assert_eq!(
        sanitize_title("ok\x1b]0;evil\x07\u{202e}txt"),
        "ok]0;eviltxt"
    );
    assert_eq!(sanitize_title(&"x".repeat(1000)).len(), MAX_TITLE_CHARS);
}

#[test]
fn snapshots_leave_the_hosts_alternate_screen_untouched() {
    let mut original = screen(20, 4);
    original.feed(
        b"prompt\r\n\x1b[?1049h\x1b[2;3r\x1b[1;8Hvim\x1b[>1u",
        |_, _, _| {},
    );
    let before = original.term().grid().cursor.point;
    let copy = round_trip(&mut original, SnapshotOptions::default());
    assert_eq!(
        original.term().grid().cursor.point,
        before,
        "host cursor unchanged"
    );
    assert_eq!(
        copy.term().grid().cursor.point,
        before,
        "client cursor matches"
    );
    original.feed(b"\x1b[<u", |_, _, _| {});
    assert!(
        !original
            .term()
            .mode()
            .contains(TermMode::DISAMBIGUATE_ESC_CODES),
        "snapshots must not push keyboard modes onto the host"
    );
}

#[test]
fn hyperlinks_end_with_their_line() {
    let mut original = screen(20, 3);
    original.feed(
        b"\x1b]8;;https://a.example\x1b\\link\x1b]8;;\x1b\\\r\nplain",
        |_, _, _| {},
    );
    let mut copy = round_trip(&mut original, SnapshotOptions::default());
    assert!(copy.term().grid()[Line(1)][Column(0)].hyperlink().is_none());
    copy.feed(b" more", |_, _, _| {});
    assert!(copy.term().grid()[Line(1)][Column(6)].hyperlink().is_none());
}

#[test]
fn a_wide_character_with_a_pending_wrap_survives() {
    let mut original = screen(10, 2);
    original.feed("abcdefgh中".as_bytes(), |_, _, _| {});
    let copy = round_trip(&mut original, SnapshotOptions::default());
    assert_eq!(text_of(&copy), text_of(&original));
}

#[test]
fn hostile_output_resets_the_screen_instead_of_panicking() {
    let mut original = screen(10, 2);
    let pushes = b"\x1b[>1u".repeat(4200);
    original.feed(&pushes, |_, _, _| {});
    original.feed(b"still alive", |_, _, _| {});
    assert!(text_of(&original).iter().any(|line| line.contains("still")));
}

#[test]
fn the_generation_moves_whenever_the_screen_may_have_changed() {
    let mut screen = screen(10, 3);
    let mut last = screen.generation();
    let mut moved = |screen: &Screen<VoidListener>| {
        let now = screen.generation();
        let changed = now != last;
        last = now;
        changed
    };
    screen.feed(b"a", |_, _, _| {});
    assert!(moved(&screen), "output");
    assert_eq!(screen.term().columns(), 10);
    assert!(!moved(&screen), "reading");
    screen.resize(TermSize::new(12, 3));
    assert!(moved(&screen), "a resize");
    screen
        .term_mut()
        .scroll_display(alacritty_terminal::grid::Scroll::Top);
    assert!(moved(&screen), "anything done to the terminal itself");
}

#[test]
fn an_image_ending_a_synchronized_update_still_shows_its_lines_to_a_watcher() {
    #[derive(Default)]
    struct Count(usize);
    impl<L> LineFeeds<L> for Count {
        fn before(&mut self, _term: &Term<L>, _extent: Option<usize>) {
            self.0 += 1;
        }
    }
    let mut screen = screen(20, 6);
    let mut count = Count::default();
    let mut bytes = b"\x1b[?2026ha\r\nb\r\n".to_vec();
    bytes.extend(kitty_png(2, 2));
    screen.feed_watching(&bytes, |_, _, _| {}, &mut count);
    assert_eq!(count.0, 2);
}
