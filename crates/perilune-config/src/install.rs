//! Copies of perilune-host and peri that sessions run from, so rebuilding, updating or
//! deleting the app leaves running shells and new panes working. Each copy sits in a
//! folder named for the binaries it came from. Whatever runs from a copy holds a shared
//! lock on its lease, and folders nobody holds are removed.

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::Paths;

const LEASE: &str = ".lease";
const BINARIES: [&str; 2] = ["perilune-host", "peri"];
const STAGING: &str = ".staging-";
/// Inside a copy, the folder holding only what sessions run as commands.
const COMMANDS: &str = "path";
/// A staging folder this old was left by an install that never finished.
const STALE_STAGING: Duration = Duration::from_secs(60 * 60);

/// Where the copies live.
pub fn binaries_root(paths: &Paths) -> PathBuf {
    paths.data_dir.join("bin")
}

/// The copy of the binaries in `source`, made under `root` unless it is already there.
pub fn install_binaries(root: &Path, source: &Path) -> io::Result<PathBuf> {
    let target = root.join(key(source)?);
    if complete(&target) {
        return Ok(target);
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    let staging = root.join(format!("{STAGING}{}", std::process::id()));
    remove_if_there(&staging)?;
    let staged = stage(&staging, source).and_then(|()| {
        // Only a copy left incomplete by hand is in the way; a finished one wins the race.
        if target.exists() && !complete(&target) {
            fs::remove_dir_all(&target)?;
        }
        match fs::rename(&staging, &target) {
            Err(_) if complete(&target) => remove_if_there(&staging),
            other => other,
        }
    });
    if let Err(err) = staged {
        // The install error is the one worth reporting.
        remove_if_there(&staging).ok();
        return Err(err);
    }
    Ok(target)
}

fn stage(staging: &Path, source: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(staging)?;
    for name in BINARIES {
        fs::copy(source.join(name), staging.join(name))?;
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staging.join(LEASE))?;
    Ok(())
}

/// The folder sessions put on `PATH` so `peri` runs as a command: `path/` in a copy,
/// holding only a link to the copy's `peri`, made the first time it is asked for. `None`
/// for a folder that is not a copy, such as a build folder.
pub fn command_dir(copy: &Path) -> io::Result<Option<PathBuf>> {
    if !copy.join(LEASE).is_file() {
        return Ok(None);
    }
    let dir = copy.join(COMMANDS);
    let link = dir.join("peri");
    if fs::symlink_metadata(&link).is_ok() {
        return Ok(Some(dir));
    }
    // Two hosts starting at once may both get here; whichever is second finds it made.
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
        _ => {}
    }
    match std::os::unix::fs::symlink("../peri", &link) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => Err(err),
        _ => Ok(Some(dir)),
    }
}

/// Keeps `dir` from being removed for as long as the returned file is open. `None` when
/// `dir` is not a copy, as when running from a build folder.
pub fn hold_lease(dir: &Path) -> Option<File> {
    let lease = File::open(dir.join(LEASE)).ok()?;
    lease.try_lock_shared().ok()?;
    Some(lease)
}

/// Removes every copy under `root` but `keep` that nothing runs from. Returns how many.
pub fn prune_binaries(root: &Path, keep: &Path) -> io::Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(root)? {
        let dir = entry?.path();
        if dir == keep || !dir.is_dir() {
            continue;
        }
        if unused(&dir)? {
            fs::remove_dir_all(&dir)?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn unused(dir: &Path) -> io::Result<bool> {
    let staging = dir
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(STAGING));
    if staging {
        let age = fs::metadata(dir)?.modified()?.elapsed().unwrap_or_default();
        return Ok(age > STALE_STAGING);
    }
    let lease = match File::open(dir.join(LEASE)) {
        Ok(lease) => lease,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(err) => return Err(err),
    };
    match lease.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

fn complete(dir: &Path) -> bool {
    let runnable = |name: &str| {
        fs::metadata(dir.join(name))
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    BINARIES.iter().all(|name| runnable(name)) && dir.join(LEASE).is_file()
}

fn remove_if_there(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Names the copy after each binary's size and modification time, which every build and
/// update changes.
fn key(source: &Path) -> io::Result<String> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for name in BINARIES {
        let meta = fs::metadata(source.join(name))?;
        let modified = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for byte in meta
            .len()
            .to_le_bytes()
            .into_iter()
            .chain(modified.to_le_bytes())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    Ok(format!("{hash:016x}"))
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    /// Marks a binary as built at `at`, for a newer build.
    fn touch(path: &Path, at: SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(at))
            .expect("touch");
    }

    fn source(dir: &Path) {
        for name in BINARIES {
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/sh\necho {name}\n")).expect("write");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
        }
    }

    #[test]
    fn a_copy_is_made_once_and_runs() {
        let built = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        source(built.path());
        let root = data.path().join("bin");
        let copy = install_binaries(&root, built.path()).unwrap();
        assert!(complete(&copy), "both binaries and the lease");
        let host = fs::metadata(copy.join("perilune-host")).unwrap();
        assert_eq!(host.permissions().mode() & 0o777, 0o755);
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let again = install_binaries(&root, built.path()).unwrap();
        assert_eq!(again, copy);
        let unchanged = fs::metadata(copy.join("perilune-host")).unwrap();
        assert_eq!(unchanged.modified().unwrap(), host.modified().unwrap());
    }

    #[test]
    fn a_new_build_gets_a_folder_of_its_own() {
        let built = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        source(built.path());
        let first = install_binaries(data.path(), built.path()).unwrap();
        touch(
            &built.path().join("peri"),
            SystemTime::now() + Duration::from_secs(5),
        );
        let second = install_binaries(data.path(), built.path()).unwrap();
        assert_ne!(first, second);
        assert!(complete(&first) && complete(&second));
    }

    #[test]
    fn copies_nothing_runs_from_are_removed() {
        let built = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        source(built.path());
        let old = install_binaries(data.path(), built.path()).unwrap();
        touch(
            &built.path().join("peri"),
            SystemTime::now() + Duration::from_secs(5),
        );
        let held = install_binaries(data.path(), built.path()).unwrap();
        let lease = hold_lease(&held).expect("a copy has a lease");
        touch(
            &built.path().join("peri"),
            SystemTime::now() + Duration::from_secs(10),
        );
        let current = install_binaries(data.path(), built.path()).unwrap();
        assert_eq!(prune_binaries(data.path(), &current).unwrap(), 1);
        assert!(!old.exists(), "nothing held the old copy");
        assert!(held.exists() && current.exists());
        drop(lease);
        assert_eq!(prune_binaries(data.path(), &current).unwrap(), 1);
        assert!(!held.exists() && current.exists());
    }

    #[test]
    fn a_build_folder_has_no_lease_and_missing_binaries_fail() {
        let built = tempfile::tempdir().unwrap();
        source(built.path());
        assert!(hold_lease(built.path()).is_none());
        let empty = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        assert!(install_binaries(data.path(), empty.path()).is_err());
        assert_eq!(
            fs::read_dir(data.path()).unwrap().count(),
            0,
            "no staging left"
        );
    }

    #[test]
    fn a_copy_offers_a_folder_holding_only_peri() {
        let build = tempfile::tempdir().expect("a build dir");
        let data = tempfile::tempdir().expect("a data dir");
        source(build.path());
        let copy = install_binaries(&data.path().join("bin"), build.path()).expect("a copy");
        let dir = command_dir(&copy)
            .expect("readable")
            .expect("a copy has one");
        assert_eq!(dir, copy.join("path"));
        let names: Vec<_> = fs::read_dir(&dir)
            .expect("listed")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(names, ["peri"]);
        let target = fs::canonicalize(dir.join("peri")).expect("a link that resolves");
        assert_eq!(
            target,
            fs::canonicalize(copy.join("peri")).expect("the copy's peri")
        );
        assert_eq!(
            command_dir(&copy).expect("again").as_deref(),
            Some(dir.as_path())
        );
        assert_eq!(
            command_dir(build.path()).expect("readable"),
            None,
            "a build folder"
        );
    }
}
