//! Dragging a tab onto the panes of the tab in front splits the pane under the pointer
//! and moves the dragged tab's pane into the new half.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree;
use iced::advanced::{Widget, mouse};
use iced::widget::{container, pane_grid, stack, text};
use iced::{
    Background, Border, Color, Element, Length, Padding, Point, Rectangle, Size, Task, window,
};

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use crate::pane::PaneId;
use crate::workspace::{Edge, WindowState};

/// How far the pointer moves before a press on a tab becomes a drag.
const DRAG_THRESHOLD: f32 = 6.0;

#[derive(Debug, Clone, Copy)]
pub struct TabDrag {
    pub window: window::Id,
    /// The dragged tab's focused pane, which finds the tab even if others close meanwhile.
    pane: PaneId,
    start: Option<Point>,
    cursor: Option<Point>,
    dragging: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum TabPointer {
    Moved(Point),
    Released,
}

struct DropTarget {
    pane: pane_grid::Pane,
    edge: Edge,
    highlight: Rectangle,
}

impl App {
    pub fn on_tab_pressed(&mut self, window: window::Id, tab: usize) -> Task<Message> {
        let pane = self
            .windows
            .get(&window)
            .and_then(|state| state.tabs.get(tab))
            .and_then(|tab| tab.focused_pane());
        self.tab_drag = pane.map(|pane| TabDrag {
            window,
            pane,
            start: None,
            cursor: None,
            dragging: false,
        });
        Task::none()
    }

    /// A release over the tab itself, seen in order with the press: a click selects it,
    /// and a drag let go over the tab bar goes nowhere.
    pub fn on_tab_released(&mut self, window: window::Id, tab: usize) -> Task<Message> {
        let Some(drag) = self.tab_drag.take().filter(|drag| drag.window == window) else {
            return Task::none();
        };
        if !drag.dragging
            && let Some(state) = self.windows.get_mut(&window)
        {
            state.select(tab);
        }
        Task::none()
    }

    pub fn cancel_tab_drag(&mut self) -> bool {
        self.tab_drag.take().is_some()
    }

    pub fn on_tab_pointer(&mut self, window: window::Id, pointer: TabPointer) -> Task<Message> {
        let Some(drag) = self.tab_drag.as_mut().filter(|drag| drag.window == window) else {
            return Task::none();
        };
        match pointer {
            TabPointer::Moved(position) => {
                let start = *drag.start.get_or_insert(position);
                drag.cursor = Some(position);
                drag.dragging |= start.distance(position) > DRAG_THRESHOLD;
            }
            TabPointer::Released => {
                let drag = *drag;
                self.tab_drag = None;
                let target = self.drop_target(&drag);
                let Some(state) = self.windows.get_mut(&window) else {
                    return Task::none();
                };
                let Some(tab) = state.locate(drag.pane) else {
                    return Task::none();
                };
                if !drag.dragging {
                    state.select(tab);
                } else if let Some(target) = target
                    && state.move_tab_pane(tab, target.pane, target.edge)
                {
                    self.save_layout();
                }
            }
        }
        Task::none()
    }

    /// The pane and side a drag in progress would drop onto, if any.
    fn drop_target(&self, drag: &TabDrag) -> Option<DropTarget> {
        let state = self.windows.get(&drag.window)?;
        let tab = state.locate(drag.pane)?;
        if !drag.dragging || tab == state.active {
            return None;
        }
        let cursor = drag.cursor?;
        let body = self.body_bounds(drag.window, state);
        if !body.contains(cursor) {
            return None;
        }
        let tab = state.active_tab()?;
        let regions = match tab.grid.maximized() {
            Some(pane) => [(pane, Rectangle::with_size(body.size()))].into(),
            None => tab.grid.layout().pane_regions(
                crate::dividers::SPACING,
                crate::dividers::MIN_PANE_SIZE,
                body.size(),
            ),
        };
        regions.into_iter().find_map(|(pane, region)| {
            let region = Rectangle {
                x: region.x + body.x,
                y: region.y + body.y,
                ..region
            };
            region.contains(cursor).then(|| {
                let (edge, highlight) = nearest_half(region, cursor);
                DropTarget {
                    pane,
                    edge,
                    highlight,
                }
            })
        })
    }

    /// The pane under `cursor` in the active tab of `window`.
    pub fn pane_at(&self, window: window::Id, cursor: Point) -> Option<PaneId> {
        let state = self.windows.get(&window)?;
        let tab = state.active_tab()?;
        let body = self.body_bounds(window, state);
        if !body.contains(cursor) {
            return None;
        }
        let regions = match tab.grid.maximized() {
            Some(pane) => [(pane, Rectangle::with_size(body.size()))].into(),
            None => tab.grid.layout().pane_regions(
                crate::dividers::SPACING,
                crate::dividers::MIN_PANE_SIZE,
                body.size(),
            ),
        };
        regions
            .into_iter()
            .find(|(_, region)| {
                Rectangle {
                    x: region.x + body.x,
                    y: region.y + body.y,
                    ..*region
                }
                .contains(cursor)
            })
            .and_then(|(handle, _)| tab.grid.get(handle).copied())
    }

    /// Where the panes are in `window`: below the title bar, the tab bar on top and the
    /// scrollback search bar, and between the sidebars.
    pub fn body_bounds(&self, window: window::Id, state: &WindowState) -> Rectangle {
        let (top_bar, bottom_bar) = crate::chrome::tab_bars(self, state);
        let searching = matches!(
            self.overlays.get(&window),
            Some(crate::overlay::Overlay::Search(_))
        );
        body_rect(state, top_bar, bottom_bar, searching)
    }
}

/// Where the panes are, given which bars show above and below them.
fn body_rect(state: &WindowState, top_bar: bool, bottom_bar: bool, searching: bool) -> Rectangle {
    let height_if = |shown: bool, height: f32| if shown { height } else { 0.0 };
    let top = state.titlebar
        + height_if(top_bar, crate::chrome::TAB_BAR_HEIGHT)
        + height_if(searching, crate::search::BAR_HEIGHT);
    let bottom = height_if(bottom_bar, crate::chrome::TAB_BAR_HEIGHT);
    let (left, right) = state.sidebar_widths();
    Rectangle {
        x: left,
        y: top,
        width: (state.size.width - left - right).max(0.0),
        height: (state.size.height - top - bottom).max(0.0),
    }
}

/// The half of `region` nearest the pointer, and which side that is.
fn nearest_half(region: Rectangle, cursor: Point) -> (Edge, Rectangle) {
    let across = (cursor.x - region.x) / region.width;
    let down = (cursor.y - region.y) / region.height;
    let edges = [
        (across, Edge::Left),
        (1.0 - across, Edge::Right),
        (down, Edge::Top),
        (1.0 - down, Edge::Bottom),
    ];
    let edge = edges
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Edge::Right, |(_, edge)| edge);
    let (half_width, half_height) = (region.width / 2.0, region.height / 2.0);
    let highlight = match edge {
        Edge::Left => Rectangle {
            width: half_width,
            ..region
        },
        Edge::Right => Rectangle {
            x: region.x + half_width,
            width: half_width,
            ..region
        },
        Edge::Top => Rectangle {
            height: half_height,
            ..region
        },
        Edge::Bottom => Rectangle {
            y: region.y + half_height,
            height: half_height,
            ..region
        },
    };
    (edge, highlight)
}

/// Left releases are always listened for, so one arriving in the same batch as the press
/// that started a drag still ends it.
pub fn releases(
    event: iced::Event,
    _status: iced::event::Status,
    window: window::Id,
) -> Option<Message> {
    matches!(
        event,
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    )
    .then_some(Message::TabPointer(window, TabPointer::Released))
}

pub fn moves(
    event: iced::Event,
    _status: iced::event::Status,
    window: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::TabPointer(window, TabPointer::Moved(position)))
        }
        _ => None,
    }
}

/// While a tab is dragged: the half it would land in, and its title by the pointer.
pub fn overlay<'a>(app: &App, window: window::Id) -> Option<Element<'a, Message>> {
    let drag = app
        .tab_drag
        .filter(|drag| drag.window == window && drag.dragging)?;
    let cursor = drag.cursor?;
    let accent = to_iced(app.palette.indexed[4]);
    let label = app
        .panes
        .get(&drag.pane)
        .map(crate::pane::Pane::label)
        .unwrap_or_default();
    let surface = to_iced(mix(app.palette.background, app.palette.foreground, 0.08));
    let foreground = to_iced(app.palette.foreground);
    let ghost = container(
        container(
            text(crate::chrome::truncate(&label, 28))
                .size(12)
                .color(foreground),
        )
        .padding([5, 10])
        .style(move |_| container::Style {
            background: Some(Background::Color(surface)),
            border: Border {
                color: accent,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..container::Style::default()
        }),
    )
    .padding(Padding {
        top: cursor.y + 12.0,
        left: cursor.x + 12.0,
        ..Padding::ZERO
    });
    let highlight = app.drop_target(&drag).map(|target| target.highlight);
    Some(
        stack![
            Highlight {
                area: highlight,
                color: accent,
            },
            ghost
        ]
        .into(),
    )
}

/// Fills one rectangle given in window coordinates.
struct Highlight {
    area: Option<Rectangle>,
    color: Color,
}

impl<Message, Theme, Renderer: renderer::Renderer> Widget<Message, Theme, Renderer> for Highlight {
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
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        if let Some(area) = self.area {
            renderer.fill_quad(
                Quad {
                    bounds: area,
                    border: Border {
                        color: self.color,
                        width: 2.0,
                        radius: 6.0.into(),
                    },
                    ..Quad::default()
                },
                Background::Color(self.color.scale_alpha(0.22)),
            );
        }
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> From<Highlight>
    for Element<'a, Message, Theme, Renderer>
{
    fn from(highlight: Highlight) -> Self {
        Element::new(highlight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_sit_between_the_sidebars_and_below_the_search_bar() {
        let mut state = WindowState::new();
        state.size = Size::new(1000.0, 600.0);
        state.titlebar = 28.0;
        let plain = body_rect(&state, true, false, false);
        assert_eq!(plain.x, 0.0);
        assert_eq!(plain.y, 28.0 + crate::chrome::TAB_BAR_HEIGHT);
        state.files = Some(crate::files::FilesPanel::new(false));
        state.agents_sidebar = true;
        let narrowed = body_rect(&state, true, false, true);
        assert_eq!(narrowed.x, crate::files::WIDTH);
        assert_eq!(
            narrowed.width,
            1000.0 - crate::files::WIDTH - crate::agents_sidebar::WIDTH
        );
        assert_eq!(narrowed.y, plain.y + crate::search::BAR_HEIGHT);
        assert_eq!(narrowed.height, plain.height - crate::search::BAR_HEIGHT);
    }

    #[test]
    fn the_nearest_edge_picks_the_half_to_fill() {
        let region = Rectangle::new(Point::new(0.0, 0.0), Size::new(100.0, 50.0));
        let (edge, half) = nearest_half(region, Point::new(10.0, 25.0));
        assert_eq!(edge, Edge::Left);
        assert_eq!(half.width, 50.0);
        let (edge, half) = nearest_half(region, Point::new(50.0, 45.0));
        assert_eq!(edge, Edge::Bottom);
        assert_eq!((half.y, half.height), (25.0, 25.0));
    }
}
