//! Confirmation dialogs and the floating notice, styled from the theme.

use iced::widget::{Space, button, column, container, opaque, row, text};
use iced::{Background, Border, Color, Element, Fill, Length, Shadow, Vector, window};
use perilune_config::AppAction;

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use crate::overlay::OverlayMessage;

const DIALOG_WIDTH: f32 = 460.0;
const NOTICE_WIDTH: f32 = 440.0;

/// A message for the user, optionally with one thing they can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub action: Option<(&'static str, AppAction)>,
}

impl From<String> for Notice {
    fn from(text: String) -> Self {
        Self { text, action: None }
    }
}

impl From<&str> for Notice {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Danger,
}

/// What a confirmation dialog says. Everything in it is centred.
pub struct Dialog {
    pub title: String,
    pub detail: String,
    pub preview: Option<String>,
    pub confirm: &'static str,
    pub tone: Tone,
    pub cancel: &'static str,
    pub hint: &'static str,
}

struct Colors {
    surface: Color,
    inset: Color,
    border: Color,
    text: Color,
    muted: Color,
    accent: Color,
    danger: Color,
    on_accent: Color,
}

impl Colors {
    fn of(app: &App) -> Self {
        let palette = &app.palette;
        Self {
            surface: to_iced(mix(palette.background, palette.foreground, 0.06)),
            inset: to_iced(mix(palette.background, palette.foreground, 0.12)),
            border: to_iced(mix(palette.background, palette.foreground, 0.2)),
            text: to_iced(palette.foreground),
            muted: to_iced(mix(palette.foreground, palette.background, 0.4)),
            accent: to_iced(palette.indexed[4]),
            danger: to_iced(palette.indexed[1]),
            on_accent: to_iced(palette.background),
        }
    }
}

fn raised(surface: Color, border: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface)),
        border: Border {
            color: border,
            width: 1.0,
            radius: radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 30.0,
        },
        ..container::Style::default()
    }
}

pub fn confirm<'a>(app: &App, window: window::Id, dialog: Dialog) -> Element<'a, Message> {
    let colors = Colors::of(app);
    let Colors {
        surface,
        inset,
        border,
        text: text_color,
        muted,
        on_accent,
        ..
    } = colors;
    let filled = match dialog.tone {
        Tone::Accent => colors.accent,
        Tone::Danger => colors.danger,
    };
    let centred = |content: String, size: f32, color: Color| {
        text(content).size(size).width(Fill).center().color(color)
    };
    let mut body = column![
        centred(dialog.title, 17.0, text_color),
        centred(dialog.detail, 13.0, muted),
    ]
    .spacing(6)
    .width(Fill)
    .align_x(iced::Center);
    if let Some(preview) = dialog.preview {
        let block = container(
            text(preview)
                .size(12)
                .font(iced::Font::MONOSPACE)
                .width(Fill)
                .center()
                .color(text_color),
        )
        .padding([10, 12])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(inset)),
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
        body = body.push(Space::new().height(6)).push(block);
    }
    let cancel = button(text(dialog.cancel).size(13).center())
        .width(Length::Fixed(120.0))
        .padding([7, 12])
        .on_press(Message::Overlay(window, OverlayMessage::Cancel))
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered)
                .then_some(Background::Color(inset)),
            text_color,
            border: Border {
                color: border,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..button::Style::default()
        });
    let confirm = button(text(dialog.confirm).size(13).center())
        .width(Length::Fixed(120.0))
        .padding([7, 12])
        .on_press(Message::Overlay(window, OverlayMessage::Confirm))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered => filled.scale_alpha(0.85),
                _ => filled,
            })),
            text_color: on_accent,
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });
    let card = column![
        body,
        Space::new().height(10),
        row![cancel, confirm].spacing(10),
        centred(dialog.hint.to_owned(), 11.0, muted),
    ]
    .spacing(8)
    .width(Fill)
    .align_x(iced::Center);
    opaque(
        container(card)
            .width(Length::Fixed(DIALOG_WIDTH))
            .padding([22, 24])
            .style(move |_| raised(surface, border, 14.0)),
    )
}

/// Dims the window behind a dialog; a click outside it cancels.
pub fn scrim<'a>(window: window::Id, content: Element<'a, Message>) -> Element<'a, Message> {
    opaque(
        iced::widget::mouse_area(container(content).center(Fill).padding(24).style(|_| {
            container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.28))),
                ..container::Style::default()
            }
        }))
        .on_press(Message::Overlay(window, OverlayMessage::Cancel)),
    )
}

/// The notice floats over the bottom of the window, so showing it never resizes panes.
pub fn toast<'a>(
    app: &App,
    window: window::Id,
    notice: &'a Notice,
    bottom_inset: f32,
) -> Element<'a, Message> {
    let Colors {
        surface,
        border,
        text: text_color,
        muted,
        accent,
        inset,
        ..
    } = Colors::of(app);
    let mut content = row![
        text("●").size(10).color(accent),
        text(&notice.text).size(13).color(text_color).width(Fill),
    ]
    .spacing(10)
    .align_y(iced::Center);
    if let Some((label, action)) = notice.action {
        content = content.push(
            button(text(label).size(12))
                .padding([5, 10])
                .on_press(Message::Action(window, action))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            accent.scale_alpha(0.25)
                        } else {
                            accent.scale_alpha(0.15)
                        },
                    )),
                    text_color: accent,
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
        );
    }
    content = content.push(
        button(text("×").size(15))
            .padding([2, 8])
            .on_press(Message::DismissNotice)
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered)
                    .then_some(Background::Color(inset)),
                text_color: muted,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }),
    );
    let card = opaque(
        container(content)
            .width(Length::Fixed(NOTICE_WIDTH))
            .padding([10, 12])
            .style(move |_| raised(surface, border, 10.0)),
    );
    container(card)
        .width(Fill)
        .height(Fill)
        .padding(iced::Padding {
            bottom: 16.0 + bottom_inset,
            ..iced::Padding::new(16.0)
        })
        .align_right(Fill)
        .align_bottom(Fill)
        .into()
}
