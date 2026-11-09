//! The panel's state and what keys and the mouse do to it, kept apart from the terminal
//! and the sessions so it can be tested.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use perilune_client::Homes;
use perilune_client::chat::Format;
use perilune_client::claude::Subagent;
use perilune_config::AgentsConfig;
use ratatui::widgets::TableState;

use super::actions::{Action, Compose, Op, Target, available};
use super::conversation::{self, Conversation};
use super::detail::{Detail, Tab, WHEEL_LINES};
use super::view::{Hits, at};
use super::{Entry, Key, Section, entries};

const PAGE: usize = 10;
/// A second click on the same agent this soon opens its session.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const MAX_MESSAGE: usize = 4000;

/// A selectable row: an agent, or one of its subagents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub section: usize,
    /// Index among all entries.
    pub entry: usize,
    /// A subagent's id and how deep it sits below the agent.
    pub sub: Option<(String, usize)>,
    /// `None` with nothing below it, else whether what is below is folded away.
    pub fold: Option<bool>,
}

/// What a row stands for, so it stays selected while the list changes around it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Choice {
    key: Key,
    sub: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Detail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Browse,
    Compose(Compose),
    Confirm { question: String, op: Op },
}

/// What the caller should do after an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Nothing,
    Quit,
    /// Start an action on the selection.
    Act(Action),
    /// Run something that was confirmed.
    Run(Op),
    /// Send a message that was written.
    Send(Compose),
}

pub struct Panel {
    pub sections: Vec<Section>,
    pub rows: Vec<Pick>,
    /// Index into `rows`.
    pub selected: usize,
    chosen: Option<Choice>,
    pub table: TableState,
    pub status: String,
    /// Where the last frame drew things.
    pub hits: Hits,
    last_click: Option<(usize, Instant)>,
    pub focus: Focus,
    pub mode: Mode,
    pub detail: Detail,
    /// What the detail pane was made for.
    detail_for: Option<Choice>,
    /// Whether the detail pane sits beside the list, as last drawn.
    pub side_by_side: bool,
    pub now_unix: u64,
    /// Conversations of finished runs, looked up when one is first chosen.
    ended: HashMap<Key, Option<Conversation>>,
    /// Sessions still running, so finished runs in them can be opened.
    pub live: HashSet<String>,
    /// Subagents are listed while active this lately.
    pub subagent_window: u64,
    /// Rows whose subagents are folded away.
    folded: HashSet<Choice>,
}

impl Panel {
    pub fn new(sections: Vec<Section>, now_unix: u64) -> Self {
        let mut panel = Self {
            sections: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            chosen: None,
            table: TableState::default(),
            status: String::new(),
            hits: Hits::default(),
            last_click: None,
            focus: Focus::List,
            mode: Mode::Browse,
            detail: Detail::default(),
            detail_for: None,
            side_by_side: true,
            now_unix,
            ended: HashMap::new(),
            live: HashSet::new(),
            subagent_window: u64::from(AgentsConfig::default().subagent_minutes) * 60,
            folded: HashSet::new(),
        };
        panel.replace(sections, now_unix);
        panel
    }

    /// New sections, keeping the same row selected when it is still there.
    pub fn replace(&mut self, sections: Vec<Section>, now_unix: u64) {
        self.sections = sections;
        self.now_unix = now_unix;
        self.rows = picks(&self.sections, now_unix, self.subagent_window, &self.folded);
        match self.chosen.clone().map(|chosen| self.find(&chosen)) {
            Some(Some(index)) => self.selected = index,
            Some(None) => {
                self.status = "The agent you chose is gone.".into();
                self.focus = Focus::List;
            }
            None => {}
        }
        self.select(self.selected);
    }

    /// The row for `chosen`; else its agent's row, for a subagent no longer listed; else
    /// the same session's, for an agent that just finished, so keys pressed next act on
    /// what the user chose rather than whichever agent took its place.
    fn find(&self, chosen: &Choice) -> Option<usize> {
        let at = |wanted: &dyn Fn(&Choice) -> bool| {
            self.rows
                .iter()
                .position(|pick| self.choice_of(pick).is_some_and(|choice| wanted(&choice)))
        };
        at(&|choice| choice == chosen)
            .or_else(|| at(&|choice| choice.key == chosen.key && choice.sub.is_none()))
            .or_else(|| {
                at(&|choice| choice.sub.is_none() && same_session(&choice.key, &chosen.key))
            })
    }

    /// The live agents' conversations, taken to be reused by the next gather.
    pub fn take_conversations(&mut self) -> HashMap<Key, Conversation> {
        self.sections
            .iter_mut()
            .flat_map(|section| section.entries.iter_mut())
            .filter_map(|entry| {
                let key = entry.key();
                let conversation = match entry {
                    Entry::Session(agent) => agent.conversation.take(),
                    Entry::Elsewhere(agent) => agent.conversation.take(),
                    Entry::Finished(_) => None,
                };
                Some((key, conversation?))
            })
            .collect()
    }

    pub fn entry_at(&self, index: usize) -> Option<&Entry> {
        entries(&self.sections).nth(index)
    }

    pub fn pick(&self) -> Option<&Pick> {
        self.rows.get(self.selected)
    }

    /// The selected row's agent, or the agent of the selected subagent.
    pub fn entry(&self) -> Option<&Entry> {
        self.pick().and_then(|pick| self.entry_at(pick.entry))
    }

    pub fn chosen(&self) -> Option<&Choice> {
        self.chosen.as_ref()
    }

    fn choice_of(&self, pick: &Pick) -> Option<Choice> {
        Some(Choice {
            key: self.entry_at(pick.entry)?.key(),
            sub: pick.sub.as_ref().map(|(id, _)| id.clone()),
        })
    }

    pub fn conversation_of<'a>(&'a self, entry: &'a Entry) -> Option<&'a Conversation> {
        match entry {
            Entry::Session(agent) => agent.conversation.as_ref(),
            Entry::Elsewhere(agent) => agent.conversation.as_ref(),
            Entry::Finished(_) => self.ended.get(&entry.key()).and_then(Option::as_ref),
        }
    }

    pub fn subagent_of(&self, pick: &Pick) -> Option<&Subagent> {
        let (id, _) = pick.sub.as_ref()?;
        self.conversation_of(self.entry_at(pick.entry)?)?
            .subagent(id)
    }

    pub fn target(&self) -> Option<Target<'_>> {
        let pick = self.pick()?;
        let entry = self.entry_at(pick.entry)?;
        Some(match self.subagent_of(pick) {
            Some(agent) => Target::Sub {
                parent: entry,
                agent,
            },
            None => Target::Agent(entry, self.conversation_of(entry)),
        })
    }

    pub fn actions(&self) -> Vec<Action> {
        let Some(target) = self.target() else {
            return Vec::new();
        };
        let live =
            matches!(self.entry(), Some(Entry::Finished(run)) if self.live.contains(&run.session));
        available(target, live, self.now_unix)
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.rows.len().saturating_sub(1));
        self.chosen = self.pick().cloned().and_then(|pick| self.choice_of(&pick));
    }

    /// Points the detail pane at the selection, finding a finished run's conversation the
    /// first time it is chosen.
    pub fn sync(&mut self, homes: &Homes) {
        let unknown = match self.entry() {
            Some(entry @ Entry::Finished(run)) if !self.ended.contains_key(&entry.key()) => {
                Some((entry.key(), conversation::of_finished(homes, run)))
            }
            _ => None,
        };
        if let Some((key, found)) = unknown {
            self.ended.insert(key, found);
        }
        let transcript = self.transcript();
        if self.detail_for == self.chosen {
            // The conversation can turn up, or move, while it is shown: Codex writes none
            // until the first prompt.
            let shown = self
                .detail
                .transcript
                .as_ref()
                .map(|shown| (shown.path(), shown.format()));
            let wanted = transcript
                .as_ref()
                .map(|(path, format)| (path.as_path(), *format));
            if shown == wanted {
                return;
            }
            let tab = self.detail.tab;
            self.detail = Detail::new(transcript, self.has_screen());
            if self.tabs().contains(&tab) {
                self.detail.tab = tab;
            }
            return;
        }
        self.detail_for = self.chosen.clone();
        self.detail = Detail::new(transcript, self.has_screen());
    }

    /// The selection's transcript, and how it reads.
    fn transcript(&self) -> Option<(PathBuf, Format)> {
        let pick = self.pick()?;
        if let Some(agent) = self.subagent_of(pick) {
            return Some((agent.transcript.clone(), Format::Claude { sidechain: true }));
        }
        let conversation = self.conversation_of(self.entry_at(pick.entry)?)?;
        Some((
            conversation.transcript.clone(),
            conversation.harness.format(),
        ))
    }

    /// Agents in sessions show their screen; finished ones what was last on it.
    fn has_screen(&self) -> bool {
        matches!(self.entry(), Some(Entry::Session(_) | Entry::Finished(_)))
            && self.pick().is_some_and(|pick| pick.sub.is_none())
    }

    /// The tabs the detail pane offers for the selection.
    pub fn tabs(&self) -> Vec<Tab> {
        match (self.detail.transcript.is_some(), self.has_screen()) {
            (true, true) => vec![Tab::Chat, Tab::Screen],
            (false, true) => vec![Tab::Screen],
            _ => vec![Tab::Chat],
        }
    }

    pub fn on_event(&mut self, event: &Event, now: Instant) -> Command {
        match (&mut self.mode, event) {
            (Mode::Compose(compose), Event::Paste(text)) => {
                push_text(&mut compose.text, text);
                Command::Nothing
            }
            (_, Event::Key(key)) if key.kind == KeyEventKind::Press => self.on_key(key),
            (_, Event::Mouse(mouse)) => self.on_mouse(mouse, now),
            _ => Command::Nothing,
        }
    }

    fn on_key(&mut self, key: &KeyEvent) -> Command {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Command::Quit;
        }
        match std::mem::replace(&mut self.mode, Mode::Browse) {
            Mode::Compose(compose) => self.compose_key(compose, key),
            Mode::Confirm { question, op } => match key.code {
                // Only a deliberate yes: Enter is too easily pressed by habit.
                KeyCode::Char('y' | 'Y') => Command::Run(op),
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.status = "Left as it was.".into();
                    Command::Nothing
                }
                _ => {
                    self.mode = Mode::Confirm { question, op };
                    Command::Nothing
                }
            },
            Mode::Browse => self.browse_key(key),
        }
    }

    fn compose_key(&mut self, mut compose: Compose, key: &KeyEvent) -> Command {
        match key.code {
            KeyCode::Enter => return Command::Send(compose),
            KeyCode::Esc => {
                self.status = "Not sent.".into();
                return Command::Nothing;
            }
            KeyCode::Backspace => {
                compose.text.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                push_text(&mut compose.text, &c.to_string());
            }
            _ => {}
        }
        self.mode = Mode::Compose(compose);
        Command::Nothing
    }

    fn browse_key(&mut self, key: &KeyEvent) -> Command {
        if let KeyCode::Char(c) = key.code
            && let Some(action) = Action::from_key(c)
        {
            return self.act(action);
        }
        match (self.focus, key.code) {
            (_, KeyCode::Char('q')) => return Command::Quit,
            (Focus::List, KeyCode::Esc) => return Command::Quit,
            (_, KeyCode::Char('s')) => self.switch_tab(),
            (_, KeyCode::Tab) => self.focus = flip(self.focus),
            (Focus::Detail, KeyCode::Esc | KeyCode::Left | KeyCode::Char('h')) => {
                self.focus = Focus::List;
            }
            (Focus::List, KeyCode::Char(' ')) => self.fold(None),
            (Focus::List, KeyCode::Left | KeyCode::Char('h')) => {
                if self.pick().and_then(|pick| pick.fold) == Some(false) {
                    self.fold(Some(true));
                } else {
                    self.select_parent();
                }
            }
            (Focus::List, KeyCode::Right | KeyCode::Char('l'))
                if self.pick().and_then(|pick| pick.fold) == Some(true) =>
            {
                self.fold(Some(false));
            }
            (Focus::List, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')) => {
                self.focus = Focus::Detail;
            }
            (Focus::List, code) => self.list_key(code),
            (Focus::Detail, code) => self.detail_key(code),
        }
        Command::Nothing
    }

    fn act(&mut self, action: Action) -> Command {
        if self.actions().contains(&action) {
            Command::Act(action)
        } else {
            self.status = format!("{} is not possible for this one.", action.label());
            Command::Nothing
        }
    }

    fn switch_tab(&mut self) {
        let tabs = self.tabs();
        if let Some(index) = tabs.iter().position(|tab| *tab == self.detail.tab) {
            self.detail.tab = tabs[(index + 1) % tabs.len()];
        }
    }

    /// Folds or unfolds what is below the selected row: to `to`, or the other way.
    fn fold(&mut self, to: Option<bool>) {
        let Some(choice) = self.chosen.clone() else {
            return;
        };
        if self.pick().and_then(|pick| pick.fold).is_none() {
            return;
        }
        let folded = to.unwrap_or(!self.folded.contains(&choice));
        if folded {
            self.folded.insert(choice);
        } else {
            self.folded.remove(&choice);
        }
        let (sections, now) = (std::mem::take(&mut self.sections), self.now_unix);
        self.replace(sections, now);
    }

    /// Moves to the row the selected subagent sits under.
    fn select_parent(&mut self) {
        let Some(Pick {
            entry,
            sub: Some((_, depth)),
            ..
        }) = self.pick().cloned()
        else {
            return;
        };
        let parent = self.rows[..self.selected].iter().rposition(|row| {
            row.entry == entry
                && match &row.sub {
                    None => depth == 0,
                    Some((_, up)) => *up + 1 == depth,
                }
        });
        if let Some(parent) = parent {
            self.select(parent);
        }
    }

    fn list_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.selected + 1),
            KeyCode::PageUp => self.select(self.selected.saturating_sub(PAGE)),
            KeyCode::PageDown => self.select(self.selected + PAGE),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(self.rows.len().saturating_sub(1)),
            _ => {}
        }
    }

    fn detail_key(&mut self, code: KeyCode) {
        let detail = &mut self.detail;
        match code {
            KeyCode::Up | KeyCode::Char('k') => detail.move_cursor(-1),
            KeyCode::Down | KeyCode::Char('j') => detail.move_cursor(1),
            KeyCode::Enter | KeyCode::Char(' ') => detail.toggle_cursor(),
            KeyCode::PageUp => detail.scroll_by(-detail.page()),
            KeyCode::PageDown => detail.scroll_by(detail.page()),
            KeyCode::Home | KeyCode::Char('g') => detail.go_top(),
            KeyCode::End | KeyCode::Char('G') => detail.go_end(),
            _ => {}
        }
    }

    fn on_mouse(&mut self, mouse: &MouseEvent, now: Instant) -> Command {
        let (x, y) = (mouse.column, mouse.row);
        let over = |rect: ratatui::layout::Rect| rect.contains((x, y).into());
        let wheel = isize::try_from(WHEEL_LINES).unwrap_or(1);
        match mouse.kind {
            MouseEventKind::ScrollUp if over(self.hits.detail) => self.detail.scroll_by(-wheel),
            MouseEventKind::ScrollDown if over(self.hits.detail) => self.detail.scroll_by(wheel),
            MouseEventKind::ScrollUp if over(self.hits.list) => {
                self.select(self.selected.saturating_sub(1));
            }
            MouseEventKind::ScrollDown if over(self.hits.list) => self.select(self.selected + 1),
            MouseEventKind::Down(MouseButton::Left) => return self.click(x, y, now),
            _ => {}
        }
        Command::Nothing
    }

    fn click(&mut self, x: u16, y: u16, now: Instant) -> Command {
        if let Some(yes) = at(&self.hits.answers, x, y) {
            let mode = std::mem::replace(&mut self.mode, Mode::Browse);
            return match mode {
                Mode::Confirm { op, .. } if yes => Command::Run(op),
                Mode::Confirm { .. } => {
                    self.status = "Left as it was.".into();
                    Command::Nothing
                }
                other => {
                    self.mode = other;
                    Command::Nothing
                }
            };
        }
        if !matches!(self.mode, Mode::Browse) {
            return Command::Nothing;
        }
        if let Some(action) = at(&self.hits.actions, x, y) {
            return self.act(action);
        }
        if let Some(tab) = at(&self.hits.tabs, x, y) {
            self.detail.tab = tab;
            return Command::Nothing;
        }
        if self
            .hits
            .back
            .is_some_and(|rect| rect.contains((x, y).into()))
        {
            self.focus = Focus::List;
            return Command::Nothing;
        }
        if let Some(row) = at(&self.hits.folds, x, y) {
            self.focus = Focus::List;
            self.select(row);
            self.fold(None);
            return Command::Nothing;
        }
        if let Some(item) = at(&self.hits.blocks, x, y) {
            self.focus = Focus::Detail;
            self.detail.toggle(item);
            return Command::Nothing;
        }
        let Some(row) = at(&self.hits.rows, x, y) else {
            return Command::Nothing;
        };
        let again = self
            .last_click
            .is_some_and(|(last, at)| last == row && now.duration_since(at) <= DOUBLE_CLICK);
        self.select(row);
        self.focus = if self.side_by_side {
            Focus::List
        } else {
            Focus::Detail
        };
        if again {
            self.last_click = None;
            return self.act(Action::Open);
        }
        self.last_click = Some((row, now));
        Command::Nothing
    }
}

fn same_session(a: &Key, b: &Key) -> bool {
    match (a, b) {
        (Key::Session(id), Key::Finished(session, _))
        | (Key::Finished(session, _), Key::Session(id)) => id.as_str() == session,
        _ => false,
    }
}

fn flip(focus: Focus) -> Focus {
    match focus {
        Focus::List => Focus::Detail,
        Focus::Detail => Focus::List,
    }
}

/// Typed or pasted text added to a message, on one line and within bounds.
fn push_text(message: &mut String, text: &str) {
    for c in text.chars() {
        if message.chars().count() >= MAX_MESSAGE {
            return;
        }
        match c {
            '\n' | '\r' | '\t' => message.push(' '),
            c if !c.is_control() => message.push(c),
            _ => {}
        }
    }
}

/// Every selectable row in order: each agent, then the subagents shown under it. Rows
/// under a folded one are left out, except subagents still running and the rows that lead
/// to them.
fn picks(
    sections: &[Section],
    now_unix: u64,
    window_secs: u64,
    folded: &HashSet<Choice>,
) -> Vec<Pick> {
    let mut rows = Vec::new();
    let mut index = 0;
    for (section, entries) in sections.iter().enumerate() {
        for entry in &entries.entries {
            let conversation = match entry {
                Entry::Session(agent) => agent.conversation.as_ref(),
                Entry::Elsewhere(agent) => agent.conversation.as_ref(),
                Entry::Finished(_) => None,
            };
            let subs = conversation.map_or_else(Vec::new, |c| c.shown(now_unix, window_secs));
            let key = entry.key();
            let is_folded = |sub: Option<&str>| {
                folded.contains(&Choice {
                    key: key.clone(),
                    sub: sub.map(str::to_owned),
                })
            };
            let entry_folded = is_folded(None);
            rows.push(Pick {
                section,
                entry: index,
                sub: None,
                fold: (!subs.is_empty()).then_some(entry_folded),
            });
            let keep = running_below(&subs);
            // Depth and fold of the rows above the current one, nearest last.
            let mut above: Vec<(usize, bool)> = Vec::new();
            for (row, (depth, agent)) in subs.iter().enumerate() {
                while above.last().is_some_and(|(up, _)| up >= depth) {
                    above.pop();
                }
                let hidden = entry_folded || above.iter().any(|(_, fold)| *fold);
                let own = is_folded(Some(&agent.id));
                if !hidden || keep[row] {
                    let has_below = subs.get(row + 1).is_some_and(|(next, _)| next > depth);
                    rows.push(Pick {
                        section,
                        entry: index,
                        sub: Some((agent.id.clone(), *depth)),
                        fold: has_below.then_some(own),
                    });
                }
                above.push((*depth, own));
            }
            index += 1;
        }
    }
    rows
}

/// For each subagent, whether it or one below it is still running, so folding leaves it
/// in sight.
fn running_below(subs: &[(usize, &Subagent)]) -> Vec<bool> {
    let mut keep: Vec<bool> = subs.iter().map(|(_, agent)| !agent.finished).collect();
    for row in (0..subs.len()).rev() {
        let depth = subs[row].0;
        let below = subs[row + 1..]
            .iter()
            .zip(&keep[row + 1..])
            .take_while(|((next, _), _)| *next > depth)
            .any(|(_, kept)| *kept);
        keep[row] |= below;
    }
    keep
}

#[cfg(test)]
mod tests;
