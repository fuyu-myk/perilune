//! The lines between split panes, drawn beneath the pane grid so its hover and drag
//! highlights stay on top.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::widget::pane_grid;
use iced::{Background, Color, Element, Length, Rectangle, Size, Vector};

pub const SPACING: f32 = 3.0;
/// The pane grid's own minimum pane size, so the lines land where its splits are.
pub const MIN_PANE_SIZE: f32 = 50.0;

pub struct Dividers<'a> {
    pub layout: &'a pane_grid::Node,
    pub color: Color,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for Dividers<'_>
where
    Renderer: renderer::Renderer,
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
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let offset = Vector::new(bounds.x, bounds.y);
        let splits = self
            .layout
            .split_regions(SPACING, MIN_PANE_SIZE, bounds.size());
        for (axis, region, ratio) in splits.into_values() {
            let line = axis.split_line_bounds(region, ratio, SPACING);
            renderer.fill_quad(
                Quad {
                    bounds: line + offset,
                    ..Quad::default()
                },
                Background::Color(self.color),
            );
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer> From<Dividers<'a>>
    for Element<'a, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer + 'a,
{
    fn from(dividers: Dividers<'a>) -> Self {
        Element::new(dividers)
    }
}
