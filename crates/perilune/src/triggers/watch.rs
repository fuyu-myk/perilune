//! Lines checked for triggers that notify or mark the tab, each once, as a line feed
//! finishes it. A line feed runs once, so redraws and resizes never check a line again,
//! and a line that scrolls away in the same chunk was checked before it went. A line
//! still being written waits for its line feed: until then the program may rewrite it,
//! as progress bars do, and a chunk can end part way through a word.
//!
//! A program that redraws lines in place, as some agents do while they work, finishes
//! the same line on the same row again; that is not news, so it is not reported again.

use std::cell::Cell;
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::term::TermMode;
use perilune_term::{LineFeeds, Marker};

use super::line::{self, MAX_LINE_CHARS};
use super::{Hit, Rules};

/// Cells a chunk may read per byte it brings. A line costs a cell per character and one
/// for its row, and printing it takes a byte per character and its line feed, so only
/// lines finished again and again, as by moving up and feeding a line, run short.
const BUDGET_PER_BYTE: usize = 4;
/// What unspent budget builds up to, for a synchronized update that lands all at once.
const MAX_BUDGET: usize = 1 << 20;
/// The time a chunk may spend matching, apart from reading output in: half a 60 Hz
/// frame, since drawing waits while a chunk is read. Ordinary output fits, even 64 KiB of
/// CJK text under four Unicode word-boundary triggers, which takes about 4 ms.
const WATCH_TIME: Duration = Duration::from_millis(8);
/// The time spent matching, apart from reading output in. Every line is timed: charging
/// some at the rate others took let one slow sample, a regex warming up or the thread
/// being descheduled, skip ordinary output. The clock costs about 20 ns a line.
#[derive(Debug, Clone, Copy)]
struct MatchClock {
    limit: Duration,
    used: Duration,
    spent: bool,
}

impl Default for MatchClock {
    fn default() -> Self {
        Self::new(WATCH_TIME)
    }
}

impl MatchClock {
    fn new(limit: Duration) -> Self {
        Self {
            limit,
            used: Duration::ZERO,
            spent: false,
        }
    }

    fn left(&self) -> bool {
        !self.spent
    }

    /// Runs `matching` and counts its time.
    fn time<R>(&mut self, matching: impl FnOnce() -> R) -> R {
        let started = Instant::now();
        let result = matching();
        self.used = self.used.saturating_add(started.elapsed());
        self.spent = self.used >= self.limit;
        result
    }
}

/// Where the lines being finished come from: a program, or the shell drawing its prompt
/// and echoing the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// Until the shell marks a prompt, every line counts as output.
    #[default]
    Output,
    Shell,
}

impl Source {
    /// Where lines come from once `marker` ends a segment of output. Full-screen
    /// programs' markers are not the shell's.
    pub fn after<T>(self, term: &Term<T>, marker: Option<&Marker>) -> Self {
        if full_screen(term) {
            return self;
        }
        match marker {
            Some(Marker::CommandStart { .. }) => Source::Output,
            Some(Marker::PromptStart | Marker::InputStart | Marker::CommandEnd { .. }) => {
                Source::Shell
            }
            _ => self,
        }
    }
}

fn full_screen<T>(term: &Term<T>) -> bool {
    term.mode().contains(TermMode::ALT_SCREEN)
}

/// A line read as a line feed finished it.
struct Finished {
    /// Its last row's place among the rows remembered.
    place: usize,
    /// What it holds, when read to its end and not blank.
    key: Option<u64>,
    /// The pieces it was read in.
    pieces: usize,
}

/// What a pane's watcher keeps from one chunk of output to the next.
#[derive(Debug, Default)]
pub struct WatchState {
    /// What each row on screen last finished, top first, to tell a redraw from news.
    rows: VecDeque<Option<u64>>,
    /// Columns and rows `rows` was kept for; a resize rewraps every line.
    size: (usize, usize),
    /// Cells left to read.
    budget: usize,
    /// The pieces of the line being read, kept to reuse their memory.
    pieces: Vec<String>,
    /// The time this chunk has left to match.
    clock: MatchClock,
    /// The time each chunk may take, when not [`WATCH_TIME`].
    limit: Option<Duration>,
    /// The version of the rules last watched for.
    rules: u64,
    hits: Vec<Hit>,
    #[cfg(test)]
    read: usize,
}

impl WatchState {
    /// Readies for a chunk of `bytes` bytes of output, to be watched for `rules`.
    pub fn begin(&mut self, bytes: usize, rules: &Rules) {
        // Output went unwatched while there were no rules to report, so what the rows
        // finished since is unknown.
        if self.rules != rules.version() {
            self.rules = rules.version();
            self.size = (0, 0);
        }
        let earned = bytes
            .saturating_mul(BUDGET_PER_BYTE)
            .saturating_add(MAX_LINE_CHARS);
        self.budget = self.budget.saturating_add(earned).min(MAX_BUDGET);
        self.clock = MatchClock::new(self.limit.unwrap_or(WATCH_TIME));
    }

    fn out_of_time(&self) -> bool {
        !self.clock.left()
    }

    /// The row the cursor is on, as a place in `rows`, after a resize clears them.
    fn place<T>(&mut self, term: &Term<T>) -> Option<usize> {
        let size = (term.columns(), term.screen_lines());
        if self.size != size {
            self.size = size;
            self.rows = std::iter::repeat_n(None, size.1).collect();
        }
        usize::try_from(term.grid().cursor.point.line.0).ok()
    }

    /// Reads the line under the cursor into `pieces`, its last row as far as `extent`
    /// when known. A line the budget runs out on is not read to its end, and none is read
    /// once the budget is spent.
    fn finished<T>(&mut self, term: &Term<T>, extent: Option<usize>) -> Option<Finished> {
        let place = self.place(term).filter(|_| self.budget > 0)?;
        let cursor = term.grid().cursor.point.line;
        // No further back than the budget could read.
        let rows = self.budget / (term.columns() + 1);
        let mut at = line::start_within(term, cursor, rows);
        let (mut used, mut cost, mut empty) = (0, 0, true);
        let mut hasher = DefaultHasher::new();
        let complete = loop {
            if self.pieces.len() == used {
                self.pieces.push(String::new());
            }
            let piece = &mut self.pieces[used];
            let read = line::read_text(term, at, extent, piece);
            piece.hash(&mut hasher);
            empty &= piece.is_empty();
            used += 1;
            cost += read.cost;
            if read.last >= cursor {
                break true;
            }
            if cost >= self.budget {
                break false;
            }
            at = read.last + 1;
        };
        self.budget = self.budget.saturating_sub(cost);
        #[cfg(test)]
        {
            self.read += cost;
        }
        Some(Finished {
            place,
            key: (complete && !empty).then(|| hasher.finish()),
            pieces: used,
        })
    }

    /// Remembers what the row at `place` finished.
    fn remember(&mut self, place: usize, key: Option<u64>) {
        if let Some(slot) = self.rows.get_mut(place) {
            *slot = key;
        }
    }

    /// The shell finished a line on the cursor's row, which is no longer what it held.
    fn forget_row<T>(&mut self, term: &Term<T>) {
        if let Some(slot) = self.place(term).and_then(|place| self.rows.get_mut(place)) {
            *slot = None;
        }
    }

    /// Forgets what every row finished, after lines moved some other way.
    pub fn forget(&mut self) {
        self.size = (0, 0);
    }

    /// The lines moved up past the row the line feed left: so do the rows' memories.
    fn scrolled(&mut self) {
        self.rows.pop_front();
        self.rows.push_back(None);
    }

    /// The lines that matched since the last call, the first for each trigger.
    pub fn take_hits(&mut self) -> Vec<Hit> {
        std::mem::take(&mut self.hits)
    }
}

/// Watches one chunk of output.
pub struct Watch<'a> {
    pub state: &'a mut WatchState,
    pub rules: &'a Rules,
    pub source: &'a Cell<Source>,
}

impl<L> LineFeeds<L> for Watch<'_> {
    fn before(&mut self, term: &Term<L>, extent: Option<usize>) {
        if full_screen(term) {
            return;
        }
        // Lines skipped for want of time are not remembered, so they count when redrawn.
        if self.source.get() == Source::Shell || self.state.out_of_time() {
            self.state.forget_row(term);
            return;
        }
        let Some(found) = self.state.finished(term, extent) else {
            return;
        };
        let rules = self.rules;
        let state = &mut *self.state;
        let seen = state.rows.get(found.place).copied().flatten();
        if found.key.is_none() || seen == found.key {
            state.remember(found.place, found.key);
            return;
        }
        let mut checked = 0;
        for piece in &state.pieces[..found.pieces] {
            if !state.clock.left() {
                break;
            }
            for rule in state.clock.time(|| rules.reporting(piece)) {
                if !state.hits.iter().any(|hit| hit.trigger == rule.index) {
                    state.hits.push(Hit::of(rule, piece));
                }
            }
            checked += 1;
        }
        // A line cut short for time is not remembered, so a redraw checks it again.
        let whole = checked == found.pieces;
        state.remember(found.place, found.key.filter(|_| whole));
    }

    // The rows remembered are the main screen's, which a full-screen program leaves alone.
    fn scrolled(&mut self, term: &Term<L>) {
        if !full_screen(term) {
            self.state.scrolled();
        }
    }

    fn rearranged(&mut self, term: &Term<L>) {
        if !full_screen(term) {
            self.state.forget();
        }
    }
}

#[cfg(test)]
mod tests {
    use perilune_config::TriggerConfig;
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;
    use crate::pane::PaneListener;
    use crate::triggers::line::MAX_LINE_CHARS;
    use crate::triggers::tests::reporting;

    struct Watched {
        screen: Screen<PaneListener>,
        state: WatchState,
        source: Cell<Source>,
        rules: Rules,
    }

    impl Watched {
        fn new(
            columns: usize,
            lines: usize,
            scrollback: usize,
            triggers: &[TriggerConfig],
        ) -> Self {
            let config = Config {
                scrolling_history: scrollback,
                ..Config::default()
            };
            Self {
                screen: Screen::new(
                    TermSize::new(columns, lines),
                    config,
                    PaneListener::default(),
                ),
                state: WatchState::default(),
                source: Cell::new(Source::default()),
                rules: Rules::compile(triggers),
            }
        }

        /// Feeds a chunk as a pane's reader does, and the lines it reported.
        fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
            let source = &self.source;
            self.state.begin(bytes.len(), &self.rules);
            let mut watch = Watch {
                state: &mut self.state,
                rules: &self.rules,
                source,
            };
            self.screen.feed_watching(
                bytes,
                |term, _, marker| source.set(source.get().after(term, marker)),
                &mut watch,
            );
            self.state
                .take_hits()
                .into_iter()
                .map(|hit| hit.line)
                .collect()
        }
    }

    fn errors() -> Watched {
        Watched::new(20, 4, 100, &[reporting("error")])
    }

    #[test]
    fn a_line_is_reported_once_its_line_feed_finishes_it() {
        let mut watched = errors();
        assert_eq!(
            watched.feed(b"ok\r\nerror one\r\nerror two\r\n"),
            ["error one"]
        );
        assert_eq!(watched.feed(b"error thr"), Vec::<String>::new());
        assert_eq!(watched.feed(b"ee"), Vec::<String>::new());
        assert_eq!(watched.feed(b"\r\n"), ["error three"]);
    }

    #[test]
    fn lines_that_scroll_away_within_a_chunk_are_still_checked() {
        let mut watched = Watched::new(20, 3, 0, &[reporting("error")]);
        let mut chunk = b"error early\r\n".to_vec();
        chunk.extend(b"more\r\n".repeat(10));
        assert_eq!(watched.feed(&chunk), ["error early"]);
    }

    #[test]
    fn the_prompt_and_command_line_do_not_count_once_the_shell_marks_them() {
        let mut watched = Watched::new(30, 6, 100, &[reporting("error")]);
        let session = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07echo error\r\n",
            "\x1b]133;C\x07error printed\r\n",
            "\x1b]133;D;0\x07\x1b]133;A\x07$ error typed\r\n",
        );
        assert_eq!(watched.feed(session.as_bytes()), ["error printed"]);
    }

    #[test]
    fn nothing_counts_while_a_full_screen_program_is_up() {
        let mut watched = errors();
        assert!(watched.feed(b"\x1b[?1049herror in vim\r\n").is_empty());
        assert!(
            watched.feed(b"\x1b]133;A\x07").is_empty(),
            "its markers are not the shell's"
        );
        assert_eq!(watched.feed(b"\x1b[?1049lerror after\r\n"), ["error after"]);
    }

    #[test]
    fn a_line_redrawn_in_place_is_not_news_but_a_changed_one_is() {
        let mut watched = errors();
        assert_eq!(watched.feed(b"error one\r\nnext"), ["error one"]);
        assert!(watched.feed(b"\x1b[1A\r\x1b[2Kerror one\r\n").is_empty());
        assert_eq!(
            watched.feed(b"\x1b[1A\r\x1b[2Kerror two\r\n"),
            ["error two"]
        );
    }

    #[test]
    fn the_same_line_after_clearing_the_screen_is_news() {
        let mut watched = errors();
        assert_eq!(watched.feed(b"error one\r\n"), ["error one"]);
        let again = watched.feed(b"\x1b[H\x1b[2Jerror one\r\n");
        assert_eq!(again, ["error one"], "a tool run again after clearing");
        let scrolled = watched.feed(b"\x1b[2S\x1b[Herror one\r\n");
        assert_eq!(scrolled, ["error one"], "lines scrolled by a sequence");
    }

    #[test]
    fn rows_are_followed_when_text_wraps_off_the_bottom_row() {
        let mut watched = Watched::new(10, 3, 100, &[reporting("error")]);
        assert_eq!(watched.feed(b"a\r\nerror A\r\n"), ["error A"]);
        // Wrapping on the last row scrolls the screen, so "error A" is now on the top row.
        assert!(watched.feed(b"0123456789xy").is_empty());
        assert!(
            watched.feed(b"\x1b[1;1H\x1b[2Kerror A\r\n").is_empty(),
            "a redraw"
        );
    }

    #[test]
    fn rows_are_followed_when_a_wide_character_wraps_off_the_bottom_row() {
        let mut watched = Watched::new(10, 3, 100, &[reporting("error")]);
        assert_eq!(watched.feed(b"\r\n\r\nerror A\r\n"), ["error A"]);
        // It does not fit in the last column, so it wraps and scrolls the screen.
        assert!(watched.feed("012345678中".as_bytes()).is_empty());
        assert!(
            watched.feed(b"\x1b[1;1H\x1b[2Kerror A\r\n").is_empty(),
            "a redraw"
        );
    }

    #[test]
    fn an_image_placed_leaves_no_memories_behind() {
        let mut watched = errors();
        assert_eq!(watched.feed(b"error one\r\n"), ["error one"]);
        // One red pixel, which takes a row and may scroll the screen.
        assert!(
            watched
                .feed(b"\x1b_Ga=T,f=32,s=1,v=1;/wAA/w==\x1b\\")
                .is_empty()
        );
        let again = watched.feed(b"\x1b[1;1H\x1b[2Kerror one\r\n");
        assert_eq!(again, ["error one"], "the rows may have moved");
    }

    #[test]
    fn a_line_feed_below_the_scroll_region_moves_nothing() {
        let mut watched = Watched::new(20, 5, 100, &[reporting("error")]);
        assert_eq!(watched.feed(b"\x1b[4;1Herror one\r\n"), ["error one"]);
        assert!(watched.feed(b"\x1b[1;2r\x1b[5;1Hx\r\n").is_empty());
        let redrawn = watched.feed(b"\x1b[4;1H\x1b[2Kerror one\r\n");
        assert!(redrawn.is_empty(), "row 4 still holds it: {redrawn:?}");
    }

    #[test]
    fn a_region_set_late_in_a_synchronized_update_applies_only_after_it_is_set() {
        let mut watched = Watched::new(20, 4, 100, &[reporting("error")]);
        assert!(watched.feed(b"a\r\nb\r\nc\r\n").is_empty());
        // The line feed scrolls the whole screen; the region comes after it.
        let update = watched.feed(b"\x1b[?2026herror X\r\n\x1b[1;2r\x1b[?2026l");
        assert_eq!(update, ["error X"]);
        let redrawn = watched.feed(b"\x1b[r\x1b[3;1H\x1b[2Kerror X\r\n");
        assert!(redrawn.is_empty(), "a redraw: {redrawn:?}");
    }

    #[test]
    fn new_triggers_start_without_memories_of_old_lines() {
        let mut watched = errors();
        assert_eq!(watched.feed(b"error one\r\nnext"), ["error one"]);
        watched.rules = Rules::compile(&[reporting("error")]);
        let redrawn = watched.feed(b"\x1b[1A\r\x1b[2Kerror one\r\n");
        assert_eq!(
            redrawn,
            ["error one"],
            "the old rules might have missed lines"
        );
    }

    #[test]
    fn every_piece_of_a_very_long_line_is_checked() {
        let mut watched = Watched::new(100, 10, 200, &[reporting("^error"), reporting("FAIL")]);
        let line = format!("error{}FAIL{}\r\n", "x".repeat(4500), "x".repeat(4500));
        let hits = watched.feed(line.as_bytes());
        assert_eq!(hits.len(), 2, "the first piece and a middle one");
        assert!(hits[0].starts_with("errorxxx"), "{}", &hits[0][..10]);
    }

    #[test]
    fn the_end_of_a_very_long_line_is_checked() {
        for columns in [100, 128] {
            let mut watched = Watched::new(columns, 10, 200, &[reporting("error$")]);
            let line = format!("{}error\r\n", "x".repeat(4995));
            assert_eq!(watched.feed(line.as_bytes()).len(), 1, "{columns} columns");
        }
    }

    #[test]
    fn short_lines_in_a_wide_pane_are_all_checked() {
        let mut watched = Watched::new(250, 50, 1000, &[reporting("FAIL")]);
        // The bytes are what count here; a busy machine must not run out the clock.
        watched.state.limit = Some(Duration::from_secs(60));
        for chunk in 0..200 {
            let lines = (0..150).map(|n| match n {
                40 => "FAIL x\r\n".to_owned(),
                n => format!("ok {n}\r\n"),
            });
            let bytes: String = lines.collect();
            assert_eq!(watched.feed(bytes.as_bytes()), ["FAIL x"], "chunk {chunk}");
        }
    }

    #[test]
    fn only_time_spent_matching_counts() {
        let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
        let mut clock = MatchClock::new(Duration::from_millis(5));
        clock.time(|| ());
        pause(10);
        clock.time(|| ());
        assert!(
            clock.left(),
            "reading output between matches is not matching"
        );
        clock.time(|| pause(10));
        assert!(!clock.left());
    }

    #[test]
    fn a_chunk_stops_matching_once_its_time_is_spent() {
        let triggers = [reporting("a$"), reporting("b$")];
        let mut watched = Watched::new(20, 5, 100, &triggers);
        watched.state.limit = Some(std::time::Duration::ZERO);
        assert_eq!(watched.feed(b"error a\r\nerror b\r\n"), ["error a"]);
        assert_eq!(
            watched.feed(b"error b\r\n"),
            ["error b"],
            "each chunk has its own"
        );
    }

    #[test]
    fn a_long_line_cut_short_for_time_is_checked_again_when_redrawn() {
        let mut watched = Watched::new(100, 60, 200, &[reporting("FAIL")]);
        watched.state.limit = Some(Duration::ZERO);
        let line = format!("{}FAIL\r\n", "x".repeat(4500));
        assert!(
            watched.feed(line.as_bytes()).is_empty(),
            "no time past its first piece"
        );
        watched.state.limit = None;
        let redrawn = watched.feed(format!("\x1b[H{line}").as_bytes());
        assert_eq!(redrawn.len(), 1, "its second piece was never checked");
    }

    #[test]
    fn the_same_line_printed_again_below_is_news() {
        let mut watched = Watched::new(20, 3, 100, &[reporting("error")]);
        for _ in 0..5 {
            assert_eq!(watched.feed(b"error\r\n"), ["error"]);
        }
    }

    #[test]
    fn finishing_a_long_line_over_and_over_reads_only_so_much() {
        let mut watched = Watched::new(100, 50, 100, &[reporting("x")]);
        let long = "x".repeat(4000);
        watched.feed(long.as_bytes());
        // Each line feed finishes the long line again, which a byte or two cannot pay for.
        let again = b"\x1b[1A\n".repeat(1000);
        watched.feed(&again);
        // What two chunks earn, and the line read when the budget was all but spent.
        let allowed = 3 * MAX_LINE_CHARS + BUDGET_PER_BYTE * (long.len() + again.len());
        assert!(watched.state.read > 4000, "{}", watched.state.read);
        assert!(
            watched.state.read <= allowed,
            "{} > {allowed}",
            watched.state.read
        );
    }
}
