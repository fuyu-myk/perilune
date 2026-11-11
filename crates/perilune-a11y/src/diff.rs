//! Turns the whole tree a window should show into the smallest update to what was last
//! sent: nodes that are new or changed, with their parents, as AccessKit requires.

use std::collections::HashMap;

use accesskit::{Node, NodeId, TreeId, TreeInfo, TreeUpdate};

/// What a window's screen reader was last sent.
#[derive(Debug, Default)]
pub struct TreeCache {
    sent: Option<HashMap<NodeId, Node>>,
}

impl TreeCache {
    /// The update from what was last sent to `nodes`, a whole tree under `root` with
    /// `focus` focused, which is remembered as sent. The first update carries the tree.
    ///
    /// A node is sent when it is new or differs. Adding or removing a child changes its
    /// parent's children, so the parent is always sent with it, as AccessKit requires.
    pub fn update(
        &mut self,
        root: NodeId,
        focus: NodeId,
        nodes: Vec<(NodeId, Node)>,
    ) -> TreeUpdate {
        let previous = self.sent.take();
        let tree = previous.is_none().then(|| TreeInfo::new(root));
        let previous = previous.unwrap_or_default();
        let mut changed = Vec::new();
        let mut sent = HashMap::with_capacity(nodes.len());
        for (id, node) in nodes {
            if previous.get(&id) != Some(&node) {
                changed.push((id, node.clone()));
            }
            sent.insert(id, node);
        }
        self.sent = Some(sent);
        TreeUpdate {
            nodes: changed,
            tree,
            tree_id: TreeId::ROOT,
            focus,
        }
    }
}

#[cfg(test)]
mod tests {
    use accesskit::{Role, TreeId};
    use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};

    use super::*;

    const ROOT: NodeId = NodeId(1);
    const TERMINAL: NodeId = NodeId(2);

    fn run(text: &str) -> Node {
        let mut node = Node::new(Role::TextRun);
        node.set_value(text);
        node.set_character_lengths(vec![1; text.len()]);
        node
    }

    /// A window holding a terminal holding one run per text, ids from 10.
    fn tree(texts: &[&str]) -> Vec<(NodeId, Node)> {
        let mut window = Node::new(Role::Window);
        window.set_children([TERMINAL]);
        let ids: Vec<NodeId> = (10..).take(texts.len()).map(NodeId).collect();
        let mut terminal = Node::new(Role::Terminal);
        terminal.set_children(ids.clone());
        let mut nodes = vec![(ROOT, window), (TERMINAL, terminal)];
        nodes.extend(ids.into_iter().zip(texts.iter().map(|text| run(text))));
        nodes
    }

    fn sent(update: &TreeUpdate) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
        ids.sort();
        ids
    }

    /// The runs a consumer saw come, change and go, by their text.
    #[derive(Default)]
    struct Seen {
        added: Vec<String>,
        updated: Vec<String>,
        removed: Vec<String>,
    }

    fn text(node: &NodeRef) -> Option<String> {
        node.value()
    }

    impl TreeChangeHandler for Seen {
        fn node_added(&mut self, node: &NodeRef) {
            self.added.extend(text(node));
        }
        fn node_updated(&mut self, _old: &NodeRef, new: &NodeRef) {
            self.updated.extend(text(new));
        }
        fn focus_moved(&mut self, _old: Option<&NodeRef>, _new: Option<&NodeRef>) {}
        fn node_removed(&mut self, node: &NodeRef) {
            self.removed.extend(text(node));
        }
    }

    #[test]
    fn the_first_update_is_the_whole_tree() {
        let mut cache = TreeCache::default();
        let update = cache.update(ROOT, TERMINAL, tree(&["a\n", "b\n"]));
        assert_eq!(update.tree.as_ref().map(|tree| tree.root), Some(ROOT));
        assert_eq!(update.tree_id, TreeId::ROOT);
        assert_eq!(sent(&update), [ROOT, TERMINAL, NodeId(10), NodeId(11)]);
        let tree = Tree::new(update, true);
        assert_eq!(
            tree.state().focus().map(|node| node.role()),
            Some(Role::Terminal)
        );
    }

    #[test]
    fn only_changed_runs_are_sent_and_every_step_is_one_a_consumer_takes() {
        let mut cache = TreeCache::default();
        let mut consumer = Tree::new(cache.update(ROOT, TERMINAL, tree(&["a\n", "b\n"])), true);

        let same = cache.update(ROOT, TERMINAL, tree(&["a\n", "b\n"]));
        assert!(
            same.nodes.is_empty() && same.tree.is_none(),
            "nothing changed"
        );

        let one = cache.update(ROOT, TERMINAL, tree(&["a\n", "c\n"]));
        assert_eq!(sent(&one), [NodeId(11)]);
        let mut seen = Seen::default();
        consumer.update_and_process_changes(one, &mut seen);
        assert_eq!(seen.updated, ["c\n"]);

        let grown = cache.update(ROOT, TERMINAL, tree(&["a\n", "c\n", "d\n"]));
        assert_eq!(
            sent(&grown),
            [TERMINAL, NodeId(12)],
            "a new run with its parent"
        );
        let mut seen = Seen::default();
        consumer.update_and_process_changes(grown, &mut seen);
        assert_eq!(seen.added, ["d\n"]);

        let shrunk = cache.update(ROOT, TERMINAL, tree(&["a\n"]));
        assert_eq!(
            sent(&shrunk),
            [TERMINAL],
            "removed runs go with their parent"
        );
        let mut seen = Seen::default();
        consumer.update_and_process_changes(shrunk, &mut seen);
        seen.removed.sort();
        assert_eq!(seen.removed, ["c\n", "d\n"]);
        let text: Vec<String> = consumer
            .state()
            .focus()
            .expect("the terminal")
            .children()
            .filter_map(|run| run.value())
            .collect();
        assert_eq!(text, ["a\n"]);
    }

    #[test]
    fn focus_moves_without_resending_nodes() {
        let mut cache = TreeCache::default();
        let mut consumer = Tree::new(cache.update(ROOT, TERMINAL, tree(&["a\n"])), true);
        let moved = cache.update(ROOT, ROOT, tree(&["a\n"]));
        assert!(moved.nodes.is_empty());
        consumer.update_and_process_changes(moved, &mut Seen::default());
        assert_eq!(
            consumer.state().focus().map(|node| node.role()),
            Some(Role::Window)
        );
    }
}
