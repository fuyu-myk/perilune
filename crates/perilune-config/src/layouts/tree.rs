//! Splits of any number of children, as the two-way splits panes are laid out in.

use super::{Child, Direction, Node, PaneSpec};

/// A tab as nested two-way splits; `ratio` is the first child's share.
#[derive(Debug, Clone, PartialEq)]
pub enum Tree<T> {
    Pane(T),
    Split {
        direction: Direction,
        ratio: f32,
        first: Box<Tree<T>>,
        second: Box<Tree<T>>,
    },
}

impl<T> Tree<T> {
    /// The panes, first to last.
    pub fn leaves(&self) -> Vec<&T> {
        match self {
            Tree::Pane(value) => vec![value],
            Tree::Split { first, second, .. } => {
                let mut leaves = first.leaves();
                leaves.extend(second.leaves());
                leaves
            }
        }
    }

    pub fn try_map<U, E>(self, f: &mut impl FnMut(T) -> Result<U, E>) -> Result<Tree<U>, E> {
        Ok(match self {
            Tree::Pane(value) => Tree::Pane(f(value)?),
            Tree::Split {
                direction,
                ratio,
                first,
                second,
            } => Tree::Split {
                direction,
                ratio,
                first: Box::new(first.try_map(f)?),
                second: Box::new(second.try_map(f)?),
            },
        })
    }
}

pub(super) fn of_node(node: &Node) -> Tree<&PaneSpec> {
    match node {
        Node::Pane(pane) => Tree::Pane(pane),
        Node::Split(split) => chain(split.direction, &shares(&split.children), &split.children),
    }
}

/// Each child's fraction of the split: its size, or an even part of what the sized leave.
fn shares(children: &[Child]) -> Vec<f32> {
    let sized: u32 = children.iter().filter_map(|c| c.size).map(u32::from).sum();
    let free = children.iter().filter(|c| c.size.is_none()).count();
    let rest = 100u32.saturating_sub(sized) as f32 / free.max(1) as f32;
    children
        .iter()
        .map(|child| child.size.map_or(rest, f32::from) / 100.0)
        .collect()
}

/// The first child against the rest, the rest split the same way in turn.
fn chain<'a>(direction: Direction, shares: &[f32], children: &'a [Child]) -> Tree<&'a PaneSpec> {
    match children {
        [] => unreachable!("validated splits have at least two children"),
        [only] => of_node(&only.node),
        [first, rest @ ..] => {
            let total: f32 = shares.iter().sum();
            Tree::Split {
                direction,
                ratio: shares[0] / total,
                first: Box::new(of_node(&first.node)),
                second: Box::new(chain(direction, &shares[1..], rest)),
            }
        }
    }
}
