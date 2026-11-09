//! Each changed file of a trusted repository, for the files sidebar's badges: the same
//! locked-down `git status` the prompt runs, read path by path.

use std::path::PathBuf;
use std::time::Duration;

use super::status::{git_status, run_with_timeout};
use super::{GitError, Repo};

/// How a file differs, most pressing last so the strongest can stand for a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileChange {
    Untracked,
    Added,
    Renamed,
    Modified,
    Deleted,
    Conflicted,
}

impl FileChange {
    /// The letter VS Code shows beside a changed file.
    pub fn letter(self) -> char {
        match self {
            FileChange::Untracked => 'U',
            FileChange::Added => 'A',
            FileChange::Renamed => 'R',
            FileChange::Modified => 'M',
            FileChange::Deleted => 'D',
            FileChange::Conflicted => '!',
        }
    }
}

/// Changed files, relative to the repository's top, with a trailing `/` on untracked
/// folders git reports whole.
pub fn file_changes(
    repo: &Repo,
    timeout: Duration,
) -> Result<Vec<(PathBuf, FileChange)>, GitError> {
    let output = run_with_timeout(git_status(repo)?, timeout)?;
    Ok(parse_file_changes(&output))
}

/// Reads `git status --porcelain=v2 -z` entry by entry.
pub fn parse_file_changes(output: &[u8]) -> Vec<(PathBuf, FileChange)> {
    let mut changes = Vec::new();
    let mut records = output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let text = String::from_utf8_lossy(record);
        let fields: Vec<&str> = text
            .splitn(fields_before_path(record[0]) + 1, ' ')
            .collect();
        let (Some(path), Some(code)) = (fields.last(), fields.get(1)) else {
            continue;
        };
        let change = match record[0] {
            b'?' => FileChange::Untracked,
            b'u' => FileChange::Conflicted,
            b'1' | b'2' => {
                // The rename's original path follows as a record of its own.
                if record[0] == b'2' {
                    records.next();
                }
                ordinary(code)
            }
            _ => continue,
        };
        changes.push((PathBuf::from(path), change));
    }
    changes
}

/// Space-separated fields before the path in each kind of record.
fn fields_before_path(kind: u8) -> usize {
    match kind {
        b'1' => 8,
        b'2' => 9,
        b'u' => 10,
        _ => 1,
    }
}

/// The worktree's change if there is one, else the index's.
fn ordinary(code: &str) -> FileChange {
    let mut letters = code.chars();
    let (staged, worktree) = (letters.next().unwrap_or('.'), letters.next().unwrap_or('.'));
    let shown = if worktree == '.' { staged } else { worktree };
    match shown {
        'A' => FileChange::Added,
        'D' => FileChange::Deleted,
        'R' | 'C' => FileChange::Renamed,
        _ => FileChange::Modified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_record_names_its_file() {
        let output = b"# branch.oid abc\0# branch.head main\0\
1 .M N... 100644 100644 100644 aaa bbb src/main.rs\0\
1 A. N... 000000 100644 100644 000 ccc new file.rs\0\
2 R. N... 100644 100644 100644 ddd eee R100 renamed.rs\0old.rs\0\
u UU N... 100644 100644 100644 100644 f g h both.rs\0\
? docs/\0? notes.txt\0";
        assert_eq!(
            parse_file_changes(output),
            [
                (PathBuf::from("src/main.rs"), FileChange::Modified),
                (PathBuf::from("new file.rs"), FileChange::Added),
                (PathBuf::from("renamed.rs"), FileChange::Renamed),
                (PathBuf::from("both.rs"), FileChange::Conflicted),
                (PathBuf::from("docs/"), FileChange::Untracked),
                (PathBuf::from("notes.txt"), FileChange::Untracked),
            ]
        );
    }

    #[test]
    fn deletions_show_whether_staged_or_not() {
        let output = b"1 D. N... 100644 000000 000000 aaa 000 gone.rs\0\
1 .D N... 100644 100644 000000 aaa aaa gone too.rs\0";
        let changes = parse_file_changes(output);
        assert!(
            changes
                .iter()
                .all(|(_, change)| *change == FileChange::Deleted)
        );
    }
}
