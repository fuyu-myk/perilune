//! Frecent directories, ranked the way zoxide ranks them.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TOTAL_RANK: f64 = 10_000.0;
const AGING_FACTOR: f64 = 0.9;
const MIN_RANK: f64 = 1.0;
const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

#[derive(Debug, thiserror::Error)]
pub enum FrecencyError {
    #[error("{path}: {source}")]
    Io { path: String, source: io::Error },
    #[error("{path}:{line}: not a frecency entry; delete the file to start over")]
    Corrupt { path: String, line: usize },
    #[error("{path}: a directory name with a newline cannot be recorded")]
    Unrecordable { path: String },
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    dir: PathBuf,
    rank: f64,
    last_access: u64,
}

impl Entry {
    fn score(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last_access);
        let weight = match age {
            age if age < HOUR => 4.0,
            age if age < DAY => 2.0,
            age if age < WEEK => 0.5,
            _ => 0.25,
        };
        self.rank * weight
    }
}

/// Directories the user visits, kept in one private file.
#[derive(Debug)]
pub struct Frecency {
    file: PathBuf,
    entries: Vec<Entry>,
}

impl Frecency {
    /// Reads `file`, or starts empty when it does not exist yet.
    pub fn load(file: impl Into<PathBuf>) -> Result<Self, FrecencyError> {
        let file = file.into();
        let entries = match fs::read(&file) {
            Ok(bytes) => parse(&bytes).map_err(|line| FrecencyError::Corrupt {
                path: file.display().to_string(),
                line,
            })?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(io_error(&file, source)),
        };
        Ok(Self { file, entries })
    }

    pub fn add(&mut self, dir: &Path) -> Result<(), FrecencyError> {
        self.add_at(dir, now())
    }

    fn add_at(&mut self, dir: &Path, now: u64) -> Result<(), FrecencyError> {
        let dir = absolute(dir)?;
        if dir.as_os_str().as_bytes().contains(&b'\n') {
            return Err(FrecencyError::Unrecordable {
                path: dir.display().to_string(),
            });
        }
        match self.entries.iter_mut().find(|entry| entry.dir == dir) {
            Some(entry) => {
                entry.rank += 1.0;
                entry.last_access = now;
            }
            None => self.entries.push(Entry {
                dir,
                rank: 1.0,
                last_access: now,
            }),
        }
        self.age();
        Ok(())
    }

    fn age(&mut self) {
        let total: f64 = self.entries.iter().map(|entry| entry.rank).sum();
        if total <= MAX_TOTAL_RANK {
            return;
        }
        self.entries
            .iter_mut()
            .for_each(|entry| entry.rank *= AGING_FACTOR);
        self.entries.retain(|entry| entry.rank >= MIN_RANK);
    }

    /// Forgets `dir`; true when it was known.
    pub fn remove(&mut self, dir: &Path) -> Result<bool, FrecencyError> {
        let dir = absolute(dir)?;
        let before = self.entries.len();
        self.entries.retain(|entry| entry.dir != dir);
        Ok(self.entries.len() != before)
    }

    /// Every known directory, best first. Directories that no longer exist are included.
    pub fn ranked(&self) -> Vec<PathBuf> {
        self.ranked_at(now())
    }

    fn ranked_at(&self, now: u64) -> Vec<PathBuf> {
        self.by_score(now).map(|entry| entry.dir.clone()).collect()
    }

    fn by_score(&self, now: u64) -> impl Iterator<Item = &Entry> {
        let mut scored: Vec<(f64, &Entry)> = self
            .entries
            .iter()
            .map(|entry| (entry.score(now), entry))
            .collect();
        scored.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .total_cmp(a_score)
                .then(b.last_access.cmp(&a.last_access))
                .then_with(|| a.dir.cmp(&b.dir))
        });
        scored.into_iter().map(|(_, entry)| entry)
    }

    /// The best existing directory matching every keyword in order, case-insensitively, with
    /// the last keyword inside its final component.
    pub fn query(&self, keywords: &[&str]) -> Option<PathBuf> {
        self.query_at(keywords, now())
    }

    fn query_at(&self, keywords: &[&str], now: u64) -> Option<PathBuf> {
        let keywords: Vec<String> = keywords.iter().map(|word| word.to_lowercase()).collect();
        self.by_score(now)
            .filter(|entry| matches_keywords(&entry.dir, &keywords))
            .find(|entry| entry.dir.is_dir())
            .map(|entry| entry.dir.clone())
    }

    /// Writes the file atomically with mode 0600.
    pub fn save(&self) -> Result<(), FrecencyError> {
        write_private(&self.file, &serialize(&self.entries))
            .map_err(|source| io_error(&self.file, source))
    }
}

fn matches_keywords(dir: &Path, keywords: &[String]) -> bool {
    let Some((last, rest)) = keywords.split_last() else {
        return true;
    };
    let path = dir.to_string_lossy().to_lowercase();
    let Some(start) = path.rfind(last.as_str()) else {
        return false;
    };
    if path[start + last.len()..].contains('/') {
        return false;
    }
    let mut remaining = &path[..start];
    rest.iter()
        .rev()
        .all(|keyword| match remaining.rfind(keyword.as_str()) {
            Some(found) => {
                remaining = &remaining[..found];
                true
            }
            None => false,
        })
}

fn absolute(dir: &Path) -> Result<PathBuf, FrecencyError> {
    std::path::absolute(dir).map_err(|source| io_error(dir, source))
}

fn io_error(path: &Path, source: io::Error) -> FrecencyError {
    FrecencyError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// One entry per line: rank, last access in Unix seconds, then the raw path bytes.
fn serialize(entries: &[Entry]) -> Vec<u8> {
    entries.iter().fold(Vec::new(), |mut out, entry| {
        out.extend_from_slice(format!("{}\t{}\t", entry.rank, entry.last_access).as_bytes());
        out.extend_from_slice(entry.dir.as_os_str().as_bytes());
        out.push(b'\n');
        out
    })
}

/// The entries in `bytes`, or the 1-based number of the first line that is not one.
fn parse(bytes: &[u8]) -> Result<Vec<Entry>, usize> {
    bytes
        .split(|&byte| byte == b'\n')
        .enumerate()
        .filter(|(_, line)| !line.is_empty())
        .map(|(index, line)| parse_entry(line).ok_or(index + 1))
        .collect()
}

fn parse_entry(line: &[u8]) -> Option<Entry> {
    let mut fields = line.splitn(3, |&byte| byte == b'\t');
    let rank: f64 = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let last_access = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let dir = PathBuf::from(OsStr::from_bytes(fields.next()?));
    (rank.is_finite() && rank > 0.0 && dir.is_absolute()).then_some(Entry {
        dir,
        rank,
        last_access,
    })
}

fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    remove_if_present(&tmp)?;
    write_new(&tmp, contents)
        .and_then(|()| fs::rename(&tmp, path))
        .or_else(|err| {
            remove_if_present(&tmp)?;
            Err(err)
        })
}

fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_data()
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
