//! Everything drawn around the terminal grids.

use iced::widget::{
    Column, Row, Space, Stack, button, center, column, container, pane_grid, row, scrollable,
    stack, text,
};
use iced::{Background, Border, Color, Element, Fill, Length, Theme as IcedTheme, window};
use perilune_config::{AppAction, TabBarPosition, Theme};
use perilune_safety::text::{reveal, reveal_line};

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use crate::dialog::{Dialog, Tone};
use crate::overlay::Overlay;
use crate::pane::{Pane, PaneId, PaneState};
use crate::terminal_view::TerminalView;
use crate::workspace::WindowState;

pub const TAB_BAR_HEIGHT: f32 = 32.0;
const TAB_WIDTH: f32 = 190.0;
const PREVIEW_LINES: usize = 8;
const LINK_PREVIEW_CHARS: usize = 160;
/// The 256-colour orange that marks the panes of a broadcasting tab, the one the agents
/// sidebar shows waiting agents in.
const BROADCAST_COLOR: usize = 208;
/// The theme's ANSI blue, the accent splits light up in, which marks a pane in copy mode.
const COPY_COLOR: usize = 4;

pub fn iced_theme(theme: &Theme) -> IcedTheme {
    let p = &theme.palette;
    let color = |rgb: perilune_config::Rgb| Color::from_rgb8(rgb.0, rgb.1, rgb.2);
    IcedTheme::custom(
        theme.name.clone(),
        iced::theme::Palette {
            background: color(p.background),
            text: color(p.foreground),
            primary: color(p.blue),
            success: color(p.green),
            warning: color(p.yellow),
            danger: color(p.red),
        },
    )
}

pub fn window_view(app: &App, window: window::Id) -> Element<'_, Message> {
    let Some(state) = app.windows.get(&window) else {
        return Space::new().into();
    };
    let body: Element<'_, Message> = match state.active_tab() {
        Some(tab) => {
            let multiple = tab.grid.len() > 1;
            let focus = tab.focus;
            let broadcast = tab.broadcast;
            let broadcast_color = to_iced(app.palette.indexed[BROADCAST_COLOR]);
            let grid = pane_grid(&tab.grid, |handle, pane, _| {
                // While the files sidebar has the keyboard, no pane looks as if it does.
                let sidebar = state.files.as_ref().is_some_and(|files| files.focused);
                let focused =
                    handle == focus && state.focused && state.floating.is_none() && !sidebar;
                pane_grid::Content::new(pane_body(app, state, *pane, focused, broadcast)).style(
                    move |theme: &IcedTheme| {
                        let palette = theme.extended_palette();
                        container::Style {
                            border: Border {
                                color: if broadcast {
                                    broadcast_color
                                } else if focused && multiple {
                                    palette.primary.base.color
                                } else {
                                    Color::TRANSPARENT
                                },
                                width: 1.0,
                                radius: 0.0.into(),
                            },
                            ..container::Style::default()
                        }
                    },
                )
            })
            .spacing(crate::dividers::SPACING)
            .style(split_style(app))
            .on_click(move |pane| Message::PaneClicked(window, pane))
            .on_drag(move |event| Message::PaneDragged(window, event))
            .on_resize(8, move |event| Message::PaneResized(window, event));
            if multiple {
                let lines = crate::dividers::Dividers {
                    layout: tab.grid.layout(),
                    color: to_iced(mix(app.palette.background, app.palette.foreground, 0.22)),
                };
                stack![lines, grid].into()
            } else {
                grid.into()
            }
        }
        None => center(text("Starting…")).into(),
    };

    let (tabs_on_top, tabs_below) = tab_bars(app, state);
    let mut layout = Column::new();
    if state.titlebar > 0.0 || tabs_on_top {
        let mut header = Column::new().push(Space::new().height(state.titlebar));
        if tabs_on_top {
            header = header.push(tab_bar(app, window, state));
        }
        layout = layout.push(bar_background(app, header));
    }
    if let Some(Overlay::Search(search)) = app.overlays.get(&window) {
        layout = layout.push(crate::search::bar(app, window, search));
    }
    let body = container(body).width(Fill).height(Fill);
    let mut middle = Row::new();
    if let Some(files) = &state.files {
        middle = middle.push(crate::files::view::view(app, window, files));
    }
    middle = middle.push(body);
    if state.agents_sidebar {
        middle = middle.push(crate::agents_sidebar::view(app, window));
    }
    layout = layout.push(middle);
    if tabs_below {
        layout = layout.push(bar_background(app, tab_bar(app, window, state)));
    }
    // One tint under everything, so the window is the same shade from the title bar down.
    let tint =
        to_iced(app.palette.background).scale_alpha(crate::glass::background_alpha(&app.config));
    let mut base: Element<'_, Message> = container(layout)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(tint)),
            ..container::Style::default()
        })
        .into();
    if let Some(notice) = &app.notice {
        let clear_of_tabs = if tabs_below { TAB_BAR_HEIGHT } else { 0.0 };
        base = stack![
            base,
            crate::dialog::toast(app, window, notice, clear_of_tabs)
        ]
        .into();
    }
    if let Some(pane) = state.floating {
        base = stack![base, floating(app, window, state, pane)].into();
    }
    if let Some(dragging) = crate::tab_drag::overlay(app, window) {
        base = stack![base, dragging].into();
    }
    match app.overlays.get(&window) {
        Some(Overlay::Search(_) | Overlay::Hints(_)) | None => base,
        Some(overlay) => stack![base, overlay_view(app, window, overlay)].into(),
    }
}

/// Splits light up in the accent colour while hovered or dragged.
fn split_style(app: &App) -> impl Fn(&IcedTheme) -> pane_grid::Style + 'static {
    let accent = to_iced(app.palette.indexed[4]);
    move |_| {
        let line = pane_grid::Line {
            color: accent,
            width: 3.0,
        };
        pane_grid::Style {
            hovered_region: pane_grid::Highlight {
                background: Background::Color(Color { a: 0.25, ..accent }),
                border: Border {
                    width: 2.0,
                    color: accent,
                    radius: 0.0.into(),
                },
            },
            picked_split: line,
            hovered_split: line,
        }
    }
}

/// `peri agents` floating over the window. A click outside it closes it.
fn floating<'a>(
    app: &'a App,
    window: window::Id,
    state: &WindowState,
    pane: PaneId,
) -> Element<'a, Message> {
    let width = (state.size.width * 0.86).min(1200.0);
    let height = (state.size.height * 0.8).max(200.0);
    let border = to_iced(mix(app.palette.background, app.palette.foreground, 0.25));
    let background = to_iced(app.palette.background);
    let card = container(pane_body(app, state, pane, state.focused, false))
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .padding(2)
        .style(move |_| container::Style {
            background: Some(Background::Color(background)),
            border: Border {
                color: border,
                width: 1.0,
                radius: 10.0.into(),
            },
            shadow: iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                offset: iced::Vector::new(0.0, 12.0),
                blur_radius: 36.0,
            },
            ..container::Style::default()
        });
    iced::widget::opaque(
        iced::widget::mouse_area(
            container(iced::widget::opaque(card))
                .center(Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.25))),
                    ..container::Style::default()
                }),
        )
        .on_press(Message::CloseFloating(window)),
    )
}

fn pane_body<'a>(
    app: &'a App,
    window: &WindowState,
    id: PaneId,
    focused: bool,
    broadcast: bool,
) -> Element<'a, Message> {
    let Some(pane) = app.panes.get(&id) else {
        return Space::new().into();
    };
    let hints = app
        .windows
        .iter()
        .find_map(|(window, _)| match app.overlays.get(window) {
            Some(Overlay::Hints(state)) if state.pane == id => {
                Some((state.ranges(), state.labels()))
            }
            _ => None,
        });
    let view = TerminalView {
        pane,
        font: &app.font,
        cell: window.cell,
        padding: f32::from(app.config.app.padding),
        palette: &app.palette,
        focused,
        cursor_visible: app.blink_on || !app.config.app.cursor.blink,
        opacity: if crate::glass::background_alpha(&app.config) < 1.0 {
            0.0
        } else {
            1.0
        },
        search_matches: hints
            .as_ref()
            .map(|(ranges, _)| ranges.clone())
            .unwrap_or_default(),
        hint_labels: hints.map(|(_, labels)| labels).unwrap_or_default(),
    };
    let banner = match &pane.state {
        PaneState::Running | PaneState::Connecting => None,
        PaneState::Failed(error) => Some(format!("This session could not start: {error}")),
        PaneState::Elsewhere => {
            Some("This session is attached in another window or terminal.".to_owned())
        }
        PaneState::Lost => Some("The session host stopped unexpectedly.".to_owned()),
    };
    let link = app
        .hovered_link
        .as_ref()
        .filter(|(pane, _)| *pane == id)
        .map(|(_, uri)| link_preview(app, uri));
    let over = match (banner, link) {
        (Some(message), _) => Some(pane_banner(app, message)),
        (None, link) => link,
    };
    let badges = badges(app, pane.in_copy_mode(), broadcast);
    // Always a stack with the terminal first, so a banner or badge coming and going keeps
    // the terminal's own state.
    Stack::with_children([Some(view.into()), over, badges].into_iter().flatten()).into()
}

/// The top right corner of a pane: "COPY" while it is in copy mode, then "Broadcasting"
/// while its tab broadcasts, side by side.
fn badges<'a>(app: &App, copying: bool, broadcast: bool) -> Option<Element<'a, Message>> {
    let shown: Vec<Element<'a, Message>> = [
        copying.then(|| badge(app, "COPY", COPY_COLOR)),
        broadcast.then(|| badge(app, "Broadcasting", BROADCAST_COLOR)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!shown.is_empty()).then(|| {
        container(Row::with_children(shown).spacing(6))
            .padding(6)
            .width(Fill)
            .align_right(Fill)
            .into()
    })
}

fn badge<'a>(app: &App, label: &'a str, color: usize) -> Element<'a, Message> {
    let fill = to_iced(app.palette.indexed[color]);
    let ink = to_iced(app.palette.background);
    container(text(label).size(11))
        .padding([2, 8])
        .style(move |_| container::Style {
            background: Some(Background::Color(fill)),
            text_color: Some(ink),
            border: Border::default().rounded(6),
            ..container::Style::default()
        })
        .into()
}

/// Where a link really points, shown before it is opened.
fn link_preview<'a>(app: &'a App, uri: &str) -> Element<'a, Message> {
    let shown: String = uri.chars().take(LINK_PREVIEW_CHARS).collect();
    let label = container(text(reveal_line(&shown)).size(12))
        .padding([3, 8])
        .style(card_style(app));
    container(label)
        .padding(6)
        .width(Fill)
        .height(Fill)
        .align_bottom(Fill)
        .into()
}

fn pane_banner<'a>(app: &'a App, message: String) -> Element<'a, Message> {
    let card = container(
        column![
            text(message).size(13),
            text("Close this pane with Cmd-W.").size(12)
        ]
        .spacing(4),
    )
    .padding(12)
    .style(card_style(app));
    container(card).padding(16).width(Fill).into()
}

/// Whether the tab bar shows above the panes, and whether below them.
pub fn tab_bars(app: &App, state: &WindowState) -> (bool, bool) {
    let shown = match app.config.app.tab_bar {
        TabBarPosition::Top | TabBarPosition::Bottom => true,
        TabBarPosition::Auto => state.tabs.len() > 1,
    };
    let below = app.config.app.tab_bar == TabBarPosition::Bottom;
    (shown && !below, shown && below)
}

/// The title bar band and tab bar: nothing over glass, so only the tabs stand out,
/// and otherwise a strip a shade lighter than the window's tint.
fn bar_background<'a>(app: &App, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let strip = (!app.config.app.glass).then(|| to_iced(app.palette.foreground).scale_alpha(0.06));
    container(content)
        .width(Fill)
        .style(move |_| container::Style {
            background: strip.map(Background::Color),
            ..container::Style::default()
        })
        .into()
}

fn tab_bar<'a>(app: &'a App, window: window::Id, state: &WindowState) -> Element<'a, Message> {
    let accent = to_iced(app.palette.indexed[4]);
    let foreground = to_iced(app.palette.foreground);
    let muted = to_iced(mix(app.palette.foreground, app.palette.background, 0.45));
    let strip = to_iced(mix(app.palette.background, app.palette.foreground, 0.1));
    let active_bg = to_iced(app.palette.background);

    let mut tabs = Row::new().spacing(2).height(Length::Fill);
    for (index, tab) in state.tabs.iter().enumerate() {
        let label = tab
            .focused_pane()
            .and_then(|pane| app.panes.get(&pane))
            .map(Pane::label)
            .unwrap_or_else(|| "shell".into());
        let active = index == state.active;
        let close = button(text("×").size(13))
            .padding([0, 4])
            .on_press(Message::CloseTab(window, index))
            .style(move |_, status| button::Style {
                background: None,
                text_color: if matches!(status, button::Status::Hovered) {
                    foreground
                } else {
                    muted
                },
                ..button::Style::default()
            });
        let content = row![
            text(truncate(&label, 28)).size(12),
            Space::new().width(Fill),
            close
        ]
        .spacing(6)
        .align_y(iced::Center);
        let pill = container(content)
            .width(Length::Fixed(TAB_WIDTH))
            .padding([5, 10])
            .style(move |_| container::Style {
                background: Some(Background::Color(if active { active_bg } else { strip })),
                text_color: Some(if active { foreground } else { muted }),
                border: Border {
                    color: if active { accent } else { Color::TRANSPARENT },
                    width: if active { 1.0 } else { 0.0 },
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            });
        let tab_button = iced::widget::mouse_area(pill)
            .on_press(Message::TabPressed(window, index))
            .on_release(Message::TabReleased(window, index))
            .interaction(iced::mouse::Interaction::Pointer);
        tabs = tabs.push(tab_button);
    }
    let add = button(text("+").size(14))
        .padding([4, 10])
        .on_press(Message::Action(window, AppAction::NewTab))
        .style(move |_, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                foreground
            } else {
                muted
            },
            ..button::Style::default()
        });
    container(row![tabs, add].spacing(4).align_y(iced::Center))
        .height(TAB_BAR_HEIGHT)
        .padding([3, 6])
        .width(Fill)
        .into()
}

pub fn card_style(app: &App) -> impl Fn(&IcedTheme) -> container::Style + 'static {
    let background = to_iced(mix(app.palette.background, app.palette.foreground, 0.08));
    let border = to_iced(mix(app.palette.background, app.palette.foreground, 0.25));
    let text_color = to_iced(app.palette.foreground);
    move |_| container::Style {
        background: Some(Background::Color(background)),
        border: Border {
            color: border,
            width: 1.0,
            radius: 10.0.into(),
        },
        text_color: Some(text_color),
        shadow: iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
            offset: iced::Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..container::Style::default()
    }
}

fn overlay_view<'a>(
    app: &'a App,
    window: window::Id,
    overlay: &'a Overlay,
) -> Element<'a, Message> {
    let dialog = match overlay {
        Overlay::Paste {
            pane,
            text: pasted,
            summary,
            ..
        } => {
            let lines = pasted.lines().count().max(1);
            let panes = app.receivers(*pane).len();
            let preview: Vec<&str> = pasted.lines().take(PREVIEW_LINES).collect();
            let mut shown = reveal(&preview.join("\n"));
            if lines > PREVIEW_LINES {
                shown.push_str("\n…");
            }
            Dialog {
                title: match (lines, panes) {
                    (1, 1) => "Paste this text?".to_owned(),
                    (_, 1) => format!("Paste {lines} lines?"),
                    (1, _) => format!("Paste this text into all {panes} panes?"),
                    _ => format!("Paste {lines} lines into all {panes} panes?"),
                },
                detail: summary.clone(),
                preview: Some(shown),
                confirm: "Paste",
                tone: Tone::Accent,
                cancel: "Cancel",
                hint: "Return pastes · Esc cancels",
            }
        }
        Overlay::Clipboard { text: copied, .. } => {
            let first: String = copied
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect();
            Dialog {
                title: "Allow clipboard access?".to_owned(),
                detail: format!(
                    "A program in this pane wants to copy {} characters to your clipboard.",
                    copied.chars().count()
                ),
                preview: Some(reveal_line(&first)),
                confirm: "Allow",
                tone: Tone::Accent,
                cancel: "Deny",
                hint: "Allowing lasts for this session · Esc denies",
            }
        }
        Overlay::ConfirmEnd { job, .. } => Dialog {
            title: "End this session?".to_owned(),
            detail: format!("{job} is still running and will be stopped."),
            preview: None,
            confirm: "End session",
            tone: Tone::Danger,
            cancel: "Keep it",
            hint: "Return ends it · Esc keeps it",
        },
        Overlay::Trash {
            paths,
            outside_home,
        } => {
            let mut names: Vec<String> = paths
                .iter()
                .take(PREVIEW_LINES)
                .map(|path| reveal_line(&path.display().to_string()))
                .collect();
            if paths.len() > PREVIEW_LINES {
                names.push("…".to_owned());
            }
            let title = match paths.as_slice() {
                [one] => format!(
                    "Move {} to the trash?",
                    reveal_line(&one.file_name().unwrap_or_default().to_string_lossy())
                ),
                many => format!("Move {} items to the trash?", many.len()),
            };
            let (detail, hint) = if *outside_home {
                (
                    "Outside your home folder. You can put them back from the Trash in Finder.",
                    "Click Move to Trash to move them · Esc keeps them",
                )
            } else {
                (
                    "You can put them back from the Trash in Finder.",
                    "Return moves them · Esc keeps them",
                )
            };
            Dialog {
                title,
                detail: detail.to_owned(),
                preview: Some(names.join("\n")),
                confirm: "Move to Trash",
                tone: Tone::Danger,
                cancel: "Keep",
                hint,
            }
        }
        Overlay::Open { paths, programs } => {
            let mut names: Vec<String> = programs
                .iter()
                .take(PREVIEW_LINES)
                .map(|path| reveal_line(&path.display().to_string()))
                .collect();
            if programs.len() > PREVIEW_LINES {
                names.push("…".to_owned());
            }
            let (title, detail) = match paths.as_slice() {
                [one] => (
                    format!(
                        "Run {}?",
                        reveal_line(&one.file_name().unwrap_or_default().to_string_lossy())
                    ),
                    "Opening it runs it as a program.",
                ),
                many => (
                    format!("Open {} items?", many.len()),
                    "These run as programs when opened.",
                ),
            };
            Dialog {
                title,
                detail: detail.to_owned(),
                preview: Some(names.join("\n")),
                confirm: "Open",
                tone: Tone::Accent,
                cancel: "Don't Open",
                hint: "Return opens · Esc doesn't",
            }
        }
        Overlay::Palette(state) => {
            return crate::dialog::scrim(window, crate::palette::view(app, window, state));
        }
        Overlay::Search(_) | Overlay::Hints(_) => return Space::new().into(),
    };
    crate::dialog::scrim(window, crate::dialog::confirm(app, window, dialog))
}

/// A scrollbar that stays out of sight until the list is hovered, with its own gutter so
/// it never covers the content.
pub fn quiet_scroll<'a>(
    content: impl Into<Element<'a, Message>>,
) -> scrollable::Scrollable<'a, Message> {
    let bar = scrollable::Scrollbar::new()
        .width(6)
        .scroller_width(6)
        .spacing(8);
    scrollable(content)
        .direction(scrollable::Direction::Vertical(bar))
        .style(|theme, status| {
            let mut style = scrollable::default(theme, status);
            let shown = !matches!(status, scrollable::Status::Active { .. });
            style.vertical_rail.background = None;
            if !shown {
                style.vertical_rail.scroller.background = Background::Color(Color::TRANSPARENT);
            }
            style.vertical_rail.scroller.border = Border::default().rounded(3);
            style
        })
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max - 1).collect();
    short.push('…');
    short
}
