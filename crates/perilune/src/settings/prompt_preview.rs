//! The live prompt preview in the settings window, drawn by the shell's own renderer.

use iced::widget::text::Span;
use iced::widget::{Column, Row, Space, button, column, container, rich_text, row, text};
use iced::{Background, Border, Color, Element, Fill, Font, font};
use perilune_config::{AnsiColor, ColorRef, Style};
use perilune_prompt::{GitInfo, Head, NoPlugins, StyledText, lay_out};

use super::prompt::send;
use super::{SettingsMessage, SettingsState};
use crate::app::{App, Message};
use crate::colors::{RenderPalette, mix, to_iced};

/// The prompt as it would look in a git repository, three seconds after a command.
pub(super) fn preview<'a>(app: &App, state: &SettingsState) -> Element<'a, Message> {
    let mut config = state.draft.prompt.clone();
    if let Some(typed) = state.format.preview() {
        config.format = typed;
    }
    let config = &config;
    let roles = config.colors.apply(&app.theme.roles);
    let mut input = state.prompt_input.clone();
    input.status = i32::from(state.show_failure);
    input.pipestatus = vec![input.status];
    let git = GitInfo {
        head: Head::Branch("main".into()),
        staged: 2,
        modified: 1,
        untracked: 3,
        conflicted: 0,
        ahead: 1,
        behind: 0,
        complete: true,
    };
    let laid = lay_out(&input, config, &roles, Some(&git), &NoPlugins);
    let palette = &app.palette;
    let mut lines = Column::new();
    let count = laid.lines.len();
    for (index, line) in laid.lines.iter().enumerate() {
        let mut shown = Row::new().push(styled(line, palette));
        if index + 1 == count && !laid.right.is_empty() {
            shown = shown
                .push(Space::new().width(Fill))
                .push(styled(&laid.right, palette));
        }
        lines = lines.push(shown);
    }
    let background = to_iced(palette.background);
    let border = to_iced(mix(palette.background, palette.foreground, 0.15));
    let failed = state.show_failure;
    let toggle = button(
        text(if failed {
            "Show success"
        } else {
            "Show after an error"
        })
        .size(11),
    )
    .padding([3, 8])
    .on_press(send(SettingsMessage::ShowFailure(!failed)))
    .style(button::secondary);
    column![
        row![
            text("Preview").size(13).color(to_iced(mix(
                palette.foreground,
                palette.background,
                0.4
            ))),
            Space::new().width(Fill),
            toggle
        ]
        .align_y(iced::Center),
        container(lines)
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

fn styled<'a>(line: &[StyledText], palette: &RenderPalette) -> Element<'a, Message> {
    let icons = perilune_render::icon_widget_font().unwrap_or(Font::MONOSPACE);
    let spans: Vec<Span<'a, (), Font>> = line
        .iter()
        .flat_map(|piece| {
            let weight = if piece.style.bold {
                font::Weight::Bold
            } else {
                font::Weight::Normal
            };
            let color = style_color(&piece.style, palette);
            let background = piece
                .style
                .background
                .map(|color| to_iced(ansi(palette, color)));
            icon_runs(&piece.text).into_iter().map(move |(text, icon)| {
                let family = if icon { icons } else { Font::MONOSPACE };
                Span::new(text.to_owned())
                    .color(color)
                    .background_maybe(background)
                    .font(Font { weight, ..family })
            })
        })
        .collect();
    // Lines touch, as in the terminal, so frames drawn with box characters join up.
    rich_text(spans).size(13).line_height(1.2).into()
}

pub(super) fn ansi(palette: &RenderPalette, color: ColorRef) -> [u8; 3] {
    match color {
        ColorRef::Ansi(AnsiColor(index)) => palette.indexed[usize::from(index)],
        ColorRef::Rgb(rgb) => [rgb.0, rgb.1, rgb.2],
    }
}

pub(super) fn style_color(style: &Style, palette: &RenderPalette) -> Color {
    let base = style
        .color
        .map_or(palette.foreground, |color| ansi(palette, color));
    to_iced(if style.dim {
        mix(base, palette.background, 0.4)
    } else {
        base
    })
}

/// `text` split into runs of icons, private-use characters drawn from the icon font, and
/// the rest.
fn icon_runs(text: &str) -> Vec<(&str, bool)> {
    let mut runs: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut current = None;
    for (index, ch) in text.char_indices() {
        let icon = perilune_render::private_use(ch);
        if current.is_some_and(|was| was != icon) {
            runs.push((&text[start..index], !icon));
            start = index;
        }
        current = Some(icon);
    }
    if let Some(icon) = current {
        runs.push((&text[start..], icon));
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_split_from_the_text_around_them() {
        assert_eq!(
            icon_runs("\u{f07c} ~/src\u{e0b0}"),
            [("\u{f07c}", true), (" ~/src", false), ("\u{e0b0}", true)]
        );
        assert_eq!(icon_runs("plain"), [("plain", false)]);
        assert!(icon_runs("").is_empty());
    }
}
