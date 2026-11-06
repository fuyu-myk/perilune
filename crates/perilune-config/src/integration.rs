//! Shell integration scripts, embedded so every binary installs the same version.

pub const FISH: &str = include_str!("../../../integration/fish/perilune.fish");

/// Path of the fish script relative to a directory placed on `XDG_DATA_DIRS`.
pub const FISH_RELATIVE_PATH: &str = "fish/vendor_conf.d/perilune.fish";
