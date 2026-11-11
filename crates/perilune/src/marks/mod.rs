//! Where each prompt, command and output began, from OSC 133 markers: the blocks a
//! pane's scrollback divides into, and which of them are folded.
//!
//! Lines are counted from the top of scrollback. Once scrollback is full, old lines
//! rotate out and shift every index, so each block remembers its prompt's line as text
//! once its command starts, and the newest of those find how far the lines moved.

pub mod block;
pub mod text;

use std::collections::VecDeque;
use std::sync::Arc;

use perilune_proto::MarkKey;
use perilune_term::Marker;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::term::TermMode;

pub use block::{Block, BlockState};

const MAX_MARKS: usize = 2000;
/// Enough of a prompt's line to tell it apart.
const FINGERPRINT_CHARS: usize = 200;
/// The newest prompts that must all agree on how far the lines moved.
const REFERENCES: usize = 2;
/// How many lost prompts are given up one at a time before all are.
const ATTEMPTS: usize = 3;
/// Rows one image can take (perilune-term's limit), which its escape sequence scrolls
/// however short the sequence is.
const IMAGE_ROWS: i64 = 297;

/// How far `bytes` of output can move lines up. A byte scrolls at most one line, and a
/// scroll, erase or delete sequence at most a screen in no fewer than three bytes.
pub fn reach(bytes: usize, rows: usize) -> i64 {
    let rows = i64::try_from(rows.max(3)).unwrap_or(i64::MAX);
    i64::try_from(bytes.div_ceil(3))
        .unwrap_or(i64::MAX)
        .saturating_mul(rows)
}

/// How far the images in a chunk of output can move lines up, apart from its text.
pub fn image_rows(bytes: &[u8]) -> i64 {
    let count = |needle: &[u8]| {
        bytes
            .windows(needle.len())
            .filter(|window| *window == needle)
            .count()
    };
    let images = count(b"\x1b_G") + count(b"\x1b]1337;");
    i64::try_from(images)
        .unwrap_or(i64::MAX)
        .saturating_mul(IMAGE_ROWS)
}

/// How many logical lines the prompt and the command took, which a reflow keeps when it
/// changes how many rows they take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    prompt_lines: usize,
    input_chars: usize,
    command_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    id: u64,
    line: i64,
    input: Option<(i64, usize)>,
    output: Option<i64>,
    command: Option<Arc<str>>,
    ended: bool,
    /// The exit status the latest end of the command said.
    exit: Option<i32>,
    /// A named command a new shell prompted over, no longer counted as running.
    abandoned: bool,
    folded: bool,
    /// The prompt's logical line once its command started, to find it again.
    text: Option<String>,
    shape: Option<Shape>,
}

impl Mark {
    fn shift(&mut self, by: i64) {
        self.line += by;
        if let Some((line, _)) = self.input.as_mut() {
            *line += by;
        }
        if let Some(output) = self.output.as_mut() {
            *output += by;
        }
    }

    fn matches<T>(&self, term: &Term<T>, line: i64) -> bool {
        self.text.as_deref().is_some_and(|expected| {
            text::starts_line(term, line)
                && text::logical_equals(term, line, expected, FINGERPRINT_CHARS)
        })
    }
}

/// The latest command to start in a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCommand {
    pub block: u64,
    /// Named only when its start carried the session's key.
    pub name: Option<Arc<str>>,
    pub ended: bool,
    /// The exit status its end said.
    pub exit: Option<i32>,
}

impl LastCommand {
    fn of(mark: &Mark) -> Self {
        Self {
            block: mark.id,
            name: mark.command.clone(),
            ended: mark.ended || mark.abandoned,
            exit: mark.exit,
        }
    }

    /// A command the shell's plugin vouched for, still running: its end will be said.
    pub fn trusted_and_running(&self) -> bool {
        self.name.is_some() && !self.ended
    }
}

#[derive(Debug, Default)]
pub struct PromptMarks {
    marks: VecDeque<Mark>,
    next_id: u64,
    /// The width changed while the alternate screen was up, hiding the main grid.
    reflow_pending: bool,
    /// Lines in the scrollback at the last look, to guess where a reflow moved things.
    total: i64,
    /// Columns at the last look, for how far a reflow can move things.
    columns: usize,
    /// How far the images in the output being fed can move lines up.
    image_rows: i64,
    /// The key the session's shell plugin marks its commands with.
    key: Option<MarkKey>,
    /// The plugin has started a command with the key, so marks without it are output.
    keyed_mode: bool,
    /// Lines compared while looking for prompts that moved.
    #[cfg(test)]
    checked: std::cell::Cell<usize>,
}

fn on_main_screen<T>(term: &Term<T>) -> bool {
    !term.mode().contains(TermMode::ALT_SCREEN)
}

impl PromptMarks {
    /// Trusts commands marked with `key` from now on; with none, as from a host older
    /// than keys, no command is.
    pub fn trust(&mut self, key: Option<MarkKey>) {
        self.key = key;
    }

    /// Whether `claimed` is the key this session's plugin marks with, which nothing else
    /// printed in the pane can know.
    pub fn vouches(&self, claimed: &str) -> bool {
        self.key.as_ref().is_some_and(|key| key.matches(claimed))
    }

    fn vouches_for(&self, claimed: Option<&str>) -> bool {
        claimed.is_some_and(|claimed| self.vouches(claimed))
    }

    /// Readies for a chunk of output, whose images move lines further than their bytes.
    pub fn before_output(&mut self, bytes: &[u8]) {
        self.image_rows = image_rows(bytes);
    }

    /// Follows one marker from the pane's output, with the screen as it was when the
    /// shell emitted it, after `segment_len` bytes since the last. Full-screen programs'
    /// markers are not the shell's.
    pub fn observe<T>(&mut self, term: &Term<T>, segment_len: usize, marker: Option<&Marker>) {
        if !on_main_screen(term) {
            return;
        }
        if self.reflow_pending {
            self.reflow(term);
        }
        let reach = reach(segment_len, term.screen_lines()).saturating_add(self.image_rows);
        self.reanchor(term, reach);
        match marker {
            Some(Marker::PromptStart) => {
                self.leave_keyed_mode_for_a_new_shell();
                self.prompt_started(term);
            }
            Some(Marker::InputStart) => self.input_started(term),
            // Any output can claim a command ran; only the plugin knows the key. Once it
            // has started one, starts without the key are output.
            Some(Marker::CommandStart { command, key }) => {
                let trusted = self.vouches_for(key.as_deref());
                self.keyed_mode |= trusted;
                if trusted || !self.keyed_mode {
                    self.command_started(term, command.as_deref().filter(|_| trusted));
                }
            }
            Some(Marker::CommandEnd { exit_code, key }) => {
                let keyed = self.vouches_for(key.as_deref());
                self.keyed_mode |= keyed;
                // A command the plugin named ends only at the plugin's own end, even after
                // prompts its output drew; an end printed in its output is output, and so
                // is one without the key once the plugin keys its ends.
                let named = keyed
                    .then(|| {
                        self.marks
                            .iter_mut()
                            .rev()
                            .find(|mark| mark.command.is_some() && !mark.ended && !mark.abandoned)
                    })
                    .flatten();
                let ending = match named {
                    Some(mark) => Some(mark),
                    None if keyed || !self.keyed_mode => self.marks.back_mut().filter(|mark| {
                        mark.output.is_some() && mark.command.is_none() && !mark.ended
                    }),
                    None => None,
                };
                if let Some(mark) = ending {
                    mark.ended = true;
                    mark.exit = *exit_code;
                }
            }
            _ => {}
        }
    }

    /// A prompt while an `exec` the plugin named runs is a new shell's, which replaced the
    /// plugin's. That command stops counting as running and the new shell's marks count,
    /// though its commands are never named. Any other command's prompt is its output, or
    /// a shell started inside it, whose marks are output until it exits.
    fn leave_keyed_mode_for_a_new_shell(&mut self) {
        if let Some(running) = self
            .marks
            .iter_mut()
            .rev()
            .find(|mark| mark.command.is_some() && !mark.ended && !mark.abandoned)
            .filter(|mark| {
                mark.command
                    .as_deref()
                    .is_some_and(perilune_term::replaces_the_shell)
            })
        {
            running.abandoned = true;
            self.keyed_mode = false;
        }
    }

    fn prompt_started<T>(&mut self, term: &Term<T>) {
        self.open(text::cursor_point(term).0);
    }

    fn open(&mut self, line: i64) {
        // A prompt drawn again, or over lines later marks were on, replaces them.
        while self.marks.back().is_some_and(|last| last.line >= line) {
            self.marks.pop_back();
        }
        self.marks.push_back(Mark {
            id: self.next_id,
            line,
            input: None,
            output: None,
            command: None,
            ended: false,
            exit: None,
            abandoned: false,
            folded: false,
            text: None,
            shape: None,
        });
        self.next_id += 1;
        if self.marks.len() > MAX_MARKS {
            self.marks.pop_front();
        }
    }

    fn input_started<T>(&mut self, term: &Term<T>) {
        let point = text::cursor_point(term);
        // A shell that redraws only its prompt's last line, as bash does after a resize,
        // marks where typing begins without a new prompt start.
        if self.marks.back().is_none_or(|last| last.output.is_some()) {
            self.open(text::line_start(term, point.0));
        }
        if let Some(last) = self.marks.back_mut() {
            last.input = Some(point);
        }
    }

    fn command_started<T>(&mut self, term: &Term<T>, command: Option<&str>) {
        // fish reports each command itself, then Perilune's plugin repeats it with the key,
        // naming the block fish's report opened.
        if let Some(last) = self
            .marks
            .back_mut()
            .filter(|mark| mark.output.is_some() && mark.command.is_none() && !mark.ended)
        {
            last.command = command.map(Arc::from);
            return;
        }
        let Some(last) = self.marks.back_mut().filter(|mark| mark.output.is_none()) else {
            return;
        };
        let (output, _) = text::cursor_point(term);
        last.output = Some(output);
        last.command = command.map(Arc::from);
        // A prompt that begins with blank lines is known by its first line with text.
        let input_line = last.input.map_or(output - 1, |(line, _)| line);
        let mut line = last.line;
        last.text = None;
        while line <= input_line {
            match text::logical_text(term, line, FINGERPRINT_CHARS) {
                Some(found) if !found.is_empty() => {
                    last.line = line;
                    last.text = Some(found);
                    break;
                }
                _ => match text::advance(term, line, 1) {
                    Some(next) => line = next,
                    None => break,
                },
            }
        }
        last.shape = last.input.map(|input| {
            let input_start = text::line_start(term, input.0);
            Shape {
                prompt_lines: text::starts_between(term, last.line, input_start),
                input_chars: text::chars_before(term, input),
                command_lines: text::starts_between(term, input_start, output),
            }
        });
    }

    /// Finds how far the lines moved since the last look, at most `reach`, from the
    /// newest prompts that remember their text, and moves every mark as far. A prompt
    /// that cannot be found any more was erased or left the scrollback, and goes; when
    /// none can be found, the scrollback was cleared and every block before the newest
    /// prompt goes with it.
    fn reanchor<T>(&mut self, term: &Term<T>, reach: i64) {
        self.total = text::total(term);
        self.columns = term.columns();
        for _ in 0..ATTEMPTS {
            let references: Vec<usize> = (0..self.marks.len())
                .rev()
                .filter(|index| self.marks[*index].text.is_some())
                .take(REFERENCES)
                .collect();
            let Some(newest) = references.first().copied() else {
                return;
            };
            match self.shift_of(term, &references, reach) {
                Some(shift) => {
                    if shift != 0 {
                        for mark in &mut self.marks {
                            mark.shift(-shift);
                        }
                        self.marks.retain(|mark| mark.line >= 0);
                    }
                    return;
                }
                None => {
                    self.marks.remove(newest);
                }
            }
        }
        if let Some(newest) = self.marks.iter().rposition(|mark| mark.text.is_some()) {
            self.marks.drain(..=newest);
        }
    }

    /// How far the lines moved, up to `reach`, when every reference still in the
    /// scrollback agrees. Lines only move up outside a resize.
    fn shift_of<T>(&self, term: &Term<T>, references: &[usize], reach: i64) -> Option<i64> {
        let newest = &self.marks[*references.first()?];
        (0..=reach.min(newest.line).max(0)).find(|shift| {
            #[cfg(test)]
            self.checked.set(self.checked.get() + 1);
            newest.matches(term, newest.line - shift)
                && references.iter().all(|index| {
                    let mark = &self.marks[*index];
                    mark.line - shift < 0 || mark.matches(term, mark.line - shift)
                })
        })
    }

    /// After the width changes the terminal rewraps its lines, so each prompt is looked
    /// for near where it was, newest first. Folds are cleared, since a fold that landed on
    /// the wrong lines would hide them. A full scrollback can also lose lines when the
    /// height shrinks.
    pub fn resized<T>(&mut self, term: &Term<T>, width_changed: bool) {
        if width_changed {
            self.unfold_all();
        }
        match (on_main_screen(term), width_changed) {
            (true, true) => self.reflow(term),
            // A shorter pane over a full scrollback drops as many lines from its top.
            (true, false) => self.reanchor(term, (self.total - text::total(term)).abs()),
            (false, true) => self.reflow_pending = true,
            (false, false) => {}
        }
    }

    fn reflow<T>(&mut self, term: &Term<T>) {
        self.reflow_pending = false;
        let rows = i64::try_from(term.screen_lines()).unwrap_or(1);
        let total = text::total(term);
        // Each row can become this many when the width shrinks.
        let spread = i64::try_from(self.columns.div_ceil(term.columns().max(1)))
            .unwrap_or(1)
            .max(1);
        let mut shift = total - self.total;
        let mut limit = total;
        let mut newer: Option<i64> = None;
        let mut kept = VecDeque::with_capacity(self.marks.len());
        while let Some(mut mark) = self.marks.pop_back() {
            let gap = newer.map_or(rows, |newer| newer - mark.line);
            let window = (gap * (spread + 1) + rows).min(total);
            let guess = mark.line + shift;
            let found = (0..=window)
                .flat_map(|distance| [guess - distance, guess + distance])
                .find(|line| *line < limit && mark.matches(term, *line));
            let Some(line) = found else {
                continue;
            };
            newer = Some(mark.line);
            shift = line - mark.line;
            limit = line;
            mark.line = line;
            mark.input = None;
            mark.output = None;
            if let Some(shape) = mark.shape {
                let input_start = text::advance(term, line, shape.prompt_lines);
                mark.input =
                    input_start.and_then(|at| text::point_after(term, at, shape.input_chars));
                mark.output =
                    input_start.and_then(|at| text::advance(term, at, shape.command_lines));
            }
            kept.push_front(mark);
        }
        self.marks = kept;
        self.total = total;
        self.columns = term.columns();
    }

    /// Forgets every block, as when the scrollback is cleared.
    pub fn clear(&mut self) {
        self.marks.clear();
    }

    /// The latest command to start: its block's id, its name when its start carried the
    /// session's key, and whether it has ended and how.
    pub fn last_command(&self) -> Option<LastCommand> {
        self.marks
            .iter()
            .rev()
            .find(|mark| mark.output.is_some())
            .map(LastCommand::of)
    }

    /// The latest command the plugin named to have ended, which the next one starting
    /// at once, as typed ahead, does not hide.
    pub fn last_ended(&self) -> Option<LastCommand> {
        self.marks
            .iter()
            .rev()
            .find(|mark| mark.command.is_some() && mark.ended)
            .map(LastCommand::of)
    }

    /// The blocks, oldest first; the last one runs down to `bottom`.
    pub fn blocks(&self, bottom: i64) -> Vec<Block> {
        let mut blocks = Vec::with_capacity(self.marks.len());
        let mut marks = self.marks.iter().peekable();
        while let Some(mark) = marks.next() {
            let next = marks.peek().map(|next| next.line);
            let input_line = mark.input.map_or(mark.line, |(line, _)| line);
            let state = match (mark.output, next) {
                (None, _) => BlockState::Prompt,
                (Some(_), Some(_)) => BlockState::Finished,
                (Some(_), None) if mark.ended => BlockState::Finished,
                (Some(_), None) => BlockState::Running,
            };
            blocks.push(Block {
                id: mark.id,
                prompt: mark.line,
                input: mark.input,
                output: mark.output.map(|output| output.max(input_line + 1)),
                end: next.map_or(bottom, |next| next - 1).max(mark.line),
                command: mark.command.clone(),
                state,
                folded: mark.folded,
            });
        }
        blocks
    }

    pub fn set_folded(&mut self, id: u64, folded: bool) {
        if let Some(mark) = self.marks.iter_mut().find(|mark| mark.id == id) {
            mark.folded = folded;
        }
    }

    /// Opens folds holding any of the lines `first..=last`.
    pub fn unfold_lines(&mut self, first: i64, last: i64, bottom: i64) {
        let opened: Vec<u64> = self
            .blocks(bottom)
            .iter()
            .filter_map(|block| block.fold().map(|fold| (block.id, fold)))
            .filter(|(_, fold)| fold.start <= last && first <= fold.end)
            .map(|(id, _)| id)
            .collect();
        for id in opened {
            self.set_folded(id, false);
        }
    }

    pub fn unfold_all(&mut self) {
        for mark in &mut self.marks {
            mark.folded = false;
        }
    }
}

#[cfg(test)]
mod tests;
