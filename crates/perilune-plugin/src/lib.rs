//! WASM plugin host with capabilities the user grants.
//!
//! A plugin is a WebAssembly component next to a `perilune-plugin.toml` manifest. Installing
//! one records the component's BLAKE3 hash and the capabilities the user approved. At runtime
//! a plugin gets exactly those capabilities, each call runs in a fresh sandbox with fuel,
//! memory and time limits, and a component that changed since its approval does not load.

mod approvals;
mod bindings;
mod capabilities;
mod error;
mod files;
mod install;
mod manifest;
mod runtime;

pub use approvals::{APPROVALS_FILE, Approval};
pub use capabilities::{Capabilities, CapabilityDiff, InvalidCapability, ReadPath};
pub use error::{LoadWarning, PluginError, Result};
pub use install::{InstallPlan, InstalledPlugin, inspect, install, list, remove};
pub use manifest::{HOOKS_DIR, MANIFEST_FILE, Manifest};
pub use runtime::{
    CommandOutput, HookEvent, HookKind, PluginHost, PluginLog, SegmentRequest, Styled,
};
