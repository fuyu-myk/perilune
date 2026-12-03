//! Light or dark: programs ask with `CSI ? 996 n` and, while they set mode 2031, are told
//! when it changes.

use std::sync::{Arc, Mutex};

use alacritty_terminal::vte::ansi::Rgb;

use super::*;

const DARK: Rgb = Rgb {
    r: 0x1e,
    g: 0x1e,
    b: 0x2e,
};
const LIGHT: Rgb = Rgb {
    r: 0xfa,
    g: 0xfa,
    b: 0xfa,
};

/// Answers what the program asks from the background it holds, as the app and host do.
#[derive(Clone)]
struct Background(Rgb, Arc<Mutex<Vec<String>>>);

impl EventListener for Background {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::ColorSchemeRequest => color_scheme::report(color_scheme::is_dark(self.0)),
            _ => return,
        };
        self.1.lock().unwrap().push(reply);
    }
}

fn replies(background: Rgb, chunks: &[&[u8]]) -> Vec<String> {
    let listener = Background(background, Arc::default());
    let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), listener.clone());
    for chunk in chunks {
        screen.feed(chunk, |_, _, _| {});
    }
    listener.1.lock().unwrap().clone()
}

fn tells(screen: &Screen<VoidListener>) -> bool {
    screen
        .term()
        .mode()
        .contains(TermMode::COLOR_SCHEME_UPDATES)
}

#[test]
fn the_colour_scheme_is_answered_from_the_background() {
    assert_eq!(replies(DARK, &[b"\x1b[?996n"]), ["\x1b[?997;1n"]);
    assert_eq!(replies(LIGHT, &[b"\x1b[?996n"]), ["\x1b[?997;2n"]);
    assert_eq!(
        replies(LIGHT, &[b"a\x1b[?9", b"96nb"]),
        ["\x1b[?997;2n"],
        "a query split across reads"
    );
}

#[test]
fn light_and_dark_split_where_neovim_splits_them() {
    assert!(color_scheme::is_dark(Rgb {
        r: 0x7f,
        g: 0x7f,
        b: 0x7f
    }));
    assert!(!color_scheme::is_dark(Rgb {
        r: 0x80,
        g: 0x80,
        b: 0x80
    }));
    assert_eq!(color_scheme::report(true), "\x1b[?997;1n");
    assert_eq!(color_scheme::report(false), "\x1b[?997;2n");
    assert!(color_scheme::is_report(b"\x1b[?997;2n"));
    assert!(
        !color_scheme::is_report(b"\x1b[?997;2n\x1b[?1;2c"),
        "with more"
    );
}

#[test]
fn mode_2031_is_kept_and_reported_until_a_reset() {
    assert_eq!(
        replies(
            LIGHT,
            &[b"\x1b[?2031$p\x1b[?2031h\x1b[?2031$p\x1b[?2031l\x1b[?2031$p"]
        ),
        ["\x1b[?2031;2$y", "\x1b[?2031;1$y", "\x1b[?2031;2$y"]
    );
    let mut screen = screen(20, 4);
    screen.feed(b"\x1b[?2031h", |_, _, _| {});
    assert!(tells(&screen));
    screen.feed(b"\x1bc", |_, _, _| {});
    assert!(!tells(&screen), "a reset turns it off");
}

#[test]
fn mode_2031_comes_back_on_reattach() {
    let mut screen = screen(20, 4);
    screen.feed(b"\x1b[?2031h", |_, _, _| {});
    let again = round_trip(&mut screen, SnapshotOptions { scrollback: false });
    assert!(tells(&again));
    let mut plain = self::screen(20, 4);
    assert!(!tells(&round_trip(
        &mut plain,
        SnapshotOptions { scrollback: false }
    )));
}
