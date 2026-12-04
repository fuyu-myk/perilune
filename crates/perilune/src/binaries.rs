//! Sessions run from a copy of perilune-host and peri, so rebuilding, updating or deleting
//! the app leaves running shells and new panes working.

use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use perilune_config::{Paths, binaries_root, hold_lease, install_binaries, prune_binaries};

/// How often copies are looked over again while the app runs, so one an old session ran
/// from goes once that session ends, not at the next launch.
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

pub struct Binaries {
    dir: PathBuf,
    /// Held while the app runs, so no other copy of the app removes this one.
    _lease: File,
    /// Dropped with the app, which stops the pruning.
    _pruning: Sender<()>,
}

impl Binaries {
    /// Copies the binaries beside the app unless that copy exists, then removes copies
    /// nothing runs from in the background, at once and every hour after. `None` leaves
    /// sessions running from beside the app.
    pub fn install(paths: &Paths) -> Option<Self> {
        let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
        let source = exe.parent()?;
        let root = binaries_root(paths);
        let dir = match install_binaries(&root, source) {
            Ok(dir) => dir,
            Err(err) => {
                eprintln!(
                    "perilune: sessions run from {} since copying perilune-host and peri failed: {err}",
                    source.display()
                );
                return None;
            }
        };
        let lease = hold_lease(&dir)?;
        let pruning = keep_pruning(root, dir.clone(), PRUNE_EVERY);
        Some(Self {
            dir,
            _lease: lease,
            _pruning: pruning,
        })
    }

    pub fn host(&self) -> PathBuf {
        self.dir.join("perilune-host")
    }

    pub fn peri(&self) -> PathBuf {
        self.dir.join("peri")
    }
}

/// Removes the copies under `root` but `keep` that nothing runs from, now and every `every`
/// after, until the returned sender is dropped.
fn keep_pruning(root: PathBuf, keep: PathBuf, every: Duration) -> Sender<()> {
    let (stop, stopped) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            if let Err(err) = prune_binaries(&root, &keep) {
                eprintln!("perilune: could not remove old copies of the binaries: {err}");
            }
            if stopped.recv_timeout(every) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    stop
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Instant;

    use perilune_config::{hold_lease, install_binaries};

    use super::*;

    /// Binaries in `dir` that get a copy of their own, told apart by `build`.
    fn built(dir: &Path, build: &str) {
        for name in ["perilune-host", "peri"] {
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/sh\necho {name} {build}\n")).expect("written");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("runnable");
        }
    }

    #[test]
    fn a_copy_that_falls_out_of_use_goes_while_the_app_runs() {
        let data = tempfile::tempdir().expect("a data dir");
        let old_build = tempfile::tempdir().expect("an old build");
        let new_build = tempfile::tempdir().expect("a new build");
        built(old_build.path(), "1");
        built(new_build.path(), "22");
        let root = data.path().join("bin");
        let old = install_binaries(&root, old_build.path()).expect("the old copy");
        let session = hold_lease(&old).expect("a session running from it");
        let current = install_binaries(&root, new_build.path()).expect("the app's copy");
        let pruning = keep_pruning(root, current.clone(), Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(100));
        assert!(old.exists(), "a session still runs from it");
        drop(session);
        let deadline = Instant::now() + Duration::from_secs(5);
        while old.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!old.exists(), "nothing runs from it any more");
        assert!(current.exists(), "the app runs from it");
        drop(pruning);
    }
}
