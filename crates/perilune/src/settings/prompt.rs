//! The prompt customizer: a live preview drawn by the same renderer as the shell, where
//! each segment goes, its symbols, and its colours.

use std::path::PathBuf;

use iced::widget::text::Span;
use iced::widget::{
    Column, Row, Space, button, column, container, rich_text, row, text, text_input,
};
use iced::{Background, Border, Color, Element, Fill, Font, Length, font};
use perilune_config::{AnsiColor, ColorRef, PromptBlocks, Roles, Style};
use perilune_prompt::{
    Format, FormatItem, GitInfo, Head, NoPlugins, PromptInput, SegmentKind, StyledText, Toolchain,
    lay_out,
};

use super::controls::labelled;
use super::{Controls, Field, SettingsMessage, SettingsState, Value};
use crate::app::{App, Message};
use crate::colors::{RenderPalette, mix, to_iced};

const SEGMENTS: &[(&str, &str)] = &[
    ("user", "User"),
    ("hostname", "Host name"),
    ("host", "User and host (follows the setting above)"),
    ("directory", "Directory"),
    ("git", "Git branch and changes"),
    ("trust", "Project trust"),
    ("status", "Exit status"),
    ("jobs", "Background jobs"),
    ("duration", "Command duration"),
    ("time", "Clock"),
    ("dotnet", ".NET version (trusted repositories)"),
    ("node", "Node version (trusted repositories)"),
    ("rust", "Rust version (trusted repositories)"),
    ("python", "Python version (trusted repositories)"),
    ("go", "Go version (trusted repositories)"),
];

const COLOR_ROLES: &[(&str, &str)] = &[
    ("path", "Directory"),
    ("git_branch", "Git branch"),
    ("git_staged", "Staged changes"),
    ("git_modified", "Modified files"),
    ("git_untracked", "Untracked files"),
    ("status_error", "Error mark"),
    ("status_success", "Success mark"),
    ("prompt_prefix", "Design before the prompt character"),
    ("prompt_success", "Prompt character after a success"),
    ("prompt_error", "Prompt character after a failure"),
    ("duration", "Duration"),
    ("time", "Clock"),
    ("host", "User and host"),
    ("trust_warning", "Untrusted warning"),
    ("dotnet", ".NET version"),
    ("node", "Node version"),
    ("rust", "Rust version"),
    ("python", "Python version"),
    ("go", "Go version"),
];

/// Colours for blocks; each `_block` role picks a background.
const BLOCK_ROLES: &[(&str, &str)] = &[
    ("block_text", "Text on blocks"),
    ("host_block", "User and host"),
    ("directory_block", "Directory"),
    ("git_block", "Git"),
    ("trust_block", "Untrusted warning"),
    ("status_block", "Exit status"),
    ("duration_block", "Duration"),
    ("time_block", "Clock"),
    ("jobs_block", "Jobs"),
    ("plugin_block", "Plugin segments"),
    ("dotnet_block", ".NET version"),
    ("node_block", "Node version"),
    ("rust_block", "Rust version"),
    ("python_block", "Python version"),
    ("go_block", "Go version"),
];

const PREVIEW_COLUMNS: u16 = 60;
const SWATCH: f32 = 14.0;

fn send(message: SettingsMessage) -> Message {
    Message::Settings(message)
}

pub fn page<'a>(
    app: &'a App,
    state: &'a SettingsState,
    controls: &Controls<'a>,
) -> Vec<Element<'a, Message>> {
    let order = Order::of(state);
    let mut segments: Vec<Element<'a, Message>> = Vec::new();
    for (name, label) in SEGMENTS {
        segments.push(segment_row(&order, name, label));
    }
    if state.format.unsaved() {
        segments.push(controls.note("Save the format above to rearrange segments here."));
    } else if !order.valid {
        segments.push(controls.note("Fix the format above to rearrange segments here."));
    }
    let colors = COLOR_ROLES
        .iter()
        .map(|(role, label)| color_row(app, state, controls, role, label))
        .collect();
    let mut sections = vec![
        preview(app, state),
        controls.section(
            "Layout",
            vec![
                controls.choice("Layout", Field::PromptLayout, &["two-line", "single-line"]),
                controls.choice(
                    "Blocks",
                    Field::PromptBlocks,
                    &["off", "powerline", "round", "slant"],
                ),
                controls.switch("Collapse old prompts", Field::PromptTransient),
                controls.switch("Git change counts (trusted repositories)", Field::GitCounts),
                controls.choice(
                    "Show user and host",
                    Field::HostVisibility,
                    &["ssh", "always", "never"],
                ),
            ],
        ),
        controls.section("Format", {
            let mut rows = super::prompt_format::rows(app, state);
            rows.push(controls.entry(
                "Right side",
                Field::PromptRightFormat,
                "$duration$time",
                220.0,
            ));
            rows
        }),
        controls.section("Segments", segments),
        controls.section(
            "Prompt character",
            vec![
                controls.entry("Design shown first", Field::PromptCharacterPrefix, "", 160.0),
                controls.switch("Exit status after the design", Field::CharacterStatus),
                controls.entry("Success mark", Field::StatusSuccessSymbol, "✓", 160.0),
                controls.entry("Error mark", Field::StatusSymbol, "✘", 160.0),
                controls.entry("After a success", Field::PromptCharacter, "❯", 160.0),
                controls.entry("After a failure", Field::PromptErrorCharacter, "❯", 160.0),
                controls.note(
                    "In order: the design, the exit status, then the character, as in ᓚ₍⑅^•⩊•^₎ ✓ ❯ or ᓚ₍⑅^•⩊•^₎ ✗ 1 ❯. A pipeline that fails part way shows every stage: [ ✓ | ✗ 1 ] => ✗ 1. The marks also apply to $status wherever it is placed.",
                ),
            ],
        ),
        controls.section(
            "Symbols",
            vec![
                controls.entry("Home directory", Field::HomeSymbol, "~", 90.0),
                controls.entry("Before the directory", Field::DirectorySymbol, "", 90.0),
                controls.entry("Git branch", Field::GitSymbol, "", 90.0),
                controls.number(
                    "Directory depth (0 shows all)",
                    Field::DirectoryTruncate,
                    0.0..=8.0,
                    1.0,
                ),
                controls.entry("Clock format", Field::TimeFormat, "%H:%M", 90.0),
                controls.number(
                    "Show duration after (seconds)",
                    Field::DurationMin,
                    0.0..=30.0,
                    1.0,
                ),
            ],
        ),
        controls.section("Colours", colors),
    ];
    if state.draft.prompt.blocks != PromptBlocks::Off {
        let mut block_colors = vec![controls.note(
            "A block without a colour of its own takes its segment's. The terminal draws the edges between blocks itself; icons in symbols, and the edges in the preview above, come from a Nerd Font when one is installed.",
        )];
        block_colors.extend(
            BLOCK_ROLES
                .iter()
                .map(|(role, label)| color_row(app, state, controls, role, label)),
        );
        sections.push(controls.section("Block colours", block_colors));
    }
    sections
}

/// Both formats as parsed items. Segments are rearranged in place, so text written
/// around them, such as a frame, stays where it is.
struct Order {
    left: Vec<FormatItem>,
    right: Vec<FormatItem>,
    /// Whether both formats parse and nothing unsaved is typed in the editor; otherwise
    /// the format is only edited as text.
    valid: bool,
}

impl Order {
    fn of(state: &SettingsState) -> Self {
        let prompt = &state.draft.prompt;
        let valid = !state.format.unsaved()
            && Format::parse(&prompt.format).is_ok()
            && Format::parse(&prompt.right_format).is_ok();
        Self {
            left: Format::parse_lenient(&prompt.format).items().to_vec(),
            right: Format::parse_lenient(&prompt.right_format).items().to_vec(),
            valid,
        }
    }

    fn side(&self, name: &str) -> Option<(bool, usize)> {
        let find = |list: &[FormatItem]| {
            list.iter()
                .position(|item| item_name(item).as_deref() == Some(name))
        };
        find(&self.left)
            .map(|index| (true, index))
            .or_else(|| find(&self.right).map(|index| (false, index)))
    }

    /// Both formats written back as text, if they still read as these items.
    fn edits(&self, left: &[FormatItem], right: &[FormatItem]) -> Option<SettingsMessage> {
        let text = |items: &[FormatItem]| {
            let text = format_text(items);
            let reads_back =
                Format::parse(&text).is_ok_and(|parsed| merged(parsed.items()) == merged(items));
            reads_back.then_some(text)
        };
        let (left, right) = (text(left)?, text(right)?);
        self.valid.then(|| {
            SettingsMessage::SetAll(vec![
                (Field::PromptFormat, Value::Text(left)),
                (Field::PromptRightFormat, Value::Text(right)),
            ])
        })
    }

    /// Takes the segment off both sides, then adds it to the end of one: on the left,
    /// just before the prompt character if the format places one.
    fn placed(&self, name: &str, left: Option<bool>) -> Option<SettingsMessage> {
        let others = |list: &[FormatItem]| -> Vec<FormatItem> {
            list.iter()
                .filter(|item| item_name(item).as_deref() != Some(name))
                .cloned()
                .collect()
        };
        let (mut on_left, mut on_right) = (others(&self.left), others(&self.right));
        match left {
            Some(true) => {
                let closing_newline = on_left.last().is_some_and(|item| {
                    matches!(item, FormatItem::Literal(text) if text.contains('\n') && text.trim().is_empty())
                });
                let at = on_left
                    .iter()
                    .position(|item| *item == FormatItem::Segment(SegmentKind::Character))
                    .unwrap_or(on_left.len() - usize::from(closing_newline));
                on_left.insert(at, segment_item(name)?);
            }
            Some(false) => on_right.push(segment_item(name)?),
            None => {}
        }
        self.edits(&on_left, &on_right)
    }

    /// Swaps the segment with the one before or after it; text stays in place.
    fn moved(&self, name: &str, earlier: bool) -> Option<SettingsMessage> {
        let (on_left, index) = self.side(name)?;
        let (mut left, mut right) = (self.left.clone(), self.right.clone());
        let list = if on_left { &mut left } else { &mut right };
        let movable = |item: &FormatItem| {
            item_name(item).is_some_and(|name| name != SegmentKind::Character.name())
        };
        let other = if earlier {
            list[..index].iter().rposition(movable)?
        } else {
            index + 1 + list[index + 1..].iter().position(movable)?
        };
        list.swap(index, other);
        self.edits(&left, &right)
    }
}

/// The name a segment row knows an item by.
fn item_name(item: &FormatItem) -> Option<String> {
    match item {
        FormatItem::Segment(kind) => Some(kind.name().to_owned()),
        FormatItem::Plugin { plugin, name } => Some(format!("{plugin}.{name}")),
        FormatItem::Literal(_) | FormatItem::Styled { .. } => None,
    }
}

fn segment_item(name: &str) -> Option<FormatItem> {
    SegmentKind::from_name(name)
        .map(FormatItem::Segment)
        .or_else(|| {
            let (plugin, name) = name.split_once('.')?;
            Some(FormatItem::Plugin {
                plugin: plugin.to_owned(),
                name: name.to_owned(),
            })
        })
}

/// A format written back as text.
fn format_text(items: &[FormatItem]) -> String {
    items
        .iter()
        .map(|item| match item {
            FormatItem::Literal(text) => text.replace('$', "$$"),
            FormatItem::Styled { text, style } => format!("[{}]({style})", text.replace('$', "$$")),
            FormatItem::Segment(kind) => format!("${}", kind.name()),
            FormatItem::Plugin { plugin, name } => format!("${plugin}.{name}"),
        })
        .collect()
}

/// Items with neighbouring plain text joined, as a parse would read them.
fn merged(items: &[FormatItem]) -> Vec<FormatItem> {
    let mut out: Vec<FormatItem> = Vec::new();
    for item in items {
        match (out.last_mut(), item) {
            (_, FormatItem::Literal(text)) if text.is_empty() => {}
            (Some(FormatItem::Literal(previous)), FormatItem::Literal(text)) => {
                previous.push_str(text)
            }
            _ => out.push(item.clone()),
        }
    }
    out
}

fn segment_row<'a>(order: &Order, name: &'static str, label: &'a str) -> Element<'a, Message> {
    let side = order.side(name).map(|(left, _)| left);
    let choice = |caption: &'a str, target: Option<bool>| {
        let chosen = side == target;
        let message = (!chosen)
            .then(|| order.placed(name, target).map(send))
            .flatten();
        button(text(caption).size(12).center())
            .width(Length::Fixed(52.0))
            .padding([4, 6])
            .on_press_maybe(message)
            .style(move |theme: &iced::Theme, status| {
                let palette = theme.extended_palette();
                button::Style {
                    background: chosen
                        .then_some(Background::Color(palette.primary.base.color))
                        .or_else(|| {
                            matches!(status, button::Status::Hovered)
                                .then_some(Background::Color(palette.background.weak.color))
                        }),
                    text_color: if chosen {
                        palette.primary.base.text
                    } else {
                        palette.background.base.text
                    },
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            })
    };
    let arrow = |glyph: &'a str, earlier: bool| {
        button(text(glyph).size(12))
            .padding([4, 8])
            .on_press_maybe(order.moved(name, earlier).map(send))
            .style(button::text)
    };
    labelled(
        label,
        row![
            choice("Left", Some(true)),
            choice("Right", Some(false)),
            choice("Off", None),
            arrow("↑", true),
            arrow("↓", false),
        ]
        .spacing(4)
        .align_y(iced::Center)
        .into(),
    )
}

/// The prompt as it would look in a git repository, three seconds after a command.
fn preview<'a>(app: &App, state: &SettingsState) -> Element<'a, Message> {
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

fn ansi(palette: &RenderPalette, color: ColorRef) -> [u8; 3] {
    match color {
        ColorRef::Ansi(AnsiColor(index)) => palette.indexed[usize::from(index)],
        ColorRef::Rgb(rgb) => [rgb.0, rgb.1, rgb.2],
    }
}

fn style_color(style: &Style, palette: &RenderPalette) -> Color {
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

/// `base` with `color` picked for `role`: the background of a block, else the text.
pub(super) fn colored(base: Style, role: &str, color: ColorRef) -> Style {
    if paints_background(role) {
        Style {
            background: Some(color),
            ..base
        }
    } else {
        Style {
            color: Some(color),
            ..base
        }
    }
}

fn paints_background(role: &str) -> bool {
    role.ends_with("_block")
}

/// The theme's style for a role, read by its config name.
pub(super) fn theme_role(roles: &Roles, name: &str) -> Style {
    roles.named(name).unwrap_or_default()
}

/// What the preview shows the prompt about: this user and machine, in a repository.
/// Gathered once, since it reads the hostname and clock.
pub(super) fn sample_input() -> PromptInput {
    let mut input = PromptInput::gather(|key| std::env::var_os(key));
    let home = input
        .home
        .clone()
        .unwrap_or_else(|| PathBuf::from("/Users/you"));
    input.cwd = home.join("Projects").join("perilune");
    input.repo_root = Some(input.cwd.clone());
    input.columns = PREVIEW_COLUMNS;
    input.duration_ms = Some(3_400);
    input.read_only = false;
    input.trust_warning = false;
    input.final_rendering = false;
    input.toolchains = [
        (Toolchain::Dotnet, "8.0.100"),
        (Toolchain::Node, "20.11.0"),
        (Toolchain::Rust, "1.90.0"),
        (Toolchain::Python, "3.12.1"),
        (Toolchain::Go, "1.22.0"),
    ]
    .map(|(tool, version)| (tool, version.to_owned()))
    .into();
    input
}

fn color_row<'a>(
    app: &App,
    state: &SettingsState,
    controls: &Controls<'a>,
    role: &'static str,
    label: &'a str,
) -> Element<'a, Message> {
    let field = Field::PromptColor(role);
    let chosen = state.draft.prompt.colors.get(role);
    let base = chosen.unwrap_or_else(|| theme_role(&app.theme.roles, role));
    let palette = &app.palette;
    let foreground = to_iced(palette.foreground);
    let set = move |color: ColorRef| {
        let style = colored(base, role, color);
        send(SettingsMessage::Set(field, Value::Text(style.to_string())))
    };
    let picked = chosen.and_then(|style| {
        if paints_background(role) {
            style.background
        } else {
            style.color
        }
    });
    let theme_chip = button(text("Theme").size(11))
        .padding([2, 7])
        .on_press_maybe(
            chosen
                .is_some()
                .then(|| send(SettingsMessage::Set(field, Value::Remove))),
        )
        .style(move |theme: &iced::Theme, _| {
            let colors = theme.extended_palette();
            button::Style {
                background: chosen
                    .is_none()
                    .then_some(Background::Color(colors.primary.base.color)),
                text_color: if chosen.is_none() {
                    colors.primary.base.text
                } else {
                    colors.background.base.text
                },
                border: Border {
                    color: colors.background.strong.color,
                    width: 1.0,
                    radius: 5.0.into(),
                },
                ..button::Style::default()
            }
        });
    let mut swatches = Row::new().spacing(3).push(theme_chip).align_y(iced::Center);
    for index in 0..16u8 {
        let color = ColorRef::Ansi(AnsiColor(index));
        let fill = to_iced(ansi(palette, color));
        let selected = picked == Some(color);
        swatches = swatches.push(
            button(Space::new().width(SWATCH).height(SWATCH))
                .padding(0)
                .on_press(set(color))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(fill)),
                    border: Border {
                        color: if selected {
                            foreground
                        } else {
                            Color::TRANSPARENT
                        },
                        width: 2.0,
                        radius: 4.0.into(),
                    },
                    ..button::Style::default()
                }),
        );
    }
    let custom = match (controls.pending(field), picked) {
        (Some(Value::Text(typed)), _) => typed,
        (_, Some(ColorRef::Rgb(rgb))) => format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2),
        _ => String::new(),
    };
    let hex = text_input("#rrggbb", &custom)
        .on_input(move |typed| send(SettingsMessage::Preview(field, Value::Text(typed))))
        .on_submit(send(SettingsMessage::Commit(field)))
        .size(12)
        .width(Length::Fixed(78.0));
    let sample = text("Aa")
        .size(13)
        .font(Font {
            weight: if base.bold {
                font::Weight::Bold
            } else {
                font::Weight::Normal
            },
            ..Font::MONOSPACE
        })
        .color(style_color(&base, palette));
    // Text on blocks shows on a block, as the accent, since alone it is the background.
    let behind = base
        .background
        .or((role == "block_text").then_some(ColorRef::Ansi(AnsiColor(4))))
        .map(|color| Background::Color(to_iced(ansi(palette, color))));
    let sample = container(sample)
        .padding([0, 4])
        .style(move |_| container::Style {
            background: behind,
            ..container::Style::default()
        });
    column![
        row![text(label).size(13).width(Fill), sample].align_y(iced::Center),
        row![swatches, Space::new().width(Fill), hex].align_y(iced::Center),
    ]
    .spacing(6)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(left: &str, right: &str) -> Order {
        let mut config = perilune_config::Config::default();
        config.prompt.format = left.into();
        config.prompt.right_format = right.into();
        Order::of(&SettingsState::from_config(&config))
    }

    fn formats(message: SettingsMessage) -> (String, String) {
        let SettingsMessage::SetAll(edits) = message else {
            panic!("segment edits change both formats together");
        };
        let text = |index: usize| match &edits[index].1 {
            Value::Text(text) => text.clone(),
            other => panic!("{other:?}"),
        };
        (text(0), text(1))
    }

    #[test]
    fn icons_are_split_from_the_text_around_them() {
        assert_eq!(
            icon_runs("\u{f07c} ~/src\u{e0b0}"),
            [("\u{f07c}", true), (" ~/src", false), ("\u{e0b0}", true)]
        );
        assert_eq!(icon_runs("plain"), [("plain", false)]);
        assert!(icon_runs("").is_empty());
    }

    #[test]
    fn a_colour_picked_for_a_block_fills_its_background() {
        let red = ColorRef::Ansi(AnsiColor(1));
        let base: Style = "bold white".parse().unwrap();
        assert_eq!(
            colored(base, "git_block", red).to_string(),
            "bold white on red"
        );
        assert_eq!(colored(base, "path", red).to_string(), "bold red");
        assert_eq!(colored(base, "block_text", red).to_string(), "bold red");
    }

    #[test]
    fn segments_move_between_sides_and_reorder() {
        let order = order("$directory$git", "$time");
        assert_eq!(
            formats(order.placed("time", Some(true)).unwrap()),
            ("$directory$git$time".into(), String::new())
        );
        assert_eq!(
            formats(order.placed("git", None).unwrap()),
            ("$directory".into(), "$time".into())
        );
        assert_eq!(
            formats(order.moved("git", true).unwrap()),
            ("$git$directory".into(), "$time".into())
        );
        assert!(order.moved("directory", true).is_none(), "already first");
    }

    #[test]
    fn rearranging_keeps_the_text_between_segments() {
        let framed = order(
            "╭ $user @ $directory\n╰─ [ᓚ](magenta) $status $character",
            "$time",
        );
        assert_eq!(
            formats(framed.placed("git", Some(true)).unwrap()).0,
            "╭ $user @ $directory\n╰─ [ᓚ](magenta) $status $git$character"
        );
        assert_eq!(
            formats(framed.placed("user", None).unwrap()).0,
            "╭  @ $directory\n╰─ [ᓚ](magenta) $status $character"
        );
        assert_eq!(
            formats(framed.moved("user", false).unwrap()).0,
            "╭ $directory @ $user\n╰─ [ᓚ](magenta) $status $character"
        );
        assert!(
            framed.moved("status", false).is_none(),
            "the character is not a place to swap with"
        );
    }

    #[test]
    fn a_segment_added_on_the_left_stays_before_a_closing_newline() {
        let order = order("$directory $git\n", "");
        assert_eq!(
            formats(order.placed("time", Some(true)).unwrap()).0,
            "$directory $git$time\n"
        );
    }

    #[test]
    fn segments_wait_while_the_format_has_unsaved_typing() {
        let mut config = perilune_config::Config::default();
        config.prompt.format = "$directory$git".into();
        let mut state = SettingsState::from_config(&config);
        state.format = super::super::prompt_format::FormatEditor::typing("$directory$git", "$git");
        assert!(Order::of(&state).placed("time", Some(true)).is_none());
    }

    #[test]
    fn a_format_that_does_not_parse_cannot_be_rearranged() {
        let broken = order("$directory$gti", "");
        assert!(broken.placed("git", Some(true)).is_none());
        assert!(broken.moved("directory", false).is_none());
    }
}
