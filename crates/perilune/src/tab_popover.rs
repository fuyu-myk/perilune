//! The rename box under a tab and the group panel under a group's chip. Each takes the
//! keyboard while open, and a click outside closes it.

use iced::widget::{
    Row, Space, button, column, container, mouse_area, opaque, stack, text, text_input,
};
use iced::{Background, Border, Color, Element, Fill, Length, Padding, window};

use crate::app::{App, Message};
use crate::chrome::card_style;
use crate::colors::{mix, to_iced};
use crate::groups::{Group, GroupColor, GroupId};
use crate::overlay::Overlay;
use crate::tab_bar::{Item, TAB_RADIUS, band, group_fill, left_of, measure, placements};
use crate::tab_edit::{GROUP_NAME_INPUT, RENAME_INPUT, Renaming, TabMessage};

const RENAME_WIDTH: f32 = 240.0;
const PANEL_WIDTH: f32 = 264.0;
/// Between a popover and the bar or the window's edge.
const GAP: f32 = 6.0;
const DOT: f32 = 16.0;

pub fn view<'a>(app: &'a App, window: window::Id, overlay: &'a Overlay) -> Element<'a, Message> {
    let Some(state) = app.windows.get(&window) else {
        return Space::new().into();
    };
    let (item, card, width) = match overlay {
        Overlay::RenameTab(renaming) => match state.locate(renaming.pane) {
            Some(index) => (
                Item::Tab(index),
                rename_box(app, window, renaming),
                RENAME_WIDTH,
            ),
            None => return Space::new().into(),
        },
        Overlay::GroupPanel(id) => match state.group(*id) {
            Some(group) => (
                Item::Chip(*id),
                group_panel(app, window, group),
                PANEL_WIDTH,
            ),
            None => return Space::new().into(),
        },
        _ => return Space::new().into(),
    };
    let card = opaque(
        container(card)
            .width(Length::Fixed(width))
            .padding(10)
            .style(card_style(app)),
    );
    let placed = placements(state, &measure);
    let x = left_of(&placed, item)
        .unwrap_or(GAP)
        .min(state.size.width - width - GAP)
        .max(GAP);
    let bar = band(app, state);
    let below_bar = bar.is_none_or(|bar| bar.y <= state.titlebar);
    let positioned = if below_bar {
        let top = bar.map_or(state.titlebar, |bar| bar.y + bar.height) + GAP;
        container(card).width(Fill).height(Fill).padding(Padding {
            top,
            left: x,
            ..Padding::ZERO
        })
    } else {
        let bottom = state.size.height - bar.map_or(state.size.height, |bar| bar.y) + GAP;
        container(card)
            .width(Fill)
            .align_bottom(Fill)
            .padding(Padding {
                bottom,
                left: x,
                ..Padding::ZERO
            })
    };
    let outside = Message::Tabs(window, TabMessage::Outside);
    let catcher = mouse_area(Space::new().width(Fill).height(Fill))
        .on_press(outside.clone())
        .on_right_press(outside);
    stack![catcher, positioned].into()
}

fn hint<'a>(app: &App, words: &'a str) -> Element<'a, Message> {
    let muted = to_iced(mix(app.palette.foreground, app.palette.background, 0.4));
    text(words).size(11).color(muted).into()
}

fn rename_box<'a>(app: &App, window: window::Id, renaming: &'a Renaming) -> Element<'a, Message> {
    let input = text_input("Tab name", &renaming.draft)
        .id(RENAME_INPUT)
        .on_input(move |name| Message::Tabs(window, TabMessage::RenameInput(name)))
        .on_submit(Message::Tabs(window, TabMessage::Submit))
        .padding(6)
        .size(13)
        .style(rounded_field);
    column![
        input,
        hint(
            app,
            "Return saves · Esc cancels · empty uses the pane's title"
        )
    ]
    .spacing(6)
    .into()
}

fn group_panel<'a>(app: &App, window: window::Id, group: &'a Group) -> Element<'a, Message> {
    let id = group.id;
    let name = text_input("Name this group", &group.name)
        .id(GROUP_NAME_INPUT)
        .on_input(move |name| Message::Tabs(window, TabMessage::GroupName(id, name)))
        .on_submit(Message::Tabs(window, TabMessage::Submit))
        .padding(6)
        .size(13)
        .style(rounded_field);
    let dots = Row::with_children(
        GroupColor::ALL.map(|color| dot(app, window, id, color, color == group.color)),
    )
    .spacing(2);
    let line = to_iced(mix(app.palette.background, app.palette.foreground, 0.2));
    let divider = container(Space::new().height(1))
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(line)),
            ..container::Style::default()
        });
    column![
        name,
        dots,
        divider,
        choice(
            app,
            "New Tab in Group",
            window,
            TabMessage::NewTabInGroup(id)
        ),
        choice(app, "Ungroup", window, TabMessage::Ungroup(id)),
        choice(app, "Close Group", window, TabMessage::CloseGroup(id)),
        choice(
            app,
            "Move Group to New Window",
            window,
            TabMessage::MoveGroup(id)
        ),
    ]
    .spacing(6)
    .into()
}

/// A name field, its corners rounded like the tabs'.
fn rounded_field(theme: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let style = text_input::default(theme, status);
    text_input::Style {
        border: style.border.rounded(TAB_RADIUS),
        ..style
    }
}

/// One colour to choose, ringed when it is the group's.
fn dot<'a>(
    app: &App,
    window: window::Id,
    id: GroupId,
    color: GroupColor,
    current: bool,
) -> Element<'a, Message> {
    let fill = to_iced(group_fill(color, app.palette.variant));
    let ring = to_iced(app.palette.foreground);
    let swatch = button(Space::new().width(DOT).height(DOT))
        .padding(0)
        .on_press(Message::Tabs(window, TabMessage::GroupColor(id, color)))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(fill)),
            border: Border::default().rounded(DOT / 2.0),
            ..button::Style::default()
        });
    container(swatch)
        .padding(2)
        .style(move |_| container::Style {
            border: Border {
                color: if current { ring } else { Color::TRANSPARENT },
                width: 1.5,
                radius: (DOT / 2.0 + 2.0).into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn choice<'a>(
    app: &App,
    label: &'a str,
    window: window::Id,
    message: TabMessage,
) -> Element<'a, Message> {
    let hover = to_iced(mix(app.palette.background, app.palette.foreground, 0.14));
    let ink = to_iced(app.palette.foreground);
    button(text(label).size(13))
        .width(Fill)
        .padding([5, 8])
        .on_press(Message::Tabs(window, message))
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered)
                .then_some(Background::Color(hover)),
            text_color: ink,
            border: Border::default().rounded(6),
            ..button::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_fields_are_rounded_like_the_tabs() {
        let theme = iced::Theme::Dark;
        for status in [
            text_input::Status::Active,
            text_input::Status::Focused { is_hovered: false },
        ] {
            let style = rounded_field(&theme, status);
            assert_eq!(style.border.radius, TAB_RADIUS.into());
        }
    }
}
