//! Where each prompt started, from OSC 133 markers, for jumping between commands.

use std::collections::VecDeque;

use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::{Dimensions, Scroll};
use perilune_term::alacritty_terminal::index::{Column, Line};

const MAX_MARKS: usize = 2000;
const REANCHOR_SEARCH: i64 = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    line: i64,
    text: Option<String>,
}

/// Lines are counted from the top of scrollback. Once scrollback is full, old lines
/// rotate out and shift every index, so marks remember their row text and re-anchor.
#[derive(Debug, Default)]
pub struct PromptMarks {
    marks: VecDeque<Mark>,
}

fn absolute_cursor_line<T>(term: &Term<T>) -> i64 {
    term.history_size() as i64 + i64::from(term.grid().cursor.point.line.0)
}

fn row_text<T>(term: &Term<T>, absolute: i64) -> Option<String> {
    let line = absolute - term.history_size() as i64;
    let within = (-(term.history_size() as i64)..term.screen_lines() as i64).contains(&line);
    within.then(|| {
        let row = &term.grid()[Line(line as i32)];
        (0..term.columns())
            .map(|column| row[Column(column)].c)
            .collect::<String>()
            .trim_end()
            .to_owned()
    })
}

impl PromptMarks {
    pub fn prompt_started<T>(&mut self, term: &Term<T>) {
        let line = absolute_cursor_line(term);
        if self.marks.back().is_some_and(|last| last.line == line) {
            return;
        }
        self.marks.push_back(Mark { line, text: None });
        if self.marks.len() > MAX_MARKS {
            self.marks.pop_front();
        }
    }

    /// Called when typing begins, once the prompt's own text is on screen.
    pub fn input_started<T>(&mut self, term: &Term<T>) {
        if let Some(last) = self.marks.back_mut().filter(|mark| mark.text.is_none()) {
            last.text = row_text(term, last.line);
        }
    }

    fn reanchor<T>(&mut self, term: &Term<T>) {
        self.marks.retain_mut(|mark| {
            let Some(expected) = mark.text.as_deref().filter(|text| !text.is_empty()) else {
                return true;
            };
            if row_text(term, mark.line).as_deref() == Some(expected) {
                return true;
            }
            let found = (1..=REANCHOR_SEARCH)
                .map(|shift| mark.line - shift)
                .take_while(|line| *line >= 0)
                .find(|line| row_text(term, *line).as_deref() == Some(expected));
            match found {
                Some(line) => {
                    mark.line = line;
                    true
                }
                None => false,
            }
        });
    }

    /// Scrolls so the previous (or next) prompt sits at the top of the viewport.
    pub fn jump<T: EventListener>(&mut self, term: &mut Term<T>, earlier: bool) {
        self.reanchor(term);
        let history = term.history_size() as i64;
        let offset = term.grid().display_offset() as i64;
        let top = history - offset;
        let target = if earlier {
            self.marks.iter().rev().find(|mark| mark.line < top)
        } else {
            self.marks.iter().find(|mark| mark.line > top)
        };
        match target {
            Some(mark) => {
                let wanted = (history - mark.line).clamp(0, history);
                term.scroll_display(Scroll::Delta((wanted - offset) as i32));
            }
            None if !earlier => term.scroll_display(Scroll::Bottom),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::pane::PaneListener;
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Marker, Screen, TermSize};

    use super::*;

    fn session(marks: &mut PromptMarks, commands: usize) -> Screen<PaneListener> {
        let mut screen = Screen::new(
            TermSize::new(20, 4),
            Config::default(),
            PaneListener::default(),
        );
        for index in 0..commands {
            let chunk = format!(
                "\x1b]133;A\x07$ cmd{index}\x1b]133;B\x07\r\nout{index}\r\nmore{index}\r\n"
            );
            screen.feed(chunk.as_bytes(), |term, _, marker| match marker {
                Some(Marker::PromptStart) => marks.prompt_started(term),
                Some(Marker::InputStart) => marks.input_started(term),
                _ => {}
            });
        }
        screen
    }

    fn top_row(screen: &Screen<PaneListener>) -> String {
        let term = screen.term();
        let line = -(term.grid().display_offset() as i32);
        (0..term.columns())
            .map(|column| term.grid()[Line(line)][Column(column)].c)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn jumping_walks_back_through_prompts_and_returns() {
        let mut marks = PromptMarks::default();
        let mut screen = session(&mut marks, 5);
        marks.jump(screen.term_mut(), true);
        assert_eq!(top_row(&screen), "$ cmd3");
        marks.jump(screen.term_mut(), true);
        assert_eq!(top_row(&screen), "$ cmd2");
        marks.jump(screen.term_mut(), false);
        assert_eq!(top_row(&screen), "$ cmd3");
    }

    #[test]
    fn marks_reanchor_after_scrollback_rotates() {
        let mut marks = PromptMarks::default();
        let mut screen = Screen::new(
            TermSize::new(20, 4),
            Config {
                scrolling_history: 6,
                ..Config::default()
            },
            PaneListener::default(),
        );
        for index in 0..6 {
            let chunk = format!("\x1b]133;A\x07$ cmd{index}\x1b]133;B\x07\r\nout{index}\r\n");
            screen.feed(chunk.as_bytes(), |term, _, marker| match marker {
                Some(Marker::PromptStart) => marks.prompt_started(term),
                Some(Marker::InputStart) => marks.input_started(term),
                _ => {}
            });
        }
        marks.jump(screen.term_mut(), true);
        assert_eq!(top_row(&screen), "$ cmd4");
    }
}
