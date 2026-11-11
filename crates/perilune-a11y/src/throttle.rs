//! Spacing in time for what a screen reader is told.

use std::time::{Duration, Instant};

use crate::lines::Seen;
use crate::speech::sanitise;

/// Whether something happened lately: within `span` of the last time it was noted.
#[derive(Debug, Clone, Copy)]
pub struct Recent {
    span: Duration,
    at: Option<Instant>,
}

impl Recent {
    pub const fn new(span: Duration) -> Self {
        Self { span, at: None }
    }

    pub fn note(&mut self, now: Instant) {
        self.at = Some(now);
    }

    pub fn within(&self, now: Instant) -> bool {
        self.at
            .is_some_and(|at| now.saturating_duration_since(at) <= self.span)
    }
}

/// Most lines said at once.
const LINES: usize = 3;
/// Most characters of each line said.
const LINE_CHARACTERS: usize = 160;
/// Most characters said at once.
const MOST_CHARACTERS: usize = 400;
/// Lines are said at most this often.
const EVERY: Duration = Duration::from_secs(1);
/// While lines come faster than that, saying so at most this often.
const CONTINUES_EVERY: Duration = Duration::from_secs(5);
const CONTINUES: &str = "Output continues";
/// Output this long quiet ends a flood.
const QUIET: Duration = Duration::from_secs(1);

/// Says new lines as they come, without drowning out everything else: at most once a
/// second, three lines at a time. Past that, output is a flood, which is said to
/// continue at most every five seconds until it goes quiet.
#[derive(Debug, Default)]
pub struct Talk {
    /// The first lines waiting to be said, and how many came after them.
    waiting: Vec<String>,
    more: usize,
    said_at: Option<Instant>,
    continued_at: Option<Instant>,
    flooding: bool,
    /// When new lines last came.
    heard_at: Option<Instant>,
}

impl Talk {
    /// Takes in what a look saw, returning what to say now, if anything. Lines are made
    /// fit to speak first.
    pub fn hear(&mut self, now: Instant, seen: Seen) -> Option<String> {
        let fresh = !seen.lines.is_empty() || seen.unseen > 0;
        if fresh {
            let quiet = self
                .heard_at
                .is_none_or(|at| now.saturating_duration_since(at) > QUIET);
            if quiet {
                self.flooding = false;
            }
            self.heard_at = Some(now);
        }
        if seen.unseen > 0 {
            self.flooding = true;
        }
        for line in seen.lines {
            let line: String = sanitise(&line).chars().take(LINE_CHARACTERS).collect();
            if line.is_empty() {
                continue;
            }
            if self.waiting.len() < LINES {
                self.waiting.push(line);
            } else {
                self.more = self.more.saturating_add(1);
            }
        }
        self.more = self.more.saturating_add(seen.unseen);
        let due = self
            .said_at
            .is_none_or(|at| now.saturating_duration_since(at) >= EVERY);
        if !due || !self.waiting() {
            return None;
        }
        let lines = std::mem::take(&mut self.waiting);
        let more = std::mem::take(&mut self.more);
        if self.flooding {
            let recently = self
                .continued_at
                .is_some_and(|at| now.saturating_duration_since(at) < CONTINUES_EVERY);
            if recently {
                return None;
            }
            self.continued_at = Some(now);
            self.said_at = Some(now);
            return Some(CONTINUES.to_owned());
        }
        self.flooding = more > 0;
        self.said_at = Some(now);
        Some(compose(&lines, more))
    }

    /// Ends a flood, as a command typed starts afresh.
    pub fn calm(&mut self) {
        self.flooding = false;
    }

    /// Whether lines wait for their turn to be said.
    pub fn waiting(&self) -> bool {
        !self.waiting.is_empty() || self.more > 0
    }
}

/// The lines, one to a line, then how many more there were, within 400 characters.
fn compose(lines: &[String], more: usize) -> String {
    let rest = match more {
        0 => String::new(),
        1 => "\nand 1 more line".to_owned(),
        more => format!("\nand {more} more lines"),
    };
    let room = MOST_CHARACTERS.saturating_sub(rest.chars().count());
    let mut said: String = lines.join("\n").chars().take(room).collect();
    said.push_str(&rest);
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_holds_for_its_span_after_each_note() {
        let start = Instant::now();
        let mut recent = Recent::new(Duration::from_millis(500));
        assert!(!recent.within(start), "nothing noted yet");
        recent.note(start);
        assert!(recent.within(start + Duration::from_millis(500)));
        assert!(!recent.within(start + Duration::from_millis(501)));
        recent.note(start + Duration::from_secs(2));
        assert!(recent.within(start + Duration::from_secs(2)));
    }

    fn seen(lines: &[&str]) -> Seen {
        Seen {
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            unseen: 0,
            passed: true,
        }
    }

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn lines_are_said_at_most_once_a_second() {
        let start = Instant::now();
        let mut talk = Talk::default();
        assert_eq!(talk.hear(start, seen(&["a", "b"])).as_deref(), Some("a\nb"));
        assert_eq!(talk.hear(after(start, 100), seen(&["c"])), None);
        assert!(talk.waiting(), "c waits its turn");
        assert_eq!(talk.hear(after(start, 500), seen(&[])), None);
        assert_eq!(
            talk.hear(after(start, 1000), seen(&[])).as_deref(),
            Some("c")
        );
        assert!(!talk.waiting());
        assert_eq!(
            talk.hear(after(start, 5000), seen(&[])),
            None,
            "nothing new"
        );
    }

    #[test]
    fn past_three_lines_it_says_how_many_more_and_then_that_output_continues() {
        let start = Instant::now();
        let mut talk = Talk::default();
        let five = || seen(&["1", "2", "3", "4", "5"]);
        assert_eq!(
            talk.hear(start, five()).as_deref(),
            Some("1\n2\n3\nand 2 more lines")
        );
        // Output keeps coming, looked at twice a second.
        let said: Vec<(u64, String)> = (1..=12)
            .map(|half| half * 500)
            .filter_map(|at| talk.hear(after(start, at), five()).map(|said| (at, said)))
            .collect();
        assert_eq!(
            said,
            [
                (1000, "Output continues".to_owned()),
                (6000, "Output continues".to_owned())
            ],
            "at most every five seconds"
        );
        assert_eq!(talk.hear(after(start, 6500), seen(&[])), None);
        assert_eq!(
            talk.hear(after(start, 8000), seen(&["done"])).as_deref(),
            Some("done"),
            "a quiet second ends the flood"
        );
    }

    #[test]
    fn a_flood_calmed_says_the_next_lines_again() {
        let start = Instant::now();
        let mut talk = Talk::default();
        let five = || seen(&["1", "2", "3", "4", "5"]);
        assert!(talk.hear(start, five()).is_some());
        talk.calm();
        assert_eq!(
            talk.hear(after(start, 1000), seen(&["ok"])).as_deref(),
            Some("ok")
        );
    }

    #[test]
    fn lines_scrolled_past_unseen_are_a_flood_at_once() {
        let mut talk = Talk::default();
        let flood = Seen {
            lines: vec!["x".to_owned(); 3],
            unseen: 200,
            passed: true,
        };
        assert_eq!(
            talk.hear(Instant::now(), flood).as_deref(),
            Some("Output continues")
        );
    }

    #[test]
    fn hostile_lines_are_made_fit_to_speak() {
        let mut talk = Talk::default();
        let long = "x".repeat(300);
        let lines = [
            "\x1b[31mred\x1b[0m \u{202e}evil",
            "━━━━━━━━━━",
            "⠋⠙⠹ loading",
            "=========== done",
            long.as_str(),
        ];
        let said = talk
            .hear(Instant::now(), seen(&lines))
            .expect("something said");
        let expected = "red evil\nloading\n= done\nand 1 more line";
        assert_eq!(said, expected);
        let mut long_talk = Talk::default();
        let said = long_talk
            .hear(Instant::now(), seen(&[long.as_str()]))
            .expect("said");
        assert_eq!(said.chars().count(), 160, "a line is cut at 160 characters");
    }
}
