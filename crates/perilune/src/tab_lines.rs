//! The line along the bottom of the tab bar under each open group's chip and tabs, which
//! rises around the tab in front when it is one of them.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::border::Radius;
use iced::{Background, Border, Color, Element, Length, Rectangle, Size};

use crate::groups::GroupId;
use crate::tab_bar::{BAR_PADDING, Item, Placed, TAB_RADIUS};
use crate::workspace::WindowState;

/// How thick a group's line is.
const LINE: f32 = 2.5;

/// Where an open group's line runs along the bar, from the window's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Underline {
    pub group: GroupId,
    pub from: f32,
    pub to: f32,
    /// The left edge and width of the group's tab in front, which the line rises around.
    pub around: Option<(f32, f32)>,
}

/// The line of each open group, from the left of its chip to the right of its last tab;
/// folded groups have none.
pub fn underlines(state: &WindowState, placed: &[Placed]) -> Vec<Underline> {
    let mut lines = Vec::new();
    for (at, chip) in placed.iter().enumerate() {
        let Item::Chip(id) = chip.item else {
            continue;
        };
        if state.group(id).is_none_or(|group| group.collapsed) {
            continue;
        }
        let in_group = |item: &&Placed| match item.item {
            Item::Tab(index) => state
                .tabs
                .get(index)
                .is_some_and(|tab| tab.group == Some(id)),
            Item::Chip(_) => false,
        };
        let members: Vec<&Placed> = placed[at + 1..].iter().take_while(in_group).collect();
        lines.push(Underline {
            group: id,
            from: chip.x,
            to: members
                .last()
                .map_or(chip.x + chip.width, |last| last.x + last.width),
            around: members
                .iter()
                .find(|member| member.item == Item::Tab(state.active))
                .map(|member| (member.x, member.width)),
        });
    }
    lines
}

/// Draws each group's line in its colour over the tab bar.
pub struct GroupLines {
    lines: Vec<(Underline, Color)>,
}

impl GroupLines {
    pub fn new(lines: Vec<(Underline, Color)>) -> Self {
        Self { lines }
    }
}

fn fill<Renderer: renderer::Renderer>(renderer: &mut Renderer, area: Rectangle, color: Color) {
    if area.width > 0.0 {
        renderer.fill_quad(
            Quad {
                bounds: area,
                ..Quad::default()
            },
            Background::Color(color),
        );
    }
}

impl<Message, Theme, Renderer: renderer::Renderer> Widget<Message, Theme, Renderer> for GroupLines {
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
        let bottom = bounds.y + bounds.height;
        let line_top = bottom - LINE;
        let tab_top = bounds.y + BAR_PADDING.0;
        let along = |from: f32, to: f32| Rectangle {
            x: bounds.x + from,
            y: line_top,
            width: to - from,
            height: LINE,
        };
        for (line, color) in &self.lines {
            let Some((left, width)) = line.around else {
                fill(renderer, along(line.from, line.to), *color);
                continue;
            };
            let right = left + width;
            // Along the bottom up to each side of the tab in front, under its edges.
            fill(renderer, along(line.from, left + LINE), *color);
            fill(renderer, along(right - LINE, line.to), *color);
            // Up its left edge, across its top and down its right, open below: the quad's
            // bottom border is cut off where the line along the bottom begins.
            let outline = Rectangle {
                x: bounds.x + left,
                y: tab_top,
                width,
                height: bottom - tab_top,
            };
            renderer.with_layer(
                Rectangle {
                    height: line_top - tab_top,
                    ..outline
                },
                |renderer| {
                    renderer.fill_quad(
                        Quad {
                            bounds: outline,
                            border: Border {
                                color: *color,
                                width: LINE,
                                radius: Radius::new(TAB_RADIUS).bottom(0.0),
                            },
                            ..Quad::default()
                        },
                        Background::Color(Color::TRANSPARENT),
                    );
                },
            );
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> From<GroupLines>
    for Element<'a, Message, Theme, Renderer>
{
    fn from(lines: GroupLines) -> Self {
        Element::new(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::PaneId;
    use crate::tab_bar::{Item, placements};
    use crate::workspace::Tab;

    fn fake_measure(text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }

    fn window(count: PaneId) -> WindowState {
        let mut state = WindowState::new();
        state.tabs = (1..=count).map(Tab::new).collect();
        state.size.width = 2000.0;
        state
    }

    fn at(placed: &[crate::tab_bar::Placed], item: Item) -> (f32, f32) {
        placed
            .iter()
            .find(|placed| placed.item == item)
            .map(|placed| (placed.x, placed.width))
            .unwrap()
    }

    #[test]
    fn an_open_group_is_underlined_from_its_chip_to_its_last_tab() {
        let mut state = window(4);
        let group = state.new_group(1).unwrap();
        state.add_to_group(2, group);
        let placed = placements(&state, &fake_measure);
        let (chip, _) = at(&placed, Item::Chip(group));
        let (last, width) = at(&placed, Item::Tab(2));
        assert_eq!(
            underlines(&state, &placed),
            [Underline {
                group,
                from: chip,
                to: last + width,
                around: None,
            }],
            "the tab in front is not in it"
        );
    }

    #[test]
    fn the_line_rises_around_the_groups_tab_in_front() {
        let mut state = window(3);
        let group = state.new_group(0).unwrap();
        state.add_to_group(1, group);
        state.select(1);
        let placed = placements(&state, &fake_measure);
        let lines = underlines(&state, &placed);
        assert_eq!(lines[0].around, Some(at(&placed, Item::Tab(1))));
    }

    #[test]
    fn a_folded_group_has_no_line() {
        let mut state = window(3);
        let group = state.new_group(1).unwrap();
        state.toggle_collapsed(group);
        let placed = placements(&state, &fake_measure);
        assert!(underlines(&state, &placed).is_empty());
        state.toggle_collapsed(group);
        let placed = placements(&state, &fake_measure);
        assert_eq!(underlines(&state, &placed).len(), 1);
    }
}
