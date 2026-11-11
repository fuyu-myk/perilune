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
}

/// What a node a screen reader acts on stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Terminal(u64),
    Tab(u64),
    CloseTab(u64),
    Chip(u64),
}

const fn id(kind: Kind, entity: u64) -> NodeId {
    NodeId(((kind as u64) << KIND_SHIFT) | (entity & ENTITY))
}

/// Each window is a tree of its own, so its root is the same in all of them.
pub const WINDOW: NodeId = id(Kind::Window, 0);

pub fn terminal(pane: u64) -> NodeId {
    id(Kind::Terminal, pane)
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

/// What a node stands for, when it is one a screen reader can act on.
pub fn target(node: NodeId) -> Option<Target> {
    let entity = node.0 & ENTITY;
    let kind = node.0 >> KIND_SHIFT;
    [
        (Kind::Terminal, Target::Terminal as fn(u64) -> Target),
        (Kind::Tab, Target::Tab),
        (Kind::CloseTab, Target::CloseTab),
        (Kind::Chip, Target::Chip),
    ]
    .into_iter()
    .find(|(each, _)| *each as u64 == kind)
    .map(|(_, target)| target(entity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_never_share_ids() {
        let ids = [
            WINDOW,
            terminal(1),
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
        assert_eq!(target(tab(3)), Some(Target::Tab(3)));
        assert_eq!(target(close_tab(3)), Some(Target::CloseTab(3)));
        assert_eq!(target(chip(2)), Some(Target::Chip(2)));
        for other in [WINDOW, TAB_LIST, TAB_PANEL, run(1, 0, 0), announcement(1)] {
            assert_eq!(target(other), None);
        }
        assert_eq!(target(NodeId(u64::MAX)), None);
    }
}
