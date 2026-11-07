//! Which rows of the sidebar are selected: a click picks one, Shift extends from the
//! last one picked, Command adds or removes one, and dragging selects the rows passed over.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Only,
    Toggle,
    Range,
}

#[derive(Debug, Default)]
pub struct Selection {
    selected: HashSet<PathBuf>,
    /// Where a Shift-click or drag measures from.
    anchor: Option<PathBuf>,
    /// The row the keyboard moves from.
    pub cursor: Option<PathBuf>,
}

impl Selection {
    pub fn contains(&self, path: &Path) -> bool {
        self.selected.contains(path)
    }

    /// The selected paths in the order they are shown.
    pub fn in_order(&self, order: &[PathBuf]) -> Vec<PathBuf> {
        order
            .iter()
            .filter(|path| self.selected.contains(*path))
            .cloned()
            .collect()
    }

    pub fn click(&mut self, path: &Path, click: Click, order: &[PathBuf]) {
        match click {
            Click::Only => {
                self.selected = HashSet::from([path.to_path_buf()]);
                self.anchor = Some(path.to_path_buf());
            }
            Click::Toggle => {
                if !self.selected.remove(path) {
                    self.selected.insert(path.to_path_buf());
                }
                self.anchor = Some(path.to_path_buf());
            }
            Click::Range => self.range_to(path, order),
        }
        self.cursor = Some(path.to_path_buf());
    }

    /// Dragging over `path` selects everything from where the drag began.
    pub fn drag_to(&mut self, path: &Path, order: &[PathBuf]) {
        self.range_to(path, order);
        self.cursor = Some(path.to_path_buf());
    }

    fn range_to(&mut self, path: &Path, order: &[PathBuf]) {
        let at = |target: &Path| order.iter().position(|shown| shown == target);
        let anchor = self.anchor.as_deref().and_then(at);
        match (anchor, at(path)) {
            (Some(from), Some(to)) => {
                let (low, high) = (from.min(to), from.max(to));
                self.selected = order[low..=high].iter().cloned().collect();
            }
            _ => {
                self.selected = HashSet::from([path.to_path_buf()]);
                self.anchor = Some(path.to_path_buf());
            }
        }
    }

    /// Moves the keyboard's row up or down, extending the selection when `extend` is set.
    pub fn step(&mut self, by: isize, extend: bool, order: &[PathBuf]) {
        if order.is_empty() {
            return;
        }
        let here = self
            .cursor
            .as_deref()
            .and_then(|cursor| order.iter().position(|shown| shown == cursor));
        let next = match here {
            Some(at) => at.saturating_add_signed(by).min(order.len() - 1),
            None if by < 0 => order.len() - 1,
            None => 0,
        };
        let path = order[next].clone();
        let click = if extend { Click::Range } else { Click::Only };
        self.click(&path, click, order);
    }

    /// Forgets rows that are no longer shown, such as those inside a folder just closed.
    pub fn retain(&mut self, order: &[PathBuf]) {
        let shown: HashSet<&PathBuf> = order.iter().collect();
        self.selected.retain(|path| shown.contains(path));
        if self
            .anchor
            .as_ref()
            .is_some_and(|path| !shown.contains(path))
        {
            self.anchor = None;
        }
        if self
            .cursor
            .as_ref()
            .is_some_and(|path| !shown.contains(path))
        {
            self.cursor = None;
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Vec<PathBuf> {
        ["a", "b", "c", "d", "e"].map(PathBuf::from).to_vec()
    }

    fn picked(selection: &Selection) -> Vec<String> {
        selection
            .in_order(&order())
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    }

    #[test]
    fn clicks_pick_one_shift_extends_and_command_toggles() {
        let order = order();
        let mut selection = Selection::default();
        selection.click(Path::new("b"), Click::Only, &order);
        assert_eq!(picked(&selection), ["b"]);
        selection.click(Path::new("d"), Click::Range, &order);
        assert_eq!(picked(&selection), ["b", "c", "d"]);
        selection.click(Path::new("c"), Click::Toggle, &order);
        assert_eq!(picked(&selection), ["b", "d"]);
        selection.click(Path::new("a"), Click::Range, &order);
        assert_eq!(picked(&selection), ["a", "b", "c"], "from the last toggled");
        selection.click(Path::new("e"), Click::Only, &order);
        assert_eq!(picked(&selection), ["e"]);
    }

    #[test]
    fn dragging_selects_the_rows_passed_over_in_either_direction() {
        let order = order();
        let mut selection = Selection::default();
        selection.click(Path::new("c"), Click::Only, &order);
        selection.drag_to(Path::new("e"), &order);
        assert_eq!(picked(&selection), ["c", "d", "e"]);
        selection.drag_to(Path::new("a"), &order);
        assert_eq!(picked(&selection), ["a", "b", "c"]);
    }

    #[test]
    fn arrows_move_and_shift_arrows_extend() {
        let order = order();
        let mut selection = Selection::default();
        selection.step(1, false, &order);
        assert_eq!(picked(&selection), ["a"]);
        selection.step(1, true, &order);
        selection.step(1, true, &order);
        assert_eq!(picked(&selection), ["a", "b", "c"]);
        selection.step(10, false, &order);
        assert_eq!(picked(&selection), ["e"]);
        selection.step(-1, false, &order);
        assert_eq!(picked(&selection), ["d"]);
    }

    #[test]
    fn rows_that_disappear_leave_the_selection() {
        let mut selection = Selection::default();
        selection.click(Path::new("b"), Click::Only, &order());
        selection.click(Path::new("c"), Click::Toggle, &order());
        selection.retain(&["a", "c"].map(PathBuf::from));
        assert_eq!(picked(&selection), ["c"]);
        assert!(selection.cursor.is_some());
    }
}
