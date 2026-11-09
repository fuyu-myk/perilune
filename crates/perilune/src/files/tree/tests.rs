use std::fs;

use super::*;

fn names(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            Row::Entry { entry, depth, .. } => format!("{}{}", "  ".repeat(*depth), entry.name),
            Row::Note { depth, text } => format!("{}({text})", "  ".repeat(*depth)),
            Row::Hit { entry, place } => format!("{place}/{}", entry.name),
            Row::Up { entry } => entry.name.clone(),
        })
        .collect()
}

fn read_all(tree: &mut Tree) {
    loop {
        let wanted = tree.take_wanted();
        if wanted.is_empty() {
            break;
        }
        for dir in wanted {
            let listing = list(&dir);
            tree.listed(dir, listing);
        }
    }
}

#[test]
fn folders_outside_the_root_never_open() {
    let mut tree = Tree::new(PathBuf::from("/a/b"), HashSet::new());
    assert!(tree.toggle(Path::new("/a")).is_empty());
    assert!(tree.expanded.is_empty());
}

#[test]
fn numbers_sort_by_value_and_case_is_ignored() {
    let mut names = vec!["file10", "File2", "file1", "b", "A", "file02x"];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(names, ["A", "b", "file1", "File2", "file02x", "file10"]);
}

#[test]
fn folders_come_first_and_open_ones_show_their_contents() {
    let root = tempfile::tempdir().expect("temp dir");
    fs::create_dir_all(root.path().join("src/inner")).expect("dirs");
    fs::write(root.path().join("src/main.rs"), "").expect("file");
    fs::write(root.path().join("a.txt"), "").expect("file");
    fs::create_dir(root.path().join("docs")).expect("dir");
    fs::create_dir(root.path().join(".git")).expect("dir");
    fs::write(root.path().join(".DS_Store"), "").expect("file");
    let mut tree = Tree::new(root.path().to_path_buf(), HashSet::new());
    assert_eq!(names(&tree.rows()), ["(Reading…)"]);
    read_all(&mut tree);
    assert_eq!(names(&tree.rows()), ["docs", "src", "a.txt"]);
    let wanted = tree.toggle(&root.path().join("src"));
    assert_eq!(wanted, [root.path().join("src")]);
    assert_eq!(
        names(&tree.rows()),
        ["docs", "src", "  (Reading…)", "a.txt"]
    );
    for dir in wanted {
        let listing = list(&dir);
        tree.listed(dir, listing);
    }
    assert_eq!(
        names(&tree.rows()),
        ["docs", "src", "  inner", "  main.rs", "a.txt"]
    );
    assert_eq!(tree.shown_dirs().len(), 2, "the root and src");
    tree.collapse_all();
    assert_eq!(names(&tree.rows()), ["docs", "src", "a.txt"]);
    let again = tree.toggle(&root.path().join("src"));
    assert_eq!(again, [root.path().join("src")], "read again on opening");
}

#[test]
fn ignored_entries_are_marked_without_running_git() {
    let root = tempfile::tempdir().expect("temp dir");
    fs::create_dir(root.path().join(".git")).expect("a repository");
    fs::write(root.path().join(".gitignore"), "target/\n*.log\n").expect("ignore file");
    fs::create_dir(root.path().join("target")).expect("dir");
    fs::write(root.path().join("run.log"), "").expect("file");
    fs::write(root.path().join("kept.rs"), "").expect("file");
    let listing = list(root.path()).expect("listing");
    let ignored: Vec<&str> = listing
        .entries
        .iter()
        .filter(|entry| entry.ignored)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(ignored, ["target", "run.log"]);
}

#[test]
fn unreadable_folders_say_so() {
    let mut tree = Tree::new(PathBuf::from("/no/such/folder"), HashSet::new());
    read_all(&mut tree);
    let rows = names(&tree.rows());
    assert!(rows[0].starts_with("(Could not read: "), "{rows:?}");
}

#[test]
fn a_folder_read_again_is_not_read_twice_at_once() {
    let root = tempfile::tempdir().expect("temp dir");
    let mut tree = Tree::new(root.path().to_path_buf(), HashSet::new());
    read_all(&mut tree);
    let dir = root.path().to_path_buf();
    assert_eq!(
        tree.stale(std::slice::from_ref(&dir)),
        std::slice::from_ref(&dir)
    );
    assert!(tree.stale(std::slice::from_ref(&dir)).is_empty());
    assert!(tree.take_wanted().is_empty(), "the old listing stays shown");
}
