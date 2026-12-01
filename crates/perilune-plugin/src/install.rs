use std::fmt;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use perilune_config::{Paths, ensure_private_dir};

use crate::approvals::{Approval, Approvals};
use crate::capabilities::CapabilityDiff;
use crate::error::{LoadWarning, PluginError, Result};
use crate::files;
use crate::manifest::{HOOKS_DIR, MANIFEST_FILE, Manifest, is_valid_name};

/// A plugin directory that has been read and checked, waiting for the user's decision.
///
/// The plan keeps the exact bytes it hashed, so what gets installed is what was shown.
#[derive(Clone)]
pub struct InstallPlan {
    manifest: Manifest,
    manifest_text: String,
    component: Vec<u8>,
    hash: String,
    previous: Option<Approval>,
    diff: CapabilityDiff,
}

impl fmt::Debug for InstallPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstallPlan")
            .field("manifest", &self.manifest)
            .field("hash", &self.hash)
            .field("previous", &self.previous)
            .field("diff", &self.diff)
            .finish_non_exhaustive()
    }
}

impl InstallPlan {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// BLAKE3 hash of the component, in hex.
    pub fn hash(&self) -> &str {
        &self.hash
    }

    /// The approval this install would replace.
    pub fn previous(&self) -> Option<&Approval> {
        self.previous.as_ref()
    }

    pub fn diff(&self) -> &CapabilityDiff {
        &self.diff
    }

    /// True for a first install, and for an upgrade that asks for anything new.
    pub fn needs_approval(&self) -> bool {
        self.previous.is_none() || !self.diff.added.is_empty()
    }

    /// What the plugin asks for, or what changed since the last approval, for a prompt.
    pub fn capability_summary(&self) -> String {
        let manifest = &self.manifest;
        let mut out = format!("{} {}", manifest.name, manifest.version);
        if !manifest.description.is_empty() {
            out.push_str(&format!(": {}", manifest.description));
        }
        out.push('\n');
        let Some(previous) = &self.previous else {
            let lines = manifest.capabilities.describe();
            if lines.is_empty() {
                out.push_str(
                    "It asks for no capabilities and sees only what Perilune passes it.\n",
                );
            } else {
                out.push_str("It asks to:\n");
                push_lines(&mut out, "  ", &lines);
            }
            return out;
        };
        out.push_str(&format!(
            "Replaces the approved version {}.\n",
            previous.version
        ));
        let added = self.diff.added.describe();
        let removed = self.diff.removed.describe();
        if added.is_empty() && removed.is_empty() {
            out.push_str("It asks for the same capabilities as before.\n");
        }
        if !added.is_empty() {
            out.push_str("It now also asks to:\n");
            push_lines(&mut out, "  + ", &added);
        }
        if !removed.is_empty() {
            out.push_str("It no longer asks to:\n");
            push_lines(&mut out, "  - ", &removed);
        }
        out
    }
}

fn push_lines(out: &mut String, prefix: &str, lines: &[String]) {
    for line in lines {
        out.push_str(prefix);
        out.push_str(line);
        out.push('\n');
    }
}

/// Reads a local plugin directory and compares it with any existing approval.
pub fn inspect(dir: &Path, paths: &Paths) -> Result<InstallPlan> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let manifest_text =
        fs::read_to_string(&manifest_path).map_err(PluginError::io(&manifest_path))?;
    let manifest = Manifest::parse(&manifest_text, &manifest_path)?;
    let component_path = manifest.component_path(dir);
    let component = fs::read(&component_path).map_err(PluginError::io(&component_path))?;
    if !files::looks_like_component(&component) {
        return Err(PluginError::NotAComponent {
            path: component_path,
        });
    }
    let previous = read_approvals(paths)?.get(&manifest.name).cloned();
    let diff = CapabilityDiff::between(
        previous.as_ref().map(|approval| &approval.capabilities),
        &manifest.capabilities,
    );
    Ok(InstallPlan {
        hash: files::component_hash(&component),
        manifest,
        manifest_text,
        component,
        previous,
        diff,
    })
}

/// Copies the plugin into `plugins_dir/<name>/` and records its approval.
///
/// Callers ask the user first whenever [`InstallPlan::needs_approval`] is true.
pub fn install(plan: &InstallPlan, paths: &Paths) -> Result<()> {
    let plugins_dir = paths.plugins_dir();
    ensure_private_dir(&plugins_dir)?;
    let mut approvals = Approvals::load(&plugins_dir)?;
    let name = &plan.manifest.name;
    let staging = plugins_dir.join(format!(".{name}.new{}", std::process::id()));
    files::remove_dir_if_exists(&staging)?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(PluginError::io(&staging))?;
    let written = files::write_new(&staging.join(MANIFEST_FILE), plan.manifest_text.as_bytes())
        .and_then(|()| files::write_new(&plan.manifest.component_path(&staging), &plan.component))
        .and_then(|()| replace_dir(&staging, &plugins_dir.join(name)));
    written.or_else(|err| files::remove_dir_if_exists(&staging).and(Err(err)))?;
    approvals.insert(
        name,
        Approval {
            version: plan.manifest.version.clone(),
            hash: plan.hash.clone(),
            capabilities: plan.manifest.capabilities.clone(),
        },
    );
    approvals.save(&plugins_dir)
}

fn replace_dir(staging: &Path, target: &Path) -> Result<()> {
    if !files::exists(target)? {
        return fs::rename(staging, target).map_err(PluginError::io(target));
    }
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let old = target.with_file_name(format!(".{name}.old{}", std::process::id()));
    files::remove_dir_if_exists(&old)?;
    fs::rename(target, &old).map_err(PluginError::io(target))?;
    if let Err(err) = fs::rename(staging, target) {
        fs::rename(&old, target).map_err(PluginError::io(target))?;
        return Err(PluginError::io(target)(err));
    }
    files::remove_dir_if_exists(&old).map(drop)
}

/// Uninstalls a plugin, revoking its approval before deleting its files.
pub fn remove(name: &str, paths: &Paths) -> Result<()> {
    let not_installed = || PluginError::NotInstalled(name.to_owned());
    let plugins_dir = paths.plugins_dir();
    if !is_plugin_name(name) || !files::exists(&plugins_dir)? {
        return Err(not_installed());
    }
    ensure_private_dir(&plugins_dir)?;
    let mut approvals = Approvals::load(&plugins_dir)?;
    let had_approval = approvals.remove(name).is_some();
    if had_approval {
        approvals.save(&plugins_dir)?;
    }
    let had_files = files::remove_dir_if_exists(&plugins_dir.join(name))?;
    if had_approval || had_files {
        Ok(())
    } else {
        Err(not_installed())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    pub manifest: Manifest,
    /// An approval exists and covers every capability the manifest asks for.
    pub approved: bool,
    /// The component on disk is the one that was approved.
    pub hash_matches: bool,
}

/// Every installed plugin, plus warnings for directories that could not be read.
pub fn list(paths: &Paths) -> Result<(Vec<InstalledPlugin>, Vec<LoadWarning>)> {
    let (installed, warnings) = scan(paths)?;
    let plugins = installed
        .into_iter()
        .map(|plugin| InstalledPlugin {
            approved: plugin.approved(),
            hash_matches: plugin.hash_matches(),
            manifest: plugin.manifest,
        })
        .collect();
    Ok((plugins, warnings))
}

pub(crate) struct Installed {
    pub manifest: Manifest,
    pub component: Vec<u8>,
    pub hash: String,
    pub approval: Option<Approval>,
}

impl Installed {
    pub fn hash_matches(&self) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|approval| approval.hash == self.hash)
    }

    pub fn approved(&self) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|approval| approval.capabilities.covers(&self.manifest.capabilities))
    }
}

/// A folder in the plugins directory that can hold a plugin.
fn is_plugin_name(name: &str) -> bool {
    is_valid_name(name) && name != HOOKS_DIR
}

pub(crate) fn scan(paths: &Paths) -> Result<(Vec<Installed>, Vec<LoadWarning>)> {
    let plugins_dir = paths.plugins_dir();
    if !files::exists(&plugins_dir)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let approvals = read_approvals(paths)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&plugins_dir).map_err(PluginError::io(&plugins_dir))? {
        let entry = entry.map_err(PluginError::io(&plugins_dir))?;
        let is_dir = entry
            .file_type()
            .map_err(PluginError::io(&entry.path()))?
            .is_dir();
        match entry.file_name().into_string() {
            Ok(name) if is_dir && is_plugin_name(&name) => names.push(name),
            _ => {}
        }
    }
    names.sort();
    let mut installed = Vec::new();
    let mut warnings = Vec::new();
    for name in names {
        match read_installed(&plugins_dir.join(&name), &name, &approvals) {
            Ok(plugin) => installed.push(plugin),
            Err(message) => warnings.push(LoadWarning::new(&name, message)),
        }
    }
    Ok((installed, warnings))
}

fn read_installed(
    dir: &Path,
    name: &str,
    approvals: &Approvals,
) -> std::result::Result<Installed, String> {
    let manifest = Manifest::read(dir).map_err(|err| err.to_string())?;
    if manifest.name != name {
        return Err(format!(
            "its manifest calls it {}; reinstall it",
            manifest.name
        ));
    }
    let path = manifest.component_path(dir);
    let component = fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Installed {
        hash: files::component_hash(&component),
        approval: approvals.get(name).cloned(),
        manifest,
        component,
    })
}

fn read_approvals(paths: &Paths) -> Result<Approvals> {
    let plugins_dir = paths.plugins_dir();
    if !files::exists(&plugins_dir)? {
        return Ok(Approvals::default());
    }
    ensure_private_dir(&plugins_dir)?;
    Approvals::load(&plugins_dir)
}
