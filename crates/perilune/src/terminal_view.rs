//! The widget that draws one pane's grid and turns pointer and IME events into messages.

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::Renderer as _;
use iced::advanced::input_method::{self, InputMethod, Preedit, Purpose};
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, mouse, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, keyboard, window};
use iced_wgpu::primitive::Renderer as _;
use perilune_render::{FontSpec, TerminalPrimitive};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Point as GridPoint;

use crate::app::Message;
use crate::blocks::Shown;
use crate::colors::RenderPalette;
use crate::grid::{FrameOptions, build_frame};
use crate::pane::Pane;
use crate::triggers::paint::paint_frame;
use crate::viewers::fit::{Fit, FitKey};

const MULTI_CLICK: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerKind {
    Press(PointerButton),
    Release(PointerButton),
    Drag(PointerButton),
    Move,
    Scroll { lines: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    pub kind: PointerKind,
    pub row: usize,
    pub column: usize,
    pub right_half: bool,
    pub clicks: u8,
    pub modifiers: keyboard::Modifiers,
}

pub struct TerminalView<'a> {
    pub pane: &'a Pane,
    pub font: &'a FontSpec,
    pub cell: Size,
    pub padding: f32,
    pub palette: &'a RenderPalette,
    pub focused: bool,
    pub cursor_visible: bool,
    pub opacity: f32,
    pub search_matches: Vec<(GridPoint, GridPoint)>,
    /// Hint labels still to type, by the cell they start on.
    pub hint_labels: Vec<(GridPoint, String)>,
    /// The window's scale factor, which a viewer pane's fit is measured at.
    pub scale: f32,
}

#[derive(Default)]
struct ViewState {
    grid: Option<(u16, u16)>,
    pressed: Option<PointerButton>,
    last_press: Option<(Instant, usize, usize)>,
    clicks: u8,
    last_cell: Option<PointerCell>,
    modifiers: keyboard::Modifiers,
    preedit: Option<Preedit>,
}

/// The cell under the pointer, and which half of it the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PointerCell {
    row: usize,
    column: usize,
    right_half: bool,
}

impl PointerCell {
    /// Whether moving here from `self` is news. Selections follow the half of a cell the
    /// pointer is on, so a drag hears it cross the middle; hovering only needs the cell.
    fn changed(self, to: PointerCell, dragging: bool) -> bool {
        (self.row, self.column) != (to.row, to.column)
            || (dragging && self.right_half != to.right_half)
    }
}

pub(crate) fn grid_size(bounds: Size, cell: Size, padding: f32) -> (u16, u16) {
    let usable = |extent: f32, cell: f32| ((extent - 2.0 * padding) / cell).floor().max(1.0) as u16;
    (
        usable(bounds.width, cell.width).max(2),
        usable(bounds.height, cell.height),
    )
}

/// Positions in the padding belong to the nearest cell's nearer half.
fn pointer_cell(bounds: Rectangle, position: Point, cell: Size, padding: f32) -> PointerCell {
    let (columns, rows) = grid_size(bounds.size(), cell, padding);
    let x = (position.x - bounds.x - padding).max(0.0) / cell.width;
    let y = (position.y - bounds.y - padding).max(0.0) / cell.height;
    let column = x.floor() as usize;
    PointerCell {
        row: (y.floor() as usize).min(usize::from(rows) - 1),
        column: column.min(usize::from(columns) - 1),
        right_half: column >= usize::from(columns) || x.fract() > 0.5,
    }
}

impl TerminalView<'_> {
    fn grid_size(&self, bounds: Rectangle) -> (u16, u16) {
        grid_size(bounds.size(), self.cell, self.padding)
    }

    /// How a viewer pane fits its owner's screen into `bounds`.
    fn fit(&self, bounds: Rectangle) -> Option<Fit> {
        let watching = self.pane.watching.as_ref()?;
        let grid = {
            let screen = self.pane.screen();
            let term = screen.term();
            (term.columns(), term.screen_lines())
        };
        let key = FitKey {
            available: bounds.size(),
            grid: (
                u16::try_from(grid.0).unwrap_or(u16::MAX),
                u16::try_from(grid.1).unwrap_or(u16::MAX),
            ),
            font_size: self.font.size,
            scale: self.scale,
            padding: self.padding,
        };
        Some(watching.fit(key, |zoom| {
            let (width, height) =
                perilune_render::cell_metrics(self.font, self.scale * zoom).logical(self.scale);
            Size::new(width, height)
        }))
    }

    /// Where the grid is drawn within `bounds`, and how big its cells are.
    fn placed(&self, bounds: Rectangle) -> (Rectangle, Size) {
        match self.fit(bounds) {
            Some(fit) => (fit.within(bounds), fit.cell),
            None => (bounds, self.cell),
        }
    }

    fn cell_at(&self, bounds: Rectangle, position: Point) -> PointerCell {
        let (bounds, cell) = self.placed(bounds);
        pointer_cell(bounds, position, cell, self.padding)
    }

    fn pointer(
        &self,
        state: &ViewState,
        bounds: Rectangle,
        position: Point,
        kind: PointerKind,
    ) -> Message {
        let PointerCell {
            row,
            column,
            right_half,
        } = self.cell_at(bounds, position);
        Message::Pointer(
            self.pane.id,
            Pointer {
                kind,
                row,
                column,
                right_half,
                clicks: state.clicks,
                modifiers: state.modifiers,
            },
        )
    }

    fn input_method<'s>(&self, bounds: Rectangle, state: &'s ViewState) -> InputMethod<&'s str> {
        let (bounds, cell) = self.placed(bounds);
        let screen = self.pane.screen();
        // Copy mode reads plain keys, so no input method composes them.
        if crate::copy_mode::is_on(screen.term()) {
            return InputMethod::Disabled;
        }
        let point = screen.term().grid().cursor.point;
        let row = Shown::of(screen.term(), &self.pane.marks())
            .row_of(point.line)
            .unwrap_or_else(|| point.into_cursor_cell().0);
        let column = point.column.0;
        drop(screen);
        InputMethod::Enabled {
            cursor: Rectangle::new(
                Point::new(
                    bounds.x + self.padding + column as f32 * cell.width,
                    bounds.y + self.padding + row as f32 * cell.height,
                ),
                cell,
            ),
            purpose: Purpose::Terminal,
            preedit: state.preedit.as_ref().map(Preedit::as_ref),
        }
    }
}

trait CursorCell {
    fn into_cursor_cell(self) -> (usize, usize);
}

impl CursorCell for GridPoint {
    fn into_cursor_cell(self) -> (usize, usize) {
        (self.line.0.max(0) as usize, self.column.0)
    }
}

fn pointer_button(button: mouse::Button) -> Option<PointerButton> {
    match button {
        mouse::Button::Left => Some(PointerButton::Left),
        mouse::Button::Middle => Some(PointerButton::Middle),
        mouse::Button::Right => Some(PointerButton::Right),
        _ => None,
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for TerminalView<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ViewState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ViewState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ViewState>();
        let bounds = layout.bounds();
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                let grid = self.grid_size(bounds);
                if state.grid != Some(grid) {
                    state.grid = Some(grid);
                    shell.publish(Message::GridResized {
                        pane: self.pane.id,
                        columns: grid.0,
                        rows: grid.1,
                        bounds: bounds.size(),
                    });
                }
                if self.focused {
                    shell.request_input_method(&self.input_method(bounds, state));
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let Some(button) = pointer_button(*button) else {
                    return;
                };
                let Some(position) = cursor.position_over(bounds) else {
                    return;
                };
                let cell = self.cell_at(bounds, position);
                let now = Instant::now();
                let repeated = state.last_press.is_some_and(|(at, row, column)| {
                    now - at < MULTI_CLICK && (row, column) == (cell.row, cell.column)
                });
                state.clicks = if repeated { (state.clicks % 3) + 1 } else { 1 };
                state.last_press = Some((now, cell.row, cell.column));
                state.pressed = Some(button);
                state.last_cell = Some(cell);
                shell.publish(self.pointer(state, bounds, position, PointerKind::Press(button)));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                let Some(button) =
                    pointer_button(*button).filter(|button| state.pressed == Some(*button))
                else {
                    return;
                };
                state.pressed = None;
                if let Some(position) = cursor.position() {
                    shell.publish(self.pointer(
                        state,
                        bounds,
                        position,
                        PointerKind::Release(button),
                    ));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let inside = bounds.contains(*position);
                if state.pressed.is_none() && !inside {
                    if state.last_cell.take().is_some() {
                        shell.publish(Message::PointerLeft(self.pane.id));
                    }
                    return;
                }
                let cell = self.cell_at(bounds, *position);
                let dragging = state.pressed.is_some();
                if state
                    .last_cell
                    .is_some_and(|last| !last.changed(cell, dragging))
                {
                    return;
                }
                state.last_cell = Some(cell);
                let kind = match state.pressed {
                    Some(button) => PointerKind::Drag(button),
                    None => PointerKind::Move,
                };
                shell.publish(self.pointer(state, bounds, *position, kind));
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(position) = cursor.position_over(bounds) else {
                    return;
                };
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / self.placed(bounds).1.height,
                };
                shell.publish(self.pointer(state, bounds, position, PointerKind::Scroll { lines }));
                shell.capture_event();
            }
            Event::InputMethod(event) if self.focused => match event {
                input_method::Event::Opened | input_method::Event::Closed => {
                    if state.preedit.take().is_some() {
                        shell.publish(Message::Composing(self.pane.id, false));
                    }
                }
                input_method::Event::Preedit(content, _) if content.is_empty() => {
                    state.preedit = None;
                    shell.publish(Message::Composing(self.pane.id, false));
                    shell.request_redraw();
                }
                input_method::Event::Preedit(content, selection) => {
                    if state.preedit.is_none() {
                        shell.publish(Message::Composing(self.pane.id, true));
                    }
                    state.preedit = Some(Preedit {
                        content: content.clone(),
                        selection: selection.clone(),
                        text_size: None,
                    });
                    shell.request_redraw();
                }
                input_method::Event::Commit(text) => {
                    state.preedit = None;
                    shell.publish(Message::Composing(self.pane.id, false));
                    shell.publish(Message::TypeText(self.pane.id, text.clone()));
                    shell.capture_event();
                }
            },
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let fit = self.fit(layout.bounds());
        if fit.is_some() {
            // The margins around a viewer pane's screen, as screen sharing leaves them.
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    ..renderer::Quad::default()
                },
                iced::Background::Color(iced::Color::from_rgba(0.0, 0.0, 0.0, 0.3)),
            );
        }
        let screen = self.pane.screen();
        // Folds are read under the same lock as the grid, so rows and lines agree.
        let shown = Shown::of(screen.term(), &self.pane.marks());
        let highlights = self.pane.highlights(&screen, &shown);
        let options = FrameOptions {
            palette: self.palette,
            focused: self.focused,
            cursor_visible: self.cursor_visible,
            padding: self.padding,
            opacity: self.opacity,
            search_matches: &self.search_matches,
            hint_labels: &self.hint_labels,
            shown: Some(&shown),
        };
        let mut frame = build_frame(screen.term(), screen.images(), &options);
        paint_frame(&mut frame, screen.term(), &options, &highlights);
        drop(screen);
        let primitive = TerminalPrimitive {
            id: self.pane.id,
            frame: Arc::new(frame),
            font: self.font.clone(),
            zoom: fit.map_or(1.0, |fit| fit.zoom),
        };
        let bounds = fit.map_or(layout.bounds(), |fit| fit.within(layout.bounds()));
        renderer.draw_primitive(bounds, primitive);
    }
}

impl<'a> From<TerminalView<'a>> for Element<'a, Message> {
    fn from(view: TerminalView<'a>) -> Self {
        Element::new(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Size = Size::new(10.0, 20.0);
    const PADDING: f32 = 8.0;

    fn at(x: f32) -> PointerCell {
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(400.0, 200.0));
        pointer_cell(bounds, Point::new(x, 15.0), CELL, PADDING)
    }

    #[test]
    fn the_padding_beside_the_grid_is_the_nearer_half_of_the_edge_cell() {
        let left = at(2.0);
        assert_eq!((left.column, left.right_half), (0, false));
        let right = at(400.0 - 2.0);
        assert_eq!((right.column, right.right_half), (37, true));
        let right_of_middle = at(PADDING + 7.0);
        assert_eq!(
            (right_of_middle.column, right_of_middle.right_half),
            (0, true)
        );
    }

    #[test]
    fn a_drag_hears_the_pointer_cross_the_middle_of_a_cell() {
        let (right, left) = (at(PADDING + 7.0), at(2.0));
        assert!(right.changed(left, true));
        assert!(!right.changed(left, false));
        assert!(right.changed(at(PADDING + 15.0), false));
    }
}
