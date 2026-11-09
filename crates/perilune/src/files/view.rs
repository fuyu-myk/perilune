//! Drawing the files sidebar, after VS Code's explorer: the folder's name with its
//! buttons, a search field, then rows with indent guides, chevrons, icons and names.

use iced::widget::{
    Column, Row, Space, button, column, container, mouse_area, row, svg, text, text_input,
};
use iced::{Background, Border, Color, Element, Fill, Font, Length, Task, window};

use super::tree::{Kind, Row as TreeRow};
use super::{FilesMessage, FilesPanel, LIST_ID, Place, SEARCH_ID, WIDTH};
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use perilune_prompt::git::FileChange;

pub const ROW_HEIGHT: f32 = 22.0;
/// Rows drawn beyond each edge of the view, so a scroll never shows a gap.
const MARGIN: usize = 10;
const INDENT: f32 = 12.0;
const ICON: f32 = 16.0;

pub fn focus_search() -> Task<Message> {
    iced::widget::operation::focus(SEARCH_ID)
}

/// While rows are pressed, where the pointer goes and when the button comes up, even
/// outside the sidebar.
pub fn drag_events(
    event: iced::Event,
    _status: iced::event::Status,
    window: window::Id,
) -> Option<Message> {
    use iced::mouse::{Button, Event as Mouse};
    let message = match event {
        iced::Event::Mouse(Mouse::CursorMoved { position }) => FilesMessage::Moved(position),
        iced::Event::Mouse(Mouse::ButtonReleased(Button::Left)) => FilesMessage::Released,
        iced::Event::Mouse(Mouse::ButtonPressed(Button::Left)) => FilesMessage::PressedElsewhere,
        // A button let go outside the window is never heard, so leaving ends the press.
        iced::Event::Mouse(Mouse::CursorLeft) => FilesMessage::CancelPress,
        _ => return None,
    };
    Some(Message::Files(window, message))
}

/// Colours and the font the sidebar draws with.
pub struct Colors {
    pub font: Font,
    pub text: Color,
    pub muted: Color,
    pub panel: Color,
    pub hover: Color,
    pub selected: Color,
    pub border: Color,
    pub guide: Color,
    modified: Color,
    added: Color,
    deleted: Color,
    conflicted: Color,
}

impl Colors {
    pub fn of(app: &App, focused: bool) -> Self {
        let palette = &app.palette;
        let (fg, bg) = (palette.foreground, palette.background);
        let alpha = crate::glass::background_alpha(&app.config);
        Self {
            font: app.widget_font,
            text: to_iced(fg),
            muted: to_iced(mix(fg, bg, 0.45)),
            panel: to_iced(mix(bg, fg, 0.04)).scale_alpha(alpha),
            hover: to_iced(mix(bg, fg, 0.08)),
            selected: if focused {
                to_iced(mix(bg, palette.indexed[4], 0.35))
            } else {
                to_iced(mix(bg, fg, 0.14))
            },
            border: to_iced(mix(bg, fg, 0.14)),
            guide: to_iced(mix(bg, fg, 0.18)),
            modified: to_iced(palette.indexed[3]),
            added: to_iced(palette.indexed[2]),
            deleted: to_iced(palette.indexed[1]),
            conflicted: to_iced(palette.indexed[5]),
        }
    }

    fn change(&self, change: FileChange) -> Color {
        match change {
            FileChange::Modified => self.modified,
            FileChange::Untracked | FileChange::Added | FileChange::Renamed => self.added,
            FileChange::Deleted => self.deleted,
            FileChange::Conflicted => self.conflicted,
        }
    }
}

pub fn view<'a>(app: &'a App, window: window::Id, panel: &'a FilesPanel) -> Element<'a, Message> {
    let colors = Colors::of(app, panel.focused);
    let on = move |message: FilesMessage| Message::Files(window, message);
    let body: Element<'a, Message> = match &panel.place {
        Place::Folder(_) => list(app, panel, &colors, window),
        Place::Elsewhere(host) => note(
            format!(
                "This pane's shell is on {}.",
                perilune_safety::text::reveal_line(host)
            ),
            &colors,
        ),
        Place::Unknown => note("Waiting for the shell to say where it is.".into(), &colors),
    };
    let search = text_input("Search files", &panel.query)
        .id(SEARCH_ID)
        .on_input(move |query| on(FilesMessage::Query(query)))
        .on_submit(on(FilesMessage::Submit))
        .size(12)
        .font(colors.font)
        .padding([4, 8])
        .style(search_style(&colors));
    let (panel_bg, border) = (colors.panel, colors.border);
    let search = container(search).padding([0, 8]);
    container(column![header(app, panel, &colors, window), search, body].spacing(6))
        .padding([8, 0])
        .width(Length::Fixed(WIDTH))
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn header<'a>(
    app: &'a App,
    panel: &FilesPanel,
    colors: &Colors,
    window: window::Id,
) -> Element<'a, Message> {
    let title = match &panel.place {
        Place::Folder(root) => root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        _ => "Files".into(),
    };
    let tool = |icon: &str, message: Message| {
        let glyph: Element<'a, Message> = match app.file_icons.get(icon) {
            Some(handle) => svg(handle).width(ICON).height(ICON).into(),
            None => Space::new().width(ICON).into(),
        };
        button(glyph)
            .padding(2)
            .style(button::text)
            .on_press(message)
    };
    let close = button(text("×").size(15).color(colors.muted).font(colors.font))
        .padding([0, 6])
        .style(button::text)
        .on_press(Message::Action(
            window,
            perilune_config::AppAction::FilesSidebar,
        ));
    row![
        text(perilune_safety::text::strip(&title))
            .size(13)
            .color(colors.text)
            .font(colors.font)
            .width(Fill),
        tool("ui_refresh", Message::Files(window, FilesMessage::Refresh)),
        tool(
            "ui_collapse",
            Message::Files(window, FilesMessage::CollapseAll)
        ),
        close,
    ]
    .spacing(2)
    .padding([0, 8])
    .align_y(iced::Center)
    .into()
}

fn note<'a>(said: String, colors: &Colors) -> Element<'a, Message> {
    container(text(said).size(12).color(colors.muted).font(colors.font))
        .padding([4, 12])
        .into()
}

fn list<'a>(
    app: &'a App,
    panel: &'a FilesPanel,
    colors: &Colors,
    window: window::Id,
) -> Element<'a, Message> {
    let shown = panel.shown();
    let total = shown.rows.len();
    let (offset, mut height) = panel.scroll;
    if height <= 0.0 {
        height = app
            .windows
            .get(&window)
            .map_or(800.0, |state| state.size.height);
    }
    // Only the rows in view are built; spacers stand in for the rest.
    let first = ((offset / ROW_HEIGHT) as usize)
        .saturating_sub(MARGIN)
        .min(total);
    let last = (first + (height / ROW_HEIGHT).ceil() as usize + 2 * MARGIN).min(total);
    let mut rows = Column::new().push(Space::new().height(first as f32 * ROW_HEIGHT));
    for row in &shown.rows[first..last] {
        rows = rows.push(match row {
            TreeRow::Entry {
                entry,
                depth,
                expanded,
            } => entry_row(
                app,
                panel,
                colors,
                window,
                entry,
                Shape::Tree {
                    depth: *depth,
                    expanded: *expanded,
                },
            ),
            TreeRow::Hit { entry, place } => {
                entry_row(app, panel, colors, window, entry, Shape::Hit(place))
            }
            TreeRow::Up { entry } => entry_row(app, panel, colors, window, entry, Shape::Up),
            TreeRow::Note { depth, text: said } => {
                let line = row![
                    guides(*depth, colors),
                    text(said.clone())
                        .size(12)
                        .color(colors.muted)
                        .font(colors.font)
                ];
                container(line.align_y(iced::Center))
                    .height(ROW_HEIGHT)
                    .padding([0, 8])
                    .into()
            }
        });
    }
    rows = rows.push(Space::new().height((total - last) as f32 * ROW_HEIGHT));
    crate::chrome::quiet_scroll(rows)
        .id(LIST_ID)
        .on_scroll(move |viewport| {
            let offset = viewport.absolute_offset().y;
            let height = viewport.bounds().height;
            Message::Files(window, FilesMessage::Scrolled(offset, height))
        })
        .height(Fill)
        .into()
}

/// The path a row stands for, if it is a file or folder.
pub fn row_path(row: &TreeRow) -> Option<&std::path::Path> {
    match row {
        TreeRow::Entry { entry, .. } | TreeRow::Hit { entry, .. } | TreeRow::Up { entry } => {
            Some(&entry.path)
        }
        TreeRow::Note { .. } => None,
    }
}

/// A thin line for each level of nesting, as VS Code draws them.
fn guides<'a>(depth: usize, colors: &Colors) -> Row<'a, Message> {
    let guide = colors.guide;
    let mut line = Row::new();
    for _ in 0..depth {
        let rule = container(Space::new().width(1).height(Fill)).style(move |_| container::Style {
            background: Some(Background::Color(guide)),
            ..container::Style::default()
        });
        line = line
            .push(Space::new().width(7))
            .push(rule)
            .push(Space::new().width(INDENT - 8.0));
    }
    line.height(ROW_HEIGHT)
}

/// Where a row sits: in the tree, as a search match with the folder it is in, or as `..`.
enum Shape<'s> {
    Tree { depth: usize, expanded: bool },
    Hit(&'s str),
    Up,
}

fn entry_row<'a>(
    app: &'a App,
    panel: &FilesPanel,
    colors: &Colors,
    window: window::Id,
    entry: &super::tree::Entry,
    shape: Shape<'_>,
) -> Element<'a, Message> {
    let on = move |message: FilesMessage| Message::Files(window, message);
    let up = matches!(shape, Shape::Up);
    let (depth, expanded, place) = match shape {
        Shape::Tree { depth, expanded } => (depth, expanded, None),
        Shape::Hit(place) => (0, false, Some(perilune_safety::text::strip(place))),
        Shape::Up => (0, false, None),
    };
    let chevron: Element<'a, Message> = match (entry.kind, &place) {
        (Kind::Dir, None) if !up => {
            let name = if expanded {
                "ui_chevron_down"
            } else {
                "ui_chevron_right"
            };
            icon(app, name)
        }
        _ => Space::new().width(ICON).into(),
    };
    let glyph = match entry.kind {
        Kind::Dir => app
            .file_icons
            .folder(app.file_names.folder(&entry.name), expanded),
        Kind::File => app.file_icons.get(app.file_names.file(&entry.name)),
    };
    let glyph: Element<'a, Message> = match glyph {
        Some(handle) => svg(handle).width(ICON).height(ICON).into(),
        None => Space::new().width(ICON).into(),
    };
    let selected = panel.selection.contains(&entry.path);
    // The folder above holds more than the sidebar shows, so it has no badge.
    let change = panel
        .git
        .as_ref()
        .filter(|_| !up)
        .and_then(|git| match entry.kind {
            Kind::Dir => git.folder(&entry.path),
            Kind::File => git.file(&entry.path),
        });
    let name_color = match change {
        Some(change) => colors.change(change),
        None if entry.ignored && !selected => colors.muted,
        None => colors.text,
    };
    let badge: Element<'a, Message> = match (change, entry.kind) {
        (Some(change), Kind::File) => text(change.letter().to_string())
            .size(12)
            .color(colors.change(change))
            .font(colors.font)
            .into(),
        (Some(change), Kind::Dir) => text("●").size(8).color(colors.change(change)).into(),
        (None, _) => Space::new().into(),
    };
    let mut name = perilune_safety::text::strip(&entry.name);
    if entry.link {
        name.push_str(" ↗");
    }
    let line = row![
        guides(depth, colors),
        chevron,
        Space::new().width(2),
        glyph,
        Space::new().width(6),
        text(name)
            .size(13)
            .color(name_color)
            .font(colors.font)
            .wrapping(text::Wrapping::None),
        Space::new().width(6),
        text(place.unwrap_or_default())
            .size(11)
            .color(colors.muted)
            .font(colors.font)
            .wrapping(text::Wrapping::None)
            .width(Fill),
        badge,
        Space::new().width(4),
    ]
    .align_y(iced::Center);
    let hovered = panel.hovered.as_deref() == Some(entry.path.as_path());
    let background = if selected {
        Some(colors.selected)
    } else if hovered {
        Some(colors.hover)
    } else {
        None
    };
    let body = container(line)
        .height(ROW_HEIGHT)
        .width(Fill)
        .padding([0, 8])
        .style(move |_| container::Style {
            background: background.map(Background::Color),
            ..container::Style::default()
        });
    let path = entry.path.clone();
    mouse_area(body)
        .on_press(on(FilesMessage::Press(path.clone())))
        .on_release(on(FilesMessage::Released))
        .on_double_click(on(FilesMessage::DoubleClick(path.clone())))
        .on_right_press(on(FilesMessage::Context(path.clone())))
        .on_enter(on(FilesMessage::Enter(path.clone())))
        .on_exit(on(FilesMessage::Exit(path)))
        .into()
}

fn icon<'a>(app: &App, name: &str) -> Element<'a, Message> {
    match app.file_icons.get(name) {
        Some(handle) => svg(handle).width(ICON).height(ICON).into(),
        None => Space::new().width(ICON).into(),
    }
}

fn search_style(
    colors: &Colors,
) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style + use<> {
    let (text_color, muted, border, field) =
        (colors.text, colors.muted, colors.border, colors.hover);
    move |_, status| text_input::Style {
        background: Background::Color(field),
        border: Border {
            color: if matches!(status, text_input::Status::Focused { .. }) {
                muted
            } else {
                border
            },
            width: 1.0,
            radius: 4.0.into(),
        },
        icon: muted,
        placeholder: muted,
        value: text_color,
        selection: muted.scale_alpha(0.4),
    }
}
