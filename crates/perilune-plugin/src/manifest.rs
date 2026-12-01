use std::fs;
use std::path::{Component, Path, PathBuf};

use perilune_safety::text::classify;
use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::error::{PluginError, Result};

pub const MANIFEST_FILE: &str = "perilune-plugin.toml";
/// The folder of hook marker files in the plugins directory, so no plugin may be named so.
pub const HOOKS_DIR: &str = "hooks";

const MAX_NAME_LEN: usize = 64;
const MAX_VERSION_LEN: usize = 64;
const MAX_DESCRIPTION_LEN: usize = 512;

/// `perilune-plugin.toml`, which sits next to the plugin's component.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// File name of the component, in the same directory as the manifest.
    pub component: String,
    #[serde(default)]
    pub capabilities: Capabilities,
}

impl Manifest {
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(MANIFEST_FILE);
        let text = fs::read_to_string(&path).map_err(PluginError::io(&path))?;
        Self::parse(&text, &path)
    }

    pub fn parse(text: &str, origin: &Path) -> Result<Self> {
        let manifest: Manifest = toml::from_str(text).map_err(|err| {
            let line = err.span().map(|span| line_of(text, span.start));
            PluginError::manifest(origin, line, err.message())
        })?;
        manifest
            .validate()
            .map_err(|message| PluginError::manifest(origin, None, &message))?;
        Ok(manifest)
    }

    pub fn component_path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.component)
    }

    fn validate(&self) -> std::result::Result<(), String> {
        if !is_valid_name(&self.name) {
            return Err(format!(
                "name {:?} must be 1 to {MAX_NAME_LEN} lowercase letters, digits or dashes",
                self.name
            ));
        }
        if self.name == HOOKS_DIR {
            return Err(format!(
                "name {HOOKS_DIR:?} is kept for Perilune's hook markers"
            ));
        }
        let version_ok = !self.version.is_empty()
            && self.version.len() <= MAX_VERSION_LEN
            && self.version.chars().all(|c| c.is_ascii_graphic());
        if !version_ok {
            return Err(format!(
                "version {:?} must be 1 to {MAX_VERSION_LEN} printable characters without spaces",
                self.version
            ));
        }
        if self.description.chars().count() > MAX_DESCRIPTION_LEN
            || self.description.chars().any(|c| classify(c).is_some())
        {
            return Err(format!(
                "description must be one line of at most {MAX_DESCRIPTION_LEN} visible characters"
            ));
        }
        if !is_plain_file_name(&self.component) {
            return Err(format!(
                "component {:?} must be a file name in the plugin directory",
                self.component
            ));
        }
        self.capabilities
            .validate()
            .map_err(|err| format!("capabilities.{err}"))
    }
}

/// Plugin, segment and command names: lowercase letters, digits and dashes.
pub(crate) fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_plain_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(part)) if part == name)
        && parts.next().is_none()
        && !name.chars().any(|c| classify(c).is_some())
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::ReadPath;

    const VALID: &str = r#"
name = "project-info"
version = "0.1.0"
description = "Shows the project name and version"
component = "project_info.wasm"

[capabilities]
read = ["cwd"]
"#;

    fn parse(text: &str) -> Result<Manifest> {
        Manifest::parse(text, Path::new("perilune-plugin.toml"))
    }

    fn with(field: &str, value: &str) -> String {
        VALID
            .lines()
            .map(|line| {
                if line.starts_with(&format!("{field} =")) {
                    format!("{field} = {value}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn message(text: &str) -> String {
        match parse(text) {
            Err(PluginError::Manifest { message, .. }) => message,
            other => panic!("expected a manifest error, got {other:?}"),
        }
    }

    #[test]
    fn valid_manifest_parses() {
        let manifest = parse(VALID).unwrap();
        assert_eq!(manifest.name, "project-info");
        assert!(manifest.capabilities.read.contains(&ReadPath::Cwd));
        assert!(!manifest.capabilities.history);
    }

    #[test]
    fn names_are_lowercase_digits_and_dashes() {
        for bad in ["\"\"", "\"Project\"", "\"a_b\"", "\"a.b\"", "\"../x\""] {
            assert!(message(&with("name", bad)).contains("name"), "{bad}");
        }
        assert!(parse(&with("name", &format!("\"{}\"", "a".repeat(65)))).is_err());
        assert!(parse(&with("name", "\"git-2\"")).is_ok());
    }

    #[test]
    fn no_plugin_takes_the_hook_markers_name() {
        assert!(message(&with("name", "\"hooks\"")).contains("hooks"));
    }

    #[test]
    fn components_cannot_leave_the_plugin_directory() {
        for bad in [
            "\"../evil.wasm\"",
            "\"/tmp/evil.wasm\"",
            "\"sub/p.wasm\"",
            "\".\"",
            "\"..\"",
            "\"\"",
            "\"./p.wasm\"",
        ] {
            assert!(
                message(&with("component", bad)).contains("component"),
                "{bad}"
            );
        }
    }

    #[test]
    fn text_fields_must_be_visible() {
        assert!(parse(&with("version", "\"1.0 beta\"")).is_err());
        assert!(parse(&with("description", "\"ok\\u001b]0;pwned\\u0007\"")).is_err());
        assert!(parse(&with("description", "\"two\\nlines\"")).is_err());
    }

    #[test]
    fn unknown_fields_are_rejected_with_their_line() {
        let err = parse(&format!("{VALID}\nautoupdate = true\n")).unwrap_err();
        let PluginError::Manifest { line, message, .. } = &err else {
            panic!("{err:?}");
        };
        assert!(message.contains("unknown field"), "{message}");
        assert!(line.is_some());
        let err = parse(&VALID.replace("read = [\"cwd\"]", "write = [\"cwd\"]")).unwrap_err();
        assert!(err.to_string().contains("unknown field `write`"), "{err}");
    }

    #[test]
    fn invalid_capabilities_are_explained() {
        let text = VALID.replace("read = [\"cwd\"]", "read = [\"../x\"]");
        assert!(parse(&text).unwrap_err().to_string().contains("read"));
        let text = VALID.replace("read = [\"cwd\"]", "network = [\"example.com\"]");
        assert!(message(&text).contains("cannot use the network"));
        let text = VALID.replace("read = [\"cwd\"]", "exec = [\"/bin/sh\"]");
        assert!(message(&text).contains("capabilities.exec"));
    }
}
