//! Fish sessions against their design targets: startup to the first prompt, keystrokes on
//! the command line and in the files picker, and reattach to a fully redrawn screen, each
//! as a client sees it through the host. Needs fish, and peri built beside the host first:
//! `cargo build --release -p perilune-cli && cargo bench -p perilune-host`.
//!
//! Commands typed here start with a space so fish keeps them out of its history.

#[path = "../tests/support/mod.rs"]
mod support;

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use perilune_bench::Report;
use perilune_client::{SpawnOptions, spawn_host};
use perilune_config::Paths;
use perilune_proto::{SessionId, WinSize};
use support::{COLUMNS, ROWS, VirtualTerminal};

const RUNS: usize = 10;
/// No output for this long after a keystroke means the screen is fully redrawn, with
/// highlighting and suggestion.
const QUIET: Duration = Duration::from_millis(250);
/// Long enough to type with fish suggesting the rest once the name is unique.
const FIXTURE: &str = "keystroke-latency-fixture.txt";
/// Folders and files in each, for the files picker to match against.
const TREE: (usize, usize) = (200, 100);
const PICKER_QUERY: &str = "crate17item4";

const FIRST_PROMPT_TARGET: Duration = Duration::from_millis(50);
const FIRST_PROMPT_LIMIT: Duration = Duration::from_millis(150);
const KEYSTROKE_TARGET: Duration = Duration::from_millis(16);
const KEYSTROKE_LIMIT: Duration = Duration::from_millis(32);
const REATTACH_TARGET: Duration = Duration::from_millis(100);
const REATTACH_LIMIT: Duration = Duration::from_millis(200);

/// Starts fish as the app does, as a login shell with the default config.
fn start(paths: &Paths, cwd: &Path, fish: &Path) -> SessionId {
    let mut options = SpawnOptions::new(WinSize::cells(COLUMNS, ROWS));
    options.command = vec![fish.into()];
    options.cwd = Some(cwd.to_path_buf());
    options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
    spawn_host(paths, &options).expect("a fish session")
}

/// Sends one key and times it until the screen stops changing.
fn time_key(terminal: &mut VirtualTerminal, key: char) -> Duration {
    let sent = Instant::now();
    terminal.send(key.to_string().as_bytes());
    let drawn = terminal
        .last_output_before(QUIET)
        .expect("a redraw after a keystroke");
    drawn - sent
}

/// From asking for a session to its first prompt on screen; the first, cold run is left out.
fn first_prompt(paths: &Paths, cwd: &Path, fish: &Path) -> Vec<Duration> {
    (0..=RUNS)
        .map(|_| {
            let started = Instant::now();
            let id = start(paths, cwd, fish);
            let mut terminal = VirtualTerminal::attach(paths, id);
            terminal.wait_for("❯");
            started.elapsed()
        })
        .skip(1)
        .collect()
}

/// Types a command one key at a time, timing each until fish stops redrawing the line.
fn keystrokes(paths: &Paths, cwd: &Path, fish: &Path) -> Vec<Duration> {
    let mut terminal = VirtualTerminal::attach(paths, start(paths, cwd, fish));
    terminal.wait_for("❯");
    terminal.settle(Duration::from_millis(500));
    let line = format!("cat {FIXTURE}");
    let shown = format!("❯ {line}");
    let mut suggested = false;
    let samples = line
        .chars()
        .enumerate()
        .map(|(typed, key)| {
            let took = time_key(&mut terminal, key);
            let before_last = typed + 1 < line.len();
            suggested |= before_last && terminal.text().lines().any(|row| row == shown);
            took
        })
        .collect();
    assert!(
        suggested,
        "fish never suggested {FIXTURE}; screen:\n{}",
        terminal.text()
    );
    samples
}

/// A project of `TREE` files such as `crates/crate_017/src/item_042.rs`.
fn tree(root: &Path) -> usize {
    let (folders, files) = TREE;
    for folder in 0..folders {
        let src = root.join(format!("crates/crate_{folder:03}/src"));
        std::fs::create_dir_all(&src).expect("a source folder");
        for file in 0..files {
            std::fs::write(src.join(format!("item_{file:03}.rs")), "").expect("a source file");
        }
    }
    folders * files
}

/// Opens the files picker on `tree` and times each key of a query until it stops redrawing.
fn picker_keystrokes(paths: &Paths, tree: &Path, files: usize, fish: &Path) -> Vec<Duration> {
    let mut terminal = VirtualTerminal::attach(paths, start(paths, tree, fish));
    terminal.wait_for("❯");
    terminal.settle(Duration::from_millis(500));
    terminal.send(b"\x14");
    terminal.wait_for(&format!(" {files}/{files}"));
    terminal.settle(Duration::from_millis(300));
    let samples = PICKER_QUERY
        .chars()
        .map(|key| time_key(&mut terminal, key))
        .collect();
    let all = format!(" {files}/{files}");
    terminal.wait_until("the query narrowing the list", |text| {
        text.contains(&format!("files> {PICKER_QUERY}")) && !text.contains(&all)
    });
    samples
}

/// Detaches and reattaches, timing each until the screen shows what it showed before.
fn reattach(paths: &Paths, cwd: &Path, fish: &Path) -> Vec<Duration> {
    let id = start(paths, cwd, fish);
    let mut terminal = VirtualTerminal::attach(paths, id);
    terminal.wait_for("❯");
    // Coloured rows filling the screen, held there with no prompt or clock to change.
    terminal.type_line(
        " for i in (seq 60); set_color (random choice red green yellow blue magenta cyan); \
         string repeat -n 8 \"row $i \"; end; set_color normal; sleep 600",
    );
    terminal.wait_for("row 60 row 60");
    terminal.settle(Duration::from_millis(300));
    let expected = terminal.text();
    let mut samples = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        terminal.detach();
        let started = Instant::now();
        terminal = VirtualTerminal::attach(paths, id);
        terminal.wait_until("the screen as it was", |text| text == expected);
        samples.push(started.elapsed());
    }
    samples
}

fn main() -> ExitCode {
    if !perilune_bench::benching() {
        return ExitCode::SUCCESS;
    }
    assert!(
        support::peri_next_to_host(),
        "build peri first: cargo build --release -p perilune-cli"
    );
    let fish = support::fish().expect("fish is installed");
    let (root, paths) = support::sandbox();
    let cwd = root.path().join("project");
    std::fs::create_dir_all(&cwd).expect("a project folder");
    std::fs::write(cwd.join(FIXTURE), "").expect("the fixture file");
    let project = root.path().join("tree");
    let files = tree(&project);

    let mut report = Report::new("Fish sessions through the host");
    report.time(
        "Startup to first prompt",
        &first_prompt(&paths, &cwd, &fish),
        FIRST_PROMPT_TARGET,
        FIRST_PROMPT_LIMIT,
    );
    report.time(
        "Keystroke to redraw, with highlighting and suggestion",
        &keystrokes(&paths, &cwd, &fish),
        KEYSTROKE_TARGET,
        KEYSTROKE_LIMIT,
    );
    report.time(
        &format!("Keystroke to redraw in the files picker, {files} files"),
        &picker_keystrokes(&paths, &project, files, &fish),
        KEYSTROKE_TARGET,
        KEYSTROKE_LIMIT,
    );
    report.time(
        "Reattach to fully redrawn screen",
        &reattach(&paths, &cwd, &fish),
        REATTACH_TARGET,
        REATTACH_LIMIT,
    );
    report.note(
        "Times are as a client sees them through the host, not including the app's own \
         drawing. Locally, fish also reads your own config.",
    );
    report.finish()
}
