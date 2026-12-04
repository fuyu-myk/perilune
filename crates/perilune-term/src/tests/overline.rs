//! Overline, SGR 53 and 55, which the parser drops and Perilune sets in its place.

use alacritty_terminal::vte::ansi::{Color, Rgb};

use super::*;

/// `^` for each overlined cell of the line, `.` for the rest.
fn overlined(screen: &Screen<VoidListener>, line: i32) -> String {
    let row = &screen.term().grid()[Line(line)];
    (0..screen.term().columns())
        .map(|column| {
            if row[Column(column)].flags.contains(Flags::OVERLINE) {
                '^'
            } else {
                '.'
            }
        })
        .collect()
}

fn fed(input: &[&[u8]]) -> Screen<VoidListener> {
    let mut screen = screen(10, 2);
    for bytes in input {
        screen.feed(bytes, |_, _, _| {});
    }
    screen
}

#[test]
fn sgr_53_draws_a_line_over_text_until_55_or_a_reset() {
    let screen = fed(&[b"a\x1b[53mbc\x1b[55md\x1b[53me\x1b[mf\x1b[53mg\x1b[0mh"]);
    assert_eq!(overlined(&screen, 0), ".^^.^.^...");
}

#[test]
fn overline_takes_its_place_among_the_other_attributes() {
    let screen = fed(&[b"\x1b[53;0ma\x1b[0;53;1mb\x1b[;53mc\x1b[1;55;3md"]);
    assert_eq!(overlined(&screen, 0), ".^^.......");
    let row = &screen.term().grid()[Line(0)];
    assert!(row[Column(1)].flags.contains(Flags::BOLD));
    assert!(
        !row[Column(2)].flags.contains(Flags::BOLD),
        "the empty first value resets"
    );
    assert!(row[Column(3)].flags.contains(Flags::BOLD | Flags::ITALIC));
}

#[test]
fn colour_values_of_53_and_55_stay_colours() {
    let screen =
        fed(&[b"\x1b[38;5;53ma\x1b[48;2;53;55;53mb\x1b[58:5:53;38;5;55mc\x1b[38;2;300;53m"]);
    assert_eq!(overlined(&screen, 0), "..........");
    let row = &screen.term().grid()[Line(0)];
    assert_eq!(row[Column(0)].fg, Color::Indexed(53));
    assert_eq!(
        row[Column(1)].bg,
        Color::Spec(Rgb {
            r: 53,
            g: 55,
            b: 53
        })
    );
    assert_eq!(row[Column(2)].fg, Color::Indexed(55));
    let template = &screen.term().grid().cursor.template;
    assert!(
        template.flags.contains(Flags::OVERLINE),
        "a value over 255 ends the colour, as the parser reads it, so 53 is overline"
    );
}

#[test]
fn a_long_sgr_and_one_split_across_reads_still_carry_overline() {
    let screen = fed(&[
        b"\x1b[0;1;53;38;2;255;255;255;48;2;0;0;0ma\x1b[0;1;5",
        b"3mb",
    ]);
    assert_eq!(overlined(&screen, 0), "^^........");
    let cell = &screen.term().grid()[Line(0)][Column(0)];
    assert_eq!(
        cell.fg,
        Color::Spec(Rgb {
            r: 255,
            g: 255,
            b: 255
        })
    );
    assert!(cell.flags.contains(Flags::BOLD));
}

#[test]
fn overline_lands_in_order_inside_a_synchronized_update_without_ending_it() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x1b[?2026ha\x1b[53mb", |_, _, _| {});
    assert_eq!(text_of(&screen)[0], "", "the update is still held back");
    screen.feed(b"\x1b[55mc\x1b[?2026l", |_, _, _| {});
    assert_eq!(text_of(&screen)[0], "abc");
    assert_eq!(overlined(&screen, 0), ".^........");
}

#[test]
fn overline_is_reported_and_comes_back_on_reattach() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(10, 2), Config::default(), listener.clone());
    screen.feed(b"\x1b[53ma \x1b[55mb\x1b[1;53m\x1bP$qm\x1b\\", |_, _, _| {});
    assert_eq!(*listener.0.lock().unwrap(), ["\x1bP1$r0;1;53m\x1b\\"]);
    let again = round_trip(&mut screen, SnapshotOptions { scrollback: false });
    assert_eq!(
        overlined(&again, 0),
        "^^........",
        "an overlined space is kept"
    );
}
