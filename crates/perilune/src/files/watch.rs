//! Keeps the files sidebars current: one watcher over the folders they show, each
//! watched on its own, with bursts of changes gathered before the folders are read again.
//! The watcher lives on a thread of its own, since adding a folder resolves its real path
//! and restarts the system's event stream; the interface only says which folders it wants.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::events::{self, AppEvent};

/// How long changes gather before the sidebars hear of them.
const SETTLE: Duration = Duration::from_millis(150);

enum Command {
    /// Watch exactly these folders.
    Want(HashSet<PathBuf>),
    Changed(PathBuf),
    Stop,
}

pub struct Watcher {
    commands: mpsc::Sender<Command>,
}

/// Where settled changes go: the folders to read again.
type Sink = Box<dyn Fn(Vec<PathBuf>) + Send>;

impl Watcher {
    /// A watcher whose changes reach the app as `FilesChanged` events.
    pub fn spawn() -> std::io::Result<Self> {
        Self::spawn_with(Box::new(|dirs| events::send(AppEvent::FilesChanged(dirs))))
    }

    fn spawn_with(sink: Sink) -> std::io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let changes = commands.clone();
        std::thread::Builder::new()
            .name("files-watch".into())
            .spawn(move || run(&receiver, changes, &sink))?;
        Ok(Self { commands })
    }

    /// Asks for exactly `dirs` to be watched; the watcher's thread does the work.
    pub fn watch_only(&self, dirs: HashSet<PathBuf>) {
        if self.commands.send(Command::Want(dirs)).is_err() {
            eprintln!("perilune: the files sidebar stopped watching for changes");
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // The thread is gone already if this fails, which is what stopping wants.
        self.commands.send(Command::Stop).unwrap_or_default();
    }
}

/// What is watched, what could not be, and real paths back to the shown ones.
#[derive(Default)]
struct Watched {
    dirs: HashSet<PathBuf>,
    /// Not tried again while they stay wanted.
    failed: HashSet<PathBuf>,
    /// Real paths, as the system reports changes, to the paths the sidebar shows, for
    /// folders reached through a link such as `/tmp`.
    aliases: HashMap<PathBuf, PathBuf>,
}

impl Watched {
    /// The folders to stop and to start watching to have exactly `wanted`.
    fn plan(&mut self, wanted: &HashSet<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
        self.failed.retain(|dir| wanted.contains(dir));
        let gone = self.dirs.difference(wanted).cloned().collect();
        let new = wanted
            .iter()
            .filter(|dir| !self.dirs.contains(*dir) && !self.failed.contains(*dir))
            .cloned()
            .collect();
        (gone, new)
    }

    fn apply(&mut self, inner: &mut RecommendedWatcher, wanted: &HashSet<PathBuf>) {
        let (gone, new) = self.plan(wanted);
        if gone.is_empty() && new.is_empty() {
            return;
        }
        let mut batch = inner.paths_mut();
        for dir in gone {
            // A folder that went away stopped being watched with it.
            batch.remove(&dir).unwrap_or_default();
            self.aliases.retain(|_, shown| *shown != dir);
            self.dirs.remove(&dir);
        }
        for dir in new {
            match batch.add(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    if let Ok(real) = std::fs::canonicalize(&dir)
                        && real != dir
                    {
                        self.aliases.insert(real, dir.clone());
                    }
                    self.dirs.insert(dir);
                }
                Err(err) => {
                    eprintln!("perilune: cannot watch {}: {err}", dir.display());
                    self.failed.insert(dir);
                }
            }
        }
        if let Err(err) = batch.commit() {
            eprintln!("perilune: watching folders: {err}");
        }
    }
}

fn run(receiver: &mpsc::Receiver<Command>, changes: mpsc::Sender<Command>, sink: &Sink) {
    let inner = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let event = match event {
            Ok(event) => event,
            Err(err) => {
                eprintln!("perilune: watching folders: {err}");
                return;
            }
        };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        for path in event.paths {
            // The thread stopped, so nobody needs the news.
            if changes.send(Command::Changed(path)).is_err() {
                return;
            }
        }
    });
    let mut inner = match inner {
        Ok(inner) => inner,
        Err(err) => {
            eprintln!("perilune: the files sidebar will not see changes: {err}");
            return;
        }
    };
    let mut watched = Watched::default();
    while let Ok(command) = receiver.recv() {
        let first = match command {
            Command::Want(wanted) => {
                watched.apply(&mut inner, &wanted);
                continue;
            }
            Command::Changed(path) => path,
            Command::Stop => return,
        };
        // Gather until the changes settle, still following what is wanted meanwhile.
        let mut changed = BTreeSet::from([first]);
        loop {
            match receiver.recv_timeout(SETTLE) {
                Ok(Command::Changed(path)) => {
                    changed.insert(path);
                }
                Ok(Command::Want(wanted)) => watched.apply(&mut inner, &wanted),
                Ok(Command::Stop) => return,
                Err(_) => break,
            }
        }
        let dirs: BTreeSet<PathBuf> = changed
            .into_iter()
            .map(|path| shown_as(path, &watched.aliases))
            .flat_map(|path| {
                let parent = path.parent().map(Path::to_path_buf);
                [Some(path), parent]
            })
            .flatten()
            .collect();
        sink(dirs.into_iter().collect());
    }
}

/// `path` as the sidebar knows it, when it lies in a folder reached through a link.
fn shown_as(path: PathBuf, aliases: &HashMap<PathBuf, PathBuf>) -> PathBuf {
    if let Some(shown) = aliases.get(&path) {
        return shown.clone();
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => aliases
            .get(parent)
            .map_or(path.clone(), |shown| shown.join(name)),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_under_a_linked_folder_come_back_as_the_shown_path() {
        let aliases = HashMap::from([(PathBuf::from("/private/tmp/x"), PathBuf::from("/tmp/x"))]);
        assert_eq!(
            shown_as(PathBuf::from("/private/tmp/x/new.txt"), &aliases),
            PathBuf::from("/tmp/x/new.txt")
        );
        assert_eq!(
            shown_as(PathBuf::from("/private/tmp/x"), &aliases),
            PathBuf::from("/tmp/x")
        );
        assert_eq!(
            shown_as(PathBuf::from("/elsewhere/a"), &aliases),
            PathBuf::from("/elsewhere/a")
        );
    }

    #[test]
    fn a_change_in_a_watched_folder_reaches_the_sink_as_the_shown_path() {
        let root = tempfile::tempdir().expect("temp dir");
        // On macOS the temporary folder sits behind a link (/var is /private/var), which
        // is what the shown paths must come back as.
        let shown = root.path().to_path_buf();
        let (sender, heard) = mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let watcher = Watcher::spawn_with(Box::new(move |dirs| {
            if let Ok(sender) = sender.lock() {
                sender.send(dirs).unwrap_or_default();
            }
        }))
        .expect("watcher");
        watcher.watch_only(HashSet::from([shown.clone()]));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = false;
        // FSEvents takes a moment to start, so keep touching until a change is heard.
        while !seen && std::time::Instant::now() < deadline {
            std::fs::write(shown.join("touched.txt"), "x").expect("write");
            if let Ok(dirs) = heard.recv_timeout(Duration::from_millis(700)) {
                seen = dirs.contains(&shown);
            }
        }
        assert!(seen, "a change under {} was heard", shown.display());
    }

    #[test]
    fn only_differences_are_watched_and_failures_wait_until_unwanted() {
        let mut watched = Watched {
            dirs: HashSet::from([PathBuf::from("/a"), PathBuf::from("/b")]),
            failed: HashSet::from([PathBuf::from("/bad"), PathBuf::from("/old-bad")]),
            ..Watched::default()
        };
        let wanted = HashSet::from([
            PathBuf::from("/b"),
            PathBuf::from("/c"),
            PathBuf::from("/bad"),
        ]);
        let (gone, new) = watched.plan(&wanted);
        assert_eq!(gone, [PathBuf::from("/a")]);
        assert_eq!(
            new,
            [PathBuf::from("/c")],
            "a failed folder is not tried again"
        );
        assert_eq!(watched.failed, HashSet::from([PathBuf::from("/bad")]));
    }
}
