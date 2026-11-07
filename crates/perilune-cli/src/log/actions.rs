//! What `peri log` can do to the repository, each asked about first and run through git,
//! and the small things done for the user: copying a hash, opening a file.

use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use super::git::{Commit, Git, GitRef};

/// A change to the repository, waiting for a yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Switch to a branch at the commit, or detach at the commit itself.
    Checkout {
        branch: Option<String>,
        hash: String,
    },
    /// A new branch at the commit, switched to.
    Branch {
        name: String,
        hash: String,
    },
    CherryPick {
        hash: String,
        merge: bool,
    },
    Revert {
        hash: String,
        merge: bool,
    },
}

fn short(hash: &str) -> &str {
    hash.get(..7).unwrap_or(hash)
}

/// The branch to switch to for a commit: one checked out elsewhere is skipped, as is the
/// current one.
fn branch_at(commit: &Commit) -> Option<String> {
    commit.refs.iter().find_map(|git_ref| match git_ref {
        GitRef::Local { name, head: false } => Some(name.clone()),
        _ => None,
    })
}

pub fn checkout(commit: &Commit) -> (String, Op) {
    let branch = branch_at(commit);
    let question = match &branch {
        Some(branch) => format!("Switch to {branch}?"),
        None => format!(
            "Check out {} by itself, detached from any branch?",
            short(&commit.hash)
        ),
    };
    let op = Op::Checkout {
        branch,
        hash: commit.hash.clone(),
    };
    (question, op)
}

pub fn cherry_pick(commit: &Commit) -> (String, Op) {
    let merge = commit.parents.len() > 1;
    let question = format!(
        "Apply {} \"{}\" onto the branch you are on?",
        short(&commit.hash),
        commit.subject
    );
    let op = Op::CherryPick {
        hash: commit.hash.clone(),
        merge,
    };
    (question, op)
}

pub fn revert(commit: &Commit) -> (String, Op) {
    let merge = commit.parents.len() > 1;
    let question = format!(
        "Add a commit undoing {} \"{}\"?",
        short(&commit.hash),
        commit.subject
    );
    let op = Op::Revert {
        hash: commit.hash.clone(),
        merge,
    };
    (question, op)
}

/// A branch name typed by the user, checked enough that git cannot read it as an option.
pub fn branch(name: &str, commit: &Commit) -> Result<(String, Op)> {
    let name = name.trim();
    ensure!(!name.is_empty(), "A branch needs a name.");
    ensure!(
        !name.starts_with('-') && !name.chars().any(|c| c.is_whitespace() || c.is_control()),
        "A branch name cannot start with - or hold spaces."
    );
    let question = format!(
        "Make branch {name} at {} and switch to it?",
        short(&commit.hash)
    );
    let op = Op::Branch {
        name: name.to_owned(),
        hash: commit.hash.clone(),
    };
    Ok((question, op))
}

/// Runs the change, returning the first line git said, or why it failed, with how to back
/// out of a pick or revert that stopped halfway.
pub fn run(repo: &Git, op: &Op) -> Result<String> {
    let undo = match op {
        Op::CherryPick { .. } => Some("git cherry-pick --abort"),
        Op::Revert { .. } => Some("git revert --abort"),
        _ => None,
    };
    attempt(repo, op).map_err(|err| {
        let said = first_line(&format!("{err:#}")).unwrap_or_else(|| "git failed.".to_owned());
        match undo {
            Some(undo) if repo.in_progress() => {
                anyhow::anyhow!("{said} Resolve it, or run {undo} to undo.")
            }
            _ => anyhow::anyhow!("{said}"),
        }
    })
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

fn attempt(repo: &Git, op: &Op) -> Result<String> {
    let said = match op {
        Op::Checkout {
            branch: Some(branch),
            ..
        } => repo.change(&["switch", branch])?,
        Op::Checkout { branch: None, hash } => repo.change(&["switch", "--detach", hash])?,
        Op::Branch { name, hash } => repo.change(&["switch", "-c", name, hash])?,
        Op::CherryPick { hash, merge } => {
            let mut args = vec!["cherry-pick"];
            if *merge {
                args.extend(["-m", "1"]);
            }
            args.push(hash);
            repo.change(&args)?
        }
        Op::Revert { hash, merge } => {
            let mut args = vec!["revert", "--no-edit"];
            if *merge {
                args.extend(["-m", "1"]);
            }
            args.push(hash);
            repo.change(&args)?
        }
    };
    Ok(first_line(&said).unwrap_or_else(|| "Done.".to_owned()))
}

/// Puts `text` on the clipboard through the terminal (OSC 52), which Perilune and most
/// terminals take, asking first when set to.
pub fn copy(text: &str) -> io::Result<()> {
    let mut out = io::stdout();
    write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    out.flush()
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (index, byte)| {
            n | u32::from(*byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * index)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Opens a file of the work tree in `$VISUAL` or `$EDITOR`, the terminal handed over to it.
pub fn edit(root: &Path, path: &str) -> Result<()> {
    let file = root.join(path);
    if !file.is_file() {
        bail!("{path} is not in the work tree now.");
    }
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());
    let mut words = editor.split_whitespace();
    let program = words.next().unwrap_or("vi");
    let status = Command::new(program)
        .args(words)
        .arg(&file)
        .status()
        .with_context(|| format!("could not run {program}"))?;
    ensure!(status.success(), "{program} exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(refs: Vec<GitRef>, parents: usize) -> Commit {
        Commit {
            hash: "9e17aa3f00".into(),
            parents: vec!["a".repeat(8); parents],
            author: "Ada".into(),
            time_unix: 0,
            subject: "Rank poses".into(),
            refs,
        }
    }

    #[test]
    fn checking_out_prefers_a_branch_at_the_commit() {
        let at_branch = commit(
            vec![GitRef::Local {
                name: "topic".into(),
                head: false,
            }],
            1,
        );
        assert_eq!(checkout(&at_branch).0, "Switch to topic?");
        let (question, op) = checkout(&commit(Vec::new(), 1));
        assert!(question.contains("9e17aa3") && question.contains("detached"));
        assert!(matches!(op, Op::Checkout { branch: None, .. }));
    }

    #[test]
    fn merges_are_picked_and_reverted_against_their_first_parent() {
        assert!(matches!(
            cherry_pick(&commit(Vec::new(), 2)).1,
            Op::CherryPick { merge: true, .. }
        ));
        assert!(matches!(
            revert(&commit(Vec::new(), 1)).1,
            Op::Revert { merge: false, .. }
        ));
    }

    #[test]
    fn branch_names_cannot_pass_for_options() {
        let at = commit(Vec::new(), 1);
        assert!(branch("--force", &at).is_err());
        assert!(branch("two words", &at).is_err());
        assert!(branch("  ", &at).is_err());
        assert!(
            matches!(branch(" fix/lexer ", &at).map(|(_, op)| op), Ok(Op::Branch { name, .. }) if name == "fix/lexer")
        );
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"9e17aa3"), "OWUxN2FhMw==");
    }
}
