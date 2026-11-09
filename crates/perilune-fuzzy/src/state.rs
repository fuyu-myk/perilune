use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use perilune_safety::text::strip;
use ratatui::layout::Rect;

use crate::matcher::Row;
use crate::render::layout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Continue,
    QueryChanged,
    Accept,
    Cancel,
}

/// Everything the picker shows, updated by keys and by the matcher, with no IO of its own.
#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    pub prompt: String,
    pub header: Option<String>,
    pub show_preview: bool,
    pub query: String,
    pub selected: usize,
    pub offset: usize,
    pub matched: usize,
    pub total: usize,
    pub width: u16,
    pub height: u16,
    pub rows: Vec<Row>,
    pub preview: Vec<String>,
}

impl State {
    pub fn new(prompt: &str, header: Option<&str>, show_preview: bool, query: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            header: header.map(str::to_owned),
            show_preview,
            query: query.to_owned(),
            ..Self::default()
        }
    }

    pub fn handle(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::Continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let page = self.page_size() as isize;
        match (key.code, ctrl) {
            (KeyCode::Esc, _) | (KeyCode::Char('c' | 'g'), true) => Action::Cancel,
            (KeyCode::Enter, _) if self.matched > 0 => Action::Accept,
            (KeyCode::Up, _) | (KeyCode::Char('p' | 'k'), true) => self.move_by(-1),
            (KeyCode::Down, _) | (KeyCode::Char('n' | 'j'), true) => self.move_by(1),
            (KeyCode::PageUp, _) => self.move_by(-page),
            (KeyCode::PageDown, _) => self.move_by(page),
            (KeyCode::Char('u'), true) => self.edit(String::clear),
            (KeyCode::Char('w'), true) => self.edit(delete_word),
            (KeyCode::Backspace, _) | (KeyCode::Char('h'), true) => self.edit(|query| {
                query.pop();
            }),
            (KeyCode::Char(c), false) if !alt => self.edit(|query| query.push(c)),
            _ => Action::Continue,
        }
    }

    /// Appends pasted text as a single line, so a pasted newline never accepts.
    pub fn paste(&mut self, text: &str) -> Action {
        let line = strip(&text.replace(['\r', '\n', '\t'], " "));
        self.edit(|query| query.push_str(&line))
    }

    fn edit(&mut self, change: impl FnOnce(&mut String)) -> Action {
        let before = self.query.clone();
        change(&mut self.query);
        if self.query == before {
            return Action::Continue;
        }
        self.selected = 0;
        self.offset = 0;
        Action::QueryChanged
    }

    fn move_by(&mut self, delta: isize) -> Action {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.matched.saturating_sub(1));
        self.scroll();
        Action::Continue
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.scroll();
    }

    pub fn set_counts(&mut self, matched: usize, total: usize) {
        self.matched = matched;
        self.total = total;
        self.selected = self.selected.min(matched.saturating_sub(1));
        self.scroll();
    }

    /// The list indices the screen can show, for fetching their rows.
    pub fn visible(&self) -> Range<usize> {
        let end = self
            .offset
            .saturating_add(self.page_size())
            .min(self.matched);
        self.offset..end.max(self.offset)
    }

    pub fn page_size(&self) -> usize {
        let screen = Rect::new(0, 0, self.width, self.height);
        usize::from(
            layout(screen, self.header.is_some(), self.show_preview)
                .list
                .height,
        )
    }

    fn scroll(&mut self) {
        let page = self.page_size().max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + page {
            self.offset = self.selected + 1 - page;
        }
        self.offset = self.offset.min(self.matched.saturating_sub(page));
    }
}

/// Deletes back to the previous whitespace, like a shell's Ctrl-W.
fn delete_word(query: &mut String) {
    let trimmed = query.trim_end_matches(char::is_whitespace);
    let cut = trimmed
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(index, c)| index + c.len_utf8());
    query.truncate(cut);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn state(matched: usize) -> State {
        let mut state = State::new("> ", None, false, "");
        state.resize(40, 6);
        state.set_counts(matched, matched);
        state
    }

    fn typed(state: &mut State, text: &str) {
        text.chars().for_each(|c| {
            state.handle(key(KeyCode::Char(c)));
        });
    }

    #[test]
    fn typing_edits_the_query() {
        let mut state = state(3);
        assert_eq!(state.handle(key(KeyCode::Char('a'))), Action::QueryChanged);
        let shifted = KeyEvent::new(KeyCode::Char('B'), KeyModifiers::SHIFT);
        assert_eq!(state.handle(shifted), Action::QueryChanged);
        assert_eq!(state.query, "aB");
        assert_eq!(state.handle(key(KeyCode::Backspace)), Action::QueryChanged);
        assert_eq!(state.query, "a");
        typed(&mut state, "bc");
        assert_eq!(state.handle(ctrl('h')), Action::QueryChanged);
        assert_eq!(state.query, "ab");
        let alt = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT);
        assert_eq!(state.handle(alt), Action::Continue);
        assert_eq!(state.handle(ctrl('u')), Action::QueryChanged);
        assert_eq!(state.query, "");
        assert_eq!(state.handle(key(KeyCode::Backspace)), Action::Continue);
    }

    #[test]
    fn ctrl_w_deletes_the_last_word() {
        let mut state = state(3);
        typed(&mut state, "git commit  ");
        state.handle(ctrl('w'));
        assert_eq!(state.query, "git ");
        state.handle(ctrl('w'));
        assert_eq!(state.query, "");
    }

    #[test]
    fn movement_is_clamped_to_the_matches() {
        let mut state = state(3);
        state.handle(key(KeyCode::Up));
        assert_eq!(state.selected, 0);
        [key(KeyCode::Down), ctrl('n'), ctrl('j')]
            .into_iter()
            .for_each(|down| {
                state.handle(down);
            });
        assert_eq!(state.selected, 2);
        state.handle(ctrl('p'));
        state.handle(ctrl('k'));
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn paging_scrolls_the_window() {
        let mut state = state(50);
        let page = state.page_size();
        assert_eq!(page, 5);
        state.handle(key(KeyCode::PageDown));
        assert_eq!(state.selected, page);
        assert_eq!(state.visible(), 1..6);
        state.handle(key(KeyCode::PageDown));
        state.handle(key(KeyCode::PageUp));
        assert_eq!(state.selected, page);
        assert_eq!(state.visible(), 5..10);
        state.set_counts(2, 50);
        assert_eq!((state.selected, state.visible()), (1, 0..2));
    }

    #[test]
    fn a_new_query_selects_the_top_match() {
        let mut state = state(10);
        state.handle(key(KeyCode::Down));
        typed(&mut state, "x");
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn enter_accepts_only_when_something_matches() {
        assert_eq!(state(1).handle(key(KeyCode::Enter)), Action::Accept);
        assert_eq!(state(0).handle(key(KeyCode::Enter)), Action::Continue);
    }

    #[test]
    fn escape_ctrl_c_and_ctrl_g_cancel() {
        let mut state = state(1);
        assert_eq!(state.handle(key(KeyCode::Esc)), Action::Cancel);
        assert_eq!(state.handle(ctrl('c')), Action::Cancel);
        assert_eq!(state.handle(ctrl('g')), Action::Cancel);
    }

    #[test]
    fn pastes_become_one_line_of_query() {
        let mut state = state(1);
        assert_eq!(state.paste("a\nb\x1b[2J"), Action::QueryChanged);
        assert_eq!(state.query, "a b");
    }
}
