use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use serde::Deserialize;

use crate::{Error, Result, TrustStore, validate_env_name};

pub const LOCAL_CONFIG_NAME: &str = ".perilune.toml";
/// Larger configs are refused outright: nobody reviews a diff that big.
pub const MAX_LOCAL_CONFIG_BYTES: usize = 64 * 1024;

/// The nearest `.perilune.toml` in `cwd` or any directory above it, by canonical path.
/// Only regular files count; a symlink named `.perilune.toml` is ignored.
pub fn find_local_config(cwd: &Path) -> Option<PathBuf> {
    let start = cwd.canonicalize().ok()?;
    start.ancestors().find_map(config_in)
}

/// The `.perilune.toml` directly inside `dir`, if it is a regular file.
pub(crate) fn config_in(dir: &Path) -> Option<PathBuf> {
    let candidate = dir.join(LOCAL_CONFIG_NAME);
    fs::symlink_metadata(&candidate)
        .is_ok_and(|meta| meta.is_file())
        .then_some(candidate)
}

/// What a project may set: environment variables for shells in its directories.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocalConfig {
    pub env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLocalConfig {
    #[serde(default)]
    env: BTreeMap<String, String>,
}

impl LocalConfig {
    pub fn parse(text: &str) -> Result<Self> {
        Self::parse_at(text, Path::new(LOCAL_CONFIG_NAME))
    }

    /// The config that applies in `cwd`, but only if the user approved exactly these contents.
    pub fn load_trusted(store: &TrustStore, cwd: &Path) -> Result<Option<(PathBuf, Self)>> {
        store
            .trusted_config(cwd)?
            .map(|(path, text)| Self::parse_at(&text, &path).map(|config| (path, config)))
            .transpose()
    }

    fn parse_at(text: &str, origin: &Path) -> Result<Self> {
        let raw: RawLocalConfig =
            toml::from_str(text).map_err(|err| Error::InvalidLocalConfig {
                path: origin.to_path_buf(),
                message: err.message().trim().to_owned(),
            })?;
        raw.env.iter().try_for_each(|(name, value)| {
            validate_env_name(name)?;
            if value.chars().any(|c| c.is_control() && c != '\t') {
                return Err(Error::InvalidLocalConfig {
                    path: origin.to_path_buf(),
                    message: format!("env.{name} contains a control character"),
                });
            }
            Ok(())
        })?;
        Ok(Self { env: raw.env })
    }
}

/// Reads a local config without following symlinks or blocking on a FIFO, refusing anything
/// that is not a small UTF-8 regular file. Show the user exactly this text before passing it
/// to [`TrustStore::allow_reviewed`].
pub fn read_local_config(path: &Path) -> Result<String> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(
        rustix::fs::open(path, flags, Mode::empty())
            .map_err(|errno| Error::io(path, io::Error::from(errno)))?,
    );
    let is_file = file
        .metadata()
        .map_err(|err| Error::io(path, err))?
        .is_file();
    if !is_file {
        return Err(Error::io(
            path,
            io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"),
        ));
    }
    let limit = u64::try_from(MAX_LOCAL_CONFIG_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| Error::io(path, err))?;
    if bytes.len() > MAX_LOCAL_CONFIG_BYTES {
        return Err(Error::LocalConfigTooLarge {
            path: path.to_path_buf(),
            limit: MAX_LOCAL_CONFIG_BYTES,
        });
    }
    String::from_utf8(bytes).map_err(|_| {
        Error::io(
            path,
            io::Error::new(io::ErrorKind::InvalidData, "not valid UTF-8"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_table_of_strings_is_accepted() {
        let config = LocalConfig::parse("[env]\nRUST_LOG = \"debug\"\n").unwrap();
        assert_eq!(config.env["RUST_LOG"], "debug");
        assert_eq!(LocalConfig::parse("").unwrap(), LocalConfig::default());
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "[env]\nRUST_LOG = 1\n",
            "[env]\nnested = { a = \"b\" }\n",
            "[plugins]\nx = \"y\"\n",
            "command = \"rm -rf ~\"\n",
            "[env\n",
        ] {
            assert!(
                matches!(
                    LocalConfig::parse(text),
                    Err(Error::InvalidLocalConfig { .. })
                ),
                "{text:?}"
            );
        }
        for value in ["x\\u0000y", "\\u001b]0;t\\u0007", "a\\nb"] {
            assert!(
                matches!(
                    LocalConfig::parse(&format!("[env]\nA = \"{value}\"\n")),
                    Err(Error::InvalidLocalConfig { .. })
                ),
                "{value}"
            );
        }
        assert!(LocalConfig::parse("[env]\nA = \"tab\\there\"\n").is_ok());
    }

    #[test]
    fn forbidden_names_are_refused() {
        assert!(matches!(
            LocalConfig::parse("[env]\nLD_PRELOAD = \"/tmp/x.so\"\n"),
            Err(Error::ForbiddenEnvName { name, .. }) if name == "LD_PRELOAD"
        ));
    }

    #[test]
    fn nearest_config_wins_and_symlinks_are_ignored() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let inner = root.join("a/b");
        fs::create_dir_all(&inner).unwrap();
        assert_eq!(find_local_config(&inner), None);
        fs::write(root.join(LOCAL_CONFIG_NAME), "").unwrap();
        assert_eq!(
            find_local_config(&inner),
            Some(root.join(LOCAL_CONFIG_NAME))
        );
        fs::write(root.join("a").join(LOCAL_CONFIG_NAME), "").unwrap();
        assert_eq!(
            find_local_config(&inner),
            Some(root.join("a").join(LOCAL_CONFIG_NAME))
        );
        std::os::unix::fs::symlink(root.join(LOCAL_CONFIG_NAME), inner.join(LOCAL_CONFIG_NAME))
            .unwrap();
        assert_eq!(
            find_local_config(&inner),
            Some(root.join("a").join(LOCAL_CONFIG_NAME))
        );
    }

    #[test]
    fn oversized_and_special_files_are_not_read() {
        let root = tempfile::tempdir().unwrap();
        let big = root.path().join("big.toml");
        fs::write(&big, vec![b'#'; MAX_LOCAL_CONFIG_BYTES + 1]).unwrap();
        assert!(matches!(
            read_local_config(&big),
            Err(Error::LocalConfigTooLarge { .. })
        ));
        let link = root.path().join("link.toml");
        std::os::unix::fs::symlink(&big, &link).unwrap();
        assert!(matches!(read_local_config(&link), Err(Error::Io { .. })));
        assert!(matches!(
            read_local_config(root.path()),
            Err(Error::Io { .. })
        ));
    }
}
