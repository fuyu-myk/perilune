//! How fast output goes through a screen, beside the parser alone, for a few kinds of
//! program output. Run with `cargo run --release -p perilune-term --example throughput`.

use std::time::{Duration, Instant};

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::VoidListener;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use perilune_term::{Screen, TermSize};

const COLUMNS: usize = 200;
const LINES: usize = 60;
const TARGET_BYTES: usize = 64 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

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

/// A name and the output it stands for.
type Case = (&'static str, fn() -> Vec<u8>);

fn size() -> TermSize {
    TermSize::new(COLUMNS, LINES)
}

fn through_screen(input: &[u8]) -> Duration {
    let mut screen = Screen::new(size(), Config::default(), Listener);
    let started = Instant::now();
    for chunk in input.chunks(CHUNK) {
        screen.feed(chunk, |_, _, _| {});
    }
    started.elapsed()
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

fn main() {
    let cases: [Case; 4] = [
        ("plain lines", plain_lines),
        ("coloured lines", coloured_lines),
        ("wide text", wide_text),
        ("full-screen redraws", full_screen_redraws),
    ];
    println!(
        "{COLUMNS}x{LINES}, {} MiB per case",
        TARGET_BYTES / 1024 / 1024
    );
    println!(
        "{:<22}{:>14}{:>14}{:>10}",
        "case", "screen MiB/s", "parser MiB/s", "ratio"
    );
    for (name, make) in cases {
        let input = make();
        let parser = rate(input.len(), through_parser(&input));
        let screen = rate(input.len(), through_screen(&input));
        println!(
            "{name:<22}{screen:>14.0}{parser:>14.0}{:>10.2}",
            screen / parser
        );
    }
}
