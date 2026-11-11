//! Accessibility trees for Perilune's windows, built with AccessKit so any platform's
//! adapter can hand them to screen readers.

pub use accesskit;

pub mod diff;
pub mod ids;
pub mod lines;
pub mod speech;
pub mod text;
pub mod throttle;

use accesskit::{Node, Role, TreeId, TreeInfo, TreeUpdate};

/// What a window shows a screen reader before the app sends its own tree: an empty
/// window, under the root the real tree keeps.
pub fn placeholder() -> TreeUpdate {
    let mut window = Node::new(Role::Window);
    window.set_label("Perilune");
    TreeUpdate {
        nodes: vec![(ids::WINDOW, window)],
        tree: Some(TreeInfo::new(ids::WINDOW)),
        tree_id: TreeId::ROOT,
        focus: ids::WINDOW,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_placeholder_is_a_window_under_the_lasting_root() {
        let update = placeholder();
        assert_eq!(update.tree.map(|tree| tree.root), Some(ids::WINDOW));
        assert_eq!(update.focus, ids::WINDOW);
        let [(id, node)] = update.nodes.as_slice() else {
            panic!("one node");
        };
        assert_eq!((*id, node.role()), (ids::WINDOW, Role::Window));
        assert!(node.children().is_empty());
    }
}
