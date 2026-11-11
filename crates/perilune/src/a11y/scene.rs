//! What a window shows a screen reader, gathered from the app: its title, the tab bar's
//! tabs and group chips, and the front tab's panes in reading order. Positions are in
//! points from the window's top left, title bar included; the window scales them to pixels.
//! Nothing here locks a pane's screen, so it is cheap enough to gather after every message.

use iced::{Rectangle, Size, window};

use crate::app::App;
use crate::chrome::TAB_BAR_HEIGHT;
use crate::groups::GroupId;
use crate::pane::{PaneId, Watching};
use crate::tab_bar::{BAR_PADDING, Item, chip_top};
use crate::viewers::fit::Fit;
use crate::workspace::{Tab, TabId, WindowState};

/// How far a tab's close button sits from its right edge, and how wide it is.
const CLOSE_INSET: f32 = 10.0;
const CLOSE_WIDTH: f32 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub title: String,
    pub size: Size,
    pub scale: f32,
    /// The tab bar, when it shows.
    pub bar: Option<Bar>,
    pub panel: Panel,
    /// `peri agents` floating over the window.
    pub floating: Option<Placed>,
    /// The pane with the keyboard.
    pub focused: Option<PaneId>,
    /// The window has the keyboard.
    pub keyboard: bool,
    /// What shows over the window and beside its panes.
    pub extras: super::extras::Extras,
}

impl Scene {
    /// Every pane in view: the front tab's, then a floating one.
    pub fn panes(&self) -> impl Iterator<Item = &Placed> {
        self.panel.panes.iter().chain(&self.floating)
    }

    pub fn shows(&self, pane: PaneId) -> bool {
        self.panes().any(|placed| placed.pane == pane)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub bounds: Rectangle,
    pub items: Vec<BarItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BarItem {
    Tab {
        id: TabId,
        label: String,
        description: String,
        selected: bool,
        bounds: Rectangle,
        close: Rectangle,
    },
    Chip {
        id: GroupId,
        label: String,
        expanded: bool,
        bounds: Rectangle,
    },
}

/// The front tab's panes.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub label: String,
    pub bounds: Rectangle,
    pub panes: Vec<Placed>,
}

/// A pane's place, name and badges, for its terminal node.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub pane: PaneId,
    pub label: String,
    pub description: String,
    pub bounds: Rectangle,
    pub grid: perilune_a11y::text::Grid,
}

/// What a pane says of itself, besides its text.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneFacts {
    pub label: String,
    /// How it is watched, as its badge says.
    pub watching: Option<String>,
    /// A viewer pane's grid, drawn to fit its owner's screen.
    pub fit: Option<Fit>,
}

/// What gathering a scene asks of the app beyond the window's own state.
pub trait Source {
    fn tab_title(&self, tab: &Tab) -> String;
    fn watchers(&self, tab: &Tab) -> usize;
    fn marked(&self, tab: &Tab) -> bool;
    fn pane(&self, pane: PaneId) -> Option<PaneFacts>;
    /// How wide a chip's text is drawn.
    fn measure(&self, text: &str) -> f32;
}

/// The window's own measures: its title, where its panes and tab bar are, and the padding
/// around a pane's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub title: String,
    pub body: Rectangle,
    pub band: Option<Rectangle>,
    pub padding: f32,
}

pub fn scene(app: &App, window: window::Id) -> Option<Scene> {
    let state = app.windows.get(&window)?;
    let frame = Frame {
        title: app.title(window),
        body: app.body_bounds(window, state),
        band: crate::tab_bar::band(app, state),
        padding: f32::from(app.config.app.padding),
    };
    let mut scene = gather(state, &frame, &AppSource(app));
    scene.extras = super::extras::gather(app, window, &scene);
    Some(scene)
}

struct AppSource<'a>(&'a App);

impl Source for AppSource<'_> {
    fn tab_title(&self, tab: &Tab) -> String {
        crate::tab_bar::title(self.0, tab)
    }

    fn watchers(&self, tab: &Tab) -> usize {
        self.0.watchers_of(tab)
    }

    fn marked(&self, tab: &Tab) -> bool {
        self.0.tab_marked(tab)
    }

    fn pane(&self, pane: PaneId) -> Option<PaneFacts> {
        let pane = self.0.panes.get(&pane)?;
        Some(PaneFacts {
            label: pane.label(),
            watching: crate::viewers::badge(pane),
            fit: pane.watching.as_ref().and_then(Watching::last_fit),
        })
    }

    fn measure(&self, text: &str) -> f32 {
        crate::tab_bar::measure(text)
    }
}

pub fn gather(state: &WindowState, frame: &Frame, source: &impl Source) -> Scene {
    let active = state.active_tab();
    let broadcast = active.is_some_and(|tab| tab.broadcast) && state.floating.is_none();
    let regions = active.map_or_else(Vec::new, |tab| regions(tab, frame.body));
    let count = regions.len();
    let panes = regions
        .into_iter()
        .enumerate()
        .filter_map(|(index, (pane, bounds))| {
            let facts = source.pane(pane)?;
            let place = (count > 1).then_some((index + 1, count));
            Some(placed(state, frame, pane, bounds, facts, place, broadcast))
        })
        .collect();
    let floating = state.floating.and_then(|pane| {
        let facts = source.pane(pane)?;
        let bounds = floating_bounds(state.size);
        Some(placed(state, frame, pane, bounds, facts, None, false))
    });
    Scene {
        title: frame.title.clone(),
        size: state.size,
        scale: state.scale,
        bar: frame.band.map(|band| bar(state, band, source)),
        panel: Panel {
            label: active.map(|tab| source.tab_title(tab)).unwrap_or_default(),
            bounds: frame.body,
            panes,
        },
        floating,
        focused: state.focused_pane(),
        keyboard: state.focused,
        extras: super::extras::Extras::default(),
    }
}

/// A pane's terminal: named after the pane and, beside others, its place among them, with
/// its badges as its description.
fn placed(
    state: &WindowState,
    frame: &Frame,
    pane: PaneId,
    bounds: Rectangle,
    facts: PaneFacts,
    place: Option<(usize, usize)>,
    broadcast: bool,
) -> Placed {
    let label = match place {
        Some((number, count)) => format!("{}, pane {number} of {count}", facts.label),
        None => facts.label,
    };
    let badges: Vec<String> = [
        broadcast.then(|| "broadcasting".to_owned()),
        facts.watching.map(|badge| badge.replace(" · ", ", ")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let (grid, cell) = match facts.fit {
        Some(fit) => (fit.within(bounds), fit.cell),
        None => (bounds, state.cell),
    };
    Placed {
        pane,
        label,
        description: badges.join(", "),
        bounds,
        grid: perilune_a11y::text::Grid {
            x: f64::from(grid.x + frame.padding),
            y: f64::from(grid.y + frame.padding),
            cell_width: f64::from(cell.width),
            cell_height: f64::from(cell.height),
        },
    }
}

/// The bar's tabs and chips as it draws them. Tabs folded away in a group are not there.
fn bar(state: &WindowState, band: Rectangle, source: &impl Source) -> Bar {
    let tab_top = band.y + BAR_PADDING.0;
    let tab_height = TAB_BAR_HEIGHT - 2.0 * BAR_PADDING.0;
    let items = crate::tab_bar::placements(state, &|text: &str| source.measure(text))
        .into_iter()
        .filter_map(|item| match item.item {
            Item::Tab(index) => {
                let tab = state.tabs.get(index)?;
                let bounds = Rectangle::new(
                    iced::Point::new(item.x, tab_top),
                    Size::new(item.width, tab_height),
                );
                Some(BarItem::Tab {
                    id: tab.id,
                    label: source.tab_title(tab),
                    description: describe(state, tab, source),
                    selected: index == state.active,
                    close: Rectangle {
                        x: bounds.x + bounds.width - CLOSE_INSET - CLOSE_WIDTH,
                        width: CLOSE_WIDTH,
                        ..bounds
                    },
                    bounds,
                })
            }
            Item::Chip(id) => {
                let group = state.group(id)?;
                let tabs = state.run(id).map_or(0, |run| run.len());
                let noun = if tabs == 1 { "tab" } else { "tabs" };
                let mut label = format!("{}, {tabs} {noun}", group_name(state, id));
                if group.collapsed {
                    label.push_str(", collapsed");
                }
                Some(BarItem::Chip {
                    id,
                    label,
                    expanded: !group.collapsed,
                    bounds: Rectangle::new(
                        iced::Point::new(item.x, band.y + chip_top()),
                        Size::new(item.width, TAB_BAR_HEIGHT - 2.0 * chip_top()),
                    ),
                })
            }
        })
        .collect();
    Bar {
        bounds: band,
        items,
    }
}

/// "Build group", or after its colour for a group with no name.
fn group_name(state: &WindowState, id: GroupId) -> String {
    match state.group(id) {
        Some(group) => match group.label() {
            Some(name) => format!("{name} group"),
            None => format!("{:?} group", group.color),
        },
        None => "group".to_owned(),
    }
}

/// What a tab's badges say: its group, who watches, new activity and broadcasting.
fn describe(state: &WindowState, tab: &Tab, source: &impl Source) -> String {
    let watchers = source.watchers(tab);
    [
        tab.group.map(|id| group_name(state, id)),
        (watchers > 0).then(|| format!("{watchers} watching")),
        source.marked(tab).then(|| "new activity".to_owned()),
        tab.broadcast.then(|| "broadcasting".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// The tab's panes with their places, in reading order: top to bottom, then left to
/// right. A zoomed pane is the only one shown.
pub fn regions(tab: &Tab, body: Rectangle) -> Vec<(PaneId, Rectangle)> {
    let regions: Vec<_> = match tab.grid.maximized() {
        Some(handle) => vec![(handle, Rectangle::with_size(body.size()))],
        None => tab
            .grid
            .layout()
            .pane_regions(
                crate::dividers::SPACING,
                crate::dividers::MIN_PANE_SIZE,
                body.size(),
            )
            .into_iter()
            .collect(),
    };
    let mut placed: Vec<(PaneId, Rectangle)> = regions
        .into_iter()
        .filter_map(|(handle, region)| {
            let pane = *tab.grid.get(handle)?;
            let region = Rectangle {
                x: region.x + body.x,
                y: region.y + body.y,
                ..region
            };
            Some((pane, region))
        })
        .collect();
    placed.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    placed
}

/// `peri agents` floating over the window, as chrome.rs lays its card out, inside the
/// card's padding.
fn floating_bounds(window: Size) -> Rectangle {
    const PADDING: f32 = 2.0;
    let width = (window.width * 0.86).min(1200.0);
    let height = (window.height * 0.8).max(200.0);
    Rectangle {
        x: (window.width - width) / 2.0 + PADDING,
        y: (window.height - height) / 2.0 + PADDING,
        width: width - 2.0 * PADDING,
        height: height - 2.0 * PADDING,
    }
}
