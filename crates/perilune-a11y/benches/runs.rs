//! How long a full 200x60 pane takes to become text runs for a screen reader, which
//! happens at most ten times a second while one listens and the pane changes.
//! Run with `cargo bench -p perilune-a11y`.

use std::hint::black_box;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use perilune_a11y::text::{Caret, Drawn, Grid, runs};
use perilune_bench::Report;
use perilune_term::TermSize;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::VoidListener;
use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

const COLUMNS: usize = 200;
const LINES: usize = 60;
const SAMPLES: usize = 31;
const CALLS_PER_SAMPLE: u32 = 20;
const TARGET: Duration = Duration::from_micros(500);
const LIMIT: Duration = Duration::from_millis(2);

/// Every row filled to the edge, with wide and accented text among the plain.
fn full_pane() -> Term<VoidListener> {
    let mut term = Term::new(
        Config::default(),
        &TermSize::new(COLUMNS, LINES),
        VoidListener,
    );
    let mut parser: Processor<StdSyncHandler> = Processor::new();
    let unit = "src/lib.rs:42:7 warning: unused import `std::fmt` 日本語 café ";
    let row: String = unit.chars().cycle().take(COLUMNS - 10).collect();
    for _ in 0..LINES {
        parser.advance(&mut term, format!("\r\n{row}").as_bytes());
    }
    term
}

fn main() -> ExitCode {
    if !perilune_bench::benching() {
        return ExitCode::SUCCESS;
    }
    let term = full_pane();
    let rows: Vec<Drawn> = (0..LINES)
        .map(|line| Drawn::Line(Line(line as i32)))
        .collect();
    let grid = Grid {
        x: 0.0,
        y: 28.0,
        cell_width: 8.0,
        cell_height: 17.0,
    };
    let caret = Some(Caret {
        row: LINES - 1,
        column: COLUMNS - 5,
    });
    let samples: Vec<Duration> = (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..CALLS_PER_SAMPLE {
                black_box(runs(&term, black_box(&rows), 1, grid, caret, None));
            }
            started.elapsed() / CALLS_PER_SAMPLE
        })
        .collect();
    let mut report = Report::new("Text runs for a screen reader");
    report.time("full 200x60 pane", &samples, TARGET, LIMIT);
    report.finish()
}
