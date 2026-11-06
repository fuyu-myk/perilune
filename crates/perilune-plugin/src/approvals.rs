use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use perilune_config::verify_private_file;
use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::error::{PluginError, Result};
use crate::files;
use crate::manifest::is_valid_name;

pub const APPROVALS_FILE: &str = "approvals.toml";

/// What the user agreed to when installing a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub version: String,
    /// BLAKE3 hash of the approved component, in hex.
    pub hash: String,
    pub capabilities: Capabilities,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approvals {
    #[serde(default)]
    plugins: BTreeMap<String, Approval>,
}

impl Approvals {
    pub(crate) fn path(plugins_dir: &Path) -> PathBuf {
        plugins_dir.join(APPROVALS_FILE)
    }

    /// Reads the approvals, refusing a file that someone else could have written.
    pub(crate) fn load(plugins_dir: &Path) -> Result<Self> {
        let path = Self::path(plugins_dir);
        if !files::exists(&path)? {
            return Ok(Self::default());
        }
        verify_private_file(&path)?;
        let text = fs::read_to_string(&path).map_err(PluginError::io(&path))?;
        let invalid = |message: String| PluginError::approvals(&path, &message);
        let approvals: Approvals =
            toml::from_str(&text).map_err(|err| invalid(err.message().to_owned()))?;
        for (name, approval) in &approvals.plugins {
            if !is_valid_name(name) {
                return Err(invalid(format!("{name:?} is not a plugin name")));
            }
            approval
                .capabilities
                .validate()
                .map_err(|err| invalid(format!("{name}: {err}")))?;
        }
        Ok(approvals)
    }

    pub(crate) fn save(&self, plugins_dir: &Path) -> Result<()> {
        let path = Self::path(plugins_dir);
        let text =
            toml::to_string(self).map_err(|err| PluginError::approvals(&path, &err.to_string()))?;
        files::write_atomic(&path, text.as_bytes())
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Approval> {
        self.plugins.get(name)
    }

    pub(crate) fn insert(&mut self, name: &str, approval: Approval) {
        self.plugins.insert(name.to_owned(), approval);
    }

    pub(crate) fn remove(&mut self, name: &str) -> Option<Approval> {
        self.plugins.remove(name)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::capabilities::ReadPath;

    fn approval() -> Approval {
        let mut capabilities = Capabilities::default();
        capabilities.read.insert(ReadPath::Cwd);
        capabilities.exec.insert("git".into());
        Approval {
            version: "1.0.0".into(),
            hash: "ab".repeat(32),
            capabilities,
        }
    }

    #[test]
    fn approvals_round_trip_with_mode_0600() {
        let dir = tempfile::tempdir().unwrap();
        let mut approvals = Approvals::default();
        approvals.insert("git-extra", approval());
        approvals.save(dir.path()).unwrap();
        let path = Approvals::path(dir.path());
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(Approvals::load(dir.path()).unwrap(), approvals);
    }

    #[test]
    fn missing_file_means_nothing_is_approved() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Approvals::load(dir.path()).unwrap().get("x").is_none());
    }

    #[test]
    fn writable_by_others_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut approvals = Approvals::default();
        approvals.insert("x", approval());
        approvals.save(dir.path()).unwrap();
        let path = Approvals::path(dir.path());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(matches!(
            Approvals::load(dir.path()),
            Err(PluginError::Paths(_))
        ));
    }

    #[test]
    fn symlinked_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let mut approvals = Approvals::default();
        approvals.insert("x", approval());
        approvals.save(elsewhere.path()).unwrap();
        std::os::unix::fs::symlink(
            Approvals::path(elsewhere.path()),
            Approvals::path(dir.path()),
        )
        .unwrap();
        assert!(matches!(
            Approvals::load(dir.path()),
            Err(PluginError::Paths(_))
        ));
    }

    #[test]
    fn tampered_contents_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = Approvals::path(dir.path());
        files::write_atomic(
            &path,
            b"[plugins.x]\nversion = \"1\"\nhash = \"00\"\ncapabilities = { exec = [\"/bin/sh\"] }\n",
        )
        .unwrap();
        assert!(matches!(
            Approvals::load(dir.path()),
            Err(PluginError::Approvals { .. })
        ));
    }
}
