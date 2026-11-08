//! Sessions run from a copy of perilune-host and peri, so rebuilding, updating or deleting
//! the app leaves running shells and new panes working.

use std::fs::File;
use std::path::PathBuf;

use perilune_config::{Paths, binaries_root, hold_lease, install_binaries, prune_binaries};

pub struct Binaries {
    dir: PathBuf,
    /// Held while the app runs, so no other copy of the app removes this one.
    _lease: File,
}

impl Binaries {
    /// Copies the binaries beside the app unless that copy exists, then removes copies
    /// nothing runs from in the background. `None` leaves sessions running from beside
    /// the app.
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
        let keep = dir.clone();
        std::thread::spawn(move || {
            if let Err(err) = prune_binaries(&root, &keep) {
                eprintln!("perilune: could not remove old copies of the binaries: {err}");
            }
        });
        Some(Self { dir, _lease: lease })
    }

    pub fn host(&self) -> PathBuf {
        self.dir.join("perilune-host")
    }

    pub fn peri(&self) -> PathBuf {
        self.dir.join("peri")
    }
}
