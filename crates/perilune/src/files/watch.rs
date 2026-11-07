//! Keeps the files sidebars current: one watcher over the folders they show, each
//! watched on its own, with bursts of changes gathered before the folders are read again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::events::{self, AppEvent};

/// How long changes gather before the sidebars hear of them.
const SETTLE: Duration = Duration::from_millis(150);

/// Real paths, as the system reports changes, back to the paths the sidebar shows, for
/// folders reached through a link such as `/tmp`.
type Aliases = Arc<Mutex<HashMap<PathBuf, PathBuf>>>;

pub struct Watcher {
    inner: RecommendedWatcher,
    watched: HashSet<PathBuf>,
    /// Folders that could not be watched, not tried again while they stay wanted.
    failed: HashSet<PathBuf>,
    aliases: Aliases,
}

impl Watcher {
    pub fn spawn() -> notify::Result<Self> {
        let (sender, receiver) = mpsc::channel::<PathBuf>();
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
                // The receiver goes only with the app, which then needs no more news.
                if sender.send(path).is_err() {
                    return;
                }
            }
        })?;
        let aliases = Aliases::default();
        let shared = Arc::clone(&aliases);
        std::thread::Builder::new()
            .name("files-watch".into())
            .spawn(move || gather(&receiver, &shared))
            .map_err(|err| notify::Error::generic(&err.to_string()))?;
        Ok(Self {
            inner,
            watched: HashSet::new(),
            failed: HashSet::new(),
            aliases,
        })
    }

    /// Watches exactly `dirs`, changing only what differs, in one batch.
    pub fn watch_only(&mut self, dirs: HashSet<PathBuf>) {
        self.failed.retain(|dir| dirs.contains(dir));
        let gone: Vec<PathBuf> = self.watched.difference(&dirs).cloned().collect();
        let new: Vec<PathBuf> = dirs
            .into_iter()
            .filter(|dir| !self.watched.contains(dir) && !self.failed.contains(dir))
            .collect();
        if gone.is_empty() && new.is_empty() {
            return;
        }
        let mut aliases = self
            .aliases
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut batch = self.inner.paths_mut();
        for dir in gone {
            // A folder that went away stopped being watched with it.
            batch.remove(&dir).unwrap_or_default();
            aliases.retain(|_, shown| *shown != dir);
            self.watched.remove(&dir);
        }
        for dir in new {
            match batch.add(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    if let Ok(real) = std::fs::canonicalize(&dir)
                        && real != dir
                    {
                        aliases.insert(real, dir.clone());
                    }
                    self.watched.insert(dir);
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

/// Gathers changed paths until they settle, then sends the folders holding them.
fn gather(receiver: &mpsc::Receiver<PathBuf>, aliases: &Mutex<HashMap<PathBuf, PathBuf>>) {
    while let Ok(first) = receiver.recv() {
        let mut changed = BTreeSet::from([first]);
        while let Ok(path) = receiver.recv_timeout(SETTLE) {
            changed.insert(path);
        }
        let aliases = aliases
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let dirs: BTreeSet<PathBuf> = changed
            .into_iter()
            .map(|path| shown_as(path, &aliases))
            .flat_map(|path| {
                let parent = path.parent().map(Path::to_path_buf);
                [Some(path), parent]
            })
            .flatten()
            .collect();
        events::send(AppEvent::FilesChanged(dirs.into_iter().collect()));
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
}
