use std::path::{Path, PathBuf};

use super::select::Click;
use super::tree::{Entry, Kind, Listing, Row};
use super::{FilesPanel, Place};

fn panel_at(root: &str) -> FilesPanel {
    let mut panel = FilesPanel::new(false);
    panel.show(Place::Folder(PathBuf::from(root)));
    panel
}

fn has_up(panel: &FilesPanel) -> bool {
    panel
        .shown()
        .rows
        .iter()
        .any(|row| matches!(row, Row::Up { .. }))
}

#[test]
fn the_folder_above_comes_first_as_dot_dot() {
    let panel = panel_at("/a/b");
    let shown = panel.shown();
    let Some(Row::Up { entry }) = shown.rows.first() else {
        panic!("the first row is ..");
    };
    assert_eq!(entry.name, "..");
    assert_eq!(entry.path, Path::new("/a"));
    assert_eq!(
        shown.order.first().map(PathBuf::as_path),
        Some(Path::new("/a"))
    );
    assert_eq!(panel.kind_of(Path::new("/a")), Some(Kind::Dir));
}

#[test]
fn there_is_no_dot_dot_at_the_top_or_while_searching() {
    assert!(!has_up(&panel_at("/")));
    let mut searching = panel_at("/a/b");
    searching.query = "x".into();
    searching.changed();
    assert!(!has_up(&searching));
}

#[test]
fn actions_never_take_the_folder_above() {
    let mut panel = panel_at("/a/b");
    let file = Entry {
        name: "c.txt".into(),
        path: PathBuf::from("/a/b/c.txt"),
        kind: Kind::File,
        link: false,
        ignored: false,
    };
    let listing = Listing {
        entries: vec![file],
        more: 0,
    };
    panel.tree.listed(PathBuf::from("/a/b"), Ok(listing));
    panel.changed();
    let shown = panel.shown();
    panel
        .selection
        .click(Path::new("/a"), Click::Only, &shown.order);
    panel
        .selection
        .click(Path::new("/a/b/c.txt"), Click::Range, &shown.order);
    assert_eq!(panel.selection.in_order(&shown.order).len(), 2);
    assert_eq!(panel.chosen(), [(PathBuf::from("/a/b/c.txt"), Kind::File)]);
}
