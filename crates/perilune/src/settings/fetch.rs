//! The Fetch page: paste art and see any characters it cannot use, colour its rows and
//! labels, choose the rows of the summary, and preview it with this machine's details.

use iced::widget::text::Span as RichSpan;
use iced::widget::{
    Column, Row, Space, button, column, container, rich_text, row, text, text_editor,
};
use iced::{Background, Border, Color, Element, Fill, Font, Length, Task, font};
use perilune_config::{AnsiColor, ColorRef, FetchConfig, FetchField};
use perilune_fetch::{Art, SystemInfo, art};

use super::{Controls, Field, SettingsMessage, SettingsState, Value};
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

/// Catppuccin Mocha's accents, from rosewater round to lavender.
const MOCHA: &[&str] = &[
    "#f5e0dc", "#f2cdcd", "#f5c2e7", "#cba6f7", "#f38ba8", "#eba0ac", "#fab387", "#f9e2af",
    "#a6e3a1", "#94e2d5", "#89dceb", "#74c7ec", "#89b4fa", "#b4befe",
];
const RAINBOW: &[&str] = &["red", "yellow", "green", "cyan", "blue", "magenta"];
const FIELDS: &[(FetchField, &str)] = &[
    (FetchField::Title, "user@host"),
    (FetchField::Separator, "Separator"),
    (FetchField::Os, "OS"),
    (FetchField::Host, "Host"),
    (FetchField::Kernel, "Kernel"),
    (FetchField::Uptime, "Uptime"),
    (FetchField::Packages, "Packages"),
    (FetchField::Terminal, "Terminal"),
    (FetchField::Cpu, "CPU"),
    (FetchField::Gpu, "GPU"),
    (FetchField::Memory, "Memory"),
    (FetchField::Battery, "Battery"),
    (FetchField::Blank, "Blank row"),
    (FetchField::Colors, "Colour dots"),
];
const SWATCH: f32 = 14.0;

/// What the page keeps between frames: the art being edited and this machine's details.
pub struct FetchPage {
    art: text_editor::Content,
    issues: Vec<String>,
    info: Option<SystemInfo>,
    reading: bool,
    row: Option<usize>,
}

impl FetchPage {
    pub fn new(config: &FetchConfig) -> Self {
        let mut page = Self {
            art: text_editor::Content::with_text(&config.art),
            issues: Vec::new(),
            info: None,
            reading: false,
            row: None,
        };
        page.check();
        page
    }

    /// Whether to start reading this machine's details: not while a read is under way.
    pub fn start_reading(&mut self) -> bool {
        let start = self.info.is_none() && !self.reading;
        self.reading |= start;
        start
    }

    fn check(&mut self) {
        self.issues = match art::check(&self.art.text()) {
            Ok(_) => Vec::new(),
            Err(issues) => issues.iter().map(ToString::to_string).collect(),
        };
    }

    /// The art as typed, or the moon while the box is empty.
    fn lines(&self, config: &FetchConfig) -> Vec<String> {
        let typed = self.art.text();
        let source = if self.issues.is_empty() && !typed.trim().is_empty() {
            typed
        } else {
            config.art.clone()
        };
        art::check(&source)
            .ok()
            .filter(|art| !art.lines.is_empty())
            .unwrap_or_else(Art::moon)
            .lines
    }
}

#[derive(Debug, Clone)]
pub enum FetchMessage {
    Edited(text_editor::Action),
    Save,
    Clear,
    Row(Option<usize>),
    Info(Box<SystemInfo>),
}

impl App {
    pub fn on_fetch_page(&mut self, message: FetchMessage) -> Task<Message> {
        let Some(settings) = self.settings.as_mut() else {
            return Task::none();
        };
        let page = &mut settings.state.fetch;
        match message {
            FetchMessage::Edited(action) => {
                page.art.perform(action);
                page.check();
                Task::none()
            }
            FetchMessage::Row(row) => {
                page.row = row;
                Task::none()
            }
            FetchMessage::Info(info) => {
                page.info = Some(*info);
                page.reading = false;
                Task::none()
            }
            FetchMessage::Save if page.issues.is_empty() => {
                let art = page.art.text().trim_end().to_owned();
                self.on_settings(SettingsMessage::Set(Field::FetchArt, Value::Text(art)))
            }
            FetchMessage::Save => Task::none(),
            FetchMessage::Clear => {
                page.art = text_editor::Content::new();
                page.check();
                self.on_settings(SettingsMessage::Set(Field::FetchArt, Value::Remove))
            }
        }
    }
}

/// Gathers this machine's details on a thread, since a cold cache waits on system tools.
pub fn gather(cache_dir: std::path::PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                if sender.send(perilune_fetch::gather(&cache_dir)).is_err() {
                    eprintln!("perilune: settings closed before the system details were read");
                }
            });
            receiver.await.ok()
        },
        std::convert::identity,
    )
    .then(|info| {
        info.map_or_else(Task::none, |info| {
            Task::done(fetch(FetchMessage::Info(Box::new(info))))
        })
    })
}

fn fetch(message: FetchMessage) -> Message {
    Message::Settings(SettingsMessage::Fetch(message))
}

fn set(field: Field, value: Value) -> Message {
    Message::Settings(SettingsMessage::Set(field, value))
}

pub fn page<'a>(
    app: &'a App,
    state: &'a SettingsState,
    controls: &Controls<'a>,
) -> Vec<Element<'a, Message>> {
    let config = &state.draft.fetch;
    let page = &state.fetch;
    let lines = page.lines(config);
    vec![
        preview(app, state),
        controls.section(
            "When",
            vec![
                controls.switch(
                    "Show at the start of each new session",
                    Field::FetchOnNewSession,
                ),
                controls.note("Run peri fetch any time to print it."),
            ],
        ),
        controls.section("Art", art_editor(app, page)),
        controls.section("Row colours", row_colours(app, config, page, &lines)),
        controls.section("Labels", vec![label_colour(app, config)]),
        controls.section("Rows", field_rows(config)),
        controls.section(
            "Spacing",
            vec![controls.number(
                "Gap after the art",
                Field::FetchGap,
                0.0..=f64::from(FetchConfig::MAX_GAP),
                1.0,
            )],
        ),
    ]
}

fn preview<'a>(app: &App, state: &SettingsState) -> Element<'a, Message> {
    let palette = &app.palette;
    let muted = to_iced(mix(palette.foreground, palette.background, 0.4));
    let Some(info) = &state.fetch.info else {
        return text("Reading this machine's details…")
            .size(12)
            .color(muted)
            .into();
    };
    let mut config = state.draft.fetch.clone();
    let typed = state.fetch.art.text();
    if state.fetch.issues.is_empty() {
        config.art = typed;
    }
    let mut shown = Column::new().spacing(0);
    for line in perilune_fetch::render(&config, info, &app.theme) {
        let spans: Vec<RichSpan<'a, (), Font>> = line
            .spans
            .into_iter()
            .map(|span| {
                let color = span.color.map_or(to_iced(palette.foreground), |rgb| {
                    Color::from_rgb8(rgb.0, rgb.1, rgb.2)
                });
                RichSpan::new(span.text).color(color).font(Font {
                    weight: if span.bold {
                        font::Weight::Bold
                    } else {
                        font::Weight::Normal
                    },
                    ..Font::MONOSPACE
                })
            })
            .collect();
        shown = shown.push(rich_text(spans).size(12));
    }
    let background = to_iced(palette.background);
    let border = to_iced(mix(palette.background, palette.foreground, 0.15));
    column![
        text("Preview").size(13).color(muted),
        container(shown)
            .padding([14, 16])
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(background)),
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            }),
    ]
    .spacing(6)
    .into()
}

fn art_editor<'a>(app: &App, page: &'a FetchPage) -> Vec<Element<'a, Message>> {
    let palette = &app.palette;
    let danger = to_iced(palette.indexed[1]);
    let muted = to_iced(mix(palette.foreground, palette.background, 0.4));
    let editor = text_editor(&page.art)
        .placeholder("Paste your art here. Empty uses the built-in moon.")
        .on_action(|action| fetch(FetchMessage::Edited(action)))
        .font(Font::MONOSPACE)
        .size(12)
        .height(Length::Fixed(220.0));
    let mut rows: Vec<Element<'a, Message>> = vec![editor.into()];
    if page.issues.is_empty() {
        rows.push(
            text(format!(
                "Up to {} lines of {} columns. Control, invisible and direction-changing characters are refused.",
                art::MAX_LINES,
                art::MAX_COLUMNS
            ))
            .size(11)
            .color(muted)
            .into(),
        );
    } else {
        for issue in page.issues.iter().take(6) {
            rows.push(text(issue.clone()).size(12).color(danger).into());
        }
        if page.issues.len() > 6 {
            rows.push(
                text(format!("and {} more", page.issues.len() - 6))
                    .size(12)
                    .color(danger)
                    .into(),
            );
        }
    }
    let save = button(text("Save art").size(13))
        .padding([5, 12])
        .on_press_maybe(page.issues.is_empty().then(|| fetch(FetchMessage::Save)));
    let clear = button(text("Use the moon").size(13))
        .padding([5, 12])
        .style(button::secondary)
        .on_press(fetch(FetchMessage::Clear));
    rows.push(row![save, clear].spacing(8).into());
    rows
}

/// The art's colour for each row: an explicit entry, the last one, or the accent.
fn colour_of(config: &FetchConfig, index: usize) -> Option<String> {
    config
        .art_colors
        .get(index)
        .or_else(|| config.art_colors.last())
        .cloned()
}

fn to_colour(app: &App, name: Option<&str>) -> Color {
    let fallback = app.theme.roles.accent.color;
    let color = name
        .and_then(|name| name.parse::<ColorRef>().ok())
        .or(fallback);
    match color {
        Some(ColorRef::Ansi(AnsiColor(index))) => to_iced(app.palette.indexed[usize::from(index)]),
        Some(ColorRef::Rgb(rgb)) => Color::from_rgb8(rgb.0, rgb.1, rgb.2),
        None => to_iced(app.palette.foreground),
    }
}

/// Every row's colour after giving row `index` (or every row) the colour `name`.
fn recoloured(config: &FetchConfig, rows: usize, index: Option<usize>, name: &str) -> Value {
    let Some(index) = index else {
        return Value::List(vec![name.to_owned()]);
    };
    let mut colours: Vec<String> = (0..rows.max(index + 1))
        .map(|row| colour_of(config, row).unwrap_or_else(|| name.to_owned()))
        .collect();
    colours[index] = name.to_owned();
    Value::List(colours)
}

fn spread(palette: &[&str], rows: usize) -> Value {
    let rows = rows.max(1);
    Value::List(
        (0..rows)
            .map(|row| palette[row * palette.len() / rows].to_owned())
            .collect(),
    )
}

fn row_colours<'a>(
    app: &App,
    config: &FetchConfig,
    page: &FetchPage,
    lines: &[String],
) -> Vec<Element<'a, Message>> {
    let palette = &app.palette;
    let accent = to_iced(palette.indexed[4]);
    let mut art_rows = Column::new().spacing(1);
    for (index, line) in lines.iter().enumerate() {
        let selected = page.row == Some(index);
        let colour = to_colour(app, colour_of(config, index).as_deref());
        art_rows = art_rows.push(
            button(
                text(line.clone())
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(colour),
            )
            .padding([0, 6])
            .width(Fill)
            .on_press(fetch(FetchMessage::Row((!selected).then_some(index))))
            .style(move |_, status| button::Style {
                background: (selected || matches!(status, button::Status::Hovered)).then_some(
                    Background::Color(accent.scale_alpha(if selected { 0.22 } else { 0.1 })),
                ),
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }),
        );
    }
    let target = match page.row {
        Some(row) => format!("Colour for row {}", row + 1),
        None => "Colour for every row (click a row to colour just that one)".to_owned(),
    };
    let rows = lines.len();
    let row = page.row;
    let pick = move |name: String| set(Field::FetchArtColors, recoloured(config, rows, row, &name));
    let presets = row![
        button(text("Catppuccin gradient").size(12))
            .padding([4, 10])
            .style(button::secondary)
            .on_press(set(Field::FetchArtColors, spread(MOCHA, rows))),
        button(text("Theme rainbow").size(12))
            .padding([4, 10])
            .style(button::secondary)
            .on_press(set(Field::FetchArtColors, spread(RAINBOW, rows))),
        button(text("Accent only").size(12))
            .padding([4, 10])
            .style(button::secondary)
            .on_press(set(Field::FetchArtColors, Value::Remove)),
    ]
    .spacing(6);
    vec![
        art_rows.into(),
        text(target).size(12).into(),
        swatches(app, &pick),
        presets.into(),
    ]
}

/// The theme's sixteen colours by name, then the Mocha accents by value.
fn choices(app: &App) -> Vec<(String, Color)> {
    let theme = (0..16u8).map(|index| {
        let color = ColorRef::Ansi(AnsiColor(index));
        (
            color.to_string(),
            to_iced(app.palette.indexed[usize::from(index)]),
        )
    });
    let mocha = MOCHA
        .iter()
        .map(|hex| ((*hex).to_owned(), to_colour(app, Some(hex))));
    theme.chain(mocha).collect()
}

fn swatches<'a>(app: &App, pick: &dyn Fn(String) -> Message) -> Element<'a, Message> {
    let border = to_iced(mix(app.palette.background, app.palette.foreground, 0.25));
    let mut first = Row::new().spacing(3);
    let mut second = Row::new().spacing(3);
    for (index, (name, fill)) in choices(app).into_iter().enumerate() {
        let swatch = button(Space::new().width(SWATCH).height(SWATCH))
            .padding(0)
            .on_press(pick(name))
            .style(move |_, _| button::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..button::Style::default()
            });
        if index < 16 {
            first = first.push(swatch);
        } else {
            second = second.push(swatch);
        }
    }
    column![first, second].spacing(4).into()
}

fn label_colour<'a>(app: &App, config: &FetchConfig) -> Element<'a, Message> {
    let current = to_colour(
        app,
        (!config.key_color.is_empty()).then_some(config.key_color.as_str()),
    );
    let sample = text("OS  CPU  Memory")
        .size(12)
        .font(Font {
            weight: font::Weight::Bold,
            ..Font::MONOSPACE
        })
        .color(current);
    let pick = |name: String| set(Field::FetchKeyColor, Value::Text(name));
    column![
        row![
            text("Title and labels").size(13).width(Fill),
            sample,
            button(text("Accent").size(11))
                .padding([2, 7])
                .style(button::secondary)
                .on_press(set(Field::FetchKeyColor, Value::Remove)),
        ]
        .spacing(10)
        .align_y(iced::Center),
        swatches(app, &pick),
        text("Any #rrggbb or colour name also works as fetch.key_color in config.toml.").size(11),
    ]
    .spacing(6)
    .into()
}

fn field_name(field: FetchField) -> String {
    serde_json::to_value(field)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn fields_value(fields: &[FetchField]) -> Value {
    Value::List(fields.iter().map(|field| field_name(*field)).collect())
}

fn field_rows<'a>(config: &FetchConfig) -> Vec<Element<'a, Message>> {
    let shown = &config.fields;
    let mut ordered: Vec<(FetchField, &str, bool)> = shown
        .iter()
        .filter_map(|field| {
            FIELDS
                .iter()
                .find(|(known, _)| known == field)
                .map(|(field, label)| (*field, *label, true))
        })
        .collect();
    ordered.extend(
        FIELDS
            .iter()
            .filter(|(field, _)| !shown.contains(field))
            .map(|(field, label)| (*field, *label, false)),
    );
    ordered
        .into_iter()
        .map(|(field, label, on)| {
            let toggled = {
                let mut fields = shown.clone();
                if on {
                    fields.retain(|item| *item != field);
                } else {
                    fields.push(field);
                }
                set(Field::FetchFields, fields_value(&fields))
            };
            let moved = |earlier: bool| {
                let index = shown.iter().position(|item| *item == field)?;
                let other = if earlier {
                    index.checked_sub(1)?
                } else {
                    (index + 1 < shown.len()).then_some(index + 1)?
                };
                let mut fields = shown.clone();
                fields.swap(index, other);
                Some(set(Field::FetchFields, fields_value(&fields)))
            };
            super::controls::labelled(
                label,
                row![
                    iced::widget::toggler(on).on_toggle(move |_| toggled.clone()),
                    button(text("↑").size(12))
                        .padding([4, 8])
                        .style(button::text)
                        .on_press_maybe(moved(true)),
                    button(text("↓").size(12))
                        .padding([4, 8])
                        .style(button::text)
                        .on_press_maybe(moved(false)),
                ]
                .spacing(4)
                .align_y(iced::Center)
                .into(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colouring_one_row_keeps_the_others_as_they_looked() {
        let config = FetchConfig {
            art_colors: vec!["red".into(), "blue".into()],
            ..FetchConfig::default()
        };
        assert_eq!(
            recoloured(&config, 4, Some(3), "green"),
            Value::List(vec![
                "red".into(),
                "blue".into(),
                "blue".into(),
                "green".into()
            ])
        );
        assert_eq!(
            recoloured(&config, 4, None, "green"),
            Value::List(vec!["green".into()])
        );
    }

    #[test]
    fn presets_spread_a_palette_across_the_rows() {
        let Value::List(colours) = spread(MOCHA, 7) else {
            panic!("a list");
        };
        assert_eq!(colours.len(), 7);
        assert_eq!(colours[0], MOCHA[0]);
        assert_eq!(colours[6], MOCHA[12]);
    }
}
