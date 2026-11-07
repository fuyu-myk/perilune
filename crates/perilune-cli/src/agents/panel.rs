//! The panel's state and what keys and the mouse do to it, kept apart from the terminal
//! and the sessions so it can be tested.

use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::widgets::TableState;

use super::view::{Hits, Preview};
use super::{Entry, Key, Section, entries};

const PAGE: usize = 10;
/// A second click on the same agent this soon opens it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// What the caller should do after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Nothing,
    Quit,
    Refresh,
    /// Open the selected agent's session.
    Open,
}

pub struct Panel {
    pub sections: Vec<Section>,
    /// Index among the entries, not counting section titles.
    pub selected: usize,
    /// The selected entry, so it stays selected while the list changes around it.
    chosen: Option<Key>,
    pub table: TableState,
    pub preview: Option<Preview>,
    pub status: String,
    /// Where the last frame drew things.
    pub hits: Hits,
    last_click: Option<(usize, Instant)>,
}

impl Panel {
    pub fn new(sections: Vec<Section>) -> Self {
        let mut panel = Self {
            sections: Vec::new(),
            selected: 0,
            chosen: None,
            table: TableState::default(),
            preview: None,
            status: String::from("Agents that need you are listed first."),
            hits: Hits::default(),
            last_click: None,
        };
        panel.replace(sections);
        panel
    }

    /// New sections, keeping the same agent selected when it is still there.
    pub fn replace(&mut self, sections: Vec<Section>) {
        self.sections = sections;
        if let Some(index) = self
            .chosen
            .as_ref()
            .and_then(|key| entries(&self.sections).position(|entry| entry.key() == *key))
        {
            self.selected = index;
        }
        self.select(self.selected);
    }

    pub fn entry(&self) -> Option<&Entry> {
        entries(&self.sections).nth(self.selected)
    }

    pub fn chosen(&self) -> Option<&Key> {
        self.chosen.as_ref()
    }

    fn count(&self) -> usize {
        entries(&self.sections).count()
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.count().saturating_sub(1));
        self.chosen = self.entry().map(Entry::key);
    }

    pub fn on_event(&mut self, event: &Event, now: Instant) -> Command {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => self.on_key(key),
            Event::Mouse(mouse) => self.on_mouse(mouse, now),
            _ => Command::Nothing,
        }
    }

    fn on_key(&mut self, key: &KeyEvent) -> Command {
        let last = self.count().saturating_sub(1);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return Command::Quit,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Command::Quit;
            }
            KeyCode::Up | KeyCode::Char('k') => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.selected + 1),
            KeyCode::PageUp => self.select(self.selected.saturating_sub(PAGE)),
            KeyCode::PageDown => self.select(self.selected + PAGE),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(last),
            KeyCode::Char('r') => return Command::Refresh,
            KeyCode::Enter => return Command::Open,
            _ => {}
        }
        Command::Nothing
    }

    fn on_mouse(&mut self, mouse: &MouseEvent, now: Instant) -> Command {
        let over_list = self.hits.list.contains((mouse.column, mouse.row).into());
        match mouse.kind {
            MouseEventKind::ScrollUp if over_list => {
                self.select(self.selected.saturating_sub(1));
            }
            MouseEventKind::ScrollDown if over_list => self.select(self.selected + 1),
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(index) = self.hits.entry_at(mouse.column, mouse.row) else {
                    return Command::Nothing;
                };
                let again = self.last_click.is_some_and(|(last, at)| {
                    last == index && now.duration_since(at) <= DOUBLE_CLICK
                });
                self.select(index);
                if again {
                    self.last_click = None;
                    return Command::Open;
                }
                self.last_click = Some((index, now));
            }
            _ => {}
        }
        Command::Nothing
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyEventState;
    use perilune_proto::AgentRun;
    use ratatui::layout::Rect;

    use super::*;

    fn run(ended_unix: u64) -> Entry {
        Entry::Finished(AgentRun {
            program: "claude".into(),
            session: "abcdefgh".into(),
            session_name: None,
            task: None,
            cwd: None,
            branch: None,
            started_unix: 0,
            ended_unix,
            exit_code: Some(0),
            last_lines: Vec::new(),
        })
    }

    fn panel(count: u64) -> Panel {
        let mut panel = Panel::new(vec![Section {
            title: "FINISHED",
            entries: (0..count).map(run).collect(),
        }]);
        panel.hits = Hits {
            list: Rect::new(0, 1, 40, 10),
            entries: (0..count)
                .map(|index| {
                    let y = 2 + u16::try_from(index).expect("a small index");
                    (
                        Rect::new(0, y, 40, 1),
                        usize::try_from(index).expect("small"),
                    )
                })
                .collect(),
        };
        panel
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn keys_move_the_selection_within_the_list() {
        let now = Instant::now();
        let mut panel = panel(3);
        panel.on_event(&key(KeyCode::Down), now);
        panel.on_event(&key(KeyCode::Down), now);
        panel.on_event(&key(KeyCode::Down), now);
        assert_eq!(panel.selected, 2);
        panel.on_event(&key(KeyCode::Home), now);
        assert_eq!(panel.selected, 0);
        assert_eq!(panel.on_event(&key(KeyCode::Enter), now), Command::Open);
        assert_eq!(panel.on_event(&key(KeyCode::Char('q')), now), Command::Quit);
    }

    #[test]
    fn a_click_selects_and_a_second_quick_one_opens() {
        let now = Instant::now();
        let mut panel = panel(3);
        let click = mouse(MouseEventKind::Down(MouseButton::Left), 5, 3);
        assert_eq!(panel.on_event(&click, now), Command::Nothing);
        assert_eq!(panel.selected, 1);
        let later = now + Duration::from_millis(100);
        assert_eq!(panel.on_event(&click, later), Command::Open);
        let much_later = later + Duration::from_secs(2);
        assert_eq!(panel.on_event(&click, much_later), Command::Nothing);
        let miss = mouse(MouseEventKind::Down(MouseButton::Left), 5, 9);
        assert_eq!(panel.on_event(&miss, much_later), Command::Nothing);
        assert_eq!(panel.selected, 1);
    }

    #[test]
    fn the_wheel_over_the_list_moves_the_selection() {
        let now = Instant::now();
        let mut panel = panel(3);
        panel.on_event(&mouse(MouseEventKind::ScrollDown, 5, 4), now);
        assert_eq!(panel.selected, 1);
        panel.on_event(&mouse(MouseEventKind::ScrollUp, 5, 4), now);
        assert_eq!(panel.selected, 0);
        panel.on_event(&mouse(MouseEventKind::ScrollDown, 60, 4), now);
        assert_eq!(panel.selected, 0, "outside the list");
    }

    #[test]
    fn the_selected_agent_stays_selected_as_the_list_changes() {
        let mut panel = panel(3);
        panel.on_event(&key(KeyCode::End), Instant::now());
        let chosen = panel.chosen().cloned();
        panel.replace(vec![Section {
            title: "FINISHED",
            entries: vec![run(9), run(2), run(5)],
        }]);
        assert_eq!(panel.selected, 1);
        assert_eq!(panel.chosen().cloned(), chosen);
    }
}
