//! Node ids: the top byte says what kind of thing a node is, the rest which one.

use accesskit::NodeId;

const KIND_SHIFT: u32 = 56;
const ENTITY: u64 = (1 << KIND_SHIFT) - 1;
/// A run's pane takes the bits above its row and chunk. Panes are numbered from 1, so
/// only panes millions apart could share runs, and a window never holds both.
const RUN_PANE: u64 = (1 << 24) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    Window = 1,
    Terminal = 2,
    Run = 3,
    Announcement = 4,
    TabList = 5,
    TabPanel = 6,
    Tab = 7,
    CloseTab = 8,
    Chip = 9,
    Palette = 10,
    PaletteInput = 11,
    PaletteList = 12,
    PaletteOption = 13,
    Dialog = 14,
    DialogButton = 15,
    Prompt = 16,
    Files = 17,
    FilesRow = 18,
    Agents = 19,
    AgentRow = 20,
    Notice = 21,
    NoticeButton = 22,
    Card = 23,
    CardButton = 24,
    Pane = 25,
    Menu = 26,
    MenuItem = 27,
}

/// What a node a screen reader acts on stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Terminal(u64),
    Tab(u64),
    CloseTab(u64),
    Chip(u64),
    PaletteOption(u64),
    /// A dialog's buttons: 0 confirms, 1 cancels.
    DialogButton(u64),
    /// A files row, by the hash of its path.
    FilesRow(u64),
    AgentRow(u64),
    /// The notice's buttons: 0 does what it offers, 1 dismisses it.
    NoticeButton(u64),
    /// A pane card's buttons: the pane, then 0 for its own and 1 for Close.
    CardButton(u64, u64),
    /// A drawn menu's choice, by its line.
    MenuItem(u64),
}

const fn id(kind: Kind, entity: u64) -> NodeId {
    NodeId(((kind as u64) << KIND_SHIFT) | (entity & ENTITY))
}

/// Each window is a tree of its own, so its root is the same in all of them.
pub const WINDOW: NodeId = id(Kind::Window, 0);

pub fn terminal(pane: u64) -> NodeId {
    id(Kind::Terminal, pane)
}

/// A group named after a pane, holding its terminal, where focus can land instead.
pub fn pane(pane: u64) -> NodeId {
    id(Kind::Pane, pane)
}

/// Chunk `chunk` of drawn row `row` in a pane: rows longer than a run holds take several.
pub fn run(pane: u64, row: u16, chunk: u16) -> NodeId {
    id(
        Kind::Run,
        ((pane & RUN_PANE) << 32) | (u64::from(row) << 16) | u64::from(chunk),
    )
}

/// Each announcement is a new node, so the same words are spoken again.
pub fn announcement(sequence: u64) -> NodeId {
    id(Kind::Announcement, sequence)
}

pub const TAB_LIST: NodeId = id(Kind::TabList, 0);
pub const TAB_PANEL: NodeId = id(Kind::TabPanel, 0);

pub fn tab(tab: u64) -> NodeId {
    id(Kind::Tab, tab)
}

pub fn close_tab(tab: u64) -> NodeId {
    id(Kind::CloseTab, tab)
}

/// A tab group's chip.
pub fn chip(group: u64) -> NodeId {
    id(Kind::Chip, group)
}

pub const PALETTE: NodeId = id(Kind::Palette, 0);
pub const PALETTE_INPUT: NodeId = id(Kind::PaletteInput, 0);
pub const PALETTE_LIST: NodeId = id(Kind::PaletteList, 0);
pub const DIALOG: NodeId = id(Kind::Dialog, 0);
/// A prompt's own field: renaming a tab or group, or searching the scrollback.
pub const PROMPT: NodeId = id(Kind::Prompt, 0);
pub const FILES: NodeId = id(Kind::Files, 0);
pub const AGENTS: NodeId = id(Kind::Agents, 0);
pub const NOTICE: NodeId = id(Kind::Notice, 0);
/// A right-click menu drawn over the window.
pub const MENU: NodeId = id(Kind::Menu, 0);

pub fn palette_option(row: u64) -> NodeId {
    id(Kind::PaletteOption, row)
}

pub fn dialog_button(button: u64) -> NodeId {
    id(Kind::DialogButton, button)
}

pub fn files_row(path_hash: u64) -> NodeId {
    id(Kind::FilesRow, path_hash)
}

pub fn agent_row(index: u64) -> NodeId {
    id(Kind::AgentRow, index)
}

pub fn menu_item(line: u64) -> NodeId {
    id(Kind::MenuItem, line)
}

pub fn notice_button(button: u64) -> NodeId {
    id(Kind::NoticeButton, button)
}

/// The card over a pane whose session is not running there.
pub fn card(pane: u64) -> NodeId {
    id(Kind::Card, pane)
}

pub fn card_button(pane: u64, button: u64) -> NodeId {
    id(Kind::CardButton, (pane << 8) | (button & 0xff))
}

/// What a node stands for, when it is one a screen reader can act on.
pub fn target(node: NodeId) -> Option<Target> {
    let entity = node.0 & ENTITY;
    let kind = node.0 >> KIND_SHIFT;
    let target = match kind {
        k if k == Kind::Terminal as u64 || k == Kind::Pane as u64 => Target::Terminal(entity),
        k if k == Kind::Tab as u64 => Target::Tab(entity),
        k if k == Kind::CloseTab as u64 => Target::CloseTab(entity),
        k if k == Kind::Chip as u64 => Target::Chip(entity),
        k if k == Kind::PaletteOption as u64 => Target::PaletteOption(entity),
        k if k == Kind::DialogButton as u64 => Target::DialogButton(entity),
        k if k == Kind::FilesRow as u64 => Target::FilesRow(entity),
        k if k == Kind::AgentRow as u64 => Target::AgentRow(entity),
        k if k == Kind::NoticeButton as u64 => Target::NoticeButton(entity),
        k if k == Kind::CardButton as u64 => Target::CardButton(entity >> 8, entity & 0xff),
        k if k == Kind::MenuItem as u64 => Target::MenuItem(entity),
        _ => return None,
    };
    Some(target)
}

/// A run's pane, drawn row and chunk, or nothing for another kind of node. The pane is
/// its id's low bits, as `run` keeps them.
pub fn run_place(node: NodeId) -> Option<(u64, u16, u16)> {
    if node.0 >> KIND_SHIFT != Kind::Run as u64 {
        return None;
    }
    let entity = node.0 & ENTITY;
    let row = u16::try_from((entity >> 16) & 0xffff).ok()?;
    let chunk = u16::try_from(entity & 0xffff).ok()?;
    Some((entity >> 32, row, chunk))
}

/// An id for something by what it is, rather than where it sits: a path among a
/// sidebar's rows, an agent's session, a palette option.
pub fn hash_of<T: std::hash::Hash + ?Sized>(value: &T) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish() & ENTITY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_never_share_ids() {
        let ids = [
            WINDOW,
            terminal(1),
            pane(1),
            run(1, 0, 0),
            run(1, 0, 1),
            run(1, 1, 0),
            run(2, 0, 0),
            announcement(1),
            announcement(2),
        ];
        for (index, id) in ids.iter().enumerate() {
            assert!(!ids[index + 1..].contains(id), "{id:?} repeats");
        }
        assert_ne!(terminal(1), WINDOW, "pane 0 aside, every pane differs");
        let more = [TAB_LIST, TAB_PANEL, tab(1), close_tab(1), chip(1)];
        for id in more {
            assert!(!ids.contains(&id), "{id:?} repeats");
        }
    }

    #[test]
    fn nodes_acted_on_say_what_they_stand_for() {
        assert_eq!(target(terminal(7)), Some(Target::Terminal(7)));
        assert_eq!(
            target(pane(7)),
            Some(Target::Terminal(7)),
            "a pane's group too"
        );
        assert_eq!(target(tab(3)), Some(Target::Tab(3)));
        assert_eq!(target(close_tab(3)), Some(Target::CloseTab(3)));
        assert_eq!(target(chip(2)), Some(Target::Chip(2)));
        for other in [WINDOW, TAB_LIST, TAB_PANEL, run(1, 0, 0), announcement(1)] {
            assert_eq!(target(other), None);
        }
        assert_eq!(target(NodeId(u64::MAX)), None);
        assert_eq!(target(palette_option(4)), Some(Target::PaletteOption(4)));
        assert_eq!(target(dialog_button(1)), Some(Target::DialogButton(1)));
        assert_eq!(target(agent_row(2)), Some(Target::AgentRow(2)));
        assert_eq!(target(notice_button(0)), Some(Target::NoticeButton(0)));
        assert_eq!(target(card_button(9, 1)), Some(Target::CardButton(9, 1)));
        assert_eq!(target(menu_item(3)), Some(Target::MenuItem(3)));
        let path = std::path::Path::new("/tmp/a");
        assert_eq!(
            target(files_row(hash_of(path))),
            Some(Target::FilesRow(hash_of(path)))
        );
        for other in [
            PALETTE,
            PALETTE_INPUT,
            PALETTE_LIST,
            DIALOG,
            PROMPT,
            FILES,
            NOTICE,
            MENU,
            card(1),
        ] {
            assert_eq!(target(other), None);
        }
    }

    #[test]
    fn a_run_says_where_it_is() {
        assert_eq!(run_place(run(5, 12, 1)), Some((5, 12, 1)));
        assert_eq!(run_place(terminal(5)), None);
    }
}
