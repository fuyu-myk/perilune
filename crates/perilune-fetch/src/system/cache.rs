//! Probe results that never change for a hardware model, kept so shells start fast.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use perilune_config::{PathError, ensure_private_dir, verify_private_file};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "hardware.json";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_AGE: Duration = Duration::from_secs(30 * DAY.as_secs());
/// Probes that timed out are retried sooner, without paying for them at every start.
const MAX_AGE_INCOMPLETE: Duration = DAY;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) struct Hardware {
    pub host: Option<String>,
    pub cpu_max_hz: Option<u64>,
    pub gpu: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum CacheError {
    #[error(transparent)]
    Directory(#[from] PathError),
    #[error("could not encode the hardware cache: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("could not write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
}

#[derive(Serialize, Deserialize)]
struct Entry {
    model: String,
    written_at_secs: u64,
    /// Whether every probe finished in time.
    complete: bool,
    hardware: Hardware,
}

/// The cached probes for `model`, unless they are missing, from another model, in a file
/// someone else could have written, or older than 30 days (one day when a probe timed out).
pub(super) fn load(dir: &Path, model: &str, now: SystemTime) -> Option<Hardware> {
    let path = dir.join(FILE_NAME);
    verify_private_file(&path).ok()?;
    // A symlink swapped in after the check fails to open, and a FIFO cannot block us.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(&path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let entry: Entry = serde_json::from_slice(&bytes).ok()?;
    let written = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(entry.written_at_secs))?;
    let age = now.duration_since(written).ok()?;
    let max_age = if entry.complete {
        MAX_AGE
    } else {
        MAX_AGE_INCOMPLETE
    };
    (entry.model == model && age < max_age).then_some(entry.hardware)
}

/// Replaces the cache atomically inside a private directory.
pub(super) fn store(
    dir: &Path,
    model: &str,
    hardware: &Hardware,
    complete: bool,
    now: SystemTime,
) -> Result<(), CacheError> {
    ensure_private_dir(dir)?;
    let entry = Entry {
        model: model.to_owned(),
        written_at_secs: now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
        complete,
        hardware: hardware.clone(),
    };
    let bytes = serde_json::to_vec(&entry)?;
    let path = dir.join(FILE_NAME);
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    write_then_rename(&temp, &path, &bytes).map_err(|source| {
        // The write error is the one worth reporting; a leftover temp file is harmless.
        fs::remove_file(&temp).ok();
        CacheError::Write { path, source }
    })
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn hardware() -> Hardware {
        Hardware {
            host: Some("MacBook Pro (14-inch, Nov 2023)".into()),
            cpu_max_hz: Some(4_056_000_000),
            gpu: Some("Apple M3 Pro (18) [Integrated]".into()),
        }
    }

    fn write_private(cache: &Path, bytes: &[u8]) {
        ensure_private_dir(cache).unwrap();
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(cache.join(FILE_NAME))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    #[test]
    fn entries_round_trip_for_the_same_model() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        let now = SystemTime::now();
        assert_eq!(load(&cache, "Mac15,6", now), None);
        store(&cache, "Mac15,6", &hardware(), true, now).unwrap();
        assert_eq!(load(&cache, "Mac15,6", now), Some(hardware()));
        assert_eq!(load(&cache, "Mac16,1", now), None, "another model");
    }

    #[test]
    fn entries_expire_after_thirty_days() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        store(&cache, "Mac15,6", &hardware(), true, then).unwrap();
        assert!(load(&cache, "Mac15,6", then + 29 * DAY).is_some());
        assert!(load(&cache, "Mac15,6", then + 31 * DAY).is_none());
        assert!(
            load(&cache, "Mac15,6", then - DAY).is_none(),
            "a clock that went backwards"
        );
    }

    #[test]
    fn incomplete_entries_expire_after_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        store(&cache, "Mac15,6", &Hardware::default(), false, then).unwrap();
        let hour = Duration::from_secs(60 * 60);
        assert_eq!(
            load(&cache, "Mac15,6", then + hour),
            Some(Hardware::default())
        );
        assert_eq!(load(&cache, "Mac15,6", then + DAY + hour), None);
    }

    #[test]
    fn timestamps_beyond_the_clock_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        let entry = format!(
            "{{\"model\":\"Mac15,6\",\"written_at_secs\":{},\"complete\":true,\"hardware\":{{}}}}",
            u64::MAX
        );
        write_private(&cache, entry.as_bytes());
        assert_eq!(load(&cache, "Mac15,6", SystemTime::now()), None);
    }

    #[test]
    fn a_fifo_in_place_of_the_file_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        ensure_private_dir(&cache).unwrap();
        let fifo = cache.join(FILE_NAME);
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg("-m")
            .arg("600")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(load(&cache, "Mac15,6", SystemTime::now()), None);
    }

    #[test]
    fn files_others_can_write_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        let now = SystemTime::now();
        store(&cache, "Mac15,6", &hardware(), true, now).unwrap();
        let file = cache.join(FILE_NAME);
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(load(&cache, "Mac15,6", now), None);
    }

    #[test]
    fn garbage_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("fetch");
        write_private(&cache, b"{not json");
        assert_eq!(load(&cache, "Mac15,6", SystemTime::now()), None);
    }
}
