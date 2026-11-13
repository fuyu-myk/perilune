//! Right-click menus drawn in the window, where the app shows no menu of the platform's:
//! on Linux, whose windows are not GTK's. Each choice carries the id a native menu item
//! would, so it goes where a native choice goes. The menu opens where the pointer is, as
//! a native one does, found on the frame it first draws.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, mouse, renderer};
use iced::widget::{Column, Space, button, container, mouse_area, opaque, stack, text};
use iced::{
    Background, Border, Element, Event, Fill, Length, Padding, Point, Rectangle, Size, window,
};

use crate::app::{App, Message};
use crate::chrome::card_style;
use crate::colors::{mix, to_iced};
use crate::overlay::OverlayMessage;

const WIDTH: f32 = 232.0;
const CHOICE_HEIGHT: f32 = 26.0;
const HEADING_HEIGHT: f32 = 22.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
const PADDING: f32 = 6.0;
/// Between the menu and the window's edges.
const GAP: f32 = 4.0;
const INDENT: f32 = 12.0;

/// Whether a debug build was asked, with `PERILUNE_DRAWN_MENUS`, to draw the menus even
/// where the platform has its own, to see them as Linux does.
#[cfg(target_os = "macos")]
pub fn forced() -> bool {
    cfg!(debug_assertions) && std::env::var_os("PERILUNE_DRAWN_MENUS").is_some()
}

/// A line of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// Something to choose, by the id a native menu item would have.
    Choice {
        id: String,
        label: String,
        /// Under a heading, as in a submenu.
        indented: bool,
    },
    /// What the indented choices after it are for.
    Heading(String),
    Separator,
}

impl Line {
    pub fn choice(id: impl Into<String>, label: impl Into<String>) -> Self {
        Line::Choice {
            id: id.into(),
            label: label.into(),
            indented: false,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Line::Choice { .. } => CHOICE_HEIGHT,
            Line::Heading(_) => HEADING_HEIGHT,
            Line::Separator => SEPARATOR_HEIGHT,
        }
    }
}

#[derive(Debug)]
pub struct DrawnMenu {
    pub lines: Vec<Line>,
    /// Where the pointer was as it opened, once seen.
    pub at: Option<Point>,
    /// The line the arrow keys are on.
    pub selected: Option<usize>,
}

impl DrawnMenu {
    pub fn new(lines: Vec<Line>) -> Self {
        Self {
            lines,
            at: None,
            selected: None,
        }
    }

    /// The id of line `line`, if it is a choice.
    pub fn id(&self, line: usize) -> Option<&str> {
        match self.lines.get(line)? {
            Line::Choice { id, .. } => Some(id),
            _ => None,
        }
    }

    /// The heading line `line` is under, if it is indented.
    pub fn heading_of(&self, line: usize) -> Option<&str> {
        let Some(Line::Choice { indented: true, .. }) = self.lines.get(line) else {
            return None;
        };
        self.lines[..line].iter().rev().find_map(|each| match each {
            Line::Heading(heading) => Some(heading.as_str()),
            _ => None,
        })
    }

    /// Moves the selection `by` choices, round from the last to the first. With nothing
    /// selected yet, down lands on the first and up on the last.
    pub fn step(&mut self, by: isize) {
        let choices: Vec<usize> = (0..self.lines.len())
            .filter(|&line| self.id(line).is_some())
            .collect();
        let Some(count) = isize::try_from(choices.len())
            .ok()
            .filter(|&count| count > 0)
        else {
            return;
        };
        let at = self
            .selected
            .and_then(|line| choices.iter().position(|&choice| choice == line))
            .and_then(|at| isize::try_from(at).ok());
        let next = match at {
            Some(at) => (at + by).rem_euclid(count),
            None if by < 0 => count - 1,
            None => 0,
        };
        self.selected = usize::try_from(next)
            .ok()
            .and_then(|next| choices.get(next))
            .copied();
    }

    pub fn size(&self) -> Size {
        let lines: f32 = self.lines.iter().map(Line::height).sum();
        Size::new(WIDTH, lines + 2.0 * PADDING)
    }

    /// Where the menu shows in a window of size `window`: right of and below the pointer,
    /// or left of or above it where it would not fit, and always inside the window.
    pub fn bounds(&self, window: Size) -> Rectangle {
        let size = self.size();
        let at = self.at.unwrap_or(Point::new(GAP, GAP));
        let fit = |at: f32, length: f32, room: f32| {
            let start = if at + length + GAP <= room {
                at
            } else {
                at - length
            };
            start.min(room - length - GAP).max(GAP)
        };
        Rectangle::new(
            Point::new(
                fit(at.x, size.width, window.width),
                fit(at.y, size.height, window.height),
            ),
            size,
        )
    }
}

pub fn view<'a>(app: &'a App, window: window::Id, menu: &'a DrawnMenu) -> Element<'a, Message> {
    let cancel = Message::Overlay(window, OverlayMessage::Cancel);
    let catcher = mouse_area(Space::new().width(Fill).height(Fill))
        .on_press(cancel.clone())
        .on_right_press(cancel);
    if menu.at.is_none() {
        return stack![catcher, Element::new(Probe { window })].into();
    }
    let room = app
        .windows
        .get(&window)
        .map_or(Size::new(f32::MAX, f32::MAX), |state| state.size);
    let bounds = menu.bounds(room);
    let lines = menu
        .lines
        .iter()
        .enumerate()
        .map(|(at, line)| line_view(app, window, line, menu.selected == Some(at), at));
    let card = opaque(
        container(Column::with_children(lines))
            .width(Length::Fixed(WIDTH))
            .padding(PADDING)
            .style(card_style(app)),
    );
    let placed = container(card).width(Fill).height(Fill).padding(Padding {
        top: bounds.y,
        left: bounds.x,
        ..Padding::ZERO
    });
    stack![catcher, placed].into()
}

fn line_view<'a>(
    app: &App,
    window: window::Id,
    line: &'a Line,
    selected: bool,
    at: usize,
) -> Element<'a, Message> {
    let muted = to_iced(mix(app.palette.foreground, app.palette.background, 0.4));
    match line {
        Line::Choice {
            label, indented, ..
        } => {
            let hover = to_iced(mix(app.palette.background, app.palette.foreground, 0.14));
            let ink = to_iced(app.palette.foreground);
            let left = if *indented { 8.0 + INDENT } else { 8.0 };
            button(text(label.as_str()).size(13))
                .width(Fill)
                .height(CHOICE_HEIGHT)
                .padding(Padding {
                    top: 5.0,
                    bottom: 5.0,
                    left,
                    right: 8.0,
                })
                .on_press(Message::Overlay(window, OverlayMessage::MenuChoose(at)))
                .style(move |_, status| button::Style {
                    background: (selected || matches!(status, button::Status::Hovered))
                        .then_some(Background::Color(hover)),
                    text_color: ink,
                    border: Border::default().rounded(6),
                    ..button::Style::default()
                })
                .into()
        }
        Line::Heading(heading) => container(text(heading.as_str()).size(11).color(muted))
            .height(HEADING_HEIGHT)
            .padding([4, 8])
            .into(),
        Line::Separator => {
            let rule = to_iced(mix(app.palette.background, app.palette.foreground, 0.2));
            let line = container(Space::new().height(1))
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(rule)),
                    ..container::Style::default()
                });
            container(line)
                .height(SEPARATOR_HEIGHT)
                .padding([4, 4])
                .into()
        }
    }
}

/// Says where the pointer is on the first frame drawn, so the menu opens there.
struct Probe {
    window: window::Id,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Probe {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let said = tree.state.downcast_mut::<bool>();
        if *said || !matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            return;
        }
        *said = true;
        // Opened from the keyboard or a screen reader with no pointer over the window,
        // it shows at the top left.
        let at = cursor.position().unwrap_or(Point::ORIGIN);
        shell.publish(Message::Overlay(self.window, OverlayMessage::MenuAt(at)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> DrawnMenu {
        DrawnMenu::new(vec![
            Line::choice("a", "First"),
            Line::Separator,
            Line::Heading("Group".into()),
            Line::Choice {
                id: "b".into(),
                label: "Second".into(),
                indented: true,
            },
            Line::choice("c", "Third"),
        ])
    }

    #[test]
    fn the_arrows_move_over_choices_only_and_wrap() {
        let mut menu = menu();
        menu.step(1);
        assert_eq!(menu.selected, Some(0));
        menu.step(1);
        assert_eq!(menu.selected, Some(3), "past the separator and heading");
        menu.step(1);
        menu.step(1);
        assert_eq!(menu.selected, Some(0), "round to the first");
        let mut fresh = self::menu();
        fresh.step(-1);
        assert_eq!(fresh.selected, Some(4), "up starts at the last");
        let mut empty = DrawnMenu::new(vec![Line::Separator]);
        empty.step(1);
        assert_eq!(empty.selected, None);
    }

    #[test]
    fn only_choices_have_ids_and_indented_ones_a_heading() {
        let menu = menu();
        assert_eq!(menu.id(0), Some("a"));
        assert_eq!(menu.id(1), None);
        assert_eq!(menu.id(2), None);
        assert_eq!(menu.heading_of(3), Some("Group"));
        assert_eq!(menu.heading_of(0), None);
        assert_eq!(menu.heading_of(9), None);
    }

    #[test]
    fn the_menu_opens_by_the_pointer_and_stays_inside_the_window() {
        let mut menu = menu();
        let size = menu.size();
        assert_eq!(
            size.height,
            3.0 * CHOICE_HEIGHT + SEPARATOR_HEIGHT + HEADING_HEIGHT + 2.0 * PADDING
        );
        let window = Size::new(800.0, 600.0);
        menu.at = Some(Point::new(100.0, 50.0));
        assert_eq!(menu.bounds(window).position(), Point::new(100.0, 50.0));
        menu.at = Some(Point::new(790.0, 590.0));
        let bounds = menu.bounds(window);
        assert_eq!(
            bounds.position(),
            Point::new(790.0 - size.width, 590.0 - size.height),
            "left of and above the pointer near the far corner"
        );
        let tiny = Size::new(100.0, 50.0);
        assert_eq!(menu.bounds(tiny).position(), Point::new(GAP, GAP));
    }
}
