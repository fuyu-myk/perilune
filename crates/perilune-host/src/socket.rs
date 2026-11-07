//! The session's socket: bound once at start, and again if its file disappears, as when a
//! cleaner empties the runtime directory while the session runs on.

use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use perilune_config::Paths;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

use crate::connection::accept_loop;
use crate::session::Event;

/// How often a session makes sure its socket is still where clients look for it.
const CHECK_EVERY: Duration = Duration::from_secs(30);

pub fn bind(path: &Path) -> Result<UnixListener> {
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            bail!("a session is already listening on {}", path.display());
        }
        std::fs::remove_file(path).context("removing a stale socket")?;
    }
    let listener =
        UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// The socket file a listener was bound at, to tell when it is removed or replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    device: u64,
    inode: u64,
}

pub fn bound(path: &Path) -> Option<Bound> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.file_type().is_socket().then(|| Bound {
        device: meta.dev(),
        inode: meta.ino(),
    })
}

/// Binds again when the socket file is no longer the one bound. A missing file is tried
/// again at every check; a file that is there but cannot be taken over is left until it
/// changes.
fn rebind_if_missing(
    paths: &Paths,
    path: &Path,
    current: &mut Option<Bound>,
) -> Option<UnixListener> {
    let now = bound(path);
    if now.is_some() && now == *current {
        return None;
    }
    let rebound = paths
        .private_run_dir()
        .map_err(anyhow::Error::from)
        .and_then(|_| bind(path));
    *current = bound(path);
    match rebound {
        Ok(listener) => Some(listener),
        Err(err) => {
            eprintln!(
                "perilune-host: could not bind {} again: {err:#}",
                path.display()
            );
            None
        }
    }
}

pub async fn keep(
    paths: Paths,
    path: PathBuf,
    mut current: Option<Bound>,
    events: mpsc::Sender<Event>,
) {
    let mut checks = tokio::time::interval(CHECK_EVERY);
    checks.tick().await;
    loop {
        checks.tick().await;
        if let Some(listener) = rebind_if_missing(&paths, &path, &mut current) {
            tokio::spawn(accept_loop(listener, events.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_removed_socket_is_bound_again() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(dir.path().to_path_buf()),
            "PERILUNE_RUNTIME_DIR" => Some(run.clone()),
            _ => None,
        })
        .unwrap();
        paths.private_run_dir().unwrap();
        let path = paths.socket_path("abcdefgh");
        let _first = bind(&path).unwrap();
        let mut current = bound(&path);
        assert!(rebind_if_missing(&paths, &path, &mut current).is_none());

        std::fs::remove_dir_all(&run).unwrap();
        let _second = rebind_if_missing(&paths, &path, &mut current).expect("bound again");
        assert!(std::os::unix::net::UnixStream::connect(&path).is_ok());
        let mode = std::fs::metadata(&run).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(rebind_if_missing(&paths, &path, &mut current).is_none());
    }
}
