//! The line along the bottom of the tab bar under each open group's chip and tabs, which
//! rises around the tab in front when it is one of them.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::border::Radius;
use iced::{Background, Border, Color, Element, Length, Point, Rectangle, Size};

use perilune_config::Variant;

use crate::colors::to_iced;
use crate::groups::GroupId;
use crate::tab_bar::{BAR_PADDING, Item, LINE, Placed, TAB_RADIUS, group_fill};
use crate::workspace::WindowState;

/// How far the line runs on past the group's last tab when that tab is in front: past
/// the foot it curves out into, and a little further.
const RUN_ON: f32 = TAB_RADIUS + LINE;

/// Where an open group's line runs along the bar, from the window's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Underline {
    pub group: GroupId,
    pub from: f32,
    pub to: f32,
    /// The left edge and width of the group's tab in front, which the line rises around.
    pub around: Option<(f32, f32)>,
}

/// The line of each open group, from the left of its chip to the right of its last tab,
/// or on past it when that tab is in front; folded groups have none.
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
        let front = members
            .iter()
            .position(|member| member.item == Item::Tab(state.active));
        let run_on = if front.is_some_and(|front| front + 1 == members.len()) {
            RUN_ON
        } else {
            0.0
        };
        lines.push(Underline {
            group: id,
            from: chip.x,
            to: members
                .last()
                .map_or(chip.x + chip.width, |last| last.x + last.width + run_on),
            around: front.map(|front| (members[front].x, members[front].width)),
        });
    }
    lines
}

/// A quad a line is drawn with, in the bar's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Piece {
    /// A stretch along the bottom, round where the line starts or ends.
    Run { area: Rectangle, radius: Radius },
    /// The border of `quad`, a rounded rectangle, cut to `clip`.
    Ring {
        quad: Rectangle,
        radius: Radius,
        clip: Rectangle,
    },
}

fn span(left: f32, top: f32, right: f32, bottom: f32) -> Rectangle {
    Rectangle::new(Point::new(left, top), Size::new(right - left, bottom - top))
}

/// The quads of a line in a bar `height` tall whose tabs start `top` down. Around the
/// tab in front it rises up its sides and over its top, and comes down into feet: each a
/// quarter of a ring centred outside the tab, curving from its side out into the line
/// along the bottom, as Chrome's tabs do.
pub fn pieces(line: &Underline, height: f32, top: f32) -> Vec<Piece> {
    let bottom = height - LINE;
    let cap = LINE / 2.0;
    let run = |from: f32, to: f32, radius: Radius| Piece::Run {
        area: span(from, bottom, to, height),
        radius,
    };
    let Some((left, width)) = line.around else {
        return vec![run(line.from, line.to, Radius::new(cap))];
    };
    let right = left + width;
    let foot = TAB_RADIUS + LINE;
    let feet_top = bottom - TAB_RADIUS;
    let pieces = [
        run(line.from, left - TAB_RADIUS, Radius::new(0.0).left(cap)),
        Piece::Ring {
            quad: span(left, top, right, height),
            radius: Radius::new(TAB_RADIUS).bottom(0.0),
            clip: span(left, top, right, feet_top),
        },
        // The left foot is the bottom right of a ring centred left of the tab.
        Piece::Ring {
            quad: span(
                left + LINE - 2.0 * foot,
                height - 2.0 * foot,
                left + LINE,
                height,
            ),
            radius: Radius::new(foot),
            clip: span(left - TAB_RADIUS, feet_top, left + LINE, height),
        },
        // And the right foot the bottom left of one centred right of it.
        Piece::Ring {
            quad: span(
                right - LINE,
                height - 2.0 * foot,
                right - LINE + 2.0 * foot,
                height,
            ),
            radius: Radius::new(foot),
            clip: span(right - LINE, feet_top, right + TAB_RADIUS, height),
        },
        run(right + TAB_RADIUS, line.to, Radius::new(0.0).right(cap)),
    ];
    pieces
        .into_iter()
        .filter(|piece| !matches!(piece, Piece::Run { area, .. } if area.width <= 0.0))
        .collect()
}

/// Draws each group's line in its colour over the tab bar.
pub struct GroupLines {
    lines: Vec<(Underline, Color)>,
}

impl GroupLines {
    /// The line of each open group in `state`, in its colour over `variant` themes.
    pub fn of(state: &WindowState, placed: &[Placed], variant: Variant) -> Self {
        let lines = underlines(state, placed)
            .into_iter()
            .filter_map(|line| {
                let group = state.group(line.group)?;
                Some((line, to_iced(group_fill(group.color, variant))))
            })
            .collect();
        Self { lines }
    }
}

fn moved(area: Rectangle, by: Point) -> Rectangle {
    Rectangle {
        x: area.x + by.x,
        y: area.y + by.y,
        ..area
    }
}

fn draw_piece<Renderer: renderer::Renderer>(
    renderer: &mut Renderer,
    piece: Piece,
    origin: Point,
    color: Color,
) {
    match piece {
        Piece::Run { area, radius } => renderer.fill_quad(
            Quad {
                bounds: moved(area, origin),
                border: Border {
                    radius,
                    ..Border::default()
                },
                ..Quad::default()
            },
            Background::Color(color),
        ),
        Piece::Ring { quad, radius, clip } => {
            renderer.with_layer(moved(clip, origin), |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: moved(quad, origin),
                        border: Border {
                            color,
                            width: LINE,
                            radius,
                        },
                        ..Quad::default()
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            });
        }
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
        for (line, color) in &self.lines {
            for piece in pieces(line, bounds.height, BAR_PADDING.0) {
                draw_piece(renderer, piece, bounds.position(), *color);
            }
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
    use crate::tab_bar::placements;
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
    fn the_line_runs_on_past_the_groups_last_tab_when_it_is_in_front() {
        let mut state = window(3);
        let group = state.new_group(0).unwrap();
        state.add_to_group(1, group);
        let placed = placements(&state, &fake_measure);
        let (last, width) = at(&placed, Item::Tab(1));
        state.select(0);
        assert_eq!(underlines(&state, &placed)[0].to, last + width, "the first");
        state.select(1);
        assert_eq!(
            underlines(&state, &placed)[0].to,
            last + width + RUN_ON,
            "the last"
        );
        const { assert!(RUN_ON > TAB_RADIUS, "past the foot") };
    }

    const H: f32 = 32.0;
    const TOP: f32 = 3.0;

    fn line(around: Option<(f32, f32)>) -> Underline {
        let mut state = window(1);
        let group = state.new_group(0).unwrap();
        Underline {
            group,
            from: 10.0,
            to: 400.0,
            around,
        }
    }

    #[test]
    fn a_plain_line_is_one_run_with_round_ends() {
        let pieces = pieces(&line(None), H, TOP);
        assert_eq!(
            pieces,
            [Piece::Run {
                area: Rectangle::new(Point::new(10.0, H - LINE), Size::new(390.0, LINE)),
                radius: Radius::new(LINE / 2.0),
            }]
        );
    }

    #[test]
    fn around_the_tab_in_front_the_line_curves_out_into_feet() {
        let (left, width) = (100.0, 190.0);
        let right = left + width;
        let pieces = pieces(&line(Some((left, width))), H, TOP);
        let bottom = H - LINE;
        let ring = TAB_RADIUS + LINE;
        let [
            Piece::Run {
                area: before,
                radius: before_radius,
            },
            Piece::Ring {
                quad: top,
                clip: top_clip,
                ..
            },
            Piece::Ring {
                quad: left_foot,
                clip: left_clip,
                radius: left_radius,
            },
            Piece::Ring {
                quad: right_foot,
                clip: right_clip,
                ..
            },
            Piece::Run {
                area: after,
                radius: after_radius,
            },
        ] = pieces[..]
        else {
            panic!("{pieces:?}");
        };
        // Along the bottom, round where the line starts and ends, up to each foot.
        assert_eq!(
            (before.x, before.x + before.width),
            (10.0, left - TAB_RADIUS)
        );
        assert_eq!(before_radius, Radius::new(0.0).left(LINE / 2.0));
        assert_eq!(
            (after.x, after.x + after.width),
            (right + TAB_RADIUS, 400.0)
        );
        assert_eq!(after_radius, Radius::new(0.0).right(LINE / 2.0));
        // Up both sides and over the top, down to where the feet begin.
        assert_eq!((top.x, top.width, top.y), (left, width, TOP));
        assert_eq!(top_clip.y + top_clip.height, bottom - TAB_RADIUS);
        // Each foot is a quarter of a ring, its centre outside the tab, cut to that
        // quarter: from the side of the tab down and out to the line along the bottom.
        assert_eq!(left_radius, Radius::new(ring));
        assert_eq!(left_foot.x + left_foot.width, left + LINE);
        assert_eq!(left_foot.y + left_foot.height, H);
        assert_eq!(
            (left_clip.x, left_clip.x + left_clip.width),
            (left - TAB_RADIUS, left + LINE)
        );
        assert_eq!(
            (left_clip.y, left_clip.y + left_clip.height),
            (bottom - TAB_RADIUS, H)
        );
        assert_eq!(right_foot.x, right - LINE);
        assert_eq!(
            (right_clip.x, right_clip.x + right_clip.width),
            (right - LINE, right + TAB_RADIUS)
        );
        assert_eq!(right_clip.y, left_clip.y);
    }

    #[test]
    fn a_tab_in_front_at_the_end_of_the_line_leaves_no_empty_run() {
        let pieces = pieces(&line(Some((10.0 + TAB_RADIUS, 100.0))), H, TOP);
        assert!(
            pieces
                .iter()
                .all(|piece| !matches!(piece, Piece::Run { area, .. } if area.width <= 0.0))
        );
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
