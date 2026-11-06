use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::{DirEntry, WalkBuilder, WalkState};
use nucleo::Injector;

use crate::item::{Item, Preview};
use crate::matcher::fill_columns;

/// Returned by [`Sink::push`] once the picker has gone; the source should stop producing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the picker has closed")]
pub struct Closed;

/// Where a [`Source`] sends its items. Cheap to clone into worker threads.
#[derive(Clone)]
pub struct Sink {
    injector: Injector<Item>,
    closed: Arc<AtomicBool>,
}

impl Sink {
    pub(crate) fn new(injector: Injector<Item>, closed: Arc<AtomicBool>) -> Self {
        Self { injector, closed }
    }

    pub fn push(&self, item: Item) -> Result<(), Closed> {
        self.push_marked(item, false)
    }

    /// `hidden` items are only listed while the query starts with `.`, for path sources.
    pub(crate) fn push_marked(&self, item: Item, hidden: bool) -> Result<(), Closed> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(Closed);
        }
        self.injector
            .push(item, |item, columns| fill_columns(item, hidden, columns));
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Lines,
    Paths,
}

type Produce = Box<dyn FnOnce(Sink) -> Result<(), Closed> + Send>;

/// Produces items on a background thread while the picker is already accepting keys.
pub struct Source {
    produce: Produce,
    kind: SourceKind,
}

impl Source {
    pub fn new(produce: impl FnOnce(Sink) -> Result<(), Closed> + Send + 'static) -> Self {
        Self {
            produce: Box::new(produce),
            kind: SourceKind::Lines,
        }
    }

    /// Runs this source and then `next`, feeding one picker.
    pub fn then(self, next: Source) -> Source {
        let kind = if self.kind == SourceKind::Paths || next.kind == SourceKind::Paths {
            SourceKind::Paths
        } else {
            SourceKind::Lines
        };
        let produce: Produce = Box::new(move |sink: Sink| {
            (self.produce)(sink.clone())?;
            (next.produce)(sink)
        });
        Source { produce, kind }
    }

    pub(crate) fn kind(&self) -> SourceKind {
        self.kind
    }

    pub(crate) fn run(self, sink: Sink) {
        match (self.produce)(sink) {
            Ok(()) | Err(Closed) => {}
        }
    }
}

/// Caller-provided entries, such as history or sessions, in the order given.
pub fn lines(items: Vec<Item>) -> Source {
    Source::new(move |sink| items.into_iter().try_for_each(|item| sink.push(item)))
}

/// Files under `root`, shown and returned relative to it.
pub fn files(root: impl Into<PathBuf>) -> Source {
    walk(root.into(), Wanted::Files)
}

/// Directories under `root`, shown and returned relative to it.
pub fn directories(root: impl Into<PathBuf>) -> Source {
    walk(root.into(), Wanted::Directories)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Files,
    Directories,
}

fn walk(root: PathBuf, wanted: Wanted) -> Source {
    Source {
        produce: Box::new(move |sink| {
            walk_into(&root, wanted, &sink);
            Ok(())
        }),
        kind: SourceKind::Paths,
    }
}

fn walker(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

fn walk_into(root: &Path, wanted: Wanted, sink: &Sink) {
    walker(root).build_parallel().run(|| {
        let sink = sink.clone();
        Box::new(move |entry| {
            // An entry the walker could not read cannot be listed either.
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            let Some((item, hidden)) = entry_item(root, &entry, wanted) else {
                return WalkState::Continue;
            };
            match sink.push_marked(item, hidden) {
                Ok(()) => WalkState::Continue,
                Err(Closed) => WalkState::Quit,
            }
        })
    });
}

fn entry_item(root: &Path, entry: &DirEntry, wanted: Wanted) -> Option<(Item, bool)> {
    if entry.depth() == 0 {
        return None;
    }
    let file_type = entry.file_type()?;
    let preview = match wanted {
        Wanted::Files if file_type.is_file() || file_type.is_symlink() => {
            Preview::File(entry.path().to_path_buf())
        }
        Wanted::Directories if file_type.is_dir() => Preview::Directory(entry.path().to_path_buf()),
        _ => return None,
    };
    // A path that is not UTF-8 cannot round-trip through the returned String.
    let relative = entry.path().strip_prefix(root).ok()?.to_str()?;
    let hidden = relative
        .split(MAIN_SEPARATOR)
        .any(|part| part.starts_with('.'));
    Some((Item::new(relative, relative).with_preview(preview), hidden))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::matcher::{Matcher, settle};

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join(".config")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/nested/deep.rs"), "").unwrap();
        fs::write(root.join("target/debug/app"), "").unwrap();
        fs::write(root.join("build.log"), "").unwrap();
        fs::write(root.join(".config/settings"), "").unwrap();
        fs::write(root.join(".git/HEAD"), "").unwrap();
        dir
    }

    fn collect(source: Source) -> Vec<String> {
        let mut matcher = Matcher::new(SourceKind::Lines, None);
        source.run(matcher.sink());
        settle(&mut matcher);
        let mut values: Vec<String> = (0..matcher.matched())
            .map(|index| matcher.get(index).unwrap().value.clone())
            .collect();
        values.sort();
        values
    }

    #[test]
    fn files_respect_gitignore_and_skip_git_metadata() {
        let dir = tree();
        assert_eq!(
            collect(files(dir.path())),
            [
                ".config/settings",
                ".gitignore",
                "src/main.rs",
                "src/nested/deep.rs"
            ]
        );
    }

    #[test]
    fn directories_are_relative_and_exclude_the_root() {
        let dir = tree();
        assert_eq!(
            collect(directories(dir.path())),
            [".config", "src", "src/nested"]
        );
    }

    #[test]
    fn hidden_paths_are_marked_and_filtered_until_the_query_starts_with_a_dot() {
        let dir = tree();
        let mut matcher = Matcher::new(SourceKind::Paths, None);
        files(dir.path()).run(matcher.sink());
        settle(&mut matcher);
        assert_eq!(matcher.total(), 4);
        assert_eq!(matcher.matched(), 2);
        matcher.set_query(".conf");
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, ".config/settings");
    }

    #[test]
    fn file_items_preview_their_path() {
        let dir = tree();
        let mut matcher = Matcher::new(SourceKind::Paths, None);
        files(dir.path()).run(matcher.sink());
        matcher.set_query("main");
        settle(&mut matcher);
        let item = matcher.get(0).unwrap();
        assert_eq!(item.display, "src/main.rs");
        assert_eq!(item.preview, Preview::File(dir.path().join("src/main.rs")));
    }

    #[test]
    fn lines_keep_their_order_and_stop_once_closed() {
        let mut matcher = Matcher::new(SourceKind::Lines, None);
        let sink = matcher.sink();
        lines(vec![Item::new("b", "2"), Item::new("a", "1")]).run(sink.clone());
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, "2");
        assert_eq!(matcher.get(1).unwrap().value, "1");
        drop(matcher);
        assert_eq!(sink.push(Item::new("c", "3")), Err(Closed));
    }

    #[test]
    fn chained_sources_feed_one_picker_in_order() {
        let mut matcher = Matcher::new(SourceKind::Lines, None);
        let first = lines(vec![Item::new("first", "1")]);
        let second = lines(vec![Item::new("second", "2")]);
        first.then(second).run(matcher.sink());
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, "1");
        assert_eq!(matcher.get(1).unwrap().value, "2");
    }
}
