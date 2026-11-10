//! The faint highlight over the hovered block, and its toolbar at the block's top right:
//! Copy Command, Copy Output, Run Again and a fold control.

use iced::widget::{Row, Space, button, column, container, text};
use iced::{Background, Border, Element, Fill, Length, Size};

use super::buttons::{BlockMessage, shell};
use super::{Shown, command};
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use crate::marks::block::can_run_again;
use crate::pane::Pane;

/// How faint the highlight over a hovered block is.
const HIGHLIGHT_ALPHA: f32 = 0.05;

/// Which buttons work for the hovered block.
struct Buttons {
    id: u64,
    command: bool,
    output: bool,
    run: bool,
    /// Whether the block is folded, when it can fold at all.
    fold: Option<bool>,
}

/// The highlight and toolbar for the block under the pointer, if it is in view.
pub fn overlay<'a>(
    app: &App,
    pane: &Pane,
    cell: Size,
    padding: f32,
) -> Option<Element<'a, Message>> {
    let id = pane.hovered_block?;
    let screen = pane.screen();
    let marks = pane.marks();
    let term = screen.term();
    let shown = Shown::of(term, &marks);
    let block = shown.block(id).filter(|_| shown.active)?;
    let (first, last) = shown.rows_of(block)?;
    let command = command::shown_command(term, block);
    let buttons = Buttons {
        id,
        command: command.is_some(),
        output: block.output_lines().is_some(),
        run: can_run_again(block, command.as_deref(), shell(pane, term, &shown.blocks)),
        fold: block.foldable().then_some(block.folded),
    };
    drop(marks);
    drop(screen);
    let top = padding + first as f32 * cell.height;
    let height = (last - first + 1) as f32 * cell.height;
    let tint = to_iced(app.palette.foreground).scale_alpha(HIGHLIGHT_ALPHA);
    let highlight = container(bar(app, pane.id, &buttons, cell.height))
        .width(Fill)
        .height(Length::Fixed(height))
        .padding(iced::Padding::ZERO.right(padding))
        .align_right(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(tint)),
            ..container::Style::default()
        });
    Some(column![Space::new().height(top), highlight].into())
}

/// The buttons, as tall as one row so the pointer on them stays on the block.
fn bar<'a>(app: &App, pane: u64, buttons: &Buttons, row_height: f32) -> Element<'a, Message> {
    let size = (row_height * 0.6).clamp(9.0, 13.0);
    let fold = buttons
        .fold
        .map(|folded| (if folded { "Unfold" } else { "Fold" }, true));
    let entries = [
        Some((
            "Copy Command",
            buttons.command,
            BlockMessage::CopyCommand(buttons.id),
        )),
        Some((
            "Copy Output",
            buttons.output,
            BlockMessage::CopyOutput(buttons.id),
        )),
        Some(("Run Again", buttons.run, BlockMessage::RunAgain(buttons.id))),
        fold.map(|(label, on)| (label, on, BlockMessage::ToggleFold(buttons.id))),
    ];
    let ink = to_iced(app.palette.foreground);
    let muted = ink.scale_alpha(0.4);
    let hover = to_iced(mix(app.palette.background, app.palette.foreground, 0.2));
    let fill = to_iced(mix(app.palette.background, app.palette.foreground, 0.1));
    let row = Row::with_children(entries.into_iter().flatten().map(|(label, on, message)| {
        button(text(label).size(size))
            .padding([0, 6])
            .on_press_maybe(on.then_some(Message::Block(pane, message)))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered | button::Status::Pressed => hover,
                    _ => fill,
                })),
                text_color: if matches!(status, button::Status::Disabled) {
                    muted
                } else {
                    ink
                },
                border: Border::default().rounded(4),
                ..button::Style::default()
            })
            .into()
    }))
    .spacing(4)
    .height(Length::Fixed(row_height))
    .align_y(iced::Center);
    row.into()
}
