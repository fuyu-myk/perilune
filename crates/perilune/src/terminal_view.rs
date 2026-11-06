//! The widget that draws one pane's grid and turns pointer and IME events into messages.

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::input_method::{self, InputMethod, Preedit, Purpose};
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, mouse, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, keyboard, window};
use iced_wgpu::primitive::Renderer as _;
use perilune_render::{FontSpec, TerminalPrimitive};
use perilune_term::alacritty_terminal::index::Point as GridPoint;

use crate::app::Message;
use crate::colors::RenderPalette;
use crate::grid::{FrameOptions, build_frame};
use crate::pane::Pane;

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
    pub search_matches: &'a [(GridPoint, GridPoint)],
}

#[derive(Default)]
struct ViewState {
    grid: Option<(u16, u16)>,
    pressed: Option<PointerButton>,
    last_press: Option<(Instant, usize, usize)>,
    clicks: u8,
    last_cell: Option<(usize, usize)>,
    modifiers: keyboard::Modifiers,
    preedit: Option<Preedit>,
}

impl TerminalView<'_> {
    fn grid_size(&self, bounds: Rectangle) -> (u16, u16) {
        let usable =
            |extent: f32, cell: f32| ((extent - 2.0 * self.padding) / cell).floor().max(1.0) as u16;
        (
            usable(bounds.width, self.cell.width).max(2),
            usable(bounds.height, self.cell.height),
        )
    }

    fn cell_at(&self, bounds: Rectangle, position: Point) -> (usize, usize, bool) {
        let (columns, rows) = self.grid_size(bounds);
        let x = (position.x - bounds.x - self.padding).max(0.0) / self.cell.width;
        let y = (position.y - bounds.y - self.padding).max(0.0) / self.cell.height;
        let column = (x.floor() as usize).min(usize::from(columns) - 1);
        let row = (y.floor() as usize).min(usize::from(rows) - 1);
        (row, column, x.fract() > 0.5)
    }

    fn pointer(
        &self,
        state: &ViewState,
        bounds: Rectangle,
        position: Point,
        kind: PointerKind,
    ) -> Message {
        let (row, column, right_half) = self.cell_at(bounds, position);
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
        let (row, column) = self
            .pane
            .screen()
            .term()
            .grid()
            .cursor
            .point
            .into_cursor_cell();
        InputMethod::Enabled {
            cursor: Rectangle::new(
                Point::new(
                    bounds.x + self.padding + column as f32 * self.cell.width,
                    bounds.y + self.padding + row as f32 * self.cell.height,
                ),
                Size::new(self.cell.width, self.cell.height),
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
                let (row, column, _) = self.cell_at(bounds, position);
                let now = Instant::now();
                let repeated = state
                    .last_press
                    .is_some_and(|(at, r, c)| now - at < MULTI_CLICK && r == row && c == column);
                state.clicks = if repeated { (state.clicks % 3) + 1 } else { 1 };
                state.last_press = Some((now, row, column));
                state.pressed = Some(button);
                state.last_cell = Some((row, column));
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
                let (row, column, _) = self.cell_at(bounds, *position);
                if state.last_cell == Some((row, column)) {
                    return;
                }
                state.last_cell = Some((row, column));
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
                    mouse::ScrollDelta::Pixels { y, .. } => *y / self.cell.height,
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
        let options = FrameOptions {
            palette: self.palette,
            focused: self.focused,
            cursor_visible: self.cursor_visible,
            padding: self.padding,
            opacity: self.opacity,
            search_matches: self.search_matches,
        };
        let screen = self.pane.screen();
        let frame = build_frame(screen.term(), screen.images(), &options);
        drop(screen);
        let primitive = TerminalPrimitive {
            id: self.pane.id,
            frame: Arc::new(frame),
            font: self.font.clone(),
        };
        renderer.draw_primitive(layout.bounds(), primitive);
    }
}

impl<'a> From<TerminalView<'a>> for Element<'a, Message> {
    fn from(view: TerminalView<'a>) -> Self {
        Element::new(view)
    }
}
