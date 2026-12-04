//! Windows, their tabs and the split layout inside each tab.

use std::sync::atomic::{AtomicU64, Ordering};

use iced::widget::pane_grid::{self, Axis, Direction};
use iced::{Size, window};
use perilune_proto::WinSize;

use crate::layout::SavedNode;
use crate::pane::PaneId;

/// A tab's own id, which it keeps wherever it moves; tabs are otherwise known by place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(u64);

impl TabId {
    fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

pub struct Tab {
    pub id: TabId,
    pub grid: pane_grid::State<PaneId>,
    pub focus: pane_grid::Pane,
    /// The pane zoomed while a `peri` panel in it is open.
    panel_zoom: Option<pane_grid::Pane>,
    /// Input typed in any pane goes to every pane of the tab. Never saved.
    pub broadcast: bool,
    /// Shown instead of the focused pane's title, when given.
    pub name: Option<String>,
    pub group: Option<crate::groups::GroupId>,
}

/// The side of a pane something is dropped against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Tab {
    pub fn new(pane: PaneId) -> Self {
        let (grid, focus) = pane_grid::State::new(pane);
        Self {
            id: TabId::fresh(),
            grid,
            focus,
            panel_zoom: None,
            broadcast: false,
            name: None,
            group: None,
        }
    }

    pub fn from_configuration(configuration: pane_grid::Configuration<PaneId>) -> Option<Self> {
        let grid = pane_grid::State::with_configuration(configuration);
        let focus = *grid.iter().next()?.0;
        Some(Self {
            id: TabId::fresh(),
            grid,
            focus,
            panel_zoom: None,
            broadcast: false,
            name: None,
            group: None,
        })
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.grid.get(self.focus).copied()
    }

    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.grid.iter().map(|(_, id)| *id)
    }

    pub fn split(&mut self, axis: Axis, pane: PaneId) -> Option<pane_grid::Pane> {
        let (created, _) = self.grid.split(axis, self.focus, pane)?;
        self.grid.restore();
        self.focus = created;
        Some(created)
    }

    /// Removes a pane; returns false when it was the last one and the tab should close.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        let Some(handle) = self.handle_of(pane) else {
            return true;
        };
        if self.grid.len() == 1 {
            return false;
        }
        if let Some((_, sibling)) = self.grid.close(handle)
            && self.focus == handle
        {
            self.focus = sibling;
        }
        true
    }

    pub fn handle_of(&self, pane: PaneId) -> Option<pane_grid::Pane> {
        self.grid
            .iter()
            .find(|(_, id)| **id == pane)
            .map(|(handle, _)| *handle)
    }

    pub fn focus_towards(&mut self, direction: Direction) {
        if let Some(next) = self.grid.adjacent(self.focus, direction) {
            self.focus = next;
        }
    }

    /// Moves the divider nearest the focused pane, on the axis the direction implies.
    pub fn nudge_divider(&mut self, direction: Direction) {
        let (axis, step) = match direction {
            Direction::Left => (Axis::Vertical, -RESIZE_STEP),
            Direction::Right => (Axis::Vertical, RESIZE_STEP),
            Direction::Up => (Axis::Horizontal, -RESIZE_STEP),
            Direction::Down => (Axis::Horizontal, RESIZE_STEP),
        };
        if let Some((split, ratio)) = nearest_split(self.grid.layout(), self.focus, axis) {
            self.grid.resize(split, (ratio + step).clamp(0.1, 0.9));
        }
    }

    /// Splits `target` and puts `pane` on the given side of it, focused.
    pub fn insert_beside(&mut self, target: pane_grid::Pane, edge: Edge, pane: PaneId) -> bool {
        let axis = match edge {
            Edge::Left | Edge::Right => Axis::Vertical,
            Edge::Top | Edge::Bottom => Axis::Horizontal,
        };
        let Some((created, _)) = self.grid.split(axis, target, pane) else {
            return false;
        };
        if matches!(edge, Edge::Left | Edge::Top) {
            self.grid.swap(created, target);
        }
        self.grid.restore();
        self.focus = created;
        true
    }

    /// Takes a pane out of this tab without ending it; false when it is the only pane.
    pub fn detach_pane(&mut self, pane: PaneId) -> bool {
        self.grid.len() > 1 && self.remove(pane)
    }

    pub fn toggle_zoom(&mut self) {
        if self.grid.maximized().is_some() {
            self.grid.restore();
        } else if self.grid.len() > 1 {
            self.grid.maximize(self.focus);
        }
    }

    /// Gives a `peri` panel opened in the focused pane the whole tab, unless the pane is
    /// alone or a pane is zoomed already.
    pub fn zoom_for_panel(&mut self, pane: PaneId) {
        if self.focused_pane() != Some(pane)
            || self.grid.len() < 2
            || self.grid.maximized().is_some()
        {
            return;
        }
        self.grid.maximize(self.focus);
        self.panel_zoom = Some(self.focus);
    }

    /// Brings the split back once the panel that zoomed it closes, unless it was put
    /// back by hand meanwhile.
    pub fn unzoom_after_panel(&mut self, pane: PaneId) {
        let Some(zoomed) = self
            .panel_zoom
            .filter(|&zoomed| self.handle_of(pane) == Some(zoomed))
        else {
            return;
        };
        self.panel_zoom = None;
        if self.grid.maximized() == Some(zoomed) {
            self.grid.restore();
        }
    }
}

pub struct WindowState {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub scale: f32,
    pub focused: bool,
    pub size: Size,
    pub cell: Size,
    /// Content extends under the macOS title bar, so this much stays clear at the top.
    pub titlebar: f32,
    pub agents_sidebar: bool,
    /// The files sidebar down the left, when open.
    pub files: Option<crate::files::FilesPanel>,
    /// `peri agents` floating over the window, which takes the keyboard while open.
    pub floating: Option<PaneId>,
    /// Sidebars put away while a full-screen program shows.
    pub tui: crate::tui::Tui,
    /// The window's tab groups, each holding tabs that sit side by side.
    pub groups: Vec<crate::groups::Group>,
}

/// A grid of `columns` by `rows` cells of `cell` points, with its size in pixels at `scale`,
/// as a pane reports it.
pub fn grid_size(columns: u16, rows: u16, cell: Size, scale: f32) -> WinSize {
    let pixels = |cells: u16, size: f32| (f32::from(cells) * size * scale).round() as u16;
    WinSize {
        cols: columns,
        rows,
        pixel_width: pixels(columns, cell.width),
        pixel_height: pixels(rows, cell.height),
    }
}

/// The usual macOS title bar height, until the window reports its own.
const DEFAULT_TITLEBAR: f32 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

impl WindowState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            scale: 1.0,
            focused: true,
            size: Size::new(960.0, 640.0),
            cell: Size::new(8.0, 16.0),
            titlebar: DEFAULT_TITLEBAR,
            agents_sidebar: false,
            files: None,
            floating: None,
            tui: crate::tui::Tui::default(),
            groups: Vec::new(),
        }
    }

    /// The grid a pane filling the window gets, with `padding` around it.
    pub fn estimated_grid(&self, padding: f32) -> WinSize {
        self.pane_grid(self.pane_area(), padding)
    }

    /// The grid each pane of a restored `node` gets once laid out, in the order its panes
    /// start.
    pub fn restored_grids(&self, node: &SavedNode, padding: f32) -> Vec<WinSize> {
        crate::layout::pane_sizes(node, self.pane_area())
            .into_iter()
            .map(|region| self.pane_grid(region, padding))
            .collect()
    }

    /// The space under the bars and between the sidebars that the panes split.
    fn pane_area(&self) -> Size {
        let (left, right) = self.sidebar_widths();
        let chrome = crate::chrome::TAB_BAR_HEIGHT + self.titlebar;
        Size::new(self.size.width - left - right, self.size.height - chrome)
    }

    /// The grid of a pane laid out in `region`, counted as the terminal view counts it.
    fn pane_grid(&self, region: Size, padding: f32) -> WinSize {
        let (columns, rows) = crate::terminal_view::grid_size(region, self.cell, padding);
        grid_size(columns, rows, self.cell, self.scale)
    }

    /// Widths of the sidebars open on the left (files) and right (agents).
    pub fn sidebar_widths(&self) -> (f32, f32) {
        let left = if self.files.is_some() {
            crate::files::WIDTH
        } else {
            0.0
        };
        let right = if self.agents_sidebar {
            crate::agents_sidebar::WIDTH
        } else {
            0.0
        };
        (left, right)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.floating
            .or_else(|| self.active_tab().and_then(Tab::focused_pane))
    }

    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.tabs.iter().flat_map(Tab::panes)
    }

    pub fn locate(&self, pane: PaneId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.handle_of(pane).is_some())
    }

    /// The panes input meant for `pane` goes to: every pane of its tab while that tab
    /// broadcasts, otherwise `pane` alone. Nothing broadcasts while a pane floats.
    pub fn input_targets(&self, pane: PaneId) -> Vec<PaneId> {
        self.locate(pane)
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| tab.broadcast && self.floating.is_none())
            .map_or_else(|| vec![pane], |tab| tab.panes().collect())
    }

    pub fn add_tab(&mut self, pane: PaneId) {
        self.insert_tab(Tab::new(pane));
    }

    /// Puts `tab` after the active tab, or after its group, and selects it; returns
    /// where it went.
    pub fn insert_tab(&mut self, tab: Tab) -> usize {
        let at = self.new_tab_place();
        self.tabs.insert(at, tab);
        self.active = at;
        at
    }

    pub fn close_tab(&mut self, index: usize) -> Option<Tab> {
        (index < self.tabs.len()).then(|| {
            let front = index == self.active;
            let tab = self.tabs.remove(index);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            } else if index < self.active {
                self.active -= 1;
            }
            self.prune_groups();
            if front {
                self.settle_active();
            }
            tab
        })
    }

    /// Moves the focused pane of tab `from` beside `target` in the active tab. A tab
    /// left empty closes; its session lives on in the pane that moved.
    pub fn move_tab_pane(&mut self, from: usize, target: pane_grid::Pane, edge: Edge) -> bool {
        if from == self.active || from >= self.tabs.len() {
            return false;
        }
        let active = self.active;
        if self.tabs[active].grid.get(target).is_none() {
            return false;
        }
        let Some(pane) = self.tabs[from].focused_pane() else {
            return false;
        };
        if !self.tabs[active].insert_beside(target, edge, pane) {
            return false;
        }
        if !self.tabs[from].remove(pane) {
            self.close_tab(from);
        }
        true
    }

    /// Turns broadcast input on or off for the active tab, unless a floating pane is open.
    pub fn toggle_broadcast(&mut self) {
        if self.floating.is_some() {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.broadcast = !tab.broadcast;
        }
    }

    /// Brings a tab to the front, unfolding its group.
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
            self.reveal_active();
        }
    }

    /// The next or previous tab in sight, past tabs folded away in their group.
    pub fn cycle(&mut self, forward: bool) {
        let count = self.tabs.len();
        if count < 2 {
            return;
        }
        let step = |index: usize| {
            if forward {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }
        };
        let mut next = step(self.active);
        while next != self.active {
            if self.shown(next) {
                self.active = next;
                return;
            }
            next = step(next);
        }
    }
}

const RESIZE_STEP: f32 = 0.05;

fn nearest_split(
    node: &pane_grid::Node,
    target: pane_grid::Pane,
    axis: Axis,
) -> Option<(pane_grid::Split, f32)> {
    let pane_grid::Node::Split {
        id,
        axis: split_axis,
        ratio,
        a,
        b,
    } = node
    else {
        return None;
    };
    let inner = [a, b]
        .into_iter()
        .filter(|child| child.pane_handles().contains(&target))
        .find_map(|child| nearest_split(child, target, axis));
    inner.or_else(|| {
        (*split_axis == axis && node.pane_handles().contains(&target)).then_some((*id, *ratio))
    })
}

trait PaneHandles {
    fn pane_handles(&self) -> Vec<pane_grid::Pane>;
}

impl PaneHandles for pane_grid::Node {
    fn pane_handles(&self) -> Vec<pane_grid::Pane> {
        match self {
            pane_grid::Node::Pane(pane) => vec![*pane],
            pane_grid::Node::Split { a, b, .. } => [a.pane_handles(), b.pane_handles()].concat(),
        }
    }
}

pub fn axis_for_split_right() -> Axis {
    Axis::Vertical
}

pub fn axis_for_split_down() -> Axis {
    Axis::Horizontal
}

pub fn find_window<'a>(
    windows: impl Iterator<Item = (&'a window::Id, &'a WindowState)>,
    pane: PaneId,
) -> Option<(window::Id, usize)> {
    windows
        .into_iter()
        .find_map(|(id, state)| state.locate(pane).map(|tab| (*id, tab)))
}

/// The window showing a pane, in a tab or floating over it.
pub fn window_of<'a>(
    windows: impl Iterator<Item = (&'a window::Id, &'a WindowState)>,
    pane: PaneId,
) -> Option<window::Id> {
    windows
        .into_iter()
        .find(|(_, state)| state.floating == Some(pane) || state.locate(pane).is_some())
        .map(|(id, _)| *id)
}

/// The panes input meant for `pane` goes to, in whichever window holds it.
pub fn input_targets<'a>(
    windows: impl Iterator<Item = (&'a window::Id, &'a WindowState)>,
    pane: PaneId,
) -> Vec<PaneId> {
    windows
        .into_iter()
        .find(|(_, state)| state.locate(pane).is_some())
        .map_or_else(|| vec![pane], |(_, state)| state.input_targets(pane))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_estimates_the_grid_its_layout_reports_with_its_pixels() {
        let mut state = WindowState::new();
        state.scale = 2.0;
        state.cell = Size::new(8.0, 15.5);
        state.titlebar = 28.0; // macOS's; none elsewhere.
        // 960 by 640, less 8 of padding each side, the tab bar and the title bar.
        assert_eq!(
            state.estimated_grid(8.0),
            WinSize {
                cols: 118,
                rows: 36,
                pixel_width: 1888,
                pixel_height: 1116,
            }
        );
    }

    #[test]
    fn a_restored_split_starts_each_pane_at_the_grid_its_region_reports() {
        let mut state = WindowState::new();
        state.scale = 2.0;
        state.cell = Size::new(8.0, 15.5);
        state.titlebar = 28.0; // macOS's; none elsewhere.
        let pane = || {
            Box::new(SavedNode::Pane {
                session: None,
                cwd: None,
                host: None,
                owner: None,
                name: None,
                watches: None,
            })
        };
        let node = SavedNode::Split {
            vertical: true,
            ratio: 0.33,
            first: pane(),
            second: Box::new(SavedNode::Split {
                vertical: false,
                ratio: 0.333,
                first: pane(),
                second: pane(),
            }),
        };
        // The 960 by 580 under the bars splits 315 | 3 | 642 across, and the right side's
        // 580 splits 192 | 3 | 385 down, each less 8 of padding a side.
        let grid = |cols: u16, rows: u16| WinSize {
            cols,
            rows,
            pixel_width: cols * 16,
            pixel_height: rows * 31,
        };
        assert_eq!(
            state.restored_grids(&node, 8.0),
            [grid(37, 36), grid(78, 11), grid(78, 23)]
        );
    }

    #[test]
    fn a_floating_pane_takes_the_keyboard_while_open() {
        let mut state = WindowState::new();
        state.add_tab(1);
        assert_eq!(state.focused_pane(), Some(1));
        state.floating = Some(9);
        assert_eq!(state.focused_pane(), Some(9));
        let id = window::Id::unique();
        let windows = [(id, state)];
        let all = || windows.iter().map(|(id, state)| (id, state));
        assert_eq!(window_of(all(), 9), Some(id), "floating");
        assert_eq!(window_of(all(), 1), Some(id), "in a tab");
        assert_eq!(window_of(all(), 2), None);
    }

    #[test]
    fn splitting_focuses_the_new_pane_and_closing_refocuses_a_sibling() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        assert_eq!(tab.focused_pane(), Some(2));
        assert!(tab.remove(2));
        assert_eq!(tab.focused_pane(), Some(1));
        assert!(!tab.remove(1), "the last pane closes its tab");
    }

    #[test]
    fn a_panel_in_a_split_gets_the_whole_tab_until_it_closes() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        tab.zoom_for_panel(2);
        assert_eq!(tab.grid.maximized(), tab.handle_of(2));
        tab.unzoom_after_panel(1);
        assert_eq!(
            tab.grid.maximized(),
            tab.handle_of(2),
            "another pane's panel"
        );
        tab.unzoom_after_panel(2);
        assert_eq!(tab.grid.maximized(), None);
    }

    #[test]
    fn a_panel_leaves_a_lone_pane_a_pane_out_of_focus_and_a_zoom_by_hand() {
        let mut tab = Tab::new(1);
        tab.zoom_for_panel(1);
        assert_eq!(tab.grid.maximized(), None, "alone");
        tab.split(axis_for_split_right(), 2).unwrap();
        tab.zoom_for_panel(1);
        assert_eq!(tab.grid.maximized(), None, "not focused");
        tab.toggle_zoom();
        tab.zoom_for_panel(2);
        tab.unzoom_after_panel(2);
        assert_eq!(tab.grid.maximized(), tab.handle_of(2), "zoomed by hand");
    }

    #[test]
    fn a_split_put_back_by_hand_meanwhile_stays_put() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        tab.zoom_for_panel(2);
        tab.toggle_zoom();
        tab.unzoom_after_panel(2);
        assert_eq!(tab.grid.maximized(), None);
        tab.toggle_zoom();
        tab.unzoom_after_panel(2);
        assert_eq!(
            tab.grid.maximized(),
            tab.handle_of(2),
            "the panel is long gone"
        );
    }

    #[test]
    fn dropping_a_tab_beside_a_pane_splits_it_and_closes_the_emptied_tab() {
        let mut window = WindowState::new();
        window.tabs.push(Tab::new(1));
        window.tabs.push(Tab::new(2));
        window.active = 1;
        let target = window.tabs[1].handle_of(2).unwrap();
        assert!(window.move_tab_pane(0, target, Edge::Left));
        assert_eq!(window.tabs.len(), 1);
        assert_eq!(window.active, 0);
        let tab = &window.tabs[0];
        assert_eq!(tab.focused_pane(), Some(1));
        let regions = tab
            .grid
            .layout()
            .pane_regions(0.0, 0.0, Size::new(100.0, 100.0));
        let left = regions[&tab.handle_of(1).unwrap()];
        let right = regions[&tab.handle_of(2).unwrap()];
        assert!(left.x < right.x, "the dropped pane went to the left");
    }

    #[test]
    fn a_tab_with_several_panes_gives_up_only_its_focused_one() {
        let mut window = WindowState::new();
        let mut source = Tab::new(1);
        source.split(axis_for_split_right(), 3).unwrap();
        window.tabs.push(source);
        window.tabs.push(Tab::new(2));
        window.active = 1;
        let target = window.tabs[1].handle_of(2).unwrap();
        assert!(window.move_tab_pane(0, target, Edge::Bottom));
        assert_eq!(window.tabs.len(), 2);
        assert_eq!(window.tabs[0].panes().collect::<Vec<_>>(), [1]);
        assert!(window.tabs[1].handle_of(3).is_some());
        assert!(
            !window.move_tab_pane(1, target, Edge::Top),
            "the active tab cannot drop on itself"
        );
    }

    #[test]
    fn keyboard_resizing_moves_the_nearest_divider() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        let before = nearest_split(tab.grid.layout(), tab.focus, Axis::Vertical)
            .unwrap()
            .1;
        tab.nudge_divider(Direction::Right);
        let after = nearest_split(tab.grid.layout(), tab.focus, Axis::Vertical)
            .unwrap()
            .1;
        assert!((after - before - RESIZE_STEP).abs() < f32::EPSILON);
        tab.nudge_divider(Direction::Up);
        assert!(nearest_split(tab.grid.layout(), tab.focus, Axis::Horizontal).is_none());
    }

    #[test]
    fn a_lone_pane_cannot_be_detached_from_its_tab() {
        let mut tab = Tab::new(1);
        assert!(!tab.detach_pane(1));
        tab.split(axis_for_split_down(), 2).unwrap();
        assert!(tab.detach_pane(2));
        assert_eq!(tab.grid.len(), 1);
    }

    #[test]
    fn closing_tabs_keeps_a_valid_selection() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.add_tab(2);
        window.add_tab(3);
        assert_eq!(window.active, 2);
        window.close_tab(2);
        assert_eq!(window.active, 1);
        window.close_tab(0);
        assert_eq!(window.active, 0);
        assert_eq!(window.focused_pane(), Some(2));
    }

    fn sorted(mut panes: Vec<PaneId>) -> Vec<PaneId> {
        panes.sort_unstable();
        panes
    }

    #[test]
    fn input_reaches_every_pane_of_a_broadcasting_tab_and_no_other() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.tabs[0].split(axis_for_split_right(), 2).unwrap();
        window.add_tab(3);
        assert_eq!(window.input_targets(1), [1], "broadcast off");
        window.select(0);
        window.toggle_broadcast();
        assert_eq!(sorted(window.input_targets(1)), [1, 2]);
        assert_eq!(sorted(window.input_targets(2)), [1, 2]);
        assert_eq!(window.input_targets(3), [3], "another tab");
        window.floating = Some(9);
        assert_eq!(window.input_targets(9), [9], "the floating pane");
        assert_eq!(window.input_targets(1), [1], "behind the floating pane");
    }

    #[test]
    fn input_finds_the_window_of_its_pane() {
        let mut first = WindowState::new();
        first.add_tab(1);
        first.tabs[0].split(axis_for_split_down(), 2).unwrap();
        first.toggle_broadcast();
        let mut second = WindowState::new();
        second.add_tab(3);
        second.tabs[0].split(axis_for_split_down(), 4).unwrap();
        let windows = [
            (window::Id::unique(), first),
            (window::Id::unique(), second),
        ];
        let all = || windows.iter().map(|(id, state)| (id, state));
        assert_eq!(sorted(input_targets(all(), 2)), [1, 2]);
        assert_eq!(input_targets(all(), 4), [4], "a window not broadcasting");
        assert_eq!(input_targets(all(), 7), [7], "a pane in no window");
    }

    #[test]
    fn broadcast_toggles_the_active_tab_alone_and_never_behind_a_floating_pane() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.add_tab(2);
        window.toggle_broadcast();
        assert!(window.tabs[1].broadcast);
        assert!(!window.tabs[0].broadcast, "another tab");
        window.floating = Some(9);
        window.toggle_broadcast();
        assert!(window.tabs[1].broadcast, "held while floating");
        window.floating = None;
        window.toggle_broadcast();
        assert!(!window.tabs[1].broadcast);
        window.toggle_broadcast();
        window.add_tab(3);
        assert!(!window.tabs[2].broadcast, "a new tab starts off");
    }

    #[test]
    fn cycling_wraps_around() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.add_tab(2);
        window.cycle(true);
        assert_eq!(window.active, 0);
        window.cycle(false);
        assert_eq!(window.active, 1);
    }
}
