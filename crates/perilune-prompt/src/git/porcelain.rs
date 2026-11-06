use perilune_safety::text::strip;

use super::{GitError, GitInfo, Head};

const SHORT_ID_LEN: usize = 7;

/// Parses `git status --porcelain=v2 --branch -z`.
pub fn parse_porcelain_v2(output: &[u8]) -> Result<GitInfo, GitError> {
    let mut oid = None;
    let mut head = None;
    let mut info = GitInfo::head_only(Head::Unborn(String::new()));
    let mut records = output
        .split(|b| *b == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        match record[0] {
            b'#' => {
                let header = String::from_utf8_lossy(record);
                if let Some(value) = header.strip_prefix("# branch.oid ") {
                    oid = Some(value.to_owned());
                } else if let Some(value) = header.strip_prefix("# branch.head ") {
                    head = Some(value.to_owned());
                } else if let Some(value) = header.strip_prefix("# branch.ab ") {
                    (info.ahead, info.behind) = ahead_behind(value)?;
                }
            }
            b'1' | b'2' => {
                let (staged, modified) = changes(record)?;
                info.staged += usize::from(staged);
                info.modified += usize::from(modified);
                if record[0] == b'2' {
                    // With -z a rename's original path is its own record.
                    records.next();
                }
            }
            b'u' => info.conflicted += 1,
            b'?' => info.untracked += 1,
            b'!' => {}
            other => {
                return Err(GitError::Malformed(format!(
                    "unknown entry type {:?}",
                    char::from(other)
                )));
            }
        }
    }
    let head = head.ok_or_else(|| GitError::Malformed("no branch.head header".into()))?;
    info.head = match (head.as_str(), oid.as_deref()) {
        ("(detached)", Some(oid)) => Head::Detached(strip(oid.get(..SHORT_ID_LEN).unwrap_or(oid))),
        ("(detached)", None) => {
            return Err(GitError::Malformed("detached without branch.oid".into()));
        }
        (name, Some("(initial)")) => Head::Unborn(strip(name)),
        (name, _) => Head::Branch(strip(name)),
    };
    info.complete = true;
    Ok(info)
}

/// The `XY` field: X is the index (staged), Y the working tree (modified); `.` is unchanged.
fn changes(record: &[u8]) -> Result<(bool, bool), GitError> {
    match record.get(1..4) {
        Some([b' ', x, y]) => Ok((*x != b'.', *y != b'.')),
        _ => Err(GitError::Malformed(
            "changed entry without an XY field".into(),
        )),
    }
}

fn ahead_behind(value: &str) -> Result<(usize, usize), GitError> {
    let malformed = || GitError::Malformed(format!("branch.ab {value:?}"));
    let (ahead, behind) = value.split_once(' ').ok_or_else(malformed)?;
    let ahead = ahead.strip_prefix('+').and_then(|n| n.parse().ok());
    let behind = behind.strip_prefix('-').and_then(|n| n.parse().ok());
    ahead.zip(behind).ok_or_else(malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "2f5e1c0a9b8d7e6f5a4b3c2d1e0f9a8b7c6d5e4f";

    fn records(lines: &[&str]) -> Vec<u8> {
        lines
            .iter()
            .flat_map(|line| line.bytes().chain([0]))
            .collect()
    }

    #[test]
    fn a_busy_branch() {
        let output = records(&[
            &format!("# branch.oid {OID}"),
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 M. N... 100644 100644 100644 aaaa bbbb staged.rs",
            "1 .M N... 100644 100644 100644 aaaa bbbb modified.rs",
            "1 MM N... 100644 100644 100644 aaaa bbbb both.rs",
            "2 R. N... 100644 100644 100644 aaaa bbbb R100 new name.rs",
            "old name.rs",
            "u UU N... 100644 100644 100644 100644 aaaa bbbb cccc conflict.rs",
            "? untracked one",
            "? untracked\ntwo",
            "! ignored.log",
        ]);
        let info = parse_porcelain_v2(&output).unwrap();
        assert_eq!(
            info,
            GitInfo {
                head: Head::Branch("main".into()),
                staged: 3,
                modified: 2,
                untracked: 2,
                conflicted: 1,
                ahead: 2,
                behind: 1,
                complete: true,
            }
        );
    }

    #[test]
    fn renamed_original_paths_are_not_entries() {
        let output = records(&[
            "# branch.oid (initial)",
            "# branch.head main",
            "2 R. N... 100644 100644 100644 aaaa bbbb R100 b",
            "? looks like an entry",
        ]);
        let info = parse_porcelain_v2(&output).unwrap();
        assert_eq!(info.staged, 1);
        assert_eq!(info.untracked, 0);
        assert_eq!(info.head, Head::Unborn("main".into()));
    }

    #[test]
    fn detached_and_clean() {
        let output = records(&[&format!("# branch.oid {OID}"), "# branch.head (detached)"]);
        let info = parse_porcelain_v2(&output).unwrap();
        assert_eq!(info.head, Head::Detached("2f5e1c0".into()));
        assert_eq!((info.staged, info.modified, info.ahead), (0, 0, 0));
    }

    #[test]
    fn hostile_branch_names_are_stripped() {
        let output = records(&[
            &format!("# branch.oid {OID}"),
            "# branch.head evil\x1b]0;owned\x07",
        ]);
        assert_eq!(
            parse_porcelain_v2(&output).unwrap().head,
            Head::Branch("evil".into())
        );
    }

    #[test]
    fn malformed_output_is_an_error() {
        assert!(matches!(
            parse_porcelain_v2(b""),
            Err(GitError::Malformed(_))
        ));
        let bad_ab = records(&["# branch.head main", "# branch.ab two -1"]);
        assert!(matches!(
            parse_porcelain_v2(&bad_ab),
            Err(GitError::Malformed(_))
        ));
        let bad_entry = records(&["# branch.head main", "7 what"]);
        assert!(matches!(
            parse_porcelain_v2(&bad_entry),
            Err(GitError::Malformed(_))
        ));
        let short = records(&["# branch.head main", "1 M"]);
        assert!(matches!(
            parse_porcelain_v2(&short),
            Err(GitError::Malformed(_))
        ));
    }
}
