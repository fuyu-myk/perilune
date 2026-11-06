//! Everything drawn around the terminal grids.

use iced::widget::{
    Column, Row, Space, button, center, column, container, mouse_area, opaque, pane_grid, row,
    scrollable, stack, text,
};
use iced::{Background, Border, Color, Element, Fill, Length, Theme as IcedTheme, window};
use perilune_config::{AppAction, TabBarPosition, Theme};
use perilune_safety::text::{reveal, reveal_line};

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};
use crate::overlay::{Overlay, OverlayMessage};
use crate::pane::{Pane, PaneId, PaneState};
use crate::terminal_view::TerminalView;
use crate::workspace::WindowState;

pub const TAB_BAR_HEIGHT: f32 = 32.0;
const TAB_WIDTH: f32 = 190.0;
const PREVIEW_LINES: usize = 8;
const LINK_PREVIEW_CHARS: usize = 160;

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
            let grid = pane_grid(&tab.grid, |handle, pane, _| {
                let focused = handle == focus && state.focused;
                pane_grid::Content::new(pane_body(app, state, *pane, focused)).style(
                    move |theme: &IcedTheme| {
                        let palette = theme.extended_palette();
                        container::Style {
                            border: Border {
                                color: if focused && multiple {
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

    let show_tabs = match app.config.app.tab_bar {
        TabBarPosition::Top | TabBarPosition::Bottom => true,
        TabBarPosition::Auto => state.tabs.len() > 1,
    };
    let mut layout = Column::new();
    if show_tabs && app.config.app.tab_bar != TabBarPosition::Bottom {
        layout = layout.push(tab_bar(app, window, state));
    }
    if let Some(Overlay::Search(search)) = app.overlays.get(&window) {
        layout = layout.push(crate::search::bar(app, window, search));
    }
    layout = layout.push(container(body).width(Fill).height(Fill));
    if show_tabs && app.config.app.tab_bar == TabBarPosition::Bottom {
        layout = layout.push(tab_bar(app, window, state));
    }
    if let Some(notice) = &app.notice {
        layout = layout.push(notice_bar(app, notice));
    }

    let background =
        to_iced(app.palette.background).scale_alpha(crate::glass::background_alpha(&app.config));
    let base = container(layout)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(background)),
            ..container::Style::default()
        });
    match app.overlays.get(&window) {
        Some(Overlay::Search(_)) | None => base.into(),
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

fn pane_body<'a>(
    app: &'a App,
    window: &WindowState,
    id: PaneId,
    focused: bool,
) -> Element<'a, Message> {
    let Some(pane) = app.panes.get(&id) else {
        return Space::new().into();
    };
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
        search_matches: &[],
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
    match (banner, link) {
        (Some(message), _) => stack![view, pane_banner(app, message)].into(),
        (None, Some(link)) => stack![view, link].into(),
        (None, None) => view.into(),
    }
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

fn tab_bar<'a>(app: &'a App, window: window::Id, state: &WindowState) -> Element<'a, Message> {
    let accent = to_iced(app.palette.indexed[4]);
    let foreground = to_iced(app.palette.foreground);
    let muted = to_iced(mix(app.palette.foreground, app.palette.background, 0.45));
    let alpha = crate::glass::background_alpha(&app.config);
    let strip =
        to_iced(mix(app.palette.background, app.palette.foreground, 0.06)).scale_alpha(alpha);
    let active_bg = to_iced(app.palette.background).scale_alpha(alpha);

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
        let tab_button = button(content)
            .width(Length::Fixed(TAB_WIDTH))
            .padding([5, 10])
            .on_press(Message::SelectTab(window, index))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if active { active_bg } else { strip })),
                text_color: if active || matches!(status, button::Status::Hovered) {
                    foreground
                } else {
                    muted
                },
                border: Border {
                    color: if active { accent } else { Color::TRANSPARENT },
                    width: if active { 1.0 } else { 0.0 },
                    radius: 6.0.into(),
                },
                ..button::Style::default()
            });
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
        .style(move |_| container::Style {
            background: Some(Background::Color(strip)),
            ..container::Style::default()
        })
        .into()
}

fn notice_bar<'a>(app: &'a App, notice: &'a str) -> Element<'a, Message> {
    let strip = to_iced(mix(app.palette.background, app.palette.indexed[3], 0.18));
    container(
        row![
            text(notice).size(12),
            Space::new().width(Fill),
            button(text("Dismiss").size(12)).on_press(Message::DismissNotice)
        ]
        .align_y(iced::Center),
    )
    .padding([4, 10])
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(strip)),
        ..container::Style::default()
    })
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
    let card: Element<'a, Message> = match overlay {
        Overlay::Paste {
            text: pasted,
            summary,
            ..
        } => {
            let heading = format!("Paste this? {summary}");
            let preview: Vec<&str> = pasted.lines().take(PREVIEW_LINES).collect();
            let mut shown = reveal(&preview.join("\n"));
            if pasted.lines().count() > PREVIEW_LINES {
                shown.push_str("\n…");
            }
            confirm_card(app, window, heading, Some(shown), "Paste", "Cancel")
        }
        Overlay::Clipboard { text: copied, .. } => confirm_card(
            app,
            window,
            format!(
                "A program in this pane wants to copy {} characters to your clipboard. Allow it for this session?",
                copied.chars().count()
            ),
            None,
            "Allow",
            "Deny",
        ),
        Overlay::ConfirmEnd { job, .. } => confirm_card(
            app,
            window,
            format!("{job} is still running. End the session anyway?"),
            None,
            "End session",
            "Keep it",
        ),
        Overlay::Palette(state) => crate::palette::view(app, window, state),
        Overlay::Search(_) => return Space::new().into(),
    };
    opaque(
        mouse_area(center(card).padding(24))
            .on_press(Message::Overlay(window, OverlayMessage::Cancel)),
    )
}

fn confirm_card<'a>(
    app: &'a App,
    window: window::Id,
    heading: String,
    detail: Option<String>,
    confirm: &'a str,
    cancel: &'a str,
) -> Element<'a, Message> {
    let mut content = column![text(heading).size(14).width(Fill).center()]
        .spacing(12)
        .max_width(560)
        .align_x(iced::Center);
    if let Some(detail) = detail {
        let mono = iced::Font::MONOSPACE;
        content = content.push(
            container(text(detail).size(12).font(mono).width(Fill).center())
                .padding(8)
                .width(Fill)
                .style(container::rounded_box),
        );
    }
    let buttons = row![
        button(text(cancel).size(13))
            .on_press(Message::Overlay(window, OverlayMessage::Cancel))
            .style(button::secondary),
        button(text(confirm).size(13)).on_press(Message::Overlay(window, OverlayMessage::Confirm)),
    ]
    .spacing(8);
    opaque(
        container(content.push(buttons))
            .padding(18)
            .style(card_style(app)),
    )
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
