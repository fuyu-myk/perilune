//! The tree a window shows a screen reader: the window, titled as the app titles it, and
//! the terminal of the pane with the keyboard. Positions are in points from the window's
//! top left, title bar included; the window scales them to pixels.

use iced::{Rectangle, Size, window};
use perilune_a11y::accesskit::{Affine, Node, NodeId, Rect, Role};
use perilune_a11y::ids;
use perilune_a11y::text::{self, Grid, Runs};

use crate::app::App;
use crate::pane::{PaneId, Watching};
use crate::workspace::{Tab, WindowState};

/// A pane's place and name, for its terminal node.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub pane: PaneId,
    pub label: String,
    pub bounds: Rectangle,
    pub grid: Grid,
}

/// What a window shows a screen reader, taken from the app.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub title: String,
    pub size: Size,
    pub scale: f32,
    /// The pane with the keyboard.
    pub focused: Option<Placed>,
}

/// A whole tree, and the node with the keyboard.
#[derive(Debug, Clone)]
pub struct Built {
    pub nodes: Vec<(NodeId, Node)>,
    pub focus: NodeId,
}

pub fn scene(app: &App, window: window::Id) -> Option<Scene> {
    let state = app.windows.get(&window)?;
    let body = app.body_bounds(window, state);
    let padding = f32::from(app.config.app.padding);
    let focused = state.focused_pane().and_then(|id| {
        let pane = app.panes.get(&id)?;
        let fit = pane.watching.as_ref().and_then(Watching::last_fit);
        place(state, body, padding, id, pane.label(), fit)
    });
    Some(Scene {
        title: app.title(window),
        size: state.size,
        scale: state.scale,
        focused,
    })
}

/// Where pane `id` is in the window, named after `label` and its place among the panes.
/// A viewer pane's grid is drawn to `fit` its owner's screen.
pub fn place(
    state: &WindowState,
    body: Rectangle,
    padding: f32,
    id: PaneId,
    label: String,
    fit: Option<crate::viewers::fit::Fit>,
) -> Option<Placed> {
    let (bounds, label) = if state.floating == Some(id) {
        (floating_bounds(state.size), label)
    } else {
        let panes = regions(state.active_tab()?, body);
        let index = panes.iter().position(|(pane, _)| *pane == id)?;
        let label = match panes.len() {
            1 => label,
            count => format!("{label}, pane {} of {count}", index + 1),
        };
        (panes[index].1, label)
    };
    let (grid, cell) = match fit {
        Some(fit) => (fit.within(bounds), fit.cell),
        None => (bounds, state.cell),
    };
    Some(Placed {
        pane: id,
        label,
        bounds,
        grid: Grid {
            x: f64::from(grid.x + padding),
            y: f64::from(grid.y + padding),
            cell_width: f64::from(cell.width),
            cell_height: f64::from(cell.height),
        },
    })
}

/// The front tab's panes with their places, in reading order: top to bottom, then left
/// to right. A zoomed pane is the only one shown.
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

fn rect(bounds: Rectangle) -> Rect {
    Rect {
        x0: f64::from(bounds.x),
        y0: f64::from(bounds.y),
        x1: f64::from(bounds.x + bounds.width),
        y1: f64::from(bounds.y + bounds.height),
    }
}

/// The window's whole tree, with `runs` as the focused pane's text, and the latest
/// announcement last.
pub fn build(scene: &Scene, runs: &Runs, announcement: Option<&(NodeId, Node)>) -> Built {
    let mut nodes = Vec::with_capacity(runs.nodes.len() + 3);
    let mut children = Vec::new();
    let mut focus = ids::WINDOW;
    if let Some(placed) = &scene.focused {
        let id = ids::terminal(placed.pane);
        children.push(id);
        focus = id;
        nodes.push((id, text::terminal(&placed.label, rect(placed.bounds), runs)));
        nodes.extend(runs.nodes.iter().cloned());
    }
    if let Some((id, node)) = announcement {
        children.push(*id);
        nodes.push((*id, node.clone()));
    }
    let mut window = Node::new(Role::Window);
    window.set_label(scene.title.as_str());
    window.set_transform(Affine::scale(f64::from(scene.scale)));
    window.set_bounds(rect(Rectangle::with_size(scene.size)));
    window.set_children(children);
    nodes.push((ids::WINDOW, window));
    Built { nodes, focus }
}
