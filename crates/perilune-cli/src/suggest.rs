//! "Did you mean" suggestions for unknown commands.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::process::ExitCode;

use anyhow::Result;

const MAX_SUGGESTIONS: usize = 3;

pub fn run(command: &str, extra: &[String]) -> Result<ExitCode> {
    let candidates = path_commands().into_iter().chain(extra.iter().cloned());
    let suggestions = closest(command, candidates);
    if suggestions.is_empty() {
        return Ok(ExitCode::from(1));
    }
    let shown = perilune_safety::text::reveal_line(&suggestions.join(", "));
    println!("Did you mean: {shown}?");
    Ok(ExitCode::SUCCESS)
}

fn path_commands() -> BTreeSet<String> {
    let Some(path) = std::env::var_os("PATH") else {
        return BTreeSet::new();
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

fn closest(typed: &str, candidates: impl Iterator<Item = String>) -> Vec<String> {
    let limit = if typed.chars().count() <= 3 { 1 } else { 2 };
    let mut scored: Vec<(usize, String)> = candidates
        .filter(|candidate| candidate != typed)
        .map(|candidate| (distance(typed, &candidate), candidate))
        .filter(|(score, _)| *score <= limit)
        .collect();
    scored.sort();
    scored.dedup_by(|a, b| a.1 == b.1);
    scored
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(_, name)| name)
        .collect()
}

/// Optimal string alignment distance: insertions, deletions, substitutions and adjacent swaps.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_and_typos_count_as_one_edit() {
        assert_eq!(distance("gti", "git"), 1);
        assert_eq!(distance("carg", "cargo"), 1);
        assert_eq!(distance("ls", "ls"), 0);
    }

    #[test]
    fn suggestions_are_close_and_ranked() {
        let candidates = ["git", "gist", "grep", "cargo"]
            .map(String::from)
            .into_iter();
        assert_eq!(closest("gti", candidates), vec!["git"]);
        let candidates = ["cargo", "cargo-fuzz"].map(String::from).into_iter();
        assert_eq!(closest("carg", candidates), vec!["cargo"]);
    }
}
