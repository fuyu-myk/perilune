//! How far the cursor's row is written, as line feeds report it. A watcher reads the row
//! only that far, so the extent may run past the row's last character but never short.

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::cell::LineLength;

use super::*;

/// Each extent line feeds reported, and any that fell short of the row's text.
#[derive(Default)]
struct Extents {
    seen: Vec<Option<usize>>,
    short: Vec<String>,
}

impl<L> LineFeeds<L> for Extents {
    fn before(&mut self, term: &Term<L>, extent: Option<usize>) {
        self.seen.push(extent);
        let row = &term.grid()[term.grid().cursor.point.line];
        let length = row.line_length().0;
        if let Some(extent) = extent.filter(|extent| *extent < length) {
            let text = |end: usize| (0..end).map(|at| row[Column(at)].c).collect::<String>();
            self.short
                .push(format!("{:?} read as {:?}", text(length), text(extent)));
        }
    }
}

/// Output, or the pane resized to so many columns and lines.
#[derive(Debug)]
enum Step {
    Out(String),
    Resize(usize, usize),
}

/// Runs `steps` on a screen of `size`, feeding `chunk` bytes at a time.
fn run(size: (usize, usize), scrollback: usize, steps: &[Step], chunk: usize) -> Extents {
    let config = Config {
        scrolling_history: scrollback,
        ..Config::default()
    };
    let size = TermSize::new(size.0, size.1);
    let mut screen = Screen::new(size, config, VoidListener::default());
    let mut extents = Extents::default();
    for step in steps {
        match step {
            Step::Out(text) => {
                for piece in text.as_bytes().chunks(chunk) {
                    screen.feed_watching(piece, |_, _, _| {}, &mut extents);
                }
            }
            Step::Resize(columns, lines) => screen.resize(TermSize::new(*columns, *lines)),
        }
    }
    extents
}

fn out(text: &str) -> Step {
    Step::Out(text.to_owned())
}

/// Every row of a 10 by 4 screen holding old text, the cursor on a row scrolled in.
const FILL: &str = "##########\r\n##########\r\n##########\r\n##########\r\n##########\r\n";

/// Ways a program writes, moves the cursor and edits rows, each finishing lines.
const CASES: &[(&str, &str)] = &[
    (
        "plain lines that scroll",
        "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\n",
    ),
    ("a shorter line over a longer one", "abcdefgh\rxy\r\n"),
    ("a longer line over a shorter one", "ab\rabcdefgh\r\n"),
    (
        "a progress bar",
        "\r[#   ] 10%\r[##  ] 50%\r[####]100%\r\ndone\r\n",
    ),
    ("a progress bar that shrinks", "\rfetch 99%\rok\x1b[K\r\n"),
    (
        "wide characters at the edge",
        "12345678中\r\n123456789中\r\n中中中中中\r\n中中中中中中\r\n",
    ),
    (
        "combining marks",
        "e\u{301}x\u{301}\r\n\u{301}\r\nabcdefghij\u{301}\r\n中\u{301}\r\n",
    ),
    (
        "inserted blanks",
        "abcdef\r\x1b[3@\r\nabcdefgh\r\x1b[5@xy\r\n",
    ),
    ("deleted characters", "abcdefgh\r\x1b[3P\r\nab\x1b[20P\r\n"),
    ("erased characters", "abcdefgh\r\x1b[3X\r\nabc\x1b[1;3X\r\n"),
    ("insert mode", "abcdef\r\x1b[4hxy\x1b[4l\r\n"),
    (
        "insert mode across a scroll",
        "\x1b[4h\r\nabc\rxy\r\n\x1b[4l",
    ),
    (
        "moving up and rewriting",
        "long line!\r\nnext\x1b[Ashort\r\n\r\n",
    ),
    ("moving down and rewriting", "\x1b[Hx\x1b[Bshort\r\n"),
    ("line feeds down old rows", "\x1b[Hx\r\ny\r\nz\r\n"),
    (
        "cursor addressing",
        "\x1b[2;3Hab\r\n\x1b[4dxy\r\n\x1b[Ez\r\n\x1b[Fw\r\n",
    ),
    (
        "a scroll region",
        "\x1b[2;3r\x1b[3;1Hregion one\r\nregion two\r\nx\r\n\x1b[r",
    ),
    (
        "a scroll region past the screen",
        "\x1b[4;1Hold text\x1b[30;40r\x1b[4;1Hx\r\ny\r\n\x1b[r",
    ),
    (
        "a scroll region past the screen, then a query",
        "\x1b[4;1Hold text\x1b[30;40r\x1b[c\x1b[4;1Hx\r\ny\r\n\x1b[r",
    ),
    ("scrolling by sequence", "abc\x1b[S\rx\r\nabc\x1b[T\rx\r\n"),
    (
        "inserted and deleted lines",
        "\x1b[2;1H\x1b[Lx\r\n\x1b[2;1H\x1b[Mx\r\n",
    ),
    ("reverse index", "\x1b[Habc\x1bMx\r\n\x1b[3;1H\x1bMy\r\n"),
    ("a saved cursor restored", "\x1b7\x1b[Hx\x1b8y\r\n"),
    (
        "the alternate screen",
        "main\x1b[?1049halt line\r\nalt\r\n\x1b[?1049lback\r\n",
    ),
    (
        "the older alternate screens",
        "hello world\r\x1b[?47h\x1b[2J\x1b[?47l\nx\r\nhello world\r\x1b[?1047halt\x1b[?1047l\ny\r\n",
    ),
    (
        "a cursor saved and restored by mode",
        "hello world\x1b[?1048h\x1b[3;1Hx\x1b[?1048l\r\nz\r\n",
    ),
    (
        "clearing the screen",
        "abcdefgh\x1b[2Jx\r\nabcdefgh\x1b[3J\rx\r\nabcdefgh\r\x1b[1Jx\r\n\x1b[0Jy\r\n",
    ),
    (
        "clearing a line",
        "abcdefgh\r\x1b[Kx\r\nabcdefgh\x1b[5G\x1b[1Kx\r\nabcdefgh\x1b[2Kx\r\n",
    ),
    ("tabs", "a\tb\r\n\tx\r\n0123456789\tz\r\n\x1b[3g\tq\r\n"),
    (
        "moves along the row",
        "abcdefgh\x08\x08\x08x\r\nab\x1b[5Cx\x1b[3Dy\r\nabc\x1b[8Gz\r\n",
    ),
    (
        "origin mode",
        "\x1b[2;3r\x1b[?6habc\x1b[5Gx\r\ny\r\n\x1b[?6l\x1b[r",
    ),
    ("wrapping off", "\x1b[?7l0123456789abc\r\n\x1b[?7h"),
    ("screen alignment", "\x1b#8x\r\n"),
    ("a reset", "abcdefgh\x1bcx\r\n"),
    ("new line mode", "\x1b[20habc\ndef\n\x1b[20l"),
    ("index and next line", "abc\x1bDx\r\nabc\x1bEy\r\n"),
    ("column mode", "abcdef\x1b[?3hx\r\n\x1b[?3l"),
    ("vertical tab and form feed", "abc\x0bx\r\nabc\x0cy\r\n"),
    (
        "a synchronized update",
        "\x1b[?2026habc\r\n\x1b[Hx\r\n\x1b[?2026ly\r\n",
    ),
];

fn assert_never_short(name: &str, size: (usize, usize), steps: &[Step]) {
    for scrollback in [0, 100] {
        for chunk in [usize::MAX, 1] {
            let extents = run(size, scrollback, steps, chunk);
            assert!(
                extents.short.is_empty(),
                "{name}, {scrollback} lines of scrollback, {chunk} bytes at a time: {:?}",
                extents.short
            );
        }
    }
}

#[test]
fn the_extent_never_falls_short_of_what_a_row_holds() {
    for (name, text) in CASES {
        assert_never_short(name, (10, 4), &[out(text)]);
        assert_never_short(name, (10, 4), &[out(FILL), out(text)]);
    }
}

#[test]
fn old_text_past_the_cursor_is_never_cut_off() {
    // Each leaves text from before past where the cursor writes, on a row that was blank.
    let cases = [
        ("screen alignment", "\x1b#8x\r\n", "xEEEEEEEEE"),
        (
            "clearing the scrollback",
            "abcdefgh\x1b[3J\rx\r\n",
            "xbcdefgh",
        ),
        ("insert mode", "abcdef\r\x1b[4hxy\x1b[4l\r\n", "xyabcdef"),
        // Ignored as xterm ignores it, so the screen scrolls as if it were never sent.
        (
            "a scroll region past the screen",
            "\x1b[4;1Hold text\x1b[30;40r\x1b[c\x1b[4;1Hx\r\ny\r\n",
            "y",
        ),
    ];
    for (name, text, last) in cases {
        let extents = run((10, 4), 100, &[out(FILL), out(text)], usize::MAX);
        assert!(extents.short.is_empty(), "{name}: {:?}", extents.short);
        let extent = extents.seen.last().copied().flatten();
        assert!(
            extent.is_none_or(|extent| extent >= last.chars().count()),
            "{name}: {extent:?}"
        );
    }
}

#[test]
fn text_wrapping_in_a_pane_too_narrow_to_tell_is_followed() {
    // In two columns the cursor wraps back to the column it left. Below an empty region
    // the last row wraps onto itself, over what it held.
    let text = "\x1b[30;40r\x1b[3;1H\x1b[2Jabc\r\n";
    assert_never_short(
        "wrapping in place",
        (2, 3),
        &[out("xy\r\nxy\r\nxy"), out(text)],
    );
}

#[test]
fn a_resize_leaves_the_extent_unknown() {
    let steps = [
        out(FILL),
        out("abcdefgh"),
        Step::Resize(6, 4),
        out("\r\nxy\r\n"),
        Step::Resize(14, 5),
        out("z\r\nmore\r\nlines\r\n"),
    ];
    assert_never_short("resizes", (10, 4), &steps);
    let extents = run((10, 4), 100, &steps, usize::MAX);
    assert_eq!(extents.seen[5], None, "the first line after a resize");
}

#[test]
fn a_line_feed_tells_how_far_a_row_scrolled_in_was_written() {
    for chunk in [usize::MAX, 1] {
        let extents = run((10, 3), 100, &[out("a\r\nb\r\nc\r\nd\r\nee\r\n")], chunk);
        // A new screen is blank; rows moved down to may not be; rows scrolled in are. Each
        // reaches only as far as its text.
        assert_eq!(
            extents.seen,
            [Some(1), None, None, Some(1), Some(2)],
            "{chunk} bytes at a time"
        );
    }
}

#[test]
fn text_wrapping_onto_a_row_scrolled_in_is_followed() {
    let extents = run(
        (10, 3),
        100,
        &[out("\r\n\r\n0123456789abc\r\n")],
        usize::MAX,
    );
    assert_eq!(extents.seen, [Some(1), None, Some(3)]);
}

#[test]
fn a_mode_that_moves_no_rows_keeps_the_extent() {
    // A progress bar hiding the cursor while it draws.
    let text = "a\r\nb\r\nc\r\n\x1b[?25lab\x1b[?25h\x1b[?2004h\r\n";
    let extents = run((10, 3), 100, &[out(text)], usize::MAX);
    assert_eq!(extents.seen.last(), Some(&Some(2)));
}

#[test]
fn anything_a_watcher_did_not_follow_leaves_the_extent_unknown() {
    let mut screen = screen(10, 3);
    let mut extents = Extents::default();
    screen.feed(b"x", |_, _, _| {});
    screen.feed_watching(b"\r\n\r\n\r\ny\r\n", |_, _, _| {}, &mut extents);
    screen.term_mut().scroll_display(Scroll::Top);
    screen.feed_watching(b"z\r\n", |_, _, _| {}, &mut extents);
    assert_eq!(extents.seen, [None, None, None, Some(1), None]);
}

/// Pieces of output for random runs: mostly plain lines, and every sequence that moves the
/// cursor, edits a row or moves rows.
const PLAIN: &[&str] = &[
    "a",
    "hello",
    "0123456789abc",
    "中",
    "中中中",
    "\r\n",
    "\r\n",
];
const SEQUENCES: &[&str] = &[
    "\u{301}",
    "e\u{301}",
    "\r",
    "\n",
    "\t",
    "\x08",
    "\x0b",
    "\x0c",
    "\x1b[A",
    "\x1b[2B",
    "\x1b[3C",
    "\x1b[D",
    "\x1b[2;5H",
    "\x1b[H",
    "\x1b[7G",
    "\x1b[3d",
    "\x1b[E",
    "\x1b[F",
    "\x1b[2@",
    "\x1b[3P",
    "\x1b[4X",
    "\x1b[K",
    "\x1b[1K",
    "\x1b[2K",
    "\x1b[J",
    "\x1b[1J",
    "\x1b[2J",
    "\x1b[3J",
    "\x1b[L",
    "\x1b[2M",
    "\x1b[S",
    "\x1b[2T",
    "\x1b[2;3r",
    "\x1b[r",
    "\x1b[30;40r",
    "\x1b[3;9r",
    "\x1bM",
    "\x1bD",
    "\x1bE",
    "\x1b7",
    "\x1b8",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[20h",
    "\x1b[20l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[?6h",
    "\x1b[?6l",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
    "\x1b[?1047h",
    "\x1b[?1047l",
    "\x1b[?1048h",
    "\x1b[?1048l",
    "\x1b[?3h",
    "\x1b#8",
    "\x1bc",
    "\x1bH",
    "\x1b[3g",
    "\x1b[Z",
    "\x1b[2I",
    "\x1b[41m",
    "\x1b[0m",
    "\x1b[8m",
    "\x1b[c",
    "\x1b[?2026h",
    "\x1b[?2026l",
    "\x1b[?25l",
    "\x1b[?2004h",
    "\x1b[?1000h",
];

/// A xorshift generator, so random runs are the same every time.
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % bound as u64).unwrap()
    }

    fn size(&mut self) -> (usize, usize) {
        (2 + self.below(11), 1 + self.below(5))
    }

    fn steps(&mut self) -> Vec<Step> {
        let mut steps = vec![out("")];
        for _ in 0..self.below(80) {
            let pieces = if self.below(2) == 0 { PLAIN } else { SEQUENCES };
            let piece = pieces[self.below(pieces.len())];
            if self.below(50) == 0 {
                let (columns, lines) = self.size();
                steps.extend([Step::Resize(columns, lines), out("")]);
            } else if let Some(Step::Out(text)) = steps.last_mut() {
                text.push_str(piece);
            }
        }
        steps
    }
}

#[test]
fn random_output_never_leaves_the_extent_short() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut known = 0;
    for at in 0..3000 {
        let size = rng.size();
        let steps = rng.steps();
        let chunk = 1 + rng.below(16);
        let extents = run(size, 5 * rng.below(2), &steps, chunk);
        assert!(
            extents.short.is_empty(),
            "run {at} on {size:?}, {chunk} bytes at a time, {steps:?}: {:?}",
            extents.short
        );
        known += extents.seen.iter().flatten().count();
    }
    assert!(known > 3000, "an extent was known only {known} times");
}
