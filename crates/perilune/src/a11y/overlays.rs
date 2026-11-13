//! Nodes for what shows over a window and beside its panes: the palette as a dialog
//! with a search field and a list of options, confirmations with their buttons, prompts'
//! fields, the files sidebar as a tree, the agents sidebar as a list, the notice, pane
//! cards as status with their buttons, and a drawn menu with its choices.

use iced::Rectangle;
use perilune_a11y::accesskit::{Action, Node, NodeId, Rect, Role};
use perilune_a11y::ids;

use super::extras::{Card, Extras, Files};

/// The nodes `extras` add to a window: those that go straight under it, the cards that
/// go after their panes, and the node that takes the keyboard, if any of them does.
pub struct Added {
    pub children: Vec<NodeId>,
    pub cards: Vec<(u64, NodeId)>,
    pub focus: Option<NodeId>,
}

/// Focus goes to the palette's field, a confirmation's button or a prompt's field while
/// one is open, and to the selected files row while the sidebar has the keyboard.
pub fn add(extras: &Extras, nodes: &mut Vec<(NodeId, Node)>) -> Added {
    let mut children = Vec::new();
    let mut focus = None;
    if let Some(files) = &extras.files {
        children.push(ids::FILES);
        let selected = files_tree(files, nodes);
        if files.focused {
            focus = selected;
        }
    }
    if let Some(agents) = &extras.agents {
        children.push(ids::AGENTS);
        let rows: Vec<NodeId> = agents
            .rows
            .iter()
            .map(|(words, opens, key)| {
                let id = ids::agent_row(*key);
                let mut row = Node::new(Role::ListItem);
                row.set_label(words.as_str());
                if *opens {
                    row.add_action(Action::Click);
                }
                nodes.push((id, row));
                id
            })
            .collect();
        let mut list = Node::new(Role::List);
        list.set_label("Agents");
        list.set_bounds(rect(agents.bounds));
        list.set_children(rows);
        nodes.push((ids::AGENTS, list));
    }
    if let Some(notice) = &extras.notice {
        children.push(ids::NOTICE);
        let mut buttons = Vec::new();
        if let Some(action) = &notice.action {
            buttons.push(button(ids::notice_button(0), action, nodes));
        }
        buttons.push(button(ids::notice_button(1), "Dismiss", nodes));
        let mut status = Node::new(Role::Status);
        status.set_label(notice.text.as_str());
        status.set_bounds(rect(notice.bounds));
        status.set_children(buttons);
        nodes.push((ids::NOTICE, status));
    }
    if let Some(prompt) = &extras.prompt {
        children.push(ids::PROMPT);
        let role = if prompt.search {
            Role::SearchInput
        } else {
            Role::TextInput
        };
        let mut field = Node::new(role);
        field.set_label(prompt.label.as_str());
        field.set_value(prompt.value.as_str());
        field.set_bounds(rect(prompt.bounds));
        field.add_action(Action::Focus);
        nodes.push((ids::PROMPT, field));
        focus = Some(ids::PROMPT);
    }
    if let Some(dialog) = &extras.dialog {
        children.push(ids::DIALOG);
        let cancel = button(ids::dialog_button(1), &dialog.cancel, nodes);
        let confirm = button(ids::dialog_button(0), &dialog.confirm, nodes);
        let mut node = Node::new(Role::Dialog);
        node.set_label(dialog.title.as_str());
        node.set_description(dialog.detail.as_str());
        node.set_modal();
        node.set_bounds(rect(dialog.bounds));
        node.set_children([cancel, confirm]);
        nodes.push((ids::DIALOG, node));
        focus = Some(confirm);
    }
    if let Some(palette) = &extras.palette {
        children.push(ids::PALETTE);
        let options: Vec<NodeId> = palette
            .options
            .iter()
            .enumerate()
            .map(|(row, (label, detail, key))| {
                let id = ids::palette_option(*key);
                let mut option = Node::new(Role::ListBoxOption);
                option.set_label(label.as_str());
                if !detail.is_empty() {
                    option.set_description(detail.as_str());
                }
                option.set_selected(row == palette.selected);
                option.add_action(Action::Click);
                option.add_action(Action::Focus);
                nodes.push((id, option));
                id
            })
            .collect();
        let selected = options.get(palette.selected).copied();
        let mut list = Node::new(Role::ListBox);
        list.set_children(options);
        nodes.push((ids::PALETTE_LIST, list));
        let mut field = Node::new(Role::SearchInput);
        field.set_label(palette.label.as_str());
        field.set_value(palette.query.as_str());
        field.set_controls([ids::PALETTE_LIST]);
        if let Some(selected) = selected {
            field.set_active_descendant(selected);
        }
        field.add_action(Action::Focus);
        nodes.push((ids::PALETTE_INPUT, field));
        let mut node = Node::new(Role::Dialog);
        node.set_label("Command palette");
        node.set_modal();
        node.set_bounds(rect(palette.bounds));
        node.set_children([ids::PALETTE_INPUT, ids::PALETTE_LIST]);
        nodes.push((ids::PALETTE, node));
        focus = Some(ids::PALETTE_INPUT);
    }
    // A menu takes the keyboard from whatever it opened over: onto the choice the arrows
    // are on, or the menu itself until they move.
    if let Some(menu) = &extras.menu {
        children.push(ids::MENU);
        let items: Vec<NodeId> = menu
            .choices
            .iter()
            .map(|choice| {
                let id = ids::menu_item(choice.line);
                let mut item = Node::new(Role::MenuItem);
                item.set_label(choice.label.as_str());
                if let Some(under) = &choice.under {
                    item.set_description(under.as_str());
                }
                item.add_action(Action::Click);
                item.add_action(Action::Focus);
                nodes.push((id, item));
                id
            })
            .collect();
        let on = menu.choices.iter().position(|choice| choice.selected);
        focus = Some(
            on.and_then(|on| items.get(on).copied())
                .unwrap_or(ids::MENU),
        );
        let mut node = Node::new(Role::Menu);
        node.set_bounds(rect(menu.bounds));
        node.set_children(items);
        nodes.push((ids::MENU, node));
    }
    let cards = extras
        .cards
        .iter()
        .map(|card| (card.pane, status_card(card, nodes)))
        .collect();
    Added {
        children,
        cards,
        focus,
    }
}

/// The files sidebar as a tree of rows, returning the selected row the keyboard is on.
fn files_tree(files: &Files, nodes: &mut Vec<(NodeId, Node)>) -> Option<NodeId> {
    let mut rows = Vec::with_capacity(files.rows.len());
    let mut met = std::collections::HashSet::with_capacity(files.rows.len());
    let mut cursor = None;
    for (index, row) in files.rows.iter().enumerate() {
        // A note in place of a folder's contents has no path, so it goes by its place.
        let id = match row.hash {
            Some(hash) => ids::files_row(hash),
            None => ids::files_row(u64::MAX - index as u64),
        };
        if !met.insert(id) {
            continue;
        }
        let mut node = Node::new(Role::TreeItem);
        node.set_label(row.name.as_str());
        node.set_level(row.depth + 1);
        node.set_selected(row.selected);
        if let Some(expanded) = row.expanded {
            node.set_expanded(expanded);
        }
        node.set_bounds(rect(row.bounds));
        if row.hash.is_some() {
            node.add_action(Action::Click);
            node.add_action(Action::ShowContextMenu);
        }
        if row.hash.is_some() && row.hash == files.cursor {
            cursor = Some(id);
        }
        nodes.push((id, node));
        rows.push(id);
    }
    let mut tree = Node::new(Role::Tree);
    tree.set_label(files.label.as_str());
    tree.set_bounds(rect(files.bounds));
    tree.set_children(rows);
    nodes.push((ids::FILES, tree));
    cursor
}

/// A card as status, its lines its words, with its buttons. Its countdown is no live
/// region; what changes is said once, as news.
fn status_card(card: &Card, nodes: &mut Vec<(NodeId, Node)>) -> NodeId {
    let id = ids::card(card.pane);
    let buttons: Vec<NodeId> = card
        .buttons
        .iter()
        .enumerate()
        .map(|(index, label)| button(ids::card_button(card.pane, index as u64), label, nodes))
        .collect();
    let mut status = Node::new(Role::Status);
    status.set_label(card.lines.join(" "));
    status.set_bounds(rect(card.bounds));
    status.set_children(buttons);
    nodes.push((id, status));
    id
}

fn button(id: NodeId, label: &str, nodes: &mut Vec<(NodeId, Node)>) -> NodeId {
    let mut node = Node::new(Role::Button);
    node.set_label(label);
    node.add_action(Action::Click);
    nodes.push((id, node));
    id
}

pub fn rect(bounds: Rectangle) -> Rect {
    Rect {
        x0: f64::from(bounds.x),
        y0: f64::from(bounds.y),
        x1: f64::from(bounds.x + bounds.width),
        y1: f64::from(bounds.y + bounds.height),
    }
}
