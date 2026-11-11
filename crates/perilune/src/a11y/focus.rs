//! Where a screen reader's focus lands on a pane. A focused text area is read out whole,
//! which drowns a command ending said soon after, so there are three ways to try.
//!
//! Temporary: `PERILUNE_A11Y_FOCUS` picks one, read once, until one is chosen; then the
//! others and the variable go.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use perilune_a11y::accesskit::{Action, Node, NodeId, Role};
use perilune_a11y::ids::{self, Target};

/// How long an ending holds focus before handing it back, and how long before a key can
/// take it back sooner.
pub const HOLD: Duration = Duration::from_secs(2);
pub const HOLD_AT_LEAST: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Style {
    /// Focus lands on the pane's text area.
    #[default]
    Text,
    /// Focus lands on a group named after the pane, holding its text area, and moves into
    /// the text area once a key is typed at the pane.
    Group,
    /// As `Text`, but an ending due while focus settles takes focus as a status for a
    /// moment, to be read at once, then hands it back.
    Hold,
}

/// The style `PERILUNE_A11Y_FOCUS` asks for: `text`, `group` or `hold`.
pub fn style() -> Style {
    static STYLE: OnceLock<Style> = OnceLock::new();
    *STYLE.get_or_init(|| parse(std::env::var("PERILUNE_A11Y_FOCUS").ok().as_deref()))
}

fn parse(value: Option<&str>) -> Style {
    match value.map(str::trim) {
        Some("group") => Style::Group,
        Some("hold") => Style::Hold,
        _ => Style::Text,
    }
}

/// Where focus goes, given where it lands of its own accord: a pane's group, in that
/// style, until a key is typed at the pane.
pub fn place(style: Style, natural: NodeId, typed: bool) -> NodeId {
    match ids::target(natural) {
        Some(Target::Terminal(pane))
            if style == Style::Group && !typed && natural == ids::terminal(pane) =>
        {
            ids::pane(pane)
        }
        _ => natural,
    }
}

/// An ending holding focus, since when.
#[derive(Debug, Clone)]
pub struct Held {
    pub since: Instant,
    pub status: (NodeId, Node),
}

/// The status an ending holds focus as: read as it takes focus, so not a live region too.
pub fn status(id: NodeId, words: &str) -> (NodeId, Node) {
    let mut node = Node::new(Role::Status);
    node.set_label(words);
    node.add_action(Action::Focus);
    (id, node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_picks_a_style_and_anything_else_is_text() {
        assert_eq!(parse(Some("group")), Style::Group);
        assert_eq!(parse(Some(" hold\n")), Style::Hold);
        for other in [None, Some("text"), Some(""), Some("GROUP")] {
            assert_eq!(parse(other), Style::Text, "{other:?}");
        }
    }

    #[test]
    fn a_group_takes_focus_until_a_key_is_typed() {
        let terminal = ids::terminal(2);
        assert_eq!(place(Style::Group, terminal, false), ids::pane(2));
        assert_eq!(place(Style::Group, terminal, true), terminal);
        assert_eq!(place(Style::Text, terminal, false), terminal);
        assert_eq!(place(Style::Hold, terminal, false), terminal);
        assert_eq!(place(Style::Group, ids::PALETTE, false), ids::PALETTE);
    }
}
