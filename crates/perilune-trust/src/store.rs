use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use perilune_config::{PathError, Paths, TrustConfig, ensure_private_dir, verify_private_file};
use perilune_safety::text::reveal;

use crate::local::{config_in, read_local_config};
use crate::private_file::write_private;
use crate::record::{STORE_VERSION, StoreFile};
use crate::{
    Decision, Error, LOCAL_CONFIG_NAME, RecordKind, Result, TrustRecord, find_local_config,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustStatus {
    NoLocalConfig,
    Trusted(PathBuf),
    Untrusted(PathBuf),
    /// Approved once, edited since. `diff` runs from the approved contents to the current
    /// ones, with escape sequences and hidden characters made visible.
    Changed {
        path: PathBuf,
        diff: String,
    },
    Denied(PathBuf),
}

#[derive(Debug)]
pub struct TrustStore {
    file: PathBuf,
    records: Vec<TrustRecord>,
}

impl TrustStore {
    /// Reads the trust file; a missing one means nothing is trusted yet. The file is refused
    /// unless it is ours and nobody else can write it.
    pub fn load(paths: &Paths) -> Result<Self> {
        paths.private_data_dir()?;
        let file = paths.trust_file();
        let records = match verify_private_file(&file) {
            Ok(()) => read_records(&file)?,
            Err(PathError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Vec::new()
            }
            Err(err) => return Err(err.into()),
        };
        Ok(Self { file, records })
    }

    pub fn save(&self) -> Result<()> {
        if let Some(dir) = self.file.parent() {
            ensure_private_dir(dir)?;
        }
        let text = toml::to_string(&StoreFile {
            version: STORE_VERSION,
            records: self.records.as_slice(),
        })?;
        write_private(&self.file, text.as_bytes())
    }

    pub fn list(&self) -> &[TrustRecord] {
        &self.records
    }

    /// Approves the directory `path` names, or the directory of the `.perilune.toml` it
    /// names: its local config is pinned to the current contents, and a git repository root
    /// is recorded as trusted. Only that directory is affected, never one above it. Returns
    /// the records written.
    pub fn allow(&mut self, path: &Path) -> Result<Vec<TrustRecord>> {
        let target = Target::resolve(path)?;
        let config = target
            .config
            .as_deref()
            .map(read_local_config)
            .transpose()?;
        Ok(self.approve(&target, config))
    }

    /// Like [`Self::allow`], but only while the local config still reads exactly `reviewed`,
    /// the text the user was shown, so it cannot be swapped between review and approval.
    pub fn allow_reviewed(&mut self, path: &Path, reviewed: &str) -> Result<Vec<TrustRecord>> {
        let target = Target::resolve(path)?;
        let current = target
            .config
            .as_deref()
            .map(read_local_config)
            .transpose()?;
        if current.as_deref() != Some(reviewed) {
            return Err(Error::ChangedSinceReview {
                path: target.dir.join(LOCAL_CONFIG_NAME),
            });
        }
        Ok(self.approve(&target, current))
    }

    /// Refuses the local config of the directory `path` names, whatever it contains now or
    /// later, and the repository when that directory is a git repository root.
    pub fn deny(&mut self, path: &Path) -> Result<Vec<TrustRecord>> {
        let target = Target::resolve(path)?;
        let directory = target
            .config
            .is_some()
            .then(|| TrustRecord::new(RecordKind::Directory, &target.dir, Decision::Deny));
        Ok(self.write(directory, &target, Decision::Deny))
    }

    /// Forgets every decision about the directory `path` names, including one that no
    /// longer exists. Returns how many records were removed.
    pub fn revoke(&mut self, path: &Path) -> Result<usize> {
        let named = directory_named(path);
        let dir = match named.canonicalize() {
            Ok(dir) => dir,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                std::path::absolute(named).map_err(|err| Error::io(named, err))?
            }
            Err(err) => return Err(Error::io(named, err)),
        };
        let before = self.records.len();
        self.records.retain(|record| record.path != dir);
        Ok(before - self.records.len())
    }

    /// Whether the local config that applies in `cwd` may be used.
    pub fn status(&self, cwd: &Path) -> Result<TrustStatus> {
        Ok(self.check(cwd)?.0)
    }

    /// Whether the prompt may read full git status for the repository at `repo_root`:
    /// never for a root owned by someone else or explicitly denied, otherwise when it lies
    /// inside one of `config.trusted_roots` or was allowed.
    pub fn repo_trusted(&self, repo_root: &Path, config: &TrustConfig) -> bool {
        let Ok(root) = repo_root.canonicalize() else {
            return false;
        };
        let owned_by_us =
            fs::metadata(&root).is_ok_and(|meta| meta.uid() == rustix::process::geteuid().as_raw());
        if !owned_by_us {
            return false;
        }
        match self.find(RecordKind::Repository, &root) {
            Some(record) => record.decision == Decision::Allow,
            None => config
                .trusted_roots
                .iter()
                .filter(|trusted| trusted.is_absolute())
                .filter_map(|trusted| trusted.canonicalize().ok())
                .any(|trusted| root.starts_with(trusted)),
        }
    }

    /// The local config path and contents for `cwd`, when they are exactly what was approved.
    pub(crate) fn trusted_config(&self, cwd: &Path) -> Result<Option<(PathBuf, String)>> {
        Ok(match self.check(cwd)? {
            (TrustStatus::Trusted(path), Some(contents)) => Some((path, contents)),
            _ => None,
        })
    }

    /// The status, plus the contents that were verified when the status is `Trusted`, so
    /// callers use exactly the bytes that were checked.
    fn check(&self, cwd: &Path) -> Result<(TrustStatus, Option<String>)> {
        let Some(config_path) = find_local_config(cwd) else {
            return Ok((TrustStatus::NoLocalConfig, None));
        };
        let dir = config_path
            .parent()
            .expect("a local config path names a file inside a directory");
        let Some(record) = self.find(RecordKind::Directory, dir) else {
            return Ok((TrustStatus::Untrusted(config_path), None));
        };
        if record.decision == Decision::Deny {
            return Ok((TrustStatus::Denied(config_path), None));
        }
        let contents = read_local_config(&config_path)?;
        if record.approves(&contents) {
            return Ok((TrustStatus::Trusted(config_path), Some(contents)));
        }
        let approved = record.config.as_deref().unwrap_or("");
        let diff = similar::TextDiff::from_lines(approved, contents.as_str())
            .unified_diff()
            .context_radius(3)
            .header("approved", "current")
            .to_string();
        Ok((
            TrustStatus::Changed {
                path: config_path,
                diff: reveal(&diff),
            },
            None,
        ))
    }

    fn approve(&mut self, target: &Target, config: Option<String>) -> Vec<TrustRecord> {
        let directory = config.map(|text| TrustRecord::approving(&target.dir, text));
        self.write(directory, target, Decision::Allow)
    }

    fn write(
        &mut self,
        directory: Option<TrustRecord>,
        target: &Target,
        decision: Decision,
    ) -> Vec<TrustRecord> {
        let repository = target
            .is_repo
            .then(|| TrustRecord::new(RecordKind::Repository, &target.dir, decision));
        let written: Vec<TrustRecord> = directory.into_iter().chain(repository).collect();
        for record in &written {
            self.records
                .retain(|old| (old.kind, &old.path) != (record.kind, &record.path));
            self.records.push(record.clone());
        }
        self.records
            .sort_by(|a, b| (a.kind, &a.path).cmp(&(b.kind, &b.path)));
        written
    }

    fn find(&self, kind: RecordKind, path: &Path) -> Option<&TrustRecord> {
        self.records
            .iter()
            .find(|record| record.kind == kind && record.path == path)
    }
}

/// The canonical directory a decision is about, and what in it can be trusted.
struct Target {
    dir: PathBuf,
    config: Option<PathBuf>,
    is_repo: bool,
}

impl Target {
    fn resolve(path: &Path) -> Result<Self> {
        let named = directory_named(path);
        let dir = named.canonicalize().map_err(|err| Error::io(named, err))?;
        let config = config_in(&dir);
        let is_repo = fs::symlink_metadata(dir.join(".git")).is_ok();
        if config.is_none() && !is_repo {
            return Err(Error::NothingToTrust { path: dir });
        }
        Ok(Self {
            dir,
            config,
            is_repo,
        })
    }
}

/// `path` itself, or its directory when it names a `.perilune.toml`.
fn directory_named(path: &Path) -> &Path {
    if path.file_name() != Some(OsStr::new(LOCAL_CONFIG_NAME)) {
        return path;
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn read_records(file: &Path) -> Result<Vec<TrustRecord>> {
    let text = fs::read_to_string(file).map_err(|err| Error::io(file, err))?;
    let stored: StoreFile<Vec<TrustRecord>> =
        toml::from_str(&text).map_err(|err| Error::InvalidStore {
            path: file.to_path_buf(),
            message: err.message().trim().to_owned(),
        })?;
    if stored.version > STORE_VERSION {
        return Err(Error::NewerStore {
            path: file.to_path_buf(),
            version: stored.version,
        });
    }
    Ok(stored.records)
}
