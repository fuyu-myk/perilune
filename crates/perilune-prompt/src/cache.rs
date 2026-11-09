//! Slow segments computed in the background, kept so the next render can use them: git
//! status per repository and toolchain versions per project and program.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use perilune_config::{PathError, ensure_private_dir, verify_private_file};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::git::{GitInfo, Head};
use crate::toolchain::{VERSION_TTL, VersionKey};

const MAX_ENTRY_BYTES: u64 = 64 * 1024;
/// Entry file names start with what they hold.
const GIT: &str = "git";
const TOOLCHAIN: &str = "toolchain";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedGit {
    pub info: GitInfo,
    pub written_at: SystemTime,
}

impl CachedGit {
    /// The cached counts while HEAD still names what they were computed for, else HEAD alone.
    pub fn for_head(self, head: Head) -> GitInfo {
        if self.info.head.same_target(&head) {
            GitInfo { head, ..self.info }
        } else {
            GitInfo::head_only(head)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedVersion {
    /// Empty when the tool gave no version, so it is not asked again until stale.
    pub version: String,
    pub written_at: SystemTime,
}

impl CachedVersion {
    /// Whether it is old enough to ask the tool again.
    pub fn stale(&self, now: SystemTime) -> bool {
        now.duration_since(self.written_at)
            .is_ok_and(|age| age > VERSION_TTL)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error(transparent)]
    Directory(#[from] PathError),
    #[error("could not encode a prompt cache entry: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("could not write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
}

#[derive(Serialize, Deserialize)]
struct Entry<I> {
    /// Guards against two entries that hash alike.
    root: String,
    written_at_ms: u64,
    info: I,
}

/// One small JSON file per repository inside a private directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCache {
    dir: PathBuf,
}

impl PromptCache {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: cache_dir.into(),
        }
    }

    /// The cached status, or `None` when there is none or it cannot be trusted.
    pub fn load(&self, repo_root: &Path) -> Option<CachedGit> {
        let id = repo_root.to_string_lossy();
        let (info, written_at) = self.load_entry(GIT, &id)?;
        Some(CachedGit { info, written_at })
    }

    /// Replaces the entry atomically, so a concurrent render sees the old or the new one.
    pub fn store(&self, repo_root: &Path, info: &GitInfo) -> Result<(), CacheError> {
        self.store_entry(GIT, &repo_root.to_string_lossy(), info)
    }

    /// The version last asked of this program in this project; empty when it gave none.
    pub fn load_version(&self, key: &VersionKey) -> Option<CachedVersion> {
        let (version, written_at) = self.load_entry(TOOLCHAIN, &key.id())?;
        Some(CachedVersion {
            version,
            written_at,
        })
    }

    pub fn store_version(&self, key: &VersionKey, version: &str) -> Result<(), CacheError> {
        self.store_entry(TOOLCHAIN, &key.id(), &version)
    }

    fn load_entry<I: DeserializeOwned>(&self, kind: &str, id: &str) -> Option<(I, SystemTime)> {
        let path = self.entry_path(kind, id);
        verify_private_file(&path).ok()?;
        let mut bytes = Vec::new();
        File::open(&path)
            .ok()?
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return None;
        }
        let entry: Entry<I> = serde_json::from_slice(&bytes).ok()?;
        (entry.root == id).then(|| {
            let written_at = SystemTime::UNIX_EPOCH + Duration::from_millis(entry.written_at_ms);
            (entry.info, written_at)
        })
    }

    fn store_entry<I: Serialize>(&self, kind: &str, id: &str, info: &I) -> Result<(), CacheError> {
        ensure_private_dir(&self.dir)?;
        let written_at_ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            });
        let entry = Entry {
            root: id.to_owned(),
            written_at_ms,
            info,
        };
        let bytes = serde_json::to_vec(&entry)?;
        let path = self.entry_path(kind, id);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        write_then_rename(&temp, &path, &bytes).map_err(|source| {
            // The write error is the one worth reporting; a leftover temp file is harmless.
            fs::remove_file(&temp).ok();
            CacheError::Write { path, source }
        })
    }

    fn entry_path(&self, kind: &str, id: &str) -> PathBuf {
        let hash = fnv1a64(id.as_bytes());
        self.dir.join(format!("{kind}-{hash:016x}.json"))
    }
}

fn write_then_rename(temp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(temp)?;
    file.write_all(bytes)?;
    fs::rename(temp, path)
}

/// 64-bit FNV-1a: stable across builds and platforms, unlike `DefaultHasher`.
fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes.iter().fold(OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(PRIME)
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn info() -> GitInfo {
        GitInfo {
            staged: 2,
            modified: 1,
            complete: true,
            ..GitInfo::head_only(Head::Branch("main".into()))
        }
    }

    #[test]
    fn fnv1a_matches_the_reference_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn entries_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PromptCache::new(dir.path().join("prompt"));
        let root = Path::new("/Users/me/Coding/perilune");
        assert_eq!(cache.load(root), None);
        let before = SystemTime::now() - Duration::from_secs(1);
        cache.store(root, &info()).unwrap();
        let loaded = cache.load(root).unwrap();
        assert_eq!(loaded.info, info());
        assert!(loaded.written_at >= before);
        assert_eq!(cache.load(Path::new("/Users/me/elsewhere")), None);
        let mut updated = info();
        updated.untracked = 5;
        cache.store(root, &updated).unwrap();
        assert_eq!(cache.load(root).unwrap().info, updated);
    }

    #[test]
    fn files_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("prompt");
        let cache = PromptCache::new(&cache_dir);
        let root = Path::new("/srv/repo");
        cache.store(root, &info()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&cache_dir), 0o700);
        let entries: Vec<PathBuf> = fs::read_dir(&cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(
            entries,
            vec![cache.entry_path(GIT, &root.to_string_lossy())]
        );
        assert_eq!(mode(&entries[0]), 0o600);

        fs::set_permissions(&entries[0], fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(cache.load(root), None, "loosened files are ignored");
    }

    #[test]
    fn a_shared_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
        let err = PromptCache::new(&shared).store(Path::new("/r"), &info());
        assert!(matches!(err, Err(CacheError::Directory(_))));
    }

    #[test]
    fn corrupt_or_mismatched_entries_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = PromptCache::new(dir.path().join("prompt"));
        let root = Path::new("/srv/repo");
        cache.store(root, &info()).unwrap();
        let path = cache.entry_path(GIT, &root.to_string_lossy());
        fs::write(&path, "{not json").unwrap();
        assert_eq!(cache.load(root), None);
        let foreign = r#"{"root":"/other","written_at_ms":0,"info":{"head":{"kind":"branch","name":"x"},"staged":0,"modified":0,"untracked":0,"conflicted":0,"ahead":0,"behind":0,"complete":true}}"#;
        fs::write(&path, foreign).unwrap();
        assert_eq!(cache.load(root), None);
    }

    #[test]
    fn cached_counts_apply_only_to_the_same_head() {
        let cached = CachedGit {
            info: info(),
            written_at: SystemTime::UNIX_EPOCH,
        };
        let same = cached.clone().for_head(Head::Unborn("main".into()));
        assert_eq!(same.staged, 2);
        assert_eq!(same.head, Head::Unborn("main".into()));
        let switched = cached.for_head(Head::Branch("feature".into()));
        assert_eq!(switched, GitInfo::head_only(Head::Branch("feature".into())));
    }
}
