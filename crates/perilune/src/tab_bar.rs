//! The tab bar: tabs, each group's coloured chip before its tabs with its line beneath
//! them, and where each sits, for the lines, drops and the popovers anchored under them.

use std::ops::Range;

use iced::alignment::Vertical;
use iced::border::Radius;
use iced::widget::text::{Shaping, Wrapping};
use iced::widget::{Row, Space, button, container, mouse_area, row, stack, text};
use iced::{Background, Border, Color, Element, Fill, Font, Length, Rectangle, window};
use perilune_config::{AppAction, Variant};
use perilune_render::Srgb;

use crate::app::{App, Message};
use crate::chrome::{TAB_BAR_HEIGHT, truncate};
use crate::colors::{mix, to_iced};
use crate::groups::{Group, GroupColor, GroupId};
use crate::pane::Pane;
use crate::tab_edit::TabMessage;
use crate::workspace::{Tab, WindowState};

pub const TAB_WIDTH: f32 = 190.0;
/// Tabs narrow to fit the window down to this, and are cut off past it.
const MIN_TAB_WIDTH: f32 = 72.0;
/// What a tab holds besides its title: its padding, the gap and the close button.
const TAB_CHROME: f32 = 42.0;
const TAB_SPACING: f32 = 2.0;
/// The "+" button after the tabs, and the gap before it.
const ADD_WIDTH: f32 = 30.0;
const ROW_SPACING: f32 = 4.0;
/// The bar's padding: above and below, and at the sides.
pub const BAR_PADDING: (f32, f32) = (3.0, 6.0);
/// The corners of tabs, and of the fields of the rename box and group panel.
pub const TAB_RADIUS: f32 = 6.0;
/// How thick a group's line is.
pub const LINE: f32 = 2.5;
const CHIP_HEIGHT: f32 = 18.0;
const CHIP_RADIUS: f32 = 6.0;
const CHIP_PADDING: f32 = 6.0;
/// Around a chip: as far as from its bottom to the line beneath it, so a tab in front
/// beside it, which the line rises around, is as far away.
const CHIP_GAP: f32 = TAB_BAR_HEIGHT - LINE - (chip_top() + CHIP_HEIGHT);
/// An unnamed group's chip, a blank pill of its colour.
const BLANK_CHIP: f32 = 12.0;
const CHIP_TEXT: f32 = 11.0;
const CHIP_FONT: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
const MAX_CHIP_CHARS: usize = 24;
const LABEL_CHARS: usize = 28;
const DARK_INK: Srgb = [0x20, 0x21, 0x24];
const LIGHT_INK: Srgb = [0xff, 0xff, 0xff];

/// Something drawn along the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Tab(usize),
    Chip(GroupId),
}

/// Where an item sits along the bar, from the window's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub item: Item,
    pub x: f32,
    pub width: f32,
}

/// Tabs as the bar draws them: lone tabs, and groups with their tabs.
enum Run<'a> {
    Tab(usize),
    Group(&'a Group, Range<usize>),
}

fn runs(state: &WindowState) -> Vec<Run<'_>> {
    let mut runs = Vec::new();
    let mut index = 0;
    while index < state.tabs.len() {
        let group = state.tabs[index].group.and_then(|id| state.group(id));
        let Some(group) = group else {
            runs.push(Run::Tab(index));
            index += 1;
            continue;
        };
        let count = state.tabs[index..]
            .iter()
            .take_while(|tab| tab.group == Some(group.id))
            .count();
        runs.push(Run::Group(group, index..index + count));
        index += count;
    }
    runs
}

/// How far below the top of the bar a chip starts: centred.
const fn chip_top() -> f32 {
    (TAB_BAR_HEIGHT - CHIP_HEIGHT) / 2.0
}

/// What a group's chip says: its name, or the number of its tabs while it is folded.
pub fn chip_text(group: &Group, tabs: usize) -> Option<String> {
    match group.label() {
        Some(name) => Some(truncate(name, MAX_CHIP_CHARS)),
        None if group.collapsed => Some(tabs.to_string()),
        None => None,
    }
}

fn chip_width(text: Option<&str>, measure: &impl Fn(&str) -> f32) -> f32 {
    text.map_or(BLANK_CHIP, |text| {
        (measure(text) + 2.0 * CHIP_PADDING).ceil()
    })
}

/// How wide chip text is drawn.
pub fn measure(content: &str) -> f32 {
    use iced::advanced::graphics::text::Paragraph;
    use iced::advanced::text::{Alignment, LineHeight, Paragraph as _, Text};
    Paragraph::with_text(Text {
        content,
        bounds: iced::Size::INFINITE,
        size: iced::Pixels(CHIP_TEXT),
        line_height: LineHeight::default(),
        font: CHIP_FONT,
        align_x: Alignment::Default,
        align_y: Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_width()
}

/// What the bar holds, in order: lone tabs, and each group's chip then its tabs unless
/// it is folded. Tabs are given a width of zero, for `placements` to fill in.
fn items(state: &WindowState, measure: &impl Fn(&str) -> f32) -> Vec<Placed> {
    let item = |item, width| Placed {
        item,
        x: 0.0,
        width,
    };
    let mut items = Vec::new();
    for run in runs(state) {
        match run {
            Run::Tab(index) => items.push(item(Item::Tab(index), 0.0)),
            Run::Group(group, range) => {
                let chip = chip_width(chip_text(group, range.len()).as_deref(), measure);
                items.push(item(Item::Chip(group.id), chip));
                if !group.collapsed {
                    items.extend(range.map(|index| item(Item::Tab(index), 0.0)));
                }
            }
        }
    }
    items
}

/// How wide each tab is drawn: full width, or narrower so every tab fits the window.
fn fit(state: &WindowState, items: &[Placed]) -> f32 {
    let tabs = items
        .iter()
        .filter(|item| matches!(item.item, Item::Tab(_)))
        .count();
    if tabs == 0 {
        return TAB_WIDTH;
    }
    let chips: f32 = items.iter().map(|item| item.width).sum();
    let count = items.len();
    let margins = items
        .iter()
        .filter(|item| matches!(item.item, Item::Chip(_)))
        .count() as f32
        * 2.0
        * (CHIP_GAP - TAB_SPACING);
    let gaps = TAB_SPACING * count.saturating_sub(1) as f32 + margins;
    let room = state.size.width - 2.0 * BAR_PADDING.1 - ROW_SPACING - ADD_WIDTH - chips - gaps;
    (room / tabs as f32).floor().clamp(MIN_TAB_WIDTH, TAB_WIDTH)
}

/// How many characters of a title a tab this wide shows.
fn label_chars(width: f32) -> usize {
    if width >= TAB_WIDTH {
        return LABEL_CHARS;
    }
    let fits = ((width - TAB_CHROME) / 7.0).floor().max(1.0) as usize;
    fits.min(LABEL_CHARS)
}

/// Where each chip and each tab in sight sits, side by side as `view` draws them.
pub fn placements(state: &WindowState, measure: &impl Fn(&str) -> f32) -> Vec<Placed> {
    let mut items = items(state, measure);
    let tab = fit(state, &items);
    let mut x = BAR_PADDING.1;
    for item in &mut items {
        // A chip keeps `CHIP_GAP` on each side; `view` pads it by the difference.
        let margin = match item.item {
            Item::Tab(_) => {
                item.width = tab;
                0.0
            }
            Item::Chip(_) => CHIP_GAP - TAB_SPACING,
        };
        item.x = x + margin;
        x += item.width + 2.0 * margin + TAB_SPACING;
    }
    items
}

/// Where a tab let go at `x` lands, as the gap before the first item whose middle is
/// past the pointer (a chip's gap is before its group's first tab), and where on the
/// bar to mark it: halfway across the gap.
pub fn drop_slot(state: &WindowState, placed: &[Placed], x: f32) -> (usize, f32) {
    let next = placed.iter().position(|item| x < item.x + item.width / 2.0);
    match next {
        Some(at) => {
            let item = placed[at];
            let slot = match item.item {
                Item::Tab(index) => index,
                Item::Chip(id) => state.run(id).map_or(0, |run| run.start),
            };
            let mark = at
                .checked_sub(1)
                .map_or(item.x - TAB_SPACING / 2.0, |before| {
                    (placed[before].x + placed[before].width + item.x) / 2.0
                });
            (slot, mark)
        }
        None => {
            let end = placed.last().map_or(BAR_PADDING.1, |last| {
                last.x + last.width + TAB_SPACING / 2.0
            });
            (state.tabs.len(), end)
        }
    }
}

/// Where a dragged tab let go goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drop {
    /// The gap before this tab in the list, or after the last.
    pub slot: usize,
    /// The group it joins.
    pub group: Option<GroupId>,
    /// Where on the bar to mark the gap.
    pub mark: f32,
}

/// Where tab `dragged`, let go at `x`, goes: nowhere over itself, and otherwise into the
/// gap nearest the pointer and the open group the pointer is over, past its chip's middle.
pub fn drop_at(state: &WindowState, placed: &[Placed], x: f32, dragged: usize) -> Option<Drop> {
    let over_itself = placed
        .iter()
        .any(|item| item.item == Item::Tab(dragged) && item.x <= x && x < item.x + item.width);
    if over_itself {
        return None;
    }
    let (slot, mark) = drop_slot(state, placed, x);
    Some(Drop {
        slot,
        group: group_under(state, placed, x),
        mark,
    })
}

/// The open group whose chip and tabs are under `x`, from the middle of its chip on.
fn group_under(state: &WindowState, placed: &[Placed], x: f32) -> Option<GroupId> {
    placed.iter().enumerate().find_map(|(at, chip)| {
        let Item::Chip(id) = chip.item else {
            return None;
        };
        let group = state.group(id).filter(|group| !group.collapsed)?;
        let member = |item: &&Placed| match item.item {
            Item::Tab(index) => state
                .tabs
                .get(index)
                .is_some_and(|tab| tab.group == Some(id)),
            Item::Chip(_) => false,
        };
        let end = placed[at + 1..]
            .iter()
            .take_while(member)
            .last()
            .map_or(chip.x + chip.width, |last| last.x + last.width);
        (chip.x + chip.width / 2.0 <= x && x < end).then_some(group.id)
    })
}

/// The left edge of an item, for a popover under it.
pub fn left_of(placed: &[Placed], item: Item) -> Option<f32> {
    placed
        .iter()
        .find(|placed| placed.item == item)
        .map(|placed| placed.x)
}

/// Where the tab bar is in the window, when it shows.
pub fn band(app: &App, state: &WindowState) -> Option<Rectangle> {
    let (top, bottom) = crate::chrome::tab_bars(app, state);
    let y = if top {
        state.titlebar
    } else if bottom {
        state.size.height - TAB_BAR_HEIGHT
    } else {
        return None;
    };
    Some(Rectangle {
        x: 0.0,
        y,
        width: state.size.width,
        height: TAB_BAR_HEIGHT,
    })
}

/// What a tab is called: its name, or else its focused pane's title.
pub fn title(app: &App, tab: &Tab) -> String {
    tab.title(|| {
        tab.focused_pane()
            .and_then(|pane| app.panes.get(&pane))
            .map_or_else(|| "shell".to_owned(), Pane::label)
    })
}

/// Each colour over dark themes and over light ones, after Chrome's tab groups. They
/// are fixed rather than the theme's, so a group looks the same in every theme.
fn shades(color: GroupColor) -> (Srgb, Srgb) {
    match color {
        GroupColor::Grey => ([0xbd, 0xc1, 0xc6], [0x5f, 0x63, 0x68]),
        GroupColor::Blue => ([0x8a, 0xb4, 0xf8], [0x1a, 0x73, 0xe8]),
        GroupColor::Red => ([0xf2, 0x8b, 0x82], [0xd9, 0x30, 0x25]),
        GroupColor::Yellow => ([0xfd, 0xd6, 0x63], [0xf9, 0xab, 0x00]),
        GroupColor::Green => ([0x81, 0xc9, 0x95], [0x1e, 0x8e, 0x3e]),
        GroupColor::Pink => ([0xff, 0x8b, 0xcb], [0xd0, 0x18, 0x84]),
        GroupColor::Purple => ([0xd7, 0xae, 0xfb], [0xa1, 0x42, 0xf4]),
        GroupColor::Cyan => ([0x78, 0xd9, 0xec], [0x00, 0x7b, 0x83]),
        GroupColor::Orange => ([0xfc, 0xad, 0x70], [0xfa, 0x90, 0x3e]),
    }
}

pub fn group_fill(color: GroupColor, variant: Variant) -> Srgb {
    let (on_dark, on_light) = shades(color);
    match variant {
        Variant::Dark => on_dark,
        Variant::Light => on_light,
    }
}

/// Dark or white text, whichever stands out more on `fill`.
pub fn ink_on(fill: Srgb) -> Srgb {
    if contrast(fill, LIGHT_INK) >= contrast(fill, DARK_INK) {
        LIGHT_INK
    } else {
        DARK_INK
    }
}

/// The WCAG contrast ratio of two colours.
fn contrast(a: Srgb, b: Srgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn luminance(color: Srgb) -> f32 {
    let linear = |channel: u8| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.0722 * linear(color[2])
}

#[derive(Clone, Copy)]
struct Colors {
    foreground: Color,
    muted: Color,
    strip: Color,
    active: Color,
}

impl Colors {
    fn of(app: &App) -> Self {
        Self {
            foreground: to_iced(app.palette.foreground),
            muted: to_iced(mix(app.palette.foreground, app.palette.background, 0.45)),
            strip: to_iced(mix(app.palette.background, app.palette.foreground, 0.1)),
            active: to_iced(app.palette.background),
        }
    }
}

/// The bar, drawn from `placements`, with each open group's line over it.
pub fn view<'a>(app: &'a App, window: window::Id, state: &WindowState) -> Element<'a, Message> {
    let colors = Colors::of(app);
    let placed = placements(state, &measure);
    let items = placed.iter().filter_map(|item| match item.item {
        Item::Tab(index) => Some(tab_pill(app, window, state, index, item.width, colors)),
        Item::Chip(id) => {
            let group = state.group(id)?;
            let tabs = state.run(id).map_or(0, |run| run.len());
            Some(chip(app, window, group, tabs, item.width))
        }
    });
    let tabs = Row::with_children(items)
        .spacing(TAB_SPACING)
        .height(Length::Fill);
    let add = button(text("+").size(14).width(Fill).center())
        .width(ADD_WIDTH)
        .padding([4, 0])
        .on_press(Message::Action(window, AppAction::NewTab))
        .style(move |_, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                colors.foreground
            } else {
                colors.muted
            },
            ..button::Style::default()
        });
    let bar = container(row![tabs, add].spacing(ROW_SPACING).align_y(iced::Center))
        .height(TAB_BAR_HEIGHT)
        .padding([BAR_PADDING.0, BAR_PADDING.1])
        .width(Fill);
    let lines = crate::tab_lines::underlines(state, &placed)
        .into_iter()
        .filter_map(|line| {
            let group = state.group(line.group)?;
            Some((line, to_iced(group_fill(group.color, app.palette.variant))))
        })
        .collect();
    // Held to the bar's height, since the lines fill whatever they are given.
    stack![bar, crate::tab_lines::GroupLines::new(lines)]
        .width(Fill)
        .height(TAB_BAR_HEIGHT)
        .into()
}

/// A tab: its title and close button on a pill, brighter or darker in front. In front
/// and in a group, its bottom corners are square, for its group's line to rise around.
fn tab_pill<'a>(
    app: &'a App,
    window: window::Id,
    state: &WindowState,
    index: usize,
    width: f32,
    colors: Colors,
) -> Element<'a, Message> {
    let Some(tab) = state.tabs.get(index) else {
        return Space::new().into();
    };
    let label = title(app, tab);
    let active = index == state.active;
    let close = button(text("×").size(13))
        .padding([0, 4])
        .on_press(Message::CloseTab(window, index))
        .style(move |_, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                colors.foreground
            } else {
                colors.muted
            },
            ..button::Style::default()
        });
    let content = row![
        text(truncate(&label, label_chars(width))).size(12),
        Space::new().width(Fill),
        close
    ]
    .spacing(6)
    .align_y(iced::Center);
    let radius = if active && tab.group.is_some() {
        Radius::new(TAB_RADIUS).bottom(0.0)
    } else {
        Radius::new(TAB_RADIUS)
    };
    let pill = container(content)
        .width(Length::Fixed(width))
        .height(Fill)
        .padding([0, 10])
        .align_y(Vertical::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(if active {
                colors.active
            } else {
                colors.strip
            })),
            text_color: Some(if active {
                colors.foreground
            } else {
                colors.muted
            }),
            border: Border::default().rounded(radius),
            ..container::Style::default()
        });
    mouse_area(pill)
        .on_press(Message::TabPressed(window, index))
        .on_release(Message::TabReleased(window))
        .on_right_press(Message::Tabs(window, TabMessage::Menu(index)))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

/// A group's chip: a bubble of its colour with its name, or its tab count while folded.
/// A click folds the group and a right-click opens its panel.
fn chip<'a>(
    app: &App,
    window: window::Id,
    group: &Group,
    tabs: usize,
    width: f32,
) -> Element<'a, Message> {
    let fill = group_fill(group.color, app.palette.variant);
    let ink = to_iced(ink_on(fill));
    let fill = to_iced(fill);
    let label: Element<'a, Message> = match chip_text(group, tabs) {
        Some(words) => text(words)
            .size(CHIP_TEXT)
            .font(CHIP_FONT)
            .shaping(Shaping::Advanced)
            .wrapping(Wrapping::None)
            .color(ink)
            .into(),
        None => Space::new().into(),
    };
    let bubble = container(label)
        .width(Length::Fixed(width))
        .height(CHIP_HEIGHT)
        .align_x(iced::Center)
        .align_y(Vertical::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(fill)),
            border: Border::default().rounded(CHIP_RADIUS),
            ..container::Style::default()
        });
    let bubble = mouse_area(bubble)
        .on_press(Message::Tabs(window, TabMessage::ToggleGroup(group.id)))
        .on_right_press(Message::Tabs(window, TabMessage::OpenPanel(group.id)))
        .interaction(iced::mouse::Interaction::Pointer);
    // Centred in the bar, with the room `placements` keeps on each side.
    container(bubble)
        .height(Fill)
        .align_y(Vertical::Center)
        .padding([0.0, CHIP_GAP - TAB_SPACING])
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Tab;

    const CHAR: f32 = 7.0;

    fn fake_measure(text: &str) -> f32 {
        text.chars().count() as f32 * CHAR
    }

    fn window(count: crate::pane::PaneId) -> WindowState {
        let mut state = WindowState::new();
        state.tabs = (1..=count).map(Tab::new).collect();
        state.size.width = 2000.0;
        state
    }

    /// A window of four tabs whose middle two are the group "ab".
    fn grouped() -> (WindowState, GroupId) {
        let mut state = window(4);
        let group = state.new_group(1).unwrap();
        state.add_to_group(2, group);
        state.rename_group(group, "ab");
        (state, group)
    }

    #[test]
    fn lone_tabs_sit_side_by_side() {
        let placed = placements(&window(2), &fake_measure);
        assert_eq!(placed[0].x, BAR_PADDING.1);
        assert_eq!(placed[1].x, BAR_PADDING.1 + TAB_WIDTH + TAB_SPACING);
        assert!(placed.iter().all(|placed| placed.width == TAB_WIDTH));
    }

    #[test]
    fn a_groups_chip_comes_before_its_tabs_side_by_side() {
        let (state, group) = grouped();
        let placed = placements(&state, &fake_measure);
        let items: Vec<Item> = placed.iter().map(|placed| placed.item).collect();
        assert_eq!(
            items,
            [
                Item::Tab(0),
                Item::Chip(group),
                Item::Tab(1),
                Item::Tab(2),
                Item::Tab(3)
            ]
        );
        let chip = 2.0 * CHAR + 2.0 * CHIP_PADDING;
        let first = BAR_PADDING.1 + TAB_WIDTH + CHIP_GAP;
        assert_eq!((placed[1].x, placed[1].width), (first, chip));
        assert_eq!(placed[2].x, first + chip + CHIP_GAP);
        assert_eq!(placed[3].x, placed[2].x + TAB_WIDTH + TAB_SPACING);
        assert_eq!(placed[4].x, placed[3].x + TAB_WIDTH + TAB_SPACING);
    }

    #[test]
    fn a_chip_sits_as_far_from_the_line_below_as_from_the_tab_beside_it() {
        let (state, _) = grouped();
        let placed = placements(&state, &fake_measure);
        let (chip, tab) = (placed[1], placed[2]);
        let beside = tab.x - (chip.x + chip.width);
        let below = (TAB_BAR_HEIGHT - LINE) - (chip_top() + CHIP_HEIGHT);
        assert_eq!(beside, below);
        assert!(beside > TAB_SPACING);
        assert_eq!(
            chip_top() + CHIP_HEIGHT / 2.0,
            TAB_BAR_HEIGHT / 2.0,
            "centred in the bar"
        );
        const {
            assert!(
                CHIP_HEIGHT < TAB_BAR_HEIGHT - 2.0 * BAR_PADDING.0,
                "shorter than tabs"
            );
            assert!(CHIP_TEXT >= 10.0, "still readable");
        }
    }

    #[test]
    fn a_folded_group_shows_only_its_chip_with_its_tab_count_when_unnamed() {
        let (mut state, group) = grouped();
        state.rename_group(group, "");
        assert_eq!(
            placements(&state, &fake_measure)[1].width,
            BLANK_CHIP,
            "a blank pill"
        );
        state.toggle_collapsed(group);
        let placed = placements(&state, &fake_measure);
        assert_eq!(placed.len(), 3);
        assert_eq!(placed[1].item, Item::Chip(group));
        assert_eq!(placed[1].width, CHAR + 2.0 * CHIP_PADDING, "2");
        assert_eq!(
            chip_text(state.group(group).unwrap(), 2).as_deref(),
            Some("2")
        );
        state.rename_group(group, "Reading");
        assert_eq!(
            chip_text(state.group(group).unwrap(), 2).as_deref(),
            Some("Reading")
        );
    }

    #[test]
    fn a_drop_lands_in_the_gap_nearest_the_pointer() {
        let (state, group) = grouped();
        let placed = placements(&state, &fake_measure);
        let center = |at: usize| placed[at].x + placed[at].width / 2.0;
        assert_eq!(drop_slot(&state, &placed, 0.0).0, 0);
        assert_eq!(
            drop_slot(&state, &placed, center(0) + 1.0).0,
            1,
            "before the chip"
        );
        let (slot, mark) = drop_slot(&state, &placed, center(1) + 1.0);
        assert_eq!(slot, 1, "between the chip and its first tab");
        assert_eq!(mark, placed[2].x - CHIP_GAP / 2.0);
        let (slot, mark) = drop_slot(&state, &placed, center(2) + 1.0);
        assert_eq!(slot, 2, "inside the group");
        assert!(placed[2].x + TAB_WIDTH < mark && mark < placed[3].x);
        let (slot, mark) = drop_slot(&state, &placed, center(3) + 1.0);
        assert_eq!(slot, 3, "the end of the group");
        assert_eq!(mark, placed[3].x + TAB_WIDTH + TAB_SPACING / 2.0);
        let (slot, mark) = drop_slot(&state, &placed, 5000.0);
        assert_eq!(slot, 4);
        assert!(mark > placed[4].x + TAB_WIDTH);
        assert!(state.group(group).is_some());
    }

    #[test]
    fn tabs_narrow_to_fit_the_window_and_the_drawing_follows() {
        let mut state = window(4);
        state.size.width = 600.0;
        let room = 600.0 - 2.0 * BAR_PADDING.1 - ROW_SPACING - ADD_WIDTH - 3.0 * TAB_SPACING;
        let width = (room / 4.0).floor();
        let placed = placements(&state, &fake_measure);
        assert!(placed.iter().all(|placed| placed.width == width));
        assert_eq!(placed[3].x, BAR_PADDING.1 + 3.0 * (width + TAB_SPACING));
        assert!(placed[3].x + width <= 600.0 - BAR_PADDING.1 - ROW_SPACING - ADD_WIDTH);
        let width_at = |state: &WindowState| placements(state, &fake_measure)[0].width;
        state.size.width = 2000.0;
        assert_eq!(width_at(&state), TAB_WIDTH, "never wider");
        state.size.width = 100.0;
        assert_eq!(width_at(&state), MIN_TAB_WIDTH, "never narrower");
        let (mut state, _) = grouped();
        state.size.width = 600.0;
        let chip = 2.0 * CHAR + 2.0 * CHIP_PADDING;
        let room = room - chip - 2.0 * CHIP_GAP + TAB_SPACING;
        assert_eq!(width_at(&state), (room / 4.0).floor(), "less the chip");
        assert_eq!(label_chars(TAB_WIDTH), LABEL_CHARS);
        assert!(label_chars(MIN_TAB_WIDTH) < LABEL_CHARS);
        assert!(label_chars(MIN_TAB_WIDTH) >= 1);
    }

    #[test]
    fn a_drop_joins_the_open_group_under_the_pointer_past_its_chip() {
        let (mut state, group) = grouped();
        let placed = placements(&state, &fake_measure);
        let at = |item: usize, part: f32| placed[item].x + placed[item].width * part;
        let drop = |x: f32, dragged: usize| drop_at(&state, &placed, x, dragged);
        assert_eq!(drop(at(0, 0.5), 3).unwrap().group, None, "a lone tab");
        assert_eq!(
            drop(at(1, 0.25), 3).unwrap().group,
            None,
            "its chip's first half"
        );
        let first = drop(at(1, 0.75), 3).unwrap();
        assert_eq!((first.slot, first.group), (1, Some(group)));
        let end = drop(at(3, 0.75), 0).unwrap();
        assert_eq!((end.slot, end.group), (3, Some(group)));
        assert_eq!(drop(at(4, 0.25), 0).unwrap().group, None, "past it");
        assert_eq!(drop(at(4, 0.5), 3), None, "over itself");
        state.toggle_collapsed(group);
        let placed = placements(&state, &fake_measure);
        for item in &placed {
            let drop = drop_at(&state, &placed, item.x + item.width * 0.75, 0);
            assert!(drop.is_none_or(|drop| drop.group.is_none()), "folded");
        }
    }

    #[test]
    fn past_a_folded_group_is_after_its_hidden_tabs() {
        let (mut state, group) = grouped();
        state.toggle_collapsed(group);
        let placed = placements(&state, &fake_measure);
        let past_chip = placed[1].x + placed[1].width - 1.0;
        assert_eq!(drop_slot(&state, &placed, past_chip).0, 3);
        assert_eq!(drop_slot(&state, &placed, placed[1].x + 1.0).0, 1);
    }

    #[test]
    fn popovers_find_their_chip_or_tab() {
        let (state, group) = grouped();
        let placed = placements(&state, &fake_measure);
        assert_eq!(left_of(&placed, Item::Chip(group)), Some(placed[1].x));
        assert_eq!(left_of(&placed, Item::Tab(3)), Some(placed[4].x));
        assert_eq!(left_of(&placed, Item::Tab(9)), None);
    }

    #[test]
    fn group_colours_carry_readable_text_in_both_variants() {
        for color in GroupColor::ALL {
            for variant in [Variant::Dark, Variant::Light] {
                let fill = group_fill(color, variant);
                let ink = ink_on(fill);
                assert!(contrast(fill, ink) >= 4.0, "{color:?} on {variant:?}");
                let other = if ink == DARK_INK { LIGHT_INK } else { DARK_INK };
                assert!(contrast(fill, ink) >= contrast(fill, other));
            }
        }
        assert_eq!(
            ink_on(group_fill(GroupColor::Yellow, Variant::Light)),
            DARK_INK
        );
        assert_eq!(
            ink_on(group_fill(GroupColor::Grey, Variant::Light)),
            LIGHT_INK
        );
        assert_eq!(
            ink_on(group_fill(GroupColor::Blue, Variant::Dark)),
            DARK_INK
        );
    }
}
