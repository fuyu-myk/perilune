//! The lines tying subagents to their agent on the left of the list, drawn like a commit
//! graph: a lane per level running down from each agent's dot, branching to the dot of
//! each subagent below it.

/// A row of the list as the graph sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    /// Rows of one agent share this.
    pub entry: usize,
    /// How deep a subagent sits below its agent; `None` for the agent itself.
    pub depth: Option<usize>,
}

/// Columns per level: the line, then room for the branch and a space before the dot.
const LANE: usize = 3;
const LINE: &str = "┃  ";
const GAP: &str = "   ";
const BRANCH: &str = "┣━ ";
const LAST_BRANCH: &str = "┗━ ";
const DOWN: &str = "┃";

/// Part of a row's graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// The lane for this level: a line, a branch, or a gap.
    Lane(usize, &'static str),
    /// The row's own dot, drawn by the caller in the agent's state colour.
    Dot,
    /// A single blank column.
    Blank,
}

/// Each row's graph: its first line, with the dot, and what its wrapped lines repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    pub first: Vec<Piece>,
    pub rest: Vec<Piece>,
}

/// Columns a graph needs to fit every row in `nodes`.
pub fn width(nodes: &[Node]) -> u16 {
    let deepest = nodes.iter().filter_map(|node| node.depth).max();
    deepest.map_or(1, |depth| {
        u16::try_from(LANE * (depth + 1) + 1).unwrap_or(u16::MAX)
    })
}

pub fn draw(nodes: &[Node]) -> Vec<Drawn> {
    (0..nodes.len()).map(|row| drawn(nodes, row)).collect()
}

fn level(node: &Node) -> isize {
    node.depth
        .map_or(-1, |depth| isize::try_from(depth).unwrap_or(isize::MAX))
}

/// Whether the lane at `lane` goes on below row `row`: another row of the same agent at
/// that level comes before anything shallower.
fn goes_on(nodes: &[Node], row: usize, lane: usize) -> bool {
    let lane = isize::try_from(lane).unwrap_or(isize::MAX);
    for node in nodes[row + 1..]
        .iter()
        .take_while(|node| node.entry == nodes[row].entry)
    {
        match level(node) {
            below if below < lane => return false,
            below if below == lane => return true,
            _ => {}
        }
    }
    false
}

/// Whether the next row hangs from this one.
fn has_child(nodes: &[Node], row: usize) -> bool {
    nodes
        .get(row + 1)
        .is_some_and(|next| next.entry == nodes[row].entry && level(next) == level(&nodes[row]) + 1)
}

fn drawn(nodes: &[Node], row: usize) -> Drawn {
    let line = |lane: usize| {
        if goes_on(nodes, row, lane) { LINE } else { GAP }
    };
    let Some(depth) = nodes[row].depth else {
        let rest = if has_child(nodes, row) {
            vec![Piece::Lane(0, DOWN)]
        } else {
            vec![Piece::Blank]
        };
        return Drawn {
            first: vec![Piece::Dot],
            rest,
        };
    };
    let mut first: Vec<Piece> = (0..depth)
        .map(|lane| Piece::Lane(lane, line(lane)))
        .collect();
    let branch = if goes_on(nodes, row, depth) {
        BRANCH
    } else {
        LAST_BRANCH
    };
    first.extend([Piece::Lane(depth, branch), Piece::Dot]);
    let mut rest: Vec<Piece> = (0..=depth)
        .map(|lane| Piece::Lane(lane, line(lane)))
        .collect();
    rest.push(if has_child(nodes, row) {
        Piece::Lane(depth + 1, DOWN)
    } else {
        Piece::Blank
    });
    Drawn { first, rest }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(entry: usize, depth: Option<usize>) -> Node {
        Node { entry, depth }
    }

    fn text(pieces: &[Piece]) -> String {
        pieces
            .iter()
            .map(|piece| match piece {
                Piece::Lane(_, text) => (*text).to_owned(),
                Piece::Dot => "●".to_owned(),
                Piece::Blank => " ".to_owned(),
            })
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn subagents_branch_from_their_agent_and_from_each_other() {
        let nodes = [
            node(0, None),
            node(0, Some(0)),
            node(0, Some(1)),
            node(0, Some(0)),
            node(0, Some(1)),
            node(1, None),
        ];
        let first: Vec<String> = draw(&nodes)
            .iter()
            .map(|drawn| text(&drawn.first))
            .collect();
        assert_eq!(first, ["●", "┣━ ●", "┃  ┗━ ●", "┗━ ●", "   ┗━ ●", "●"]);
        let rest: Vec<String> = draw(&nodes).iter().map(|drawn| text(&drawn.rest)).collect();
        assert_eq!(rest, ["┃", "┃  ┃", "┃", "   ┃", "", ""]);
        assert_eq!(width(&nodes), 7);
    }

    #[test]
    fn lanes_are_coloured_by_level() {
        let nodes = [node(0, None), node(0, Some(0)), node(0, Some(1))];
        let drawn = draw(&nodes);
        assert_eq!(drawn[2].first[0], Piece::Lane(0, GAP));
        assert_eq!(drawn[2].first[1], Piece::Lane(1, LAST_BRANCH));
    }

    #[test]
    fn a_list_without_subagents_needs_one_column() {
        assert_eq!(width(&[node(0, None), node(1, None)]), 1);
    }
}
