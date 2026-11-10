//! A dot on each tab a trigger marked, which stays until the tab is looked at, and on a
//! folded group's chip while one of its tabs has one.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::{Background, Border, Color, Element, Length, Point, Rectangle, Size};

use crate::app::App;
use crate::chrome::TAB_BAR_HEIGHT;
use crate::colors::to_iced;
use crate::tab_bar::{Item, Placed, chip_top};
use crate::workspace::{Tab, WindowState};

const RADIUS: f32 = 3.0;
/// From a tab's left edge to its dot's centre, in the padding before its title.
const TAB_INSET: f32 = 5.0;

/// Each dot's centre, from the bar's top left. A chip's sits on its top right corner.
pub fn centres(
    state: &WindowState,
    placed: &[Placed],
    marked: impl Fn(&Tab) -> bool,
) -> Vec<Point> {
    placed
        .iter()
        .filter_map(|item| match item.item {
            Item::Tab(index) => state
                .tabs
                .get(index)
                .filter(|tab| marked(tab))
                .map(|_| Point::new(item.x + TAB_INSET, TAB_BAR_HEIGHT / 2.0)),
            Item::Chip(id) => {
                let folded = state.group(id).is_some_and(|group| group.collapsed);
                let tabs = state.run(id).and_then(|run| state.tabs.get(run));
                (folded && tabs.is_some_and(|tabs| tabs.iter().any(&marked)))
                    .then(|| Point::new(item.x + item.width, chip_top()))
            }
        })
        .collect()
}

/// Draws the dots over the tab bar, in the accent colour.
pub struct Dots {
    centres: Vec<Point>,
    color: Color,
}

impl Dots {
    pub fn of(app: &App, state: &WindowState, placed: &[Placed]) -> Self {
        Self {
            centres: centres(state, placed, |tab| app.tab_marked(tab)),
            color: to_iced(app.palette.indexed[4]),
        }
    }
}

impl<Message, Theme, Renderer: renderer::Renderer> Widget<Message, Theme, Renderer> for Dots {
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
        _viewport: &Rectangle,
    ) {
        let origin = layout.bounds().position();
        for centre in &self.centres {
            let corner = Point::new(origin.x + centre.x - RADIUS, origin.y + centre.y - RADIUS);
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(corner, Size::new(2.0 * RADIUS, 2.0 * RADIUS)),
                    border: Border::default().rounded(RADIUS),
                    ..Quad::default()
                },
                Background::Color(self.color),
            );
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> From<Dots>
    for Element<'a, Message, Theme, Renderer>
{
    fn from(dots: Dots) -> Self {
        Element::new(dots)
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

    fn of(placed: &[Placed], item: Item) -> &Placed {
        placed.iter().find(|placed| placed.item == item).unwrap()
    }

    fn marking(pane: crate::pane::PaneId) -> impl Fn(&Tab) -> bool {
        move |tab| tab.panes().any(|each| each == pane)
    }

    #[test]
    fn a_marked_tab_has_a_dot_before_its_title() {
        let state = window(3);
        let placed = placements(&state, &fake_measure);
        let tab = of(&placed, Item::Tab(1));
        assert_eq!(
            centres(&state, &placed, marking(2)),
            [Point::new(tab.x + TAB_INSET, TAB_BAR_HEIGHT / 2.0)]
        );
        assert!(centres(&state, &placed, marking(9)).is_empty());
    }

    #[test]
    fn a_folded_group_shows_its_tabs_dot_on_its_chip() {
        let mut state = window(3);
        let group = state.new_group(1).unwrap();
        state.add_to_group(2, group);
        state.select(0);
        let open = placements(&state, &fake_measure);
        let tab = of(&open, Item::Tab(2));
        assert_eq!(
            centres(&state, &open, marking(3)),
            [Point::new(tab.x + TAB_INSET, TAB_BAR_HEIGHT / 2.0)],
            "open, the tab shows it"
        );
        state.toggle_collapsed(group);
        let folded = placements(&state, &fake_measure);
        let chip = of(&folded, Item::Chip(group));
        assert_eq!(
            centres(&state, &folded, marking(3)),
            [Point::new(chip.x + chip.width, chip_top())]
        );
    }
}
