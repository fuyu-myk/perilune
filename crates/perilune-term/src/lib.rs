//! The terminal core shared by the Perilune app and session host, so a
//! reattached screen matches exactly what the host recorded.

mod capture;
mod filter;
mod markers;
mod snapshot;

use std::time::Instant;

pub use alacritty_terminal;
pub use capture::OutputCapture;
pub use filter::ClipboardReadFilter;
pub use markers::{Marker, MarkerScanner};
pub use snapshot::{SnapshotOptions, snapshot};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Config;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

const MAX_TITLE_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub columns: usize,
    pub lines: usize,
}

impl TermSize {
    pub fn new(columns: usize, lines: usize) -> Self {
        Self {
            columns: columns.max(2),
            lines: lines.max(1),
        }
    }
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// The shell prompt on screen, known from its markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prompt {
    line_breaks: usize,
    drawn: bool,
}

/// A terminal grid plus the parser state needed to keep feeding it.
pub struct Screen<L: EventListener> {
    term: Term<L>,
    parser: Processor<StdSyncHandler>,
    markers: MarkerScanner,
    prompt: Option<Prompt>,
}

impl<L: EventListener> Screen<L> {
    pub fn new(size: TermSize, config: Config, listener: L) -> Self {
        Self {
            term: Term::new(config, &size, listener),
            parser: Processor::new(),
            markers: MarkerScanner::default(),
            prompt: None,
        }
    }

    /// Feeds output in segments that each end at a marker (the last segment may
    /// have none), so callers see the grid exactly as it was when the shell emitted it.
    pub fn feed(
        &mut self,
        bytes: &[u8],
        mut on_segment: impl FnMut(&mut Term<L>, &[u8], Option<&Marker>),
    ) {
        let mut start = 0;
        for (end, marker) in self.markers.scan(bytes) {
            self.advance(&bytes[start..end]);
            self.track_prompt(&bytes[start..end], Some(&marker));
            on_segment(&mut self.term, &bytes[start..end], Some(&marker));
            start = end;
        }
        if start < bytes.len() {
            self.advance(&bytes[start..]);
            self.track_prompt(&bytes[start..], None);
            on_segment(&mut self.term, &bytes[start..], None);
        }
    }

    fn track_prompt(&mut self, segment: &[u8], marker: Option<&Marker>) {
        if let Some(prompt) = self.prompt.as_mut().filter(|prompt| !prompt.drawn) {
            prompt.line_breaks += segment.iter().filter(|byte| **byte == b'\n').count();
        }
        match marker {
            Some(Marker::PromptStart) => {
                self.prompt = Some(Prompt {
                    line_breaks: 0,
                    drawn: false,
                })
            }
            Some(Marker::InputStart) => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.drawn = true;
                }
            }
            Some(Marker::CommandStart { .. } | Marker::CommandEnd { .. }) => self.prompt = None,
            _ => {}
        }
    }

    /// Program output must never take the session down, so a panic inside the terminal
    /// core resets this screen instead of unwinding into the caller.
    fn advance(&mut self, bytes: &[u8]) {
        let fed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.parser.advance(&mut self.term, bytes);
        }));
        if fed.is_err() {
            self.parser = Processor::new();
            let reset = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.parser.advance(&mut self.term, b"\x1bc");
            }));
            if reset.is_err() {
                eprintln!("perilune: the terminal could not be reset after an error");
            }
        }
    }

    /// Applies any buffered synchronized update now, for example before a snapshot.
    pub fn flush_sync(&mut self) {
        if self.sync_deadline().is_some() {
            self.parser.stop_sync(&mut self.term);
        }
    }

    /// Flushes a synchronized update whose deadline has passed.
    pub fn flush_expired_sync(&mut self) -> bool {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= Instant::now());
        if expired {
            self.parser.stop_sync(&mut self.term);
        }
        expired
    }

    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// A prompt on screen is blanked before the grid rewraps, as the shell redraws it at
    /// the new width and would otherwise leave the rewrapped copy behind.
    pub fn resize(&mut self, size: TermSize) {
        if size.columns != self.term.columns()
            && let Some(top) = self.prompt_top()
        {
            let grid = self.term.grid_mut();
            for line in top.0..grid.screen_lines() as i32 {
                grid[Line(line)].reset(&Cell::default());
            }
        }
        self.term.resize(size);
    }

    /// First row of the prompt: the cursor's line, then one line up per line break the
    /// shell printed in its prompt, where each line may have wrapped across rows.
    fn prompt_top(&self) -> Option<Line> {
        let prompt = self.prompt.filter(|prompt| prompt.drawn)?;
        let grid = self.term.grid();
        let topmost = grid.topmost_line();
        let last_column = Column(grid.columns() - 1);
        let wrapped = |line: Line| grid[line][last_column].flags.contains(Flags::WRAPLINE);
        let line_start = |mut line: Line| {
            while line > topmost && wrapped(line - 1) {
                line -= 1;
            }
            line
        };
        let mut top = line_start(grid.cursor.point.line);
        for _ in 0..prompt.line_breaks {
            if top <= topmost {
                break;
            }
            top = line_start(top - 1);
        }
        Some(top)
    }

    pub fn term(&self) -> &Term<L> {
        &self.term
    }

    pub fn term_mut(&mut self) -> &mut Term<L> {
        &mut self.term
    }

    pub fn snapshot(&mut self, options: SnapshotOptions) -> Vec<u8> {
        snapshot(&mut self.term, options)
    }
}

/// Window and tab titles without control characters, bounded in length.
pub fn sanitize_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .take(MAX_TITLE_CHARS)
        .collect()
}

pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::TermMode;
    use alacritty_terminal::term::cell::Flags;

    use super::*;

    fn screen(columns: usize, lines: usize) -> Screen<VoidListener> {
        Screen::new(
            TermSize::new(columns, lines),
            Config::default(),
            VoidListener,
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

    /// Draws a two-line prompt the way fish does, with the clock padded to the right edge.
    fn draw_prompt(screen: &mut Screen<VoidListener>, columns: usize, redraw: bool) {
        let clock = "12:00";
        let info = format!("~{}{clock}", " ".repeat(columns - 1 - clock.len()));
        let lead = if redraw { "\r\r\x1b[A\x1b[K" } else { "" };
        let bytes =
            format!("{lead}\x1b]133;A\x1b\\{info}\r\n\u{276f} \x1b]133;B\x1b\\\x1b[J\r\x1b[2C");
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
        let mut copy = Screen::new(size, Config::default(), VoidListener);
        copy.feed(&bytes, |_, _, _| {});
        copy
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
            vec![(Marker::CommandEnd { exit_code: Some(0) }, 1)]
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
}
