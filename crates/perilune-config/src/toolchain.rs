//! Segments for the toolchain a project uses, such as `$rust`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A toolchain's version, shown inside trusted repositories that use it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ToolchainSegment {
    /// Shown before the version, such as a Nerd Font icon.
    pub symbol: String,
}

impl ToolchainSegment {
    pub(crate) fn named(symbol: &str) -> Self {
        Self {
            symbol: symbol.into(),
        }
    }
}
