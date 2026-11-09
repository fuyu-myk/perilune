//! The sidebar's search: every file and folder under the root, gitignored ones left out
//! as Ctrl-T leaves them, matched fuzzily against the path as you type.

use std::path::Path;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::tree::Kind;

/// Paths read at most; a bigger tree is searched in part.
pub const MAX_INDEXED: usize = 50_000;
/// Matches shown at most.
const MAX_HITS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Relative to the root, with `/` between parts.
    pub relative: String,
    pub kind: Kind,
}

/// Reads the tree under `root`, blocking; run it off the main thread.
pub fn index(root: &Path) -> Vec<Candidate> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
        .flatten()
        .filter(|entry| entry.depth() > 0)
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(root).ok()?.to_str()?.to_owned();
            let kind = if entry.file_type()?.is_dir() {
                Kind::Dir
            } else {
                Kind::File
            };
            Some(Candidate { relative, kind })
        })
        .take(MAX_INDEXED)
        .collect()
}

/// The candidates matching `query`, best first; among equals, shorter paths first.
pub fn hits(candidates: &[Candidate], query: &str) -> Vec<usize> {
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buffer = Vec::new();
    let mut scored: Vec<(u32, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(at, candidate)| {
            let haystack = Utf32Str::new(&candidate.relative, &mut buffer);
            pattern
                .score(haystack, &mut matcher)
                .map(|score| (score, at))
        })
        .collect();
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score.cmp(left_score).then_with(|| {
            candidates[*left]
                .relative
                .len()
                .cmp(&candidates[*right].relative.len())
        })
    });
    scored
        .into_iter()
        .take(MAX_HITS)
        .map(|(_, at)| at)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_tree_is_indexed_without_ignored_files_and_matched_fuzzily() {
        let root = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(root.path().join(".git")).expect("repository");
        fs::write(root.path().join(".gitignore"), "target/\n").expect("ignore file");
        fs::create_dir_all(root.path().join("src/files")).expect("dirs");
        fs::create_dir_all(root.path().join("target/debug")).expect("dirs");
        fs::write(root.path().join("src/files/tree.rs"), "").expect("file");
        fs::write(root.path().join("src/main.rs"), "").expect("file");
        fs::write(root.path().join("target/debug/tree.d"), "").expect("file");
        let candidates = index(root.path());
        assert!(
            candidates
                .iter()
                .all(|candidate| !candidate.relative.starts_with("target"))
        );
        assert!(
            candidates
                .iter()
                .all(|candidate| !candidate.relative.starts_with(".git/"))
        );
        let found: Vec<&str> = hits(&candidates, "flstree")
            .into_iter()
            .map(|at| candidates[at].relative.as_str())
            .collect();
        assert_eq!(found, ["src/files/tree.rs"]);
        let folders: Vec<&Candidate> = hits(&candidates, "files")
            .into_iter()
            .map(|at| &candidates[at])
            .collect();
        assert_eq!(folders[0].relative, "src/files", "the shorter path first");
        assert_eq!(folders[0].kind, Kind::Dir);
    }
}
