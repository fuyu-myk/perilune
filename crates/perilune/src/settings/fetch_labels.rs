//! Colours for the fetch title and its labels, each part on its own or all at once.

use iced::widget::{Row, button, row, text};
use iced::{Background, Border, Color, Element, Font, font};
use perilune_config::FetchConfig;

use super::fetch::{FetchMessage, FetchPage, fetch, set, swatches, to_colour};
use super::{Field, Value};
use crate::app::{App, Message};
use crate::colors::to_iced;

/// The labels in the order the summary shows them, with their names in config.toml.
const LABELS: &[(&str, &str)] = &[
    ("os", "OS"),
    ("host", "Host"),
    ("kernel", "Kernel"),
    ("uptime", "Uptime"),
    ("packages", "Packages"),
    ("terminal", "Terminal"),
    ("cpu", "CPU"),
    ("gpu", "GPU"),
    ("memory", "Memory"),
    ("battery", "Battery"),
];

/// Parts drawn plain unless given a colour of their own.
const PLAIN: &[&str] = &["at", "separator"];

pub fn rows<'a>(app: &App, config: &FetchConfig, page: &FetchPage) -> Vec<Element<'a, Message>> {
    let (user, host) = page
        .info
        .as_ref()
        .and_then(|info| info.title.as_ref())
        .map_or(("user".to_owned(), "host".to_owned()), |title| {
            (title.user.clone(), title.host.clone())
        });
    let chip = |part: &'static str, label: String| chip(app, config, page.label, part, label);
    let title = row![
        chip("user", user),
        chip("at", "@".to_owned()),
        chip("hostname", host),
        chip("separator", "---".to_owned()),
    ]
    .spacing(2);
    let labels = Row::with_children(
        LABELS
            .iter()
            .map(|(part, label)| chip(part, (*label).to_owned())),
    )
    .spacing(2)
    .wrap();
    let (target, field, reset) = match page.label {
        Some(part) => (
            format!("Colour for {}", describe(part)),
            Field::FetchColor(part),
            "Default",
        ),
        None => (
            "Colour for every label without its own (click one to colour just that)".to_owned(),
            Field::FetchKeyColor,
            "Accent",
        ),
    };
    let pick = move |name: String| set(field, Value::Text(name));
    vec![
        title.into(),
        labels.into(),
        row![
            text(target).size(12).width(iced::Fill),
            button(text(reset).size(11))
                .padding([2, 7])
                .style(button::secondary)
                .on_press(set(field, Value::Remove)),
        ]
        .spacing(10)
        .align_y(iced::Center)
        .into(),
        swatches(app, &pick),
        text("Any #rrggbb or colour name also works under [fetch.colors] in config.toml.")
            .size(11)
            .into(),
    ]
}

fn chip<'a>(
    app: &App,
    config: &FetchConfig,
    selected: Option<&'static str>,
    part: &'static str,
    label: String,
) -> Element<'a, Message> {
    let colour = shown_colour(app, config, part);
    let selected = selected == Some(part);
    let accent = to_iced(app.palette.indexed[4]);
    button(text(label).size(12).color(colour).font(Font {
        weight: font::Weight::Bold,
        ..Font::MONOSPACE
    }))
    .padding([2, 6])
    .on_press(fetch(FetchMessage::Label((!selected).then_some(part))))
    .style(move |_, status| button::Style {
        background: (selected || matches!(status, button::Status::Hovered)).then_some(
            Background::Color(accent.scale_alpha(if selected { 0.22 } else { 0.1 })),
        ),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

/// A part's colour as the summary draws it: its own, else plain or the label colour.
fn shown_colour(app: &App, config: &FetchConfig, part: &str) -> Color {
    match config.colors.get(part) {
        Some(own) => to_colour(app, Some(own)),
        None if PLAIN.contains(&part) => to_iced(app.palette.foreground),
        None => to_colour(
            app,
            (!config.key_color.is_empty()).then_some(config.key_color.as_str()),
        ),
    }
}

fn describe(part: &str) -> String {
    match part {
        "user" => "the user name".to_owned(),
        "at" => "the @".to_owned(),
        "hostname" => "the host name".to_owned(),
        "separator" => "the dashes".to_owned(),
        label => LABELS.iter().find(|(name, _)| *name == label).map_or_else(
            || label.to_owned(),
            |(_, shown)| format!("the {shown} label"),
        ),
    }
}
