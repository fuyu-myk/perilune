//! The folder tree under a root, as the sidebar shows it: a directory is read when it is
//! expanded, entries are sorted folders first and then by name, numbers in order, and the
//! open folders flatten into the rows on screen.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// More entries than this in one folder are counted, not listed.
pub const MAX_ENTRIES: usize = 5000;
/// Never listed, as in VS Code.
const HIDDEN: &[&str] = &[".git", ".DS_Store"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub link: bool,
    /// Matched by a .gitignore, so drawn dimmed.
    pub ignored: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Entries past `MAX_ENTRIES`.
    pub more: usize,
}

/// Reads a directory, blocking; run it off the interface's thread.
pub fn list(dir: &Path) -> Result<Listing, String> {
    let ignored = ignored_names(dir);
    let mut entries = Vec::new();
    let mut more = 0;
    let read = std::fs::read_dir(dir).map_err(|err| err.to_string())?;
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if HIDDEN.contains(&name.as_str()) {
            continue;
        }
        if entries.len() >= MAX_ENTRIES {
            more += 1;
            continue;
        }
        let path = item.path();
        let link = item.file_type().is_ok_and(|kind| kind.is_symlink());
        // A link counts as what it points at, so a linked folder opens like any other.
        let kind = if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            Kind::Dir
        } else {
            Kind::File
        };
        entries.push(Entry {
            ignored: ignored.contains(&name),
            name,
            path,
            kind,
            link,
        });
    }
    entries.sort_by(order);
    Ok(Listing { entries, more })
}

/// Names in `dir` that the repository's ignore files exclude. Only the files are read;
/// git itself never runs, so this is safe in any repository.
fn ignored_names(dir: &Path) -> HashSet<String> {
    let kept: HashSet<String> = ignore::WalkBuilder::new(dir)
        .max_depth(Some(1))
        .hidden(false)
        .follow_links(false)
        .build()
        .flatten()
        .filter(|entry| entry.depth() == 1)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let Ok(read) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    read.flatten()
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|name| !kept.contains(name))
        .collect()
}

/// Folders first, then names without regard to case, with runs of digits compared as
/// numbers so `file2` comes before `file10`.
pub fn order(a: &Entry, b: &Entry) -> Ordering {
    let rank = |entry: &Entry| entry.kind != Kind::Dir;
    rank(a)
        .cmp(&rank(b))
        .then_with(|| natural(&a.name, &b.name))
        .then_with(|| a.name.cmp(&b.name))
}

pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let left = digits(&mut a);
                let right = digits(&mut b);
                let by_value = left
                    .trim_start_matches('0')
                    .len()
                    .cmp(&right.trim_start_matches('0').len())
                    .then_with(|| {
                        left.trim_start_matches('0')
                            .cmp(right.trim_start_matches('0'))
                    });
                if by_value != Ordering::Equal {
                    return by_value;
                }
            }
            (Some(x), Some(y)) => {
                let by_letter = x.to_lowercase().cmp(y.to_lowercase());
                if by_letter != Ordering::Equal {
                    return by_letter;
                }
                a.next();
                b.next();
            }
        }
    }
}

fn digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        run.push(c);
    }
    run
}

/// One line of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Entry {
        entry: Entry,
        depth: usize,
        expanded: bool,
    },
    /// Something said in place of a folder's contents: still reading, unreadable, or how
    /// many more there are.
    Note { depth: usize, text: String },
    /// A search match, with the folder it is in relative to the root.
    Hit { entry: Entry, place: String },
    /// The folder above the root, named `..`.
    Up { entry: Entry },
}

#[derive(Debug, Default)]
pub struct Tree {
    pub root: PathBuf,
    listings: HashMap<PathBuf, Result<Listing, String>>,
    pub expanded: HashSet<PathBuf>,
    reading: HashSet<PathBuf>,
}

impl Tree {
    pub fn new(root: PathBuf, expanded: HashSet<PathBuf>) -> Self {
        Self {
            root,
            listings: HashMap::new(),
            expanded,
            reading: HashSet::new(),
        }
    }

    /// Folders that are open but not read yet, now marked as being read.
    pub fn take_wanted(&mut self) -> Vec<PathBuf> {
        let mut wanted = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            match self.listings.get(&dir) {
                Some(Ok(listing)) => stack.extend(
                    listing
                        .entries
                        .iter()
                        .filter(|entry| self.expanded.contains(&entry.path))
                        .map(|entry| entry.path.clone()),
                ),
                Some(Err(_)) => {}
                None if self.reading.insert(dir.clone()) => wanted.push(dir),
                None => {}
            }
        }
        wanted
    }

    pub fn listed(&mut self, dir: PathBuf, listing: Result<Listing, String>) {
        self.reading.remove(&dir);
        self.listings.insert(dir, listing);
    }

    /// Reads these folders again, keeping what is shown until the new listing comes.
    pub fn stale(&mut self, dirs: &[PathBuf]) -> Vec<PathBuf> {
        dirs.iter()
            .filter(|dir| self.listings.contains_key(*dir) && self.reading.insert((*dir).clone()))
            .cloned()
            .collect()
    }

    /// Opens or closes a folder. One opened again is read again, since it was not
    /// watched while closed.
    pub fn toggle(&mut self, dir: &Path) -> Vec<PathBuf> {
        // `..` is a folder on screen, but not one this tree can open.
        if !dir.starts_with(&self.root) {
            return Vec::new();
        }
        if self.expanded.remove(dir) {
            return Vec::new();
        }
        self.expanded.insert(dir.to_path_buf());
        let mut wanted = self.stale(&[dir.to_path_buf()]);
        wanted.extend(self.take_wanted());
        wanted
    }

    /// The folders on screen: the root and every open folder inside it.
    pub fn shown_dirs(&self) -> Vec<PathBuf> {
        let mut shown = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            if let Some(Ok(listing)) = self.listings.get(&dir) {
                stack.extend(
                    listing
                        .entries
                        .iter()
                        .filter(|entry| self.expanded.contains(&entry.path))
                        .map(|entry| entry.path.clone()),
                );
            }
            shown.push(dir);
        }
        shown
    }

    pub fn collapse_all(&mut self) {
        self.expanded.clear();
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.push_rows(&self.root, 0, &mut rows);
        rows
    }

    fn push_rows(&self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        let note = |text: String| Row::Note { depth, text };
        match self.listings.get(dir) {
            None => rows.push(note("Reading…".into())),
            Some(Err(err)) => rows.push(note(format!("Could not read: {err}"))),
            Some(Ok(listing)) => {
                for entry in &listing.entries {
                    let expanded = entry.kind == Kind::Dir && self.expanded.contains(&entry.path);
                    rows.push(Row::Entry {
                        entry: entry.clone(),
                        depth,
                        expanded,
                    });
                    if expanded {
                        self.push_rows(&entry.path, depth + 1, rows);
                    }
                }
                if listing.more > 0 {
                    rows.push(note(format!("{} more not shown", listing.more)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
