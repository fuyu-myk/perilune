//! vttest, run through a session as the app would run it. Every screen it draws goes to a
//! transcript to review, and each must come back the same when a client reattaches.
//!
//! Opt-in, as it needs vttest (`brew install vttest`; PERILUNE_VTTEST names one elsewhere):
//! `cargo test -p perilune-host --test vttest -- --ignored --nocapture`

mod support;

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use perilune_client::Connection;
use perilune_config::Paths;
use perilune_proto::{HostMessage, SessionId};
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line};
use perilune_term::alacritty_terminal::term::cell::{Cell, Flags};
use perilune_term::alacritty_terminal::term::{Config, Term, TermMode};
use perilune_term::alacritty_terminal::vte::ansi::{Color, NamedColor};
use perilune_term::{Screen, TermSize};
use support::*;

const COLUMNS: u16 = 80;
const ROWS: u16 = 24;
/// How long the screen stays still before it counts as drawn.
const QUIET: Duration = Duration::from_millis(600);
/// How long a key may go unanswered before the run counts as stuck.
const ANSWER: Duration = Duration::from_secs(20);
const MAX_STEPS: usize = 1500;
const MAX_DIFFERENCES: usize = 12;

/// A listener for the reattached screen, which answers nothing.
#[derive(Clone)]
struct Quiet;

impl EventListener for Quiet {}

fn vttest() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PERILUNE_VTTEST") {
        return Some(path.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("vttest"))
        .find(|path| path.is_file())
}

#[test]
#[ignore = "needs vttest; run with --ignored"]
fn vttest_screens_come_back_the_same_on_reattach() {
    let Some(vttest) = vttest() else {
        eprintln!("skipping: no vttest on PATH or in PERILUNE_VTTEST");
        return;
    };
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), "/bin/sh".into()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    wait_for_prompt(&mut terminal);
    terminal.resize(COLUMNS, ROWS);
    terminal.type_line(&format!(
        "exec '{}' -l vttest.log 24x80.80",
        vttest.display()
    ));

    let mut run = Run::default();
    drive(&mut terminal, &paths, id, &mut run);

    let out = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let transcript = out.join("vttest.txt");
    std::fs::write(&transcript, &run.transcript).unwrap();
    if let Err(err) = std::fs::copy(root.path().join("vttest.log"), out.join("vttest.log")) {
        eprintln!("no vttest.log: {err}");
    }
    eprintln!("transcript: {}", transcript.display());
    assert!(
        run.differences.is_empty(),
        "{} screens came back different on reattach:\n{}",
        run.differences.len(),
        run.differences.join("\n")
    );
}

#[derive(Default)]
struct Run {
    transcript: String,
    differences: Vec<String>,
}

/// The items each menu runs, found by its title. Settings and tests that need someone at a
/// keyboard stay out; a menu not named here is left at once and said so.
const PLANS: &[(&str, &[&str])] = &[
    (
        "VT100 test program",
        &["1", "2", "3", "4", "6", "7", "8", "9", "10", "11"],
    ),
    ("Menu 3: Character-Set Tests", &["8", "9", "10", "11"]),
    (
        "Menu 6: Terminal Reports",
        &["1", "2", "3", "4", "5", "6", "7"],
    ),
    (
        "Test of known bugs",
        &["1", "2", "3", "4", "5", "6", "7", "8", "9"],
    ),
    ("Menu 10: Test of reset", &["1", "2", "3"]),
    (
        "Menu 11: Non-VT100 Tests",
        &["1", "2", "3", "4", "5", "6", "7", "8"],
    ),
    // Each later model's menu offers the one before it again, which runs once only.
    ("Menu 11.1: VT220 Tests", &["1", "2", "3", "6"]),
    ("Menu 11.2: VT320 Tests", &["2", "3", "4", "5", "6"]),
    ("Menu 11.3: VT420 Tests", &["2", "3", "6", "7", "8"]),
    ("Menu 11.4: VT520 Tests", &["2", "5", "6"]),
    (
        "Menu 11.5: ISO-6429 (ECMA-48) Cursor-Movement",
        &["1", "2", "3", "4", "5", "6", "7", "8", "9"],
    ),
    (
        "Menu 11.6: ISO 6429 colors",
        &["2", "3", "4", "5", "6", "7", "8", "9"],
    ),
    (
        "Menu 11.7: Miscellaneous ISO-6429",
        &["1", "2", "3", "4", "5", "6"],
    ),
    // Fonts and mouse need someone there, and window changes would resize the session.
    ("Menu 11.8: XTERM special features", &["2", "3", "7", "9"]),
    ("Menu 11.1.1: VT220 Reports", &["1"]),
    // Send/Receive mode needs someone typing.
    ("Menu 11.1.2: VT220 Screen-Display Tests", &["2", "3", "4"]),
    ("Menu 11.2.2: VT320 Cursor-Movement Tests", &["1", "2"]),
    ("Menu 11.2.3: Page Format Tests", &["1", "2"]),
    ("Menu 11.2.4: Page Format Tests", &[]),
    ("Menu 11.2.5: VT320 Reports", &["2", "3", "4", "5", "6"]),
    ("Menu 11.2.6: VT320 Screen-Display Tests", &["2"]),
    // The margin menus run their tests again with left and right margins: DECLRMM on and
    // each margin setting stepped on three times, to the middle of the screen.
    (
        "Menu 11.3.2: VT420 Cursor-Movement Tests",
        &["7", "8", "9", "10", "3", "5", "5", "5", "9", "10"],
    ),
    // With the margins it shows DECRQM's and DECRQSS's answers too.
    (
        "Menu 11.3.3: VT420 Editing Sequence Tests",
        &[
            "9", "10", "11", "12", "13", "2", "3", "3", "3", "4", "4", "4", "6", "8", "10", "11",
            "12", "13",
        ],
    ),
    (
        "Menu 11.3.6: VT420 Rectangular Area Tests",
        &["7", "8", "9", "10", "11", "12"],
    ),
    ("Menu 11.3.7: VT420 Reports", &["2", "3"]),
    ("Menu 11.3.8: VT420 Screen-Display Tests", &["2"]),
    // Again in origin mode, which addresses columns from the left margin.
    (
        "Menu 11.4.2: VT520 Cursor-Movement",
        &[
            "7", "8", "9", "10", "11", "12", "13", "14", "2", "3", "5", "5", "5", "7", "8", "9",
            "10", "11", "12", "13", "14",
        ],
    ),
    ("Menu 11.4.5: VT520 Reports", &["2", "3"]),
    ("Menu 11.4.6: VT520 Screen-Display Tests", &["1", "2", "3"]),
    (
        "Menu 11.6.6: Test VT102-style features with BCE",
        &["1", "2", "3"],
    ),
    (
        "Menu 11.6.7: Miscellaneous ISO-6429",
        &["1", "2", "3", "4", "5", "6"],
    ),
    ("Menu 11.7.1: Protected-Areas Tests", &["2"]),
    (
        "Menu 11.8.2: XTERM miscellaneous reports",
        &["2", "3", "4", "5"],
    ),
];

/// Answers each screen vttest draws until it exits, the steps run out or it gets stuck.
fn drive(terminal: &mut VirtualTerminal, paths: &Paths, id: SessionId, run: &mut Run) {
    let mut queues = Queues::new();
    let mut sent = String::from("(start)");
    let mut unknown = 0;
    for step in 0..MAX_STEPS {
        if !next_screen(terminal) {
            writeln!(run.transcript, "\n=== stuck after {sent:?}").unwrap();
            return;
        }
        let mut reply = answer(terminal, &mut queues);
        if reply.is_none() {
            // vttest sleeps in places, as after a reset, before it asks anything.
            terminal.settle(PATIENCE);
            reply = answer(terminal, &mut queues);
        }
        record(run, step, &sent, terminal, paths, id);
        let text = terminal.text();
        if text.contains("Enter choice number") {
            let title = menu_title(&text);
            if !PLANS.iter().any(|(name, _)| title.contains(name)) {
                let items = plan(&title, &text).join(" ");
                writeln!(run.transcript, "  UNPLANNED MENU, ran {items}").unwrap();
            }
        }
        let keys = match reply {
            Some(Answer::Keys(keys)) => {
                unknown = 0;
                keys
            }
            Some(Answer::Exit) => {
                terminal.send(enter(terminal, "0").as_bytes());
                terminal.last_output_before(QUIET);
                return;
            }
            None => {
                unknown += 1;
                if unknown > 3 {
                    writeln!(run.transcript, "\n=== no prompt known, giving up").unwrap();
                    return;
                }
                writeln!(run.transcript, "  NO PROMPT, sent Return").unwrap();
                enter(terminal, "")
            }
        };
        terminal.send(keys.as_bytes());
        sent = keys;
    }
}

/// How long a screen without a prompt is given before the run presses Return.
const PATIENCE: Duration = Duration::from_secs(6);

enum Answer {
    Keys(String),
    /// The main menu has run everything planned.
    Exit,
}

/// What to type at the screen showing now, or none if it asks nothing the run knows.
fn answer(terminal: &VirtualTerminal, queues: &mut Queues) -> Option<Answer> {
    let text = terminal.text();
    if text.contains("Enter choice number") {
        let title = menu_title(&text);
        let queue = queues
            .entry(title.clone())
            .or_insert_with(|| plan(&title, &text).into());
        return Some(match queue.pop_front() {
            Some(item) => Answer::Keys(enter(terminal, &item)),
            None if title.contains(PLANS[0].0) => Answer::Exit,
            None => {
                queues.remove(&title);
                Answer::Keys(enter(terminal, "0"))
            }
        });
    }
    if text.contains("Please enter the new window name") {
        return Some(Answer::Keys(enter(terminal, "vttest title")));
    }
    if text.contains("Enter 0 to exit") {
        return Some(Answer::Keys(enter(terminal, "0")));
    }
    if text.contains("Push <RETURN>") || text.contains("Push the RETURN key") {
        return Some(Answer::Keys(enter(terminal, "")));
    }
    None
}

/// The items left to run in each menu met so far, by its title.
type Queues = HashMap<String, VecDeque<String>>;

/// A menu's `Menu 11.2:` line, or its first line if it has none.
fn menu_title(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines()
        .find(|line| line.starts_with("Menu ") && line.contains(':'))
        .or_else(|| lines().next())
        .unwrap_or_default()
        .to_owned()
}

/// Labels of items that change settings, or offer another menu again, rather than test.
const NOT_TESTS: &[&str] = &[
    "Enable",
    "Disable",
    "Do not",
    "Show",
    "Reset",
    "Specify",
    "Set ",
    "Select",
    "Use ",
    "Test Keyboard",
];

/// The items a menu runs: as `PLANS` says, or else every test it lists.
fn plan(title: &str, text: &str) -> Vec<String> {
    if let Some((_, items)) = PLANS.iter().find(|(name, _)| title.contains(name)) {
        return items.iter().map(|item| (*item).to_owned()).collect();
    }
    text.lines()
        .filter_map(|line| line.trim().split_once(". "))
        .filter(|(number, label)| {
            number.parse::<u32>().is_ok_and(|number| number > 0)
                && !NOT_TESTS.iter().any(|word| label.starts_with(word))
                && !(label.starts_with("Test VT") && label.ends_with("features"))
        })
        .map(|(number, _)| number.to_owned())
        .collect()
}

/// `typed` then Return, which sends CR LF in LineFeed/NewLine mode, as the app's does.
fn enter(terminal: &VirtualTerminal, typed: &str) -> String {
    let newline = terminal
        .term()
        .mode()
        .contains(TermMode::LINE_FEED_NEW_LINE);
    format!("{typed}{}", if newline { "\r\n" } else { "\r" })
}

/// Waits for what the last keys drew; false if nothing came. A test that never stops
/// drawing, as one waiting on answers Perilune does not give, is taken as it stands.
fn next_screen(terminal: &mut VirtualTerminal) -> bool {
    let start = Instant::now();
    let mut last = None;
    loop {
        if terminal.pump(Duration::from_millis(50)) {
            last = Some(Instant::now());
        }
        match last {
            Some(last) if last.elapsed() >= QUIET => return true,
            Some(_) if start.elapsed() >= BUSY => return true,
            None if start.elapsed() >= ANSWER => return false,
            _ => {}
        }
    }
}

/// How long a screen may keep changing before the run takes it as it is.
const BUSY: Duration = Duration::from_secs(30);

fn record(
    run: &mut Run,
    step: usize,
    sent: &str,
    terminal: &VirtualTerminal,
    paths: &Paths,
    id: SessionId,
) {
    let live = terminal.term();
    let out = &mut run.transcript;
    writeln!(out, "\n=== step {step}, after {sent:?}").unwrap();
    writeln!(out, "+{}+", "-".repeat(COLUMNS.into())).unwrap();
    for line in 0..live.screen_lines() {
        let row: String = (0..live.columns())
            .map(|column| live.grid()[Line(line as i32)][Column(column)].c)
            .collect();
        writeln!(out, "|{row}|").unwrap();
    }
    writeln!(out, "+{}+", "-".repeat(COLUMNS.into())).unwrap();
    let cursor = live.grid().cursor.point;
    writeln!(
        out,
        "cursor {},{} modes {:?}",
        cursor.line.0,
        cursor.column.0,
        live.mode()
    )
    .unwrap();
    for (line, spans) in styled_spans(live) {
        writeln!(out, "  row {line}: {}", spans.join("; ")).unwrap();
    }
    let again = reattached(paths, id);
    let differences = differences(live, again.term());
    if !differences.is_empty() {
        writeln!(out, "  REATTACH DIFFERS:").unwrap();
        for difference in &differences {
            writeln!(out, "    {difference}").unwrap();
        }
        run.differences
            .push(format!("step {step} after {sent:?}: {}", differences[0]));
    }
}

/// What a client attaching now would draw: the host's snapshot on a fresh screen.
fn reattached(paths: &Paths, id: SessionId) -> Screen<Quiet> {
    let (_sender, mut receiver) = Connection::open(paths, id)
        .unwrap()
        .view("vttest", 1, false)
        .unwrap();
    let mut screen = Screen::new(
        TermSize::new(COLUMNS.into(), ROWS.into()),
        Config {
            kitty_keyboard: true,
            ..Config::default()
        },
        Quiet,
    );
    loop {
        match receiver.recv().unwrap() {
            Some(HostMessage::Snapshot(bytes)) => {
                screen.feed(&bytes, |_, _, _| {});
                return screen;
            }
            Some(_) => {}
            None => panic!("the host hung up on a viewer"),
        }
    }
}

/// What a cell shows, as a snapshot redraws it: a tab shows as the blank it is, and a
/// blank's weight and colour show only when it is inverse, underlined or struck through.
fn look(cell: &Cell) -> (char, Flags, Color, Color, Vec<char>) {
    let shown = Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT;
    let structure = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    let zerowidth = cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default();
    let flags = cell.flags - Flags::WRAPLINE;
    let blank = matches!(cell.c, ' ' | '\t') && !flags.intersects(shown) && zerowidth.is_empty();
    if blank {
        let plain = Color::Named(NamedColor::Foreground);
        return (' ', flags & structure, plain, cell.bg, zerowidth);
    }
    (cell.c, flags, cell.fg, cell.bg, zerowidth)
}

fn differences(live: &Term<impl EventListener>, again: &Term<Quiet>) -> Vec<String> {
    let mut found = Vec::new();
    if live.mode() != again.mode() {
        found.push(format!(
            "modes: live {:?}, reattached {:?}",
            *live.mode() - *again.mode(),
            *again.mode() - *live.mode()
        ));
    }
    let (here, there) = (live.grid().cursor.point, again.grid().cursor.point);
    if here != there {
        found.push(format!("cursor: live {here:?}, reattached {there:?}"));
    }
    for line in 0..live.screen_lines() as i32 {
        for column in 0..live.columns() {
            let (a, b) = (
                &live.grid()[Line(line)][Column(column)],
                &again.grid()[Line(line)][Column(column)],
            );
            if look(a) != look(b) && found.len() < MAX_DIFFERENCES {
                found.push(format!(
                    "row {line} col {column}: live {:?}, reattached {:?}",
                    look(a),
                    look(b)
                ));
            }
        }
    }
    found
}

/// Runs of cells drawn other than plainly, per row, to read beside the text.
fn styled_spans(term: &Term<impl EventListener>) -> Vec<(usize, Vec<String>)> {
    let plain = (
        Flags::empty(),
        Color::Named(NamedColor::Foreground),
        Color::Named(NamedColor::Background),
    );
    let mut rows = Vec::new();
    for line in 0..term.screen_lines() {
        let row = &term.grid()[Line(line as i32)];
        let mut spans = Vec::new();
        let mut start = 0;
        let mut style = None;
        for column in 0..=term.columns() {
            let here = (column < term.columns()).then(|| {
                let cell = &row[Column(column)];
                (cell.flags - Flags::WRAPLINE, cell.fg, cell.bg)
            });
            if here != style {
                if let Some(style) = style.filter(|style| *style != plain) {
                    let (flags, fg, bg) = style;
                    spans.push(format!(
                        "{start}-{} {flags:?} fg {fg:?} bg {bg:?}",
                        column - 1
                    ));
                }
                start = column;
                style = here;
            }
        }
        if !spans.is_empty() {
            rows.push((line, spans));
        }
    }
    rows
}
