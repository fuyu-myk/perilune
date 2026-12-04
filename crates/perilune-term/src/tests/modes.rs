//! Screen modes as xterm sets them, which vttest checks.

use super::*;

fn fed(screen: &mut Screen<VoidListener>, input: &[u8]) -> Vec<String> {
    screen.feed(input, |_, _, _| {});
    screen.visible_lines()
}

fn on_alternate(screen: &Screen<VoidListener>) -> bool {
    screen.term().mode().contains(TermMode::ALT_SCREEN)
}

fn cursor(screen: &Screen<VoidListener>) -> (i32, usize) {
    let point = screen.term().grid().cursor.point;
    (point.line.0, point.column.0)
}

#[test]
fn mode_47_switches_screens_keeping_the_cursor_and_the_alternate_screen() {
    let mut screen = screen(20, 6);
    fed(&mut screen, b"main\x1b[?47h");
    assert!(on_alternate(&screen));
    assert_eq!(cursor(&screen), (0, 4), "the cursor stays where it was");
    assert_eq!(fed(&mut screen, b"alt")[0], "    alt");
    assert_eq!(fed(&mut screen, b"\x1b[?47l")[0], "main");
    assert!(!on_alternate(&screen));
    assert_eq!(
        fed(&mut screen, b"\x1b[?47h")[0],
        "    alt",
        "47 never clears it"
    );
}

#[test]
fn mode_1047_clears_the_alternate_screen_on_leaving_it() {
    let mut screen = screen(20, 6);
    fed(&mut screen, b"main\x1b[?1047halt\x1b[?1047l");
    assert!(!on_alternate(&screen));
    assert_eq!(fed(&mut screen, b"\x1b[?1047h")[0], "");
}

#[test]
fn mode_1048_saves_and_restores_the_cursor() {
    let mut screen = screen(20, 6);
    fed(&mut screen, b"\x1b[3;5H\x1b[?1048h\x1b[5;10H\x1b[?1048l");
    assert_eq!(cursor(&screen), (2, 4));
}

#[test]
fn modes_47_and_1047_are_reported_with_the_alternate_screen() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b[?47$p\x1b[?47h\x1b[?47$p\x1b[?1047$p", |_, _, _| {});
    assert_eq!(
        *listener.0.lock().unwrap(),
        ["\x1b[?47;2$y", "\x1b[?47;1$y", "\x1b[?1047;1$y"]
    );
}

fn reversed(screen: &Screen<VoidListener>) -> bool {
    screen.term().mode().contains(TermMode::REVERSE_VIDEO)
}

#[test]
fn reverse_video_follows_decscnm_until_a_reset() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b[?5h\x1b[?5$p", |_, _, _| {});
    assert!(reversed(&screen));
    screen.feed(b"\x1b[?5l\x1b[?5$p", |_, _, _| {});
    assert!(!reversed(&screen));
    assert_eq!(*listener.0.lock().unwrap(), ["\x1b[?5;1$y", "\x1b[?5;2$y"]);
    screen.feed(b"\x1b[?5h\x1bc", |_, _, _| {});
    assert!(!reversed(&screen), "a reset turns it off");
}

#[test]
fn reverse_video_comes_back_on_reattach() {
    let mut screen = screen(20, 6);
    screen.feed(b"\x1b[?5h", |_, _, _| {});
    let snapshot = screen.snapshot(SnapshotOptions { scrollback: false });
    let mut again = self::screen(20, 6);
    again.feed(&snapshot, |_, _, _| {});
    assert!(reversed(&again));
}

#[test]
fn a_snapshot_on_the_mode_47_screen_leaves_the_saved_cursor_alone() {
    let mut screen = screen(20, 6);
    screen.feed(b"\x1b[1;1H\x1b7\x1b[5;5H\x1b[?47h", |_, _, _| {});
    screen.snapshot(SnapshotOptions { scrollback: false });
    screen.feed(b"\x1b[?47l\x1b8", |_, _, _| {});
    assert_eq!(cursor(&screen), (0, 0));
}

/// Counts the screen's requests for a size report.
#[derive(Clone, Default)]
struct SizeReports(std::sync::Arc<std::sync::Mutex<usize>>);

impl EventListener for SizeReports {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::SizeReportRequest) {
            *self.0.lock().unwrap() += 1;
        }
    }
}

#[test]
fn mode_2048_asks_for_a_size_report_when_set_and_stays_until_reset() {
    let listener = SizeReports::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b[?2048h", |_, _, _| {});
    assert_eq!(*listener.0.lock().unwrap(), 1);
    assert!(screen.term().mode().contains(TermMode::IN_BAND_RESIZE));
    screen.feed(b"\x1b[?2048l", |_, _, _| {});
    assert!(!screen.term().mode().contains(TermMode::IN_BAND_RESIZE));
    assert_eq!(*listener.0.lock().unwrap(), 1, "resetting it asks nothing");
}

#[test]
fn mode_2048_is_reported_and_comes_back_on_reattach() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b[?2048$p\x1b[?2048h\x1b[?2048$p", |_, _, _| {});
    assert_eq!(
        *listener.0.lock().unwrap(),
        ["\x1b[?2048;2$y", "\x1b[?2048;1$y"]
    );
    let again = round_trip(&mut screen, SnapshotOptions { scrollback: false });
    assert!(again.term().mode().contains(TermMode::IN_BAND_RESIZE));
    screen.feed(b"\x1bc", |_, _, _| {});
    assert!(!screen.term().mode().contains(TermMode::IN_BAND_RESIZE));
}

#[test]
fn pushing_keyboard_modes_past_the_limit_drops_the_oldest_rather_than_failing() {
    let config = Config {
        kitty_keyboard: true,
        ..Config::default()
    };
    let mut screen = Screen::new(TermSize::new(20, 2), config, VoidListener::default());
    let pushes = b"\x1b[>1u".repeat(4097);
    screen.feed(&pushes, |_, _, _| {});
    screen.feed(b"\x1b[>3u\x1b[<1u", |_, _, _| {});
    assert!(
        screen
            .term()
            .mode()
            .contains(TermMode::DISAMBIGUATE_ESC_CODES)
    );
}

fn other_keys(screen: &Screen<VoidListener>) -> (bool, bool) {
    let mode = screen.term().mode();
    (
        mode.contains(TermMode::MODIFY_OTHER_KEYS),
        mode.contains(TermMode::MODIFY_ALL_OTHER_KEYS),
    )
}

#[test]
fn modify_other_keys_is_set_reported_and_comes_back_on_reattach() {
    let listener = VoidListener::default();
    let mut screen = Screen::new(TermSize::new(20, 6), Config::default(), listener.clone());
    screen.feed(b"\x1b[?4m\x1b[>4;1m\x1b[?4m", |_, _, _| {});
    assert_eq!(other_keys(&screen), (true, false));
    screen.feed(b"\x1b[>4;2m\x1b[?4m", |_, _, _| {});
    assert_eq!(other_keys(&screen), (false, true), "one level at a time");
    assert_eq!(
        *listener.0.lock().unwrap(),
        ["\x1b[>4;0m", "\x1b[>4;1m", "\x1b[>4;2m"]
    );
    let again = round_trip(&mut screen, SnapshotOptions { scrollback: false });
    assert_eq!(other_keys(&again), (false, true));
    screen.feed(b"\x1b[>4m", |_, _, _| {});
    assert_eq!(other_keys(&screen), (false, false));
    screen.feed(b"\x1b[>4;1m\x1bc", |_, _, _| {});
    assert_eq!(other_keys(&screen), (false, false), "a reset turns it off");
}
