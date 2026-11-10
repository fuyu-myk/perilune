//! An eye with a count on each tab whose session others watch, drawn over the tab's
//! title just before its close button.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self, Text};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::alignment::Vertical;
use iced::{Background, Border, Color, Element, Font, Length, Pixels, Point, Rectangle, Size};

use crate::app::{App, Message};
use crate::chrome::TAB_BAR_HEIGHT;
use crate::colors::to_iced;
use crate::tab_bar::{Item, Placed};
use crate::workspace::{Tab, WindowState};

/// From a tab's right edge to the badge's: the tab's padding and its close button.
const RIGHT_INSET: f32 = 30.0;
const HEIGHT: f32 = 14.0;
const PADDING: f32 = 4.0;
const EYE: Size = Size::new(10.0, 6.0);
const PUPIL: f32 = 3.0;
const GAP: f32 = 3.0;
const TEXT_SIZE: f32 = 10.0;
/// Narrower tabs have no room for one.
const MIN_TAB: f32 = 90.0;

/// A badge's place from the bar's top left, and the count it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub bounds: Rectangle,
    pub count: String,
}

/// Each watched tab's badge. `watchers` counts a tab's viewers and `measure` how wide
/// text is drawn.
pub fn badges(
    state: &WindowState,
    placed: &[Placed],
    watchers: impl Fn(&Tab) -> usize,
    measure: impl Fn(&str) -> f32,
) -> Vec<Badge> {
    placed
        .iter()
        .filter(|item| item.width >= MIN_TAB)
        .filter_map(|item| {
            let Item::Tab(index) = item.item else {
                return None;
            };
            let count = watchers(state.tabs.get(index)?);
            (count > 0).then(|| {
                let count = count.to_string();
                let width = 2.0 * PADDING + EYE.width + GAP + measure(&count).ceil();
                let right = item.x + item.width - RIGHT_INSET;
                Badge {
                    bounds: Rectangle::new(
                        Point::new(right - width, (TAB_BAR_HEIGHT - HEIGHT) / 2.0),
                        Size::new(width, HEIGHT),
                    ),
                    count,
                }
            })
        })
        .collect()
}

/// How wide a count is drawn.
fn measure(content: &str) -> f32 {
    content.chars().count() as f32 * TEXT_SIZE * 0.62
}

/// What the tab bar shows over its tabs: trigger dots, then the eyes of watched tabs.
pub fn marks<'a>(app: &App, state: &WindowState, placed: &[Placed]) -> Element<'a, Message> {
    iced::widget::stack![
        crate::tab_dots::Dots::of(app, state, placed),
        Eyes::of(app, state, placed)
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Draws the badges over the tab bar.
pub struct Eyes {
    badges: Vec<Badge>,
    fill: Color,
    ink: Color,
}

impl Eyes {
    pub fn of(app: &App, state: &WindowState, placed: &[Placed]) -> Self {
        Self {
            badges: badges(state, placed, |tab| app.watchers_of(tab), measure),
            fill: to_iced(app.palette.indexed[5]),
            ink: to_iced(app.palette.background),
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for Eyes
where
    Renderer: text::Renderer<Font = Font>,
{
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let origin = layout.bounds().position();
        for badge in &self.badges {
            let pill = Rectangle::new(
                Point::new(origin.x + badge.bounds.x, origin.y + badge.bounds.y),
                badge.bounds.size(),
            );
            let quad = |bounds: Rectangle, border: Border| Quad {
                bounds,
                border,
                ..Quad::default()
            };
            renderer.fill_quad(
                quad(pill, Border::default().rounded(HEIGHT / 2.0)),
                Background::Color(self.fill),
            );
            let eye = Rectangle::new(
                Point::new(pill.x + PADDING, pill.center_y() - EYE.height / 2.0),
                EYE,
            );
            let outline = Border {
                color: self.ink,
                width: 1.2,
                radius: (EYE.height / 2.0).into(),
            };
            renderer.fill_quad(quad(eye, outline), Background::Color(Color::TRANSPARENT));
            let pupil = Rectangle::new(
                Point::new(eye.center_x() - PUPIL / 2.0, eye.center_y() - PUPIL / 2.0),
                Size::new(PUPIL, PUPIL),
            );
            renderer.fill_quad(
                quad(pupil, Border::default().rounded(PUPIL / 2.0)),
                Background::Color(self.ink),
            );
            renderer.fill_text(
                Text {
                    content: badge.count.clone(),
                    bounds: Size::new(pill.width, HEIGHT),
                    size: Pixels(TEXT_SIZE),
                    line_height: text::LineHeight::default(),
                    font: Font::DEFAULT,
                    align_x: text::Alignment::Left,
                    align_y: Vertical::Center,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                },
                Point::new(eye.x + EYE.width + GAP, pill.center_y()),
                self.ink,
                *viewport,
            );
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer> From<Eyes> for Element<'a, Message, Theme, Renderer>
where
    Renderer: text::Renderer<Font = Font> + 'a,
{
    fn from(eyes: Eyes) -> Self {
        Element::new(eyes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_bar::placements;

    fn fake_measure(text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }

    fn window(count: crate::pane::PaneId) -> WindowState {
        let mut state = WindowState::new();
        state.tabs = (1..=count).map(Tab::new).collect();
        state.size.width = 2000.0;
        state
    }

    #[test]
    fn a_watched_tab_shows_its_count_before_its_close_button() {
        let state = window(3);
        let placed = placements(&state, &fake_measure);
        let watched = |tab: &Tab| {
            if tab.panes().any(|pane| pane == 2) {
                3
            } else {
                0
            }
        };
        let shown = badges(&state, &placed, watched, fake_measure);
        assert_eq!(shown.len(), 1);
        let tab = placed
            .iter()
            .find(|item| item.item == Item::Tab(1))
            .unwrap();
        let badge = &shown[0];
        assert_eq!(badge.count, "3");
        assert_eq!(
            badge.bounds.x + badge.bounds.width,
            tab.x + tab.width - RIGHT_INSET
        );
        assert!(badge.bounds.x > tab.x);
        assert_eq!(badge.bounds.center_y(), TAB_BAR_HEIGHT / 2.0);
        assert!(badges(&state, &placed, |_| 0, fake_measure).is_empty());
    }

    #[test]
    fn counts_widen_the_badge() {
        let state = window(1);
        let placed = placements(&state, &fake_measure);
        let one = &badges(&state, &placed, |_| 1, fake_measure)[0];
        let many = &badges(&state, &placed, |_| 12, fake_measure)[0];
        assert_eq!(many.count, "12");
        assert!(many.bounds.width > one.bounds.width);
    }
}
