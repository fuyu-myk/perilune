//! History read through the git command: commits with their parents and the refs that
//! point at them, a commit's changed files, and one file's change. The user's git config
//! applies, except what would change the shape of the output. Everything git prints comes
//! from the repository, so it is stripped before it is drawn.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use perilune_safety::text::strip;

/// Reading history should never keep the panel waiting long.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Changing the repository can take longer: hooks, large checkouts.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_OUTPUT: u64 = 32 << 20;
const FIELD: char = '\u{0}';
const RECORD: char = '\u{1e}';
const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%at%x00%s%x00%D%x1e";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time_unix: u64,
    pub subject: String,
    pub refs: Vec<GitRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRef {
    /// A detached HEAD.
    Head,
    /// A local branch, `head` when it is checked out.
    Local {
        name: String,
        head: bool,
    },
    Remote(String),
    Tag(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    /// Where it was before a rename.
    pub old_path: Option<String>,
    /// `None` for a binary file.
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// A repository, by the folder it was opened from.
#[derive(Debug, Clone)]
pub struct Git {
    dir: PathBuf,
}

impl Git {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// The top of the work tree that `dir` is in.
    pub fn root(&self) -> Result<PathBuf> {
        let out = self.read(&["rev-parse", "--show-toplevel"])?;
        Ok(PathBuf::from(out.trim_end_matches('\n')))
    }

    /// `count` commits of every branch, remote and tag, newest first with children before
    /// their parents, after skipping `skip`.
    pub fn log(&self, skip: usize, count: usize) -> Result<Vec<Commit>> {
        let skip = format!("--skip={skip}");
        let count = format!("--max-count={count}");
        let out = self.read(&[
            "log",
            "--branches",
            "--remotes",
            "--tags",
            "HEAD",
            "--topo-order",
            "--decorate=full",
            "--no-color",
            FORMAT,
            &skip,
            &count,
            "--",
        ])?;
        Ok(parse_log(&out))
    }

    /// What a commit changed, against its first parent.
    pub fn files(&self, commit: &Commit) -> Result<Vec<ChangedFile>> {
        let out = match commit.parents.first() {
            Some(parent) => self.read(&[
                "diff",
                "--numstat",
                "-z",
                "-M",
                "--no-color",
                "--no-ext-diff",
                parent,
                &commit.hash,
                "--",
            ])?,
            None => self.read(&[
                "diff-tree",
                "--numstat",
                "-z",
                "-M",
                "-r",
                "--root",
                "--no-commit-id",
                &commit.hash,
                "--",
            ])?,
        };
        Ok(parse_numstat(&out))
    }

    /// One file's change in a commit, as a unified diff.
    pub fn diff(&self, commit: &Commit, file: &ChangedFile) -> Result<String> {
        let mut paths = vec![file.path.as_str()];
        paths.extend(file.old_path.as_deref());
        let empty_tree = self.empty_tree()?;
        let parent = commit
            .parents
            .first()
            .map_or(empty_tree.as_str(), String::as_str);
        let mut args = vec![
            "diff",
            "-M",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            parent,
            &commit.hash,
            "--",
        ];
        args.extend(paths);
        self.read(&args)
    }

    /// Whether a cherry-pick or revert stopped halfway and waits to be resolved.
    pub fn in_progress(&self) -> bool {
        ["CHERRY_PICK_HEAD", "REVERT_HEAD"]
            .iter()
            .any(|name| self.read(&["rev-parse", "-q", "--verify", name]).is_ok())
    }

    fn empty_tree(&self) -> Result<String> {
        let out = self.read(&["hash-object", "-t", "tree", "/dev/null"])?;
        Ok(out.trim().to_owned())
    }

    fn read(&self, args: &[&str]) -> Result<String> {
        run(&self.dir, args, READ_TIMEOUT)
    }

    /// Runs a command that changes the repository, returning what git said.
    pub fn change(&self, args: &[&str]) -> Result<String> {
        run(&self.dir, args, CHANGE_TIMEOUT)
    }
}

/// Runs git in `dir` without a terminal or an editor to ask, so it can never stop to wait
/// for input, and returns its output, or its own words when it fails.
fn run(dir: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "color.ui=never", "-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run git")?;
    let (stdout, stderr) = match (drain(child.stdout.take()), drain(child.stderr.take())) {
        (Ok(stdout), Ok(stderr)) => (stdout, stderr),
        (Err(err), _) | (_, Err(err)) => {
            stop(&mut child);
            return Err(err).context("reading git's output");
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
            Ok(None) => {
                stop(&mut child);
                bail!("git took too long and was stopped");
            }
            Err(err) => return Err(err).context("waiting for git"),
        }
    };
    let out = stdout
        .join()
        .map_err(|_| anyhow!("reading git's output failed"))?;
    let err = stderr
        .join()
        .map_err(|_| anyhow!("reading git's errors failed"))?;
    if !status.success() {
        // Line by line, so stripping keeps the lines apart.
        let said = err.trim().lines().map(strip).collect::<Vec<_>>().join("\n");
        bail!(if said.is_empty() {
            format!("git failed: {status}")
        } else {
            said
        });
    }
    Ok(out)
}

/// Reads a pipe to its end on a thread of its own, so a full pipe never blocks git.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::io::Result<thread::JoinHandle<String>> {
    thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            // A pipe that breaks leaves what was read, which is all there is.
            pipe.take(MAX_OUTPUT).read_to_end(&mut bytes).ok();
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn stop(child: &mut Child) {
    // Killing fails only when it already exited, which the wait below reaps.
    child.kill().ok();
    child.wait().ok();
}

fn parse_log(out: &str) -> Vec<Commit> {
    out.split(RECORD)
        .filter_map(|record| {
            let mut fields = record.trim_start_matches('\n').split(FIELD);
            let hash = fields.next().filter(|hash| is_hash(hash))?.to_owned();
            let parents = fields
                .next()?
                .split_whitespace()
                .filter(|parent| is_hash(parent))
                .map(str::to_owned)
                .collect();
            let author = strip(fields.next()?);
            let time_unix = fields.next()?.trim().parse().unwrap_or(0);
            let subject = strip(fields.next()?);
            let refs = parse_refs(fields.next().unwrap_or_default());
            Some(Commit {
                hash,
                parents,
                author,
                time_unix,
                subject,
                refs,
            })
        })
        .collect()
}

fn is_hash(text: &str) -> bool {
    (4..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `%D` with full names: `HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1`.
fn parse_refs(decorations: &str) -> Vec<GitRef> {
    let mut refs = Vec::new();
    for part in decorations
        .split(", ")
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        if part == "HEAD" {
            refs.push(GitRef::Head);
        } else if let Some(branch) = part.strip_prefix("HEAD -> refs/heads/") {
            refs.push(GitRef::Local {
                name: strip(branch),
                head: true,
            });
        } else if let Some(branch) = part.strip_prefix("refs/heads/") {
            refs.push(GitRef::Local {
                name: strip(branch),
                head: false,
            });
        } else if let Some(remote) = part.strip_prefix("refs/remotes/") {
            if !remote.ends_with("/HEAD") {
                refs.push(GitRef::Remote(strip(remote)));
            }
        } else if let Some(tag) = part.strip_prefix("tag: refs/tags/") {
            refs.push(GitRef::Tag(strip(tag)));
        }
    }
    refs
}

/// `git diff --numstat -z`: `added\tremoved\tpath\0`, or for a rename
/// `added\tremoved\t\0old\0new\0`; binary files count `-`.
fn parse_numstat(out: &str) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    let mut fields = out.split(FIELD);
    while let Some(entry) = fields.next() {
        let mut parts = entry.trim_start_matches('\n').splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (path, old_path) = if path.is_empty() {
            let old = fields.next().unwrap_or_default();
            let new = fields.next().unwrap_or_default();
            (new.to_owned(), Some(old.to_owned()))
        } else {
            (path.to_owned(), None)
        };
        files.push(ChangedFile {
            path,
            old_path,
            added: added.parse().ok(),
            removed: removed.parse().ok(),
        });
    }
    files
}

#[cfg(test)]
mod tests;
