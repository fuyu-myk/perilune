//! Node ids: the top byte says what kind of thing a node is, the rest which one.

use accesskit::NodeId;

const KIND_SHIFT: u32 = 56;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    Window = 1,
}

const fn id(kind: Kind, entity: u64) -> NodeId {
    NodeId(((kind as u64) << KIND_SHIFT) | (entity & ((1 << KIND_SHIFT) - 1)))
}

/// Each window is a tree of its own, so its root is the same in all of them.
pub const WINDOW: NodeId = id(Kind::Window, 0);
