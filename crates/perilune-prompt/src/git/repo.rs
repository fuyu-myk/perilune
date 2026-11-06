use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use perilune_safety::text::strip;
use rustix::fs::{Mode, OFlags};

use super::{GitError, Head};

const MAX_POINTER_BYTES: usize = 4096;
const MAX_HEAD_BYTES: usize = 4096;
/// Larger packed-refs files are not scanned; HEAD's branch is then assumed to exist.
const MAX_PACKED_REFS_BYTES: u64 = 1 << 20;
const SHORT_ID_LEN: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The working tree's top directory.
    pub root: PathBuf,
    pub git_dir: PathBuf,
    /// Both the working tree and the git directory belong to the effective user.
    pub owned_by_us: bool,
}

/// Walks up from `cwd` to the nearest `.git`, which may be a directory or a `gitdir:` file.
pub fn find_repo(cwd: &Path) -> Option<Repo> {
    for dir in cwd.ancestors() {
        let marker = dir.join(".git");
        let Ok(meta) = fs::metadata(&marker) else {
            continue;
        };
        let git_dir = if meta.is_dir() {
            marker
        } else {
            follow_gitdir_file(&marker)?
        };
        return Some(Repo {
            owned_by_us: owned_by_us(dir) && owned_by_us(&git_dir),
            root: dir.to_path_buf(),
            git_dir,
        });
    }
    None
}

fn follow_gitdir_file(marker: &Path) -> Option<PathBuf> {
    let bytes = read_small_file(marker, MAX_POINTER_BYTES).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let target = Path::new(text.strip_prefix("gitdir:")?.trim());
    let git_dir = marker.parent()?.join(target);
    git_dir.is_dir().then_some(git_dir)
}

fn owned_by_us(path: &Path) -> bool {
    let euid = rustix::process::geteuid().as_raw();
    fs::metadata(path).is_ok_and(|meta| meta.uid() == euid)
}

/// Reads HEAD without running git. Branch names are stripped of anything that is not text.
pub fn read_head(git_dir: &Path) -> Result<Head, GitError> {
    let path = git_dir.join("HEAD");
    let bytes = read_small_file(&path, MAX_HEAD_BYTES)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_end();
    if let Some(target) = text.strip_prefix("ref:").map(str::trim)
        && !target.is_empty()
    {
        let name = strip(target.strip_prefix("refs/heads/").unwrap_or(target));
        return Ok(if ref_exists(git_dir, target) {
            Head::Branch(name)
        } else {
            Head::Unborn(name)
        });
    }
    if is_object_id(text) {
        return Ok(Head::Detached(text[..SHORT_ID_LEN].to_owned()));
    }
    Err(GitError::InvalidHead { path })
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ref_exists(git_dir: &Path, target: &str) -> bool {
    let safe = target.starts_with("refs/")
        && target
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if !safe {
        return false;
    }
    let common = common_dir(git_dir);
    common.join(target).is_file() || packed_ref_exists(&common, target)
}

/// Linked worktrees keep HEAD in their own directory but refs in the shared one.
fn common_dir(git_dir: &Path) -> PathBuf {
    read_small_file(&git_dir.join("commondir"), MAX_POINTER_BYTES)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|text| git_dir.join(text.trim()))
        .unwrap_or_else(|| git_dir.to_path_buf())
}

fn packed_ref_exists(common: &Path, target: &str) -> bool {
    let Ok(file) = open_regular(&common.join("packed-refs")) else {
        return false;
    };
    if file
        .metadata()
        .is_ok_and(|meta| meta.len() > MAX_PACKED_REFS_BYTES)
    {
        return true;
    }
    BufReader::new(file.take(MAX_PACKED_REFS_BYTES))
        .split(b'\n')
        .map_while(Result::ok)
        .any(|line| line.splitn(2, |b| *b == b' ').nth(1) == Some(target.as_bytes()))
}

/// Reads at most `limit` bytes from a regular file without blocking on FIFOs or devices.
pub(super) fn read_small_file(path: &Path, limit: usize) -> Result<Vec<u8>, GitError> {
    let file = open_regular(path)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| GitError::Read {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() > limit {
        return Err(GitError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(bytes)
}

/// Checks the type before opening as well as after, since opening some devices has effects.
fn open_regular(path: &Path) -> Result<File, GitError> {
    let read_error = |source: std::io::Error| GitError::Read {
        path: path.to_path_buf(),
        source,
    };
    let not_regular = || GitError::NotRegularFile {
        path: path.to_path_buf(),
    };
    if !fs::metadata(path).map_err(read_error)?.is_file() {
        return Err(not_regular());
    }
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = File::from(
        rustix::fs::open(path, flags, Mode::empty()).map_err(|err| read_error(err.into()))?,
    );
    if !file.metadata().map_err(read_error)?.is_file() {
        return Err(not_regular());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_ids_are_forty_or_sixty_four_hex_digits() {
        assert!(is_object_id(&"a".repeat(40)));
        assert!(is_object_id(&"0".repeat(64)));
        assert!(!is_object_id(&"g".repeat(40)));
        assert!(!is_object_id("abc"));
    }

    #[test]
    fn oversized_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("HEAD");
        fs::write(&path, vec![b'x'; MAX_HEAD_BYTES + 1]).unwrap();
        assert!(matches!(
            read_small_file(&path, MAX_HEAD_BYTES),
            Err(GitError::TooLarge { .. })
        ));
    }

    #[test]
    fn refs_cannot_escape_the_git_directory() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(dir.path().join("outside"), "").unwrap();
        assert!(!ref_exists(&git_dir, "refs/../../outside"));
        assert!(!ref_exists(&git_dir, "/etc/passwd"));
    }
}
