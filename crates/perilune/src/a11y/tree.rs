//! The tree a window shows a screen reader, built from its scene: the window, titled as
//! the app titles it, holding the tab bar's tabs and chips, the front tab's panes as
//! terminals reading their text, a floating pane, and the latest announcement.

use std::collections::{HashMap, HashSet};

use iced::Rectangle;
use perilune_a11y::accesskit::{Action, Affine, Node, NodeId, Rect, Role};
use perilune_a11y::ids;
use perilune_a11y::text::{self, Runs};

use super::pane::PaneText;
use super::scene::{Bar, BarItem, Placed, Scene};
use crate::pane::PaneId;

/// A whole tree, and the node with the keyboard.
#[derive(Debug, Clone)]
pub struct Built {
    pub nodes: Vec<(NodeId, Node)>,
    pub focus: NodeId,
}

/// The window's whole tree. `texts` holds each pane's text, and the announcement comes
/// last, after everything it speaks of. A node only ever has one parent, which a screen
/// reader's tree insists on, so anything met twice is left out the second time.
#[cfg(test)]
pub fn build(
    scene: &Scene,
    texts: &HashMap<PaneId, PaneText>,
    announcement: Option<&(NodeId, Node)>,
) -> Built {
    build_as(scene, texts, announcement, false)
}

/// As `build`, with each pane's terminal held in a group named after the pane when
/// `grouped`. Focus is where it lands of its own accord, on the terminal.
pub fn build_as(
    scene: &Scene,
    texts: &HashMap<PaneId, PaneText>,
    announcement: Option<&(NodeId, Node)>,
    grouped: bool,
) -> Built {
    let mut nodes = Vec::new();
    let mut children = Vec::new();
    let mut met = HashSet::new();
    let added = super::overlays::add(&scene.extras, &mut nodes);
    let card_of = |pane: PaneId| {
        added
            .cards
            .iter()
            .find(|(card, _)| *card == pane)
            .map(|(_, id)| *id)
    };
    if let Some(bar) = &scene.bar {
        children.push(ids::TAB_LIST);
        tab_list(bar, &mut met, &mut nodes);
    }
    children.push(ids::TAB_PANEL);
    // Each pane's card follows its terminal.
    let terminals = scene
        .panel
        .panes
        .iter()
        .filter(|placed| met.insert(ids::terminal(placed.pane)))
        .flat_map(|placed| {
            let terminal = terminal(placed, texts, grouped, &mut nodes);
            [Some(terminal), card_of(placed.pane)]
        })
        .flatten()
        .collect::<Vec<_>>();
    let mut panel = Node::new(Role::TabPanel);
    panel.set_label(scene.panel.label.as_str());
    panel.set_bounds(rect(scene.panel.bounds));
    panel.set_children(terminals);
    nodes.push((ids::TAB_PANEL, panel));
    if let Some(floating) = scene
        .floating
        .as_ref()
        .filter(|floating| met.insert(ids::terminal(floating.pane)))
    {
        children.push(terminal(floating, texts, grouped, &mut nodes));
        children.extend(card_of(floating.pane));
    }
    children.extend(added.children);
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
    let focus = added.focus.unwrap_or_else(|| {
        scene
            .focused
            .filter(|pane| scene.shows(*pane))
            .map_or(ids::WINDOW, ids::terminal)
    });
    Built { nodes, focus }
}

/// A pane's terminal with its runs, held in a group when `grouped`, returning the id of
/// the outermost.
fn terminal(
    placed: &Placed,
    texts: &HashMap<PaneId, PaneText>,
    grouped: bool,
    nodes: &mut Vec<(NodeId, Node)>,
) -> NodeId {
    static NONE: Runs = Runs {
        nodes: Vec::new(),
        caret: None,
        selection: None,
    };
    let id = ids::terminal(placed.pane);
    let text = texts.get(&placed.pane);
    let runs = text.map_or(&NONE, |text| &text.runs);
    let mut node = text::terminal(&placed.label, rect(placed.bounds), runs);
    let copying = text.is_some_and(|text| text.copying);
    let description = match (copying, placed.description.is_empty()) {
        (true, true) => "copy mode".to_owned(),
        (true, false) => format!("copy mode, {}", placed.description),
        (false, _) => placed.description.clone(),
    };
    if !description.is_empty() {
        node.set_description(description.as_str());
    }
    node.add_action(Action::Focus);
    nodes.push((id, node));
    nodes.extend(runs.nodes.iter().cloned());
    if !grouped {
        return id;
    }
    let mut group = Node::new(Role::Group);
    group.set_label(placed.label.as_str());
    if !description.is_empty() {
        group.set_description(description);
    }
    group.set_bounds(rect(placed.bounds));
    group.set_children([id]);
    group.add_action(Action::Focus);
    nodes.push((ids::pane(placed.pane), group));
    ids::pane(placed.pane)
}

fn tab_list(bar: &Bar, met: &mut HashSet<NodeId>, nodes: &mut Vec<(NodeId, Node)>) {
    let mut children = Vec::with_capacity(bar.items.len());
    for item in &bar.items {
        let id = match item {
            BarItem::Tab { id, .. } => ids::tab(id.get()),
            BarItem::Chip { id, .. } => ids::chip(id.get()),
        };
        if !met.insert(id) {
            continue;
        }
        match item {
            BarItem::Tab {
                id,
                label,
                description,
                selected,
                bounds,
                close,
            } => {
                let tab = id.get();
                let mut button = Node::new(Role::Button);
                button.set_label("Close tab");
                button.set_bounds(rect(*close));
                button.add_action(Action::Click);
                nodes.push((ids::close_tab(tab), button));
                let mut node = Node::new(Role::Tab);
                node.set_label(label.as_str());
                if !description.is_empty() {
                    node.set_description(description.as_str());
                }
                node.set_selected(*selected);
                node.set_bounds(rect(*bounds));
                node.add_action(Action::Click);
                node.add_action(Action::ShowContextMenu);
                node.set_children([ids::close_tab(tab)]);
                nodes.push((ids::tab(tab), node));
                children.push(ids::tab(tab));
            }
            BarItem::Chip {
                id,
                label,
                expanded,
                bounds,
            } => {
                let mut node = Node::new(Role::Button);
                node.set_label(label.as_str());
                node.set_expanded(*expanded);
                node.set_bounds(rect(*bounds));
                node.add_action(Action::Click);
                node.add_action(Action::ShowContextMenu);
                nodes.push((ids::chip(id.get()), node));
                children.push(ids::chip(id.get()));
            }
        }
    }
    let mut list = Node::new(Role::TabList);
    list.set_bounds(rect(bar.bounds));
    list.set_children(children);
    nodes.push((ids::TAB_LIST, list));
}

fn rect(bounds: Rectangle) -> Rect {
    Rect {
        x0: f64::from(bounds.x),
        y0: f64::from(bounds.y),
        x1: f64::from(bounds.x + bounds.width),
        y1: f64::from(bounds.y + bounds.height),
    }
}
