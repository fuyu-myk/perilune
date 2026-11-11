//! Hints, after kitty's: every URL, path and commit hash on the focused pane's screen gets
//! a short label. Typing a label opens the URL, types the path at the prompt or copies the
//! hash; holding Shift on its last letter copies whichever it is.

use iced::keyboard::Key;
use iced::{Task, window};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Boundary, Column, Direction, Point};
use perilune_term::alacritty_terminal::term::search::{RegexIter, RegexSearch};

use crate::app::{App, Message};
use crate::blocks::Shown;
use crate::overlay::Overlay;
use crate::pane::PaneId;

/// Letters for labels, the easiest to reach first.
const LETTERS: &str = "asdfjklghqwertyuiopzxcvbnm";
/// More than this on one screen is noise, not something to pick from.
const MAX_HINTS: usize = 200;
const URL: &str = r#"(https?|ftp|file)://[^\s<>"'`{}|\\^]+"#;
const PATH: &str = r"[~.]?[A-Za-z0-9_.~+-]*/[A-Za-z0-9_./~+-]*[A-Za-z0-9_~+-](:[0-9]+){0,2}";
const HASH: &str = r"(?-u:\b)[0-9a-f]{7,40}(?-u:\b)";
/// Punctuation that ends a sentence rather than a link.
const TRAILING: &[char] = &['.', ',', ':', ';', '!', '?', ')', ']', '}', '\'', '"'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Url,
    Path,
    Hash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub start: Point,
    pub end: Point,
    pub text: String,
    pub kind: Kind,
    pub label: String,
}

pub struct HintsState {
    pub pane: PaneId,
    pub hints: Vec<Hint>,
    pub typed: String,
}

impl HintsState {
    /// Where each label still to be typed goes, and what is left of it to type.
    pub fn labels(&self) -> Vec<(Point, String)> {
        self.hints
            .iter()
            .filter_map(|hint| {
                let rest = hint.label.strip_prefix(&self.typed)?;
                Some((hint.start, rest.to_owned()))
            })
            .collect()
    }

    /// The text each still-possible hint covers, for highlighting.
    pub fn ranges(&self) -> Vec<(Point, Point)> {
        self.hints
            .iter()
            .filter(|hint| hint.label.starts_with(&self.typed))
            .map(|hint| (hint.start, hint.end))
            .collect()
    }
}

/// Everything worth a hint on the drawn rows: URLs first, then paths and hashes that do
/// not overlap them, labelled from the bottom up so the nearest get the easiest. Text a
/// fold hides gets none.
pub fn find<T>(term: &Term<T>, shown: &Shown) -> Vec<Hint> {
    let rows = shown.view.rows().len().saturating_sub(1);
    let top = Point::new(shown.line_at(0), Column(0));
    let bottom = Point::new(
        shown.line_at(rows),
        Column(term.columns().saturating_sub(1)),
    );
    let drawn = |point: Point| shown.row_of(point.line).is_some();
    let mut found: Vec<(Point, Point, String, Kind)> = Vec::new();
    for (pattern, kind) in [(URL, Kind::Url), (PATH, Kind::Path), (HASH, Kind::Hash)] {
        let Ok(mut regex) = RegexSearch::new(pattern) else {
            continue;
        };
        for found_match in RegexIter::new(top, bottom, Direction::Right, term, &mut regex) {
            let (start, end) = (*found_match.start(), *found_match.end());
            if !(drawn(start) && drawn(end)) {
                continue;
            }
            let Some((end, text)) = trimmed(term, start, end, kind) else {
                continue;
            };
            let overlaps = found
                .iter()
                .any(|(other_start, other_end, _, _)| start <= *other_end && *other_start <= end);
            if !overlaps {
                found.push((start, end, text, kind));
            }
        }
    }
    found.sort_by_key(|(start, ..)| std::cmp::Reverse(*start));
    found.truncate(MAX_HINTS);
    let labels = labels(found.len());
    found
        .into_iter()
        .zip(labels)
        .map(|((start, end, text, kind), label)| Hint {
            start,
            end,
            text,
            kind,
            label,
        })
        .collect()
}

/// A match without the punctuation a sentence put after it, and its text; `None` when
/// what is left is not worth a hint.
fn trimmed<T>(term: &Term<T>, start: Point, end: Point, kind: Kind) -> Option<(Point, String)> {
    let text = term.bounds_to_string(start, end);
    let text = text.replace('\n', "");
    let kept = text.trim_end_matches(TRAILING);
    let cut = text.chars().count() - kept.chars().count();
    let end = end.sub(term, Boundary::None, cut);
    let worth = match kind {
        Kind::Url => kept.contains("://"),
        Kind::Path => kept.contains('/') && kept.chars().count() > 1,
        // A hash has letters and digits; a plain number is not one.
        Kind::Hash => {
            kept.chars().any(|c| c.is_ascii_digit())
                && kept.chars().any(|c| c.is_ascii_alphabetic())
        }
    };
    let clean = !kept.chars().any(char::is_control);
    (worth && clean).then(|| (end, kept.to_owned()))
}

/// `count` labels, all one letter when there are few enough, else all two.
pub fn labels(count: usize) -> Vec<String> {
    let letters: Vec<char> = LETTERS.chars().collect();
    if count <= letters.len() {
        return letters.iter().take(count).map(char::to_string).collect();
    }
    letters
        .iter()
        .flat_map(|first| letters.iter().map(move |second| format!("{first}{second}")))
        .take(count)
        .collect()
}

impl App {
    pub fn open_hints(&mut self, window: window::Id) -> Task<Message> {
        let Some(pane_id) = self
            .windows
            .get(&window)
            .and_then(crate::workspace::WindowState::focused_pane)
        else {
            return Task::none();
        };
        let Some(pane) = self.panes.get(&pane_id) else {
            return Task::none();
        };
        let hints = {
            let screen = pane.screen();
            let shown = Shown::of(screen.term(), &pane.marks());
            find(screen.term(), &shown)
        };
        if hints.is_empty() {
            self.notice = Some("No links, paths or hashes on screen.".into());
            return Task::none();
        }
        self.overlays.insert(
            window,
            Overlay::Hints(HintsState {
                pane: pane_id,
                hints,
                typed: String::new(),
            }),
        );
        Task::none()
    }

    /// A letter narrows the labels; once one is whole, its hint is used.
    pub fn hint_key(&mut self, window: window::Id, key: &Key, shift: bool) -> Task<Message> {
        let Some(Overlay::Hints(state)) = self.overlays.get_mut(&window) else {
            return Task::none();
        };
        match key {
            Key::Named(iced::keyboard::key::Named::Backspace) => {
                state.typed.pop();
                return Task::none();
            }
            Key::Character(letter) => state.typed.push_str(&letter.to_lowercase()),
            _ => return Task::none(),
        }
        let typed = state.typed.clone();
        let chosen = state.hints.iter().find(|hint| hint.label == typed).cloned();
        let possible = state
            .hints
            .iter()
            .any(|hint| hint.label.starts_with(&typed));
        let pane = state.pane;
        match chosen {
            Some(hint) => {
                self.overlays.remove(&window);
                self.use_hint(pane, &hint, shift)
            }
            None if !possible => {
                state.typed.pop();
                Task::none()
            }
            None => Task::none(),
        }
    }

    fn use_hint(&mut self, pane: PaneId, hint: &Hint, copy: bool) -> Task<Message> {
        if copy || hint.kind == Kind::Hash {
            return iced::clipboard::write(hint.text.clone());
        }
        match hint.kind {
            Kind::Url => {
                let remote = self
                    .panes
                    .get(&pane)
                    .is_some_and(crate::pane::Pane::is_remote);
                if let Err(err) = crate::input::open_link(&hint.text, remote) {
                    self.notice = Some(err.into());
                }
            }
            Kind::Path => {
                if let Some(pane) = self.panes.get(&pane) {
                    pane.send(hint.text.as_bytes());
                }
            }
            Kind::Hash => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
