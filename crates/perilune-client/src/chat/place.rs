//! Folders and files as harnesses record them.

use std::path::Path;
use std::time::UNIX_EPOCH;

/// Whether two paths name the same folder, however each was written.
pub(crate) fn same_dir(a: &str, b: &str) -> bool {
    let trimmed = |path: &str| path.trim_end_matches('/').to_owned();
    trimmed(a) == trimmed(b)
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

/// When a file was last written, in Unix seconds.
pub(crate) fn modified_unix(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs())
}
