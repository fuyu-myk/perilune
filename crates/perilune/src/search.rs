//! Scrollback search: a bar above the pane that walks matches from newest to oldest.
//! Copy mode's `/` and `?` use the same bar to move its cursor to a match.

use iced::widget::{button, container, row, text, text_input};
use iced::{Element, Fill, Task, window};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};
use perilune_term::alacritty_terminal::term::search::{Match, RegexSearch};

use crate::app::{App, Message};
use crate::chrome::card_style;
use crate::overlay::{Overlay, OverlayMessage};
use crate::pane::PaneId;

const INPUT_ID: &str = "perilune-search-input";
/// The bar's height, fixed at what its contents take, so drops below it can allow for it.
pub const BAR_HEIGHT: f32 = 57.0;
const REGEX_META: &str = "\\.+*?()|[]{}^$#&-~";

pub struct SearchState {
    pub pane: PaneId,
    query: String,
    current: Option<Match>,
    missing: bool,
    /// Copy mode opened the bar, to search this way from its cursor.
    pub copy: Option<Direction>,
}

#[derive(Debug, Clone)]
pub enum SearchMessage {
    Query(String),
    Older,
    Newer,
    /// Return in copy mode's bar: the cursor goes to the next match.
    Jump,
}

impl SearchState {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn new(pane: PaneId) -> Self {
        Self {
            pane,
            query: String::new(),
            current: None,
            missing: false,
            copy: None,
        }
    }
}

pub fn focus_input() -> Task<Message> {
    iced::widget::operation::focus(INPUT_ID)
}

pub(crate) fn literal(query: &str) -> String {
    query.chars().fold(String::new(), |mut escaped, c| {
        if REGEX_META.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
        escaped
    })
}

/// Searches outward from the current match (or the bottom of the screen); reaching the
/// end of the scrollback is "no more matches", never a wrap back to the start.
fn find<T>(term: &Term<T>, query: &str, from: Option<&Match>, older: bool) -> Option<Match> {
    let mut regex = RegexSearch::new(&literal(query)).ok()?;
    let last_line = Line(term.screen_lines() as i32 - 1);
    let last_column = Column(term.columns() - 1);
    let (origin, direction, side) = match (from, older) {
        (Some(current), true) => (
            current.start().sub(term, Boundary::None, 1),
            Direction::Left,
            Side::Left,
        ),
        (Some(current), false) => (
            current.end().add(term, Boundary::None, 1),
            Direction::Right,
            Side::Right,
        ),
        (None, _) => (
            Point::new(last_line, last_column),
            Direction::Left,
            Side::Right,
        ),
    };
    let found = term.search_next(&mut regex, origin, direction, side, None)?;
    let moved_on = match from {
        Some(current) if older => found.start() < current.start(),
        Some(current) => found.start() > current.start(),
        None => true,
    };
    moved_on.then_some(found)
}

fn highlight<T: EventListener>(term: &mut Term<T>, found: &Match) {
    let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
    selection.update(*found.end(), Side::Right);
    term.selection = Some(selection);
    term.scroll_to_point(*found.start());
}

impl App {
    pub fn open_search(&mut self, window: window::Id, pane: PaneId) -> Task<Message> {
        self.overlays
            .insert(window, Overlay::Search(SearchState::new(pane)));
        focus_input()
    }

    pub fn open_copy_search(
        &mut self,
        window: window::Id,
        pane: PaneId,
        direction: Direction,
    ) -> Task<Message> {
        let state = SearchState {
            copy: Some(direction),
            ..SearchState::new(pane)
        };
        self.overlays.insert(window, Overlay::Search(state));
        focus_input()
    }

    pub fn on_search(&mut self, window: window::Id, message: SearchMessage) -> Task<Message> {
        let Some(Overlay::Search(state)) = self.overlays.get_mut(&window) else {
            return Task::none();
        };
        if let Some(direction) = state.copy {
            return self.on_copy_search(window, direction, message);
        }
        let Some(pane) = self.panes.get(&state.pane) else {
            return Task::none();
        };
        let mut screen = pane.screen();
        let term = screen.term_mut();
        let found = match message {
            SearchMessage::Query(query) => {
                state.query = query;
                state.current = None;
                if state.query.is_empty() {
                    term.selection = None;
                    state.missing = false;
                    return Task::none();
                }
                find(term, &state.query, None, true)
            }
            SearchMessage::Older | SearchMessage::Jump => {
                find(term, &state.query, state.current.as_ref(), true)
            }
            SearchMessage::Newer => find(term, &state.query, state.current.as_ref(), false),
        };
        state.missing = found.is_none() && state.current.is_none();
        if let Some(found) = found {
            crate::blocks::open_lines(
                term,
                &mut pane.marks(),
                found.start().line,
                found.end().line,
            );
            highlight(term, &found);
            state.current = Some(found);
        }
        Task::none()
    }

    /// Typing only edits the query; Return moves the cursor to the next match and
    /// closes the bar, or says there is none.
    fn on_copy_search(
        &mut self,
        window: window::Id,
        direction: Direction,
        message: SearchMessage,
    ) -> Task<Message> {
        let Some(Overlay::Search(state)) = self.overlays.get_mut(&window) else {
            return Task::none();
        };
        match message {
            SearchMessage::Query(query) => {
                state.query = query;
                state.missing = false;
            }
            SearchMessage::Jump => {
                let found = state.query.is_empty()
                    || self.panes.get_mut(&state.pane).is_some_and(|pane| {
                        crate::copy_mode::search(pane, &state.query, direction)
                    });
                if found {
                    self.overlays.remove(&window);
                } else {
                    state.missing = true;
                }
            }
            SearchMessage::Older | SearchMessage::Newer => {}
        }
        Task::none()
    }
}

pub fn bar<'a>(app: &'a App, window: window::Id, state: &'a SearchState) -> Element<'a, Message> {
    let send =
        move |message: SearchMessage| Message::Overlay(window, OverlayMessage::Search(message));
    let (placeholder, submit) = match state.copy {
        Some(Direction::Right) => ("Search down", SearchMessage::Jump),
        Some(Direction::Left) => ("Search up", SearchMessage::Jump),
        None => ("Search scrollback", SearchMessage::Older),
    };
    let input = text_input(placeholder, &state.query)
        .id(INPUT_ID)
        .on_input(move |query| send(SearchMessage::Query(query)))
        .on_submit(send(submit))
        .size(13)
        .padding(6)
        .width(260);
    let status = if state.missing { "No matches" } else { "" };
    // Copy mode's bar finds one match; n and N walk on from there.
    let walk = state.copy.is_none().then(|| {
        row![
            button(text("Older").size(12))
                .on_press(send(SearchMessage::Older))
                .style(button::secondary),
            button(text("Newer").size(12))
                .on_press(send(SearchMessage::Newer))
                .style(button::secondary),
        ]
        .spacing(8)
    });
    let controls = row![input]
        .push(walk)
        .push(text(status).size(12).style(text::secondary))
        .push(iced::widget::Space::new().width(Fill))
        .push(
            button(text("Done").size(12))
                .on_press(Message::Overlay(window, OverlayMessage::Cancel)),
        )
        .spacing(8)
        .align_y(iced::Center);
    container(container(controls).padding(8).style(card_style(app)))
        .padding([6, 10])
        .width(Fill)
        .height(BAR_HEIGHT)
        .align_y(iced::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use crate::pane::PaneListener;
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;

    #[test]
    fn literal_queries_escape_regex_syntax() {
        assert_eq!(literal("a.b*(c)"), "a\\.b\\*\\(c\\)");
    }

    #[test]
    fn search_walks_from_newest_to_oldest_and_stops() {
        let mut screen = Screen::new(
            TermSize::new(20, 3),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(b"error one\r\nok\r\nerror two\r\nok\r\nok", |_, _, _| {});
        let term = screen.term();
        let newest = find(term, "error", None, true).unwrap();
        let older = find(term, "error", Some(&newest), true).unwrap();
        assert!(older.start() < newest.start());
        assert!(find(term, "error", Some(&older), true).is_none());
        assert_eq!(find(term, "error", Some(&older), false).unwrap(), newest);
    }
}
