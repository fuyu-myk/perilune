//! How fast output goes through a screen, beside bare alacritty_terminal parsing, for a few
//! kinds of program output. Fails when a screen falls clearly behind the parser it wraps.
//! Run with `cargo bench -p perilune-term`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use perilune_bench::{Report, median};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::VoidListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Column;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::term::cell::LineLength;
use perilune_term::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use perilune_term::{LineFeeds, Screen, TermSize};

const COLUMNS: usize = 200;
const LINES: usize = 60;
const TARGET_BYTES: usize = 32 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const RUNS: usize = 5;
/// On par with Alacritty: within a fifth of the parser alone.
const TARGET_SHARE: f64 = 0.8;
const LIMIT_SHARE: f64 = 0.6;

#[derive(Clone)]
struct Listener;

impl perilune_term::alacritty_terminal::event::EventListener for Listener {}

fn repeat_to_target(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(TARGET_BYTES + unit.len());
    while out.len() < TARGET_BYTES {
        out.extend_from_slice(unit);
    }
    out
}

fn plain_lines() -> Vec<u8> {
    let line = "The quick brown fox jumps over the lazy dog; 0123456789 abcdefghij\r\n";
    repeat_to_target(line.as_bytes())
}

fn coloured_lines() -> Vec<u8> {
    let mut unit = String::new();
    for colour in 31..37 {
        unit.push_str(&format!(
            "\x1b[{colour};1mwarning\x1b[0m: \x1b[38;2;137;180;250msrc/lib.rs\x1b[0m:{colour}:7 \x1b[2munused import\x1b[0m\r\n"
        ));
    }
    repeat_to_target(unit.as_bytes())
}

fn wide_text() -> Vec<u8> {
    repeat_to_target(
        "日本語のテキストと한국어 텍스트, emoji 🌙✨ and ᓚ₍⑅^•⩊•^₎ ╭──╮\r\n".as_bytes(),
    )
}

/// A full-screen program repainting: cursor jumps, erases and short coloured runs.
fn full_screen_redraws() -> Vec<u8> {
    let mut unit = String::from("\x1b[?2026h\x1b[H");
    for row in 1..=LINES {
        unit.push_str(&format!(
            "\x1b[{row};1H\x1b[2K\x1b[48;5;236m{row:>4}\x1b[0m \x1b[36mfn\x1b[0m main() {{ \x1b[33mlet\x1b[0m x = {row}; }}"
        ));
    }
    unit.push_str("\x1b[?2026l");
    repeat_to_target(unit.as_bytes())
}

/// A name, the output it stands for, and whether line feeds are watched as the app
/// watches them for triggers.
type Case = (&'static str, fn() -> Vec<u8>, bool);

/// Reads each line's text as it is finished and hashes it, as a trigger watcher does
/// before matching: only as far as the row was written, when that is known.
#[derive(Default)]
struct Watcher {
    lines: usize,
    text: String,
    hashes: u64,
}

impl<L> LineFeeds<L> for Watcher {
    fn before(&mut self, term: &Term<L>, extent: Option<usize>) {
        let row = &term.grid()[term.grid().cursor.point.line];
        let end = extent.map_or_else(|| row.line_length().0, |end| end.min(term.columns()));
        self.text.clear();
        self.text
            .extend((0..end).map(|column| row[Column(column)].c));
        let kept = self.text.trim_end().len();
        self.text.truncate(kept);
        let mut hasher = DefaultHasher::new();
        self.text.hash(&mut hasher);
        self.hashes ^= hasher.finish();
        self.lines += usize::from(!self.text.is_empty());
    }
}

fn size() -> TermSize {
    TermSize::new(COLUMNS, LINES)
}

fn through_screen(input: &[u8], watched: bool) -> Duration {
    let mut screen = Screen::new(size(), Config::default(), Listener);
    let mut watcher = Watcher::default();
    let started = Instant::now();
    for chunk in input.chunks(CHUNK) {
        if watched {
            screen.feed_watching(chunk, |_, _, _| {}, &mut watcher);
        } else {
            screen.feed(chunk, |_, _, _| {});
        }
    }
    let took = started.elapsed();
    assert!(!watched || watcher.lines > 0, "line feeds were watched");
    std::hint::black_box(watcher.hashes);
    took
}

fn through_parser(input: &[u8]) -> Duration {
    let mut term = Term::new(Config::default(), &size(), VoidListener);
    let mut parser: Processor<StdSyncHandler> = Processor::new();
    let started = Instant::now();
    for chunk in input.chunks(CHUNK) {
        parser.advance(&mut term, chunk);
    }
    started.elapsed()
}

fn rate(bytes: usize, took: Duration) -> f64 {
    bytes as f64 / (1024.0 * 1024.0) / took.as_secs_f64()
}

fn main() -> ExitCode {
    if !perilune_bench::benching() {
        return ExitCode::SUCCESS;
    }
    let cases: [Case; 5] = [
        ("plain lines", plain_lines, false),
        ("coloured lines", coloured_lines, false),
        ("wide text", wide_text, false),
        ("full-screen redraws", full_screen_redraws, false),
        ("plain lines, line feeds watched", plain_lines, true),
    ];
    let mut report = Report::new("Output throughput, share of bare alacritty_terminal parsing");
    let mut rates = Vec::new();
    for (name, make, watched) in cases {
        let input = make();
        // Alternating the two spreads any slowdown of the machine over both.
        let runs: Vec<(f64, f64)> = (0..RUNS)
            .map(|_| {
                let parser = rate(input.len(), through_parser(&input));
                let screen = rate(input.len(), through_screen(&input, watched));
                (screen, parser)
            })
            .collect();
        let shares: Vec<f64> = runs
            .iter()
            .map(|(screen, parser)| screen / parser)
            .collect();
        report.share(name, &shares, TARGET_SHARE, LIMIT_SHARE);
        let screen = median(&runs.iter().map(|run| run.0).collect::<Vec<_>>());
        let parser = median(&runs.iter().map(|run| run.1).collect::<Vec<_>>());
        rates.push(format!("{name} {screen:.0} ({parser:.0})"));
    }
    report.note(format!(
        "Median MiB/s through a {COLUMNS}x{LINES} screen (bare parser): {}.",
        rates.join(", ")
    ));
    report.finish()
}
