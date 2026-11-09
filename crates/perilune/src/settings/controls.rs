//! The rows settings pages are built from, each bound to one config field.

use iced::widget::{Column, column, container, pick_list, row, slider, text, text_input, toggler};
use iced::{Background, Border, Element, Fill, Length};

use super::{Field, SettingsMessage, SettingsState, Value, current};
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

pub struct Controls<'a> {
    state: &'a SettingsState,
    surface: iced::Color,
    divider: iced::Color,
    muted: iced::Color,
}

fn send(message: SettingsMessage) -> Message {
    Message::Settings(message)
}

impl<'a> Controls<'a> {
    pub fn new(app: &App, state: &'a SettingsState) -> Self {
        let palette = &app.palette;
        Self {
            state,
            surface: to_iced(mix(palette.background, palette.foreground, 0.04)),
            divider: to_iced(mix(palette.background, palette.foreground, 0.1)),
            muted: to_iced(mix(palette.foreground, palette.background, 0.4)),
        }
    }

    /// An edit in progress on this field, if there is one.
    pub fn pending(&self, field: Field) -> Option<Value> {
        self.state
            .pending
            .as_ref()
            .filter(|(pending, _)| *pending == field)
            .map(|(_, value)| value.clone())
    }

    /// The value shown for a field: an edit in progress, else what the config holds.
    pub fn value(&self, field: Field) -> Value {
        match &self.state.pending {
            Some((pending, value)) if *pending == field => value.clone(),
            _ => current(&self.state.draft, field),
        }
    }

    pub fn text_of(&self, field: Field) -> String {
        match self.value(field) {
            Value::Text(text) => text,
            _ => String::new(),
        }
    }

    /// A titled group of rows, drawn as one card.
    pub fn section(&self, title: &'a str, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        let (surface, divider) = (self.surface, self.divider);
        let mut card = Column::new().spacing(0);
        let count = rows.len();
        for (index, row) in rows.into_iter().enumerate() {
            card = card.push(container(row).padding([9, 14]));
            if index + 1 < count {
                card = card.push(
                    container(iced::widget::Space::new().height(1))
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(divider)),
                            ..container::Style::default()
                        }),
                );
            }
        }
        column![
            text(title).size(13).color(self.muted),
            container(card)
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(surface)),
                    border: Border {
                        color: divider,
                        width: 1.0,
                        radius: 10.0.into(),
                    },
                    ..container::Style::default()
                }),
        ]
        .spacing(6)
        .into()
    }

    pub fn note(&self, words: impl Into<String>) -> Element<'a, Message> {
        text(words.into()).size(11).color(self.muted).into()
    }

    pub fn choice(
        &self,
        label: &'a str,
        field: Field,
        options: &'a [&'a str],
    ) -> Element<'a, Message> {
        let shown = self.text_of(field);
        let selected = options.iter().find(|option| **option == shown).copied();
        labelled(
            label,
            pick_list(options, selected, move |picked: &str| {
                send(SettingsMessage::Set(field, Value::Text(picked.to_owned())))
            })
            .text_size(13)
            .into(),
        )
    }

    /// A choice among owned names, such as the themes found on disk.
    pub fn choice_of(
        &self,
        label: &'a str,
        field: Field,
        options: &'a [String],
    ) -> Element<'a, Message> {
        let shown = self.text_of(field);
        let selected = options.iter().find(|option| **option == shown).cloned();
        labelled(
            label,
            pick_list(options, selected, move |picked: String| {
                send(SettingsMessage::Set(field, Value::Text(picked)))
            })
            .text_size(13)
            .into(),
        )
    }

    pub fn themes(&self) -> &'a [String] {
        self.state.themes()
    }

    pub fn switch(&self, label: &'a str, field: Field) -> Element<'a, Message> {
        let on = matches!(self.value(field), Value::Bool(true));
        labelled(
            label,
            toggler(on)
                .on_toggle(move |flag| send(SettingsMessage::Set(field, Value::Bool(flag))))
                .into(),
        )
    }

    pub fn number(
        &self,
        label: &'a str,
        field: Field,
        range: std::ops::RangeInclusive<f64>,
        step: f64,
    ) -> Element<'a, Message> {
        let current = match self.value(field) {
            Value::Number(number) => number,
            _ => *range.start(),
        };
        let shown = format!("{current:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned();
        labelled(
            label,
            row![
                slider(range, current, move |value| send(SettingsMessage::Preview(
                    field,
                    Value::Number(value)
                )))
                .step(step)
                .on_release(send(SettingsMessage::Commit(field)))
                .width(180),
                text(shown).size(12).width(44),
            ]
            .spacing(8)
            .align_y(iced::Center)
            .into(),
        )
    }

    /// A text field that previews as you type and saves on Return.
    pub fn entry(
        &self,
        label: &'a str,
        field: Field,
        placeholder: &'a str,
        width: f32,
    ) -> Element<'a, Message> {
        labelled(
            label,
            text_input(placeholder, &self.text_of(field))
                .on_input(move |text| send(SettingsMessage::Preview(field, Value::Text(text))))
                .on_submit(send(SettingsMessage::Commit(field)))
                .size(13)
                .width(Length::Fixed(width))
                .into(),
        )
    }
}

pub fn labelled<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).size(13).width(Fill), control]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}
