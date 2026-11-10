//! Dragging a tab along the tab bar moves it, into or out of groups; dragging it onto
//! the panes of the tab in front splits the pane under the pointer and moves the dragged
//! tab's pane into the new half. A click selects a tab, and a double click renames it.

use std::time::{Duration, Instant};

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
use crate::tab_bar::Drop;
use crate::workspace::{Edge, WindowState};

/// How far the pointer moves before a press on a tab becomes a drag.
const DRAG_THRESHOLD: f32 = 6.0;
/// Two clicks on a tab this close together make a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy)]
pub struct TabDrag {
    pub window: window::Id,
    /// The dragged tab's focused pane, which finds the tab even if others close meanwhile.
    pane: PaneId,
    start: Option<Point>,
    cursor: Option<Point>,
    dragging: bool,
}

/// A press and release on a tab that never became a drag.
#[derive(Debug, Clone, Copy)]
pub struct TabClick {
    window: window::Id,
    pane: PaneId,
    at: Instant,
}

impl TabClick {
    /// Whether this click follows `previous` on the same tab soon enough to double it.
    fn doubles(&self, previous: Option<TabClick>) -> bool {
        previous.is_some_and(|previous| {
            previous.window == self.window
                && previous.pane == self.pane
                && self.at.saturating_duration_since(previous.at) <= DOUBLE_CLICK
        })
    }
}

impl TabDrag {
    fn pressed(window: window::Id, pane: PaneId) -> Self {
        Self {
            window,
            pane,
            start: None,
            cursor: None,
            dragging: false,
        }
    }

    /// The pointer moved; far enough from where it started, the press becomes a drag.
    fn moved(&mut self, position: Point) {
        let start = *self.start.get_or_insert(position);
        self.cursor = Some(position);
        self.dragging |= start.distance(position) > DRAG_THRESHOLD;
    }

    /// Where on the tab bar this drag would land, while the pointer is over the bar,
    /// which `band` is.
    fn on_bar(
        &self,
        state: &WindowState,
        band: Option<Rectangle>,
        measure: &impl Fn(&str) -> f32,
    ) -> Option<Drop> {
        let cursor = self.cursor.filter(|_| self.dragging)?;
        band.filter(|band| band.contains(cursor))?;
        let dragged = state.locate(self.pane)?;
        let placed = crate::tab_bar::placements(state, measure);
        crate::tab_bar::drop_at(state, &placed, cursor.x, dragged)
    }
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
        self.tab_drag = pane.map(|pane| TabDrag::pressed(window, pane));
        Task::none()
    }

    /// A release over a tab, seen in order with the press.
    pub fn on_tab_released(&mut self, window: window::Id) -> Task<Message> {
        match self.tab_drag.take().filter(|drag| drag.window == window) {
            Some(drag) => self.finish_tab_drag(drag),
            None => Task::none(),
        }
    }

    pub fn cancel_tab_drag(&mut self) -> bool {
        self.tab_drag.take().is_some()
    }

    pub fn on_tab_pointer(&mut self, window: window::Id, pointer: TabPointer) -> Task<Message> {
        let Some(drag) = self.tab_drag.as_mut().filter(|drag| drag.window == window) else {
            return Task::none();
        };
        match pointer {
            TabPointer::Moved(position) => drag.moved(position),
            TabPointer::Released => {
                let drag = *drag;
                self.tab_drag = None;
                return self.finish_tab_drag(drag);
            }
        }
        Task::none()
    }

    /// A click selects the tab, or renames it when it doubles the last; a drag let go
    /// over the tab bar moves the tab there, and over a pane splits that pane.
    fn finish_tab_drag(&mut self, drag: TabDrag) -> Task<Message> {
        let target = self.drop_target(&drag);
        let over_bar = self.over_bar(&drag);
        let landed = self.bar_drop(&drag);
        let Some(tab) = self
            .windows
            .get(&drag.window)
            .and_then(|state| state.locate(drag.pane))
        else {
            return Task::none();
        };
        if !drag.dragging {
            return self.tab_clicked(drag.window, drag.pane, tab);
        }
        let Some(state) = self.windows.get_mut(&drag.window) else {
            return Task::none();
        };
        let moved = match (landed, target) {
            (Some(drop), _) => state.drop_tab(tab, drop.slot, drop.group),
            // Let go over itself, it stays as it was.
            (None, _) if over_bar => false,
            (None, Some(target)) => state.move_tab_pane(tab, target.pane, target.edge),
            (None, None) => false,
        };
        if moved {
            self.save_layout();
        }
        Task::none()
    }

    fn tab_clicked(&mut self, window: window::Id, pane: PaneId, tab: usize) -> Task<Message> {
        let click = TabClick {
            window,
            pane,
            at: Instant::now(),
        };
        if click.doubles(self.last_tab_click.take()) {
            return self.rename_tab(window, tab);
        }
        self.last_tab_click = Some(click);
        if let Some(state) = self.windows.get_mut(&window) {
            state.select(tab);
        }
        Task::none()
    }

    /// The gap in the tab bar a drag in progress would land in, and where it is drawn.
    fn bar_drop(&self, drag: &TabDrag) -> Option<Drop> {
        let state = self.windows.get(&drag.window)?;
        let band = crate::tab_bar::band(self, state);
        drag.on_bar(state, band, &crate::tab_bar::measure)
    }

    fn over_bar(&self, drag: &TabDrag) -> bool {
        let state = self.windows.get(&drag.window);
        let band = state.and_then(|state| crate::tab_bar::band(self, state));
        band.zip(drag.cursor)
            .is_some_and(|(band, cursor)| band.contains(cursor))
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

/// While a tab is dragged: the half or the gap in the tab bar it would land in, and its
/// title by the pointer.
pub fn overlay<'a>(app: &App, window: window::Id) -> Option<Element<'a, Message>> {
    let drag = app
        .tab_drag
        .filter(|drag| drag.window == window && drag.dragging)?;
    let cursor = drag.cursor?;
    let accent = to_iced(app.palette.indexed[4]);
    let state = app.windows.get(&window)?;
    let label = state
        .locate(drag.pane)
        .and_then(|index| state.tabs.get(index))
        .map(|tab| crate::tab_bar::title(app, tab))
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
    // The gap it would land in, in the colour of the group it would join.
    let gap = app.bar_drop(&drag).and_then(|drop| {
        let band = crate::tab_bar::band(app, state)?;
        let area = Rectangle {
            x: drop.mark - 1.0,
            y: band.y + 4.0,
            width: 2.0,
            height: band.height - 8.0,
        };
        let color = drop
            .group
            .and_then(|id| state.group(id))
            .map_or(accent, |group| {
                to_iced(crate::tab_bar::group_fill(group.color, app.palette.variant))
            });
        Some((area, color))
    });
    let (area, color) = match app.drop_target(&drag) {
        Some(target) => (Some(target.highlight), accent),
        None => (
            gap.map(|(area, _)| area),
            gap.map_or(accent, |(_, color)| color),
        ),
    };
    Some(stack![Highlight { area, color }, ghost].into())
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

    fn fake_measure(text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }

    /// Tabs showing panes 1 to `count` in a wide window, the bar under a title bar.
    fn wide(count: PaneId) -> (WindowState, Rectangle) {
        let mut state = WindowState::new();
        state.tabs = (1..=count).map(crate::workspace::Tab::new).collect();
        state.size = Size::new(2000.0, 600.0);
        state.titlebar = 28.0;
        let band = Rectangle::new(
            Point::new(0.0, state.titlebar),
            Size::new(state.size.width, crate::chrome::TAB_BAR_HEIGHT),
        );
        (state, band)
    }

    /// What the app does with a press on the tab showing `pane`, the pointer moving to
    /// `to` across the bar, and a release there: the same steps as its messages take.
    fn drag_along_bar(state: &mut WindowState, band: Rectangle, pane: PaneId, to: f32) {
        let placed = crate::tab_bar::placements(state, &fake_measure);
        let from = state.locate(pane).unwrap();
        let start = placed
            .iter()
            .find(|placed| placed.item == crate::tab_bar::Item::Tab(from))
            .unwrap();
        let y = band.y + band.height / 2.0;
        let mut drag = TabDrag::pressed(window::Id::unique(), pane);
        let begin = start.x + start.width / 2.0;
        for step in 0..=10 {
            drag.moved(Point::new(begin + (to - begin) * step as f32 / 10.0, y));
        }
        assert!(drag.dragging);
        if let Some(drop) = drag.on_bar(state, Some(band), &fake_measure) {
            state.drop_tab(from, drop.slot, drop.group);
        }
    }

    fn placed_of(state: &WindowState, item: crate::tab_bar::Item) -> crate::tab_bar::Placed {
        crate::tab_bar::placements(state, &fake_measure)
            .into_iter()
            .find(|placed| placed.item == item)
            .unwrap()
    }

    #[test]
    fn a_tab_dragged_onto_the_end_of_the_group_beside_it_joins_the_group() {
        let (mut state, band) = wide(3);
        let group = state.new_group(0).unwrap();
        let last = placed_of(&state, crate::tab_bar::Item::Tab(0));
        drag_along_bar(&mut state, band, 2, last.x + last.width * 0.75);
        assert_eq!(
            state.tabs[1].group,
            Some(group),
            "{:?}",
            state.tabs[1].group
        );
    }

    #[test]
    fn a_tab_dragged_between_two_tabs_of_a_group_joins_it() {
        let (mut state, band) = wide(4);
        let group = state.new_group(0).unwrap();
        state.add_to_group(1, group);
        let first = placed_of(&state, crate::tab_bar::Item::Tab(0));
        drag_along_bar(&mut state, band, 4, first.x + first.width * 0.75);
        assert_eq!(state.locate(4), Some(1));
        assert_eq!(state.tabs[1].group, Some(group));
    }

    #[test]
    fn a_tab_let_go_over_itself_stays_out_of_the_group_before_it() {
        let (mut state, band) = wide(3);
        state.new_group(0).unwrap();
        let own = placed_of(&state, crate::tab_bar::Item::Tab(1));
        drag_along_bar(&mut state, band, 2, own.x + own.width * 0.3);
        assert_eq!(state.tabs[1].group, None);
        let next = placed_of(&state, crate::tab_bar::Item::Tab(2));
        drag_along_bar(&mut state, band, 2, next.x + next.width * 0.25);
        assert_eq!(state.locate(2), Some(1));
        assert_eq!(state.tabs[1].group, None, "after itself, outside the group");
    }

    #[test]
    fn only_a_second_click_on_the_same_tab_soon_after_doubles_it() {
        let window = window::Id::unique();
        let first = TabClick {
            window,
            pane: 1,
            at: Instant::now(),
        };
        let soon = TabClick {
            at: first.at + Duration::from_millis(250),
            ..first
        };
        assert!(soon.doubles(Some(first)));
        assert!(!first.doubles(None));
        assert!(
            !TabClick { pane: 2, ..soon }.doubles(Some(first)),
            "another tab"
        );
        let other = window::Id::unique();
        assert!(
            !TabClick {
                window: other,
                ..soon
            }
            .doubles(Some(first)),
            "another window"
        );
        let late = TabClick {
            at: first.at + DOUBLE_CLICK + Duration::from_millis(1),
            ..first
        };
        assert!(!late.doubles(Some(first)), "too slow");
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
