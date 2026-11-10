//! The tabs `peri layout` asks Perilune to show: sessions already running, arranged in
//! two-way splits. They travel as `OSC 5379;layout;<tab>[;<tab>...]`, where
//!
//! ```text
//! tab   = leaf | split
//! leaf  = ["*"] session-id          the star marks the pane that takes focus
//! split = ("R" | "D") permille "(" tab "," tab ")"
//! ```
//!
//! `R` puts its children side by side and `D` stacks them; the per-mille number is the
//! first child's share. Only running sessions can be named, so nothing here starts one.

/// How deep splits may nest: a split of a layout's most panes, 64, nests 63 deep.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabTree {
    Session {
        id: String,
        focus: bool,
    },
    Split {
        down: bool,
        /// The first child's share, in thousandths, from 1 to 999.
        permille: u16,
        first: Box<TabTree>,
        second: Box<TabTree>,
    },
}

impl TabTree {
    pub fn encode(&self) -> String {
        match self {
            TabTree::Session { id, focus } => format!("{}{id}", if *focus { "*" } else { "" }),
            TabTree::Split {
                down,
                permille,
                first,
                second,
            } => format!(
                "{}{permille}({},{})",
                if *down { 'D' } else { 'R' },
                first.encode(),
                second.encode()
            ),
        }
    }

    pub fn parse(text: &str) -> Option<TabTree> {
        let mut rest = text;
        let tree = tree(&mut rest, 0)?;
        rest.is_empty().then_some(tree)
    }
}

fn tree(rest: &mut &str, depth: usize) -> Option<TabTree> {
    let down = match rest.as_bytes().first()? {
        b'R' => false,
        b'D' => true,
        _ => return leaf(rest),
    };
    if depth >= MAX_DEPTH {
        return None;
    }
    *rest = &rest[1..];
    let digits = rest.find('(')?;
    let permille: u16 = rest[..digits].parse().ok()?;
    if !(1..=999).contains(&permille) || !rest[..digits].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    *rest = &rest[digits + 1..];
    let first = tree(rest, depth + 1)?;
    *rest = rest.strip_prefix(',')?;
    let second = tree(rest, depth + 1)?;
    *rest = rest.strip_prefix(')')?;
    Some(TabTree::Split {
        down,
        permille,
        first: Box::new(first),
        second: Box::new(second),
    })
}

fn leaf(rest: &mut &str) -> Option<TabTree> {
    let focus = rest.starts_with('*');
    let id = rest.get(usize::from(focus)..usize::from(focus) + 8)?;
    if !crate::markers::is_session_id(id) {
        return None;
    }
    *rest = &rest[usize::from(focus) + 8..];
    Some(TabTree::Session {
        id: id.to_owned(),
        focus,
    })
}

/// The escape sequence asking Perilune to open `tabs`.
pub fn layout_sequence(tabs: &[TabTree]) -> String {
    let tabs: Vec<String> = tabs.iter().map(TabTree::encode).collect();
    format!("\x1b]5379;layout;{}\x1b\\", tabs.join(";"))
}

/// The tabs after `5379;layout;`, or nothing when any of them is malformed.
pub(crate) fn parse_layout(text: &str) -> Option<Vec<TabTree>> {
    text.split(';').map(TabTree::parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str) -> TabTree {
        TabTree::Session {
            id: id.into(),
            focus: false,
        }
    }

    fn sample() -> TabTree {
        TabTree::Split {
            down: false,
            permille: 600,
            first: Box::new(leaf("abcdefgh")),
            second: Box::new(TabTree::Split {
                down: true,
                permille: 500,
                first: Box::new(TabTree::Session {
                    id: "ijklmnop".into(),
                    focus: true,
                }),
                second: Box::new(leaf("rstuvwx2")),
            }),
        }
    }

    #[test]
    fn trees_encode_compactly_and_parse_back() {
        let tree = sample();
        let text = tree.encode();
        assert_eq!(text, "R600(abcdefgh,D500(*ijklmnop,rstuvwx2))");
        assert_eq!(TabTree::parse(&text), Some(tree));
        assert_eq!(TabTree::parse("dabcdefg"), Some(leaf("dabcdefg")));
    }

    #[test]
    fn malformed_trees_are_refused() {
        for text in [
            "",
            "abcdefg",
            "abcdefghi",
            "ABCDEFGH",
            "../etc/x",
            "*",
            "**abcdefgh",
            "R0(abcdefgh,ijklmnop)",
            "R1000(abcdefgh,ijklmnop)",
            "R(abcdefgh,ijklmnop)",
            "R-5(abcdefgh,ijklmnop)",
            "R500(abcdefgh)",
            "R500(abcdefgh,ijklmnop",
            "R500(abcdefgh,ijklmnop))",
            "R500(abcdefgh;ijklmnop)",
            "X500(abcdefgh,ijklmnop)",
        ] {
            assert_eq!(TabTree::parse(text), None, "{text:?}");
        }
        let mut deep = "abcdefgh".to_owned();
        for _ in 0..=MAX_DEPTH {
            deep = format!("D500(abcdefgh,{deep})");
        }
        assert_eq!(TabTree::parse(&deep), None, "too deep");
    }

    #[test]
    fn the_widest_layout_fits_in_one_sequence() {
        // A split of 64 panes, a layout's most, nests 63 deep as two-way splits.
        let mut chain = "abcdefgh".to_owned();
        for _ in 1..64 {
            chain = format!("R500(abcdefgh,{chain})");
        }
        let tree = TabTree::parse(&chain).expect("64 panes in a row");
        let sequence = layout_sequence(&[tree]);
        let markers = crate::MarkerScanner::default().scan(sequence.as_bytes());
        assert_eq!(markers.len(), 1, "short enough to scan");
    }

    #[test]
    fn a_layout_carries_several_tabs_and_scans_as_one_marker() {
        let tabs = vec![sample(), leaf("zzzzzzzz")];
        let sequence = layout_sequence(&tabs);
        let markers: Vec<_> = crate::MarkerScanner::default()
            .scan(sequence.as_bytes())
            .into_iter()
            .map(|(_, marker)| marker)
            .collect();
        assert_eq!(markers, [crate::Marker::OpenLayout(tabs)]);
        assert_eq!(parse_layout("abcdefgh;"), None, "an empty tab");
        assert_eq!(parse_layout("abcdefgh;nope"), None);
    }
}
