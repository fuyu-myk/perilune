//! Shell integration scripts, embedded so every binary installs the same version.

pub const FISH: &str = include_str!("../../../integration/fish/perilune.fish");

/// Path of the fish script relative to a directory placed on `XDG_DATA_DIRS`.
pub const FISH_RELATIVE_PATH: &str = "fish/vendor_conf.d/perilune.fish";

pub const ZSH_ENV: &str = include_str!("../../../integration/zsh/.zshenv");
pub const ZSH_PLUGIN: &str = include_str!("../../../integration/zsh/perilune.zsh");

/// zsh reads `.zshenv` from `ZDOTDIR`, which points here while the plugin loads.
pub const ZSH_DIR: &str = "zsh";

pub const BASH_RC: &str = include_str!("../../../integration/bash/bashrc");
pub const BASH_PLUGIN: &str = include_str!("../../../integration/bash/perilune.bash");

/// bash starts with `--rcfile` pointing at this folder's `bashrc`.
pub const BASH_DIR: &str = "bash";
