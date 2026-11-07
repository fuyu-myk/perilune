//! Keeps the files sidebars current: one watcher over the folders they show, each
//! watched on its own, with bursts of changes gathered before the folders are read again.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::events::{self, AppEvent};

/// How long changes gather before the sidebars hear of them.
const SETTLE: Duration = Duration::from_millis(150);

pub struct Watcher {
    inner: RecommendedWatcher,
    watched: HashSet<PathBuf>,
}

impl Watcher {
    pub fn spawn() -> notify::Result<Self> {
        let (sender, receiver) = mpsc::channel::<PathBuf>();
        let inner = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else {
                return;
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
        std::thread::Builder::new()
            .name("files-watch".into())
            .spawn(move || gather(&receiver))
            .map_err(|err| notify::Error::generic(&err.to_string()))?;
        Ok(Self {
            inner,
            watched: HashSet::new(),
        })
    }

    /// Watches exactly `dirs`, starting and stopping only what changed.
    pub fn watch_only(&mut self, dirs: HashSet<PathBuf>) {
        let gone: Vec<PathBuf> = self.watched.difference(&dirs).cloned().collect();
        for dir in gone {
            // A folder that went away stopped being watched with it.
            self.inner.unwatch(&dir).unwrap_or_default();
            self.watched.remove(&dir);
        }
        for dir in dirs {
            if !self.watched.contains(&dir)
                && self.inner.watch(&dir, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched.insert(dir);
            }
        }
    }
}

/// Gathers changed paths until they settle, then sends the folders holding them.
fn gather(receiver: &mpsc::Receiver<PathBuf>) {
    while let Ok(first) = receiver.recv() {
        let mut changed = BTreeSet::from([first]);
        while let Ok(path) = receiver.recv_timeout(SETTLE) {
            changed.insert(path);
        }
        let dirs: BTreeSet<PathBuf> = changed
            .into_iter()
            .flat_map(|path| {
                let parent = path.parent().map(PathBuf::from);
                [Some(path), parent]
            })
            .flatten()
            .collect();
        events::send(AppEvent::FilesChanged(dirs.into_iter().collect()));
    }
}
