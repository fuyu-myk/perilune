//! Resolving arguments to paths and measuring what lives under them.

use std::fs::{self, Metadata};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use super::TargetKind;

const WALK_ENTRIES: u64 = 100_000;
const WALK_TIME: Duration = Duration::from_millis(200);

/// Shared by every walk in one analysis, so a huge tree cannot stall the prompt.
#[derive(Debug)]
pub(super) struct Budget {
    deadline: Instant,
    entries_left: u64,
}

impl Budget {
    pub fn new(entries: u64, time: Duration) -> Self {
        Self {
            deadline: Instant::now() + time,
            entries_left: entries,
        }
    }

    pub fn standard() -> Self {
        Self::new(WALK_ENTRIES, WALK_TIME)
    }

    fn spend(&mut self) -> bool {
        if self.entries_left == 0 || Instant::now() >= self.deadline {
            self.entries_left = 0;
            return false;
        }
        self.entries_left -= 1;
        true
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Usage {
    pub files: u64,
    pub bytes: u64,
    pub truncated: bool,
}

pub(super) fn kind_of(meta: &Metadata) -> TargetKind {
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        TargetKind::Symlink
    } else if file_type.is_dir() {
        TargetKind::Directory
    } else if file_type.is_block_device() || file_type.is_char_device() {
        TargetKind::Device
    } else {
        TargetKind::File
    }
}

/// Counts the non-directory entries under `root` without following symlinks.
pub(super) fn walk(root: &Path, budget: &mut Budget) -> Usage {
    let mut usage = Usage::default();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            usage.truncated = true;
            continue;
        };
        for entry in entries {
            if !budget.spend() {
                usage.truncated = true;
                return usage;
            }
            let Ok((entry, file_type)) = entry.and_then(|e| e.file_type().map(|t| (e, t))) else {
                usage.truncated = true;
                continue;
            };
            if file_type.is_dir() {
                pending.push(entry.path());
                continue;
            }
            usage.files += 1;
            if file_type.is_file() {
                usage.bytes += entry.metadata().map_or(0, |meta| meta.len());
            }
        }
    }
    usage
}

/// Makes `arg` absolute against `cwd`, resolving `.`, `..` and symlinks in the parent
/// but never the final component, which is what commands like `rm` act on.
pub(super) fn resolve(arg: &str, cwd: &Path, home: &Path) -> PathBuf {
    let expanded = match arg.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(arg),
    };
    let lexical = normalize(&cwd.join(expanded));
    match (lexical.parent(), lexical.file_name()) {
        (Some(parent), Some(name)) => fs::canonicalize(parent)
            .map(|parent| parent.join(name))
            .unwrap_or(lexical),
        _ => lexical,
    }
}

pub(super) fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| normalize(path))
}

fn normalize(path: &Path) -> PathBuf {
    path.components()
        .fold(PathBuf::new(), |mut out, component| {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other),
            }
            out
        })
}

/// `/`, the home directory, or the root of a mounted filesystem.
pub(super) fn is_critical(resolved: &Path, home: &Path) -> bool {
    resolved.parent().is_none() || resolved == home || is_mount_root(resolved)
}

fn is_mount_root(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    path.parent()
        .and_then(|parent| fs::metadata(parent).ok())
        .is_some_and(|parent| parent.dev() != meta.dev())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_handles_relative_home_and_dots() {
        let cwd = Path::new("/nonexistent/work");
        let home = Path::new("/nonexistent/home");
        assert_eq!(
            resolve("a/../b", cwd, home),
            Path::new("/nonexistent/work/b")
        );
        assert_eq!(resolve("~", cwd, home), home);
        assert_eq!(resolve("~/x", cwd, home), Path::new("/nonexistent/home/x"));
        assert_eq!(
            resolve("/etc/./x", cwd, home).file_name(),
            Some("x".as_ref())
        );
        assert_eq!(resolve("/..", cwd, home), Path::new("/"));
        assert_eq!(
            resolve("~other", cwd, home),
            Path::new("/nonexistent/work/~other")
        );
    }

    #[test]
    fn root_and_home_are_critical() {
        let home = Path::new("/nonexistent/home");
        assert!(is_critical(Path::new("/"), home));
        assert!(is_critical(home, home));
        assert!(!is_critical(Path::new("/nonexistent/home/x"), home));
    }

    #[test]
    fn walk_counts_files_and_respects_the_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir(dir.path().join("sub")).expect("mkdir");
        fs::write(dir.path().join("a"), b"12345").expect("write");
        fs::write(dir.path().join("sub/b"), b"123").expect("write");
        let usage = walk(dir.path(), &mut Budget::standard());
        assert_eq!(
            usage,
            Usage {
                files: 2,
                bytes: 8,
                truncated: false
            }
        );
        let limited = walk(dir.path(), &mut Budget::new(1, WALK_TIME));
        assert!(limited.truncated);
        assert!(limited.files <= 1);
    }
}
