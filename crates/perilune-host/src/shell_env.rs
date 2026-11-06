use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use perilune_config::{Paths, ensure_private_dir, integration};
use perilune_pty::ShellCommand;

use crate::HostConfig;
use crate::files::write_private;

const DEFAULT_XDG_DATA_DIRS: &str = "/usr/local/share:/usr/share";

/// Variables a fresh session must not inherit from whoever started its host.
const STRIPPED: &[&str] = &[
    "LINES",
    "COLUMNS",
    "TERMCAP",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ITERM_SESSION_ID",
    "KITTY_WINDOW_ID",
    "WEZTERM_PANE",
    "PERILUNE_SESSION",
    "PERILUNE_SOCKET",
    "PERILUNE_ENV_FILE",
    "PERILUNE_BIN",
    "PERILUNE_XDG_DATA_DIRS",
    "PERILUNE_ZDOTDIR",
    "PERILUNE_ZSH_PLUGIN",
];

pub fn shell_command(config: &HostConfig) -> Result<ShellCommand> {
    let (program, args) = config.command.split_first().context("no shell to run")?;
    let mut command = ShellCommand::new(PathBuf::from(program), &config.cwd);
    command.args = args.to_vec();
    command.login = config.login;
    command.env_remove = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| is_stripped(key))
        .collect();

    let id = config.id.as_str();
    command = command
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "Perilune")
        .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
        .env("PERILUNE_SESSION", id)
        .env("PERILUNE_SOCKET", config.paths.socket_path(id))
        .env("PERILUNE_ENV_FILE", config.paths.env_path(id));
    if let Some(peri) = sibling_binary("peri") {
        command = command.env("PERILUNE_BIN", peri);
    }
    if is_shell(program, "fish") {
        command = with_fish_integration(command, &config.paths)?;
    } else if is_shell(program, "zsh") {
        command = with_zsh_integration(command, &config.paths)?;
    }
    Ok(command)
}

fn is_stripped(key: &OsStr) -> bool {
    STRIPPED.contains(&key.to_string_lossy().as_ref())
}

fn is_shell(program: &OsStr, name: &str) -> bool {
    Path::new(program).file_name() == Some(OsStr::new(name))
}

fn sibling_binary(name: &str) -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let candidate = exe.parent()?.join(name);
    candidate.is_file().then_some(candidate)
}

/// Puts the fish plugin on `XDG_DATA_DIRS` so fish loads it from `vendor_conf.d`
/// without touching the user's own config. The plugin restores the original value.
fn with_fish_integration(command: ShellCommand, paths: &Paths) -> Result<ShellCommand> {
    let root = paths.shell_integration_dir();
    install(&root, integration::FISH_RELATIVE_PATH, integration::FISH)?;
    let original = std::env::var_os("XDG_DATA_DIRS").unwrap_or_default();
    let mut dirs = root.into_os_string();
    dirs.push(":");
    if original.is_empty() {
        dirs.push(DEFAULT_XDG_DATA_DIRS);
    } else {
        dirs.push(&original);
    }
    Ok(command
        .env("XDG_DATA_DIRS", dirs)
        .env("PERILUNE_XDG_DATA_DIRS", original))
}

/// Points `ZDOTDIR` at Perilune's `.zshenv`, which restores the user's own `ZDOTDIR`,
/// sources their files as usual and then loads the plugin.
fn with_zsh_integration(command: ShellCommand, paths: &Paths) -> Result<ShellCommand> {
    let root = paths.shell_integration_dir();
    install(
        &root,
        &format!("{}/.zshenv", integration::ZSH_DIR),
        integration::ZSH_ENV,
    )?;
    install(
        &root,
        &format!("{}/perilune.zsh", integration::ZSH_DIR),
        integration::ZSH_PLUGIN,
    )?;
    let zsh_dir = root.join(integration::ZSH_DIR);
    let original = std::env::var_os("ZDOTDIR").unwrap_or_default();
    Ok(command
        .env("PERILUNE_ZDOTDIR", original)
        .env("PERILUNE_ZSH_PLUGIN", zsh_dir.join("perilune.zsh"))
        .env("ZDOTDIR", zsh_dir))
}

fn install(root: &Path, relative: &str, contents: &str) -> Result<()> {
    ensure_private_dir(root)?;
    let target = root.join(relative);
    if fs::read(&target).is_ok_and(|current| current == contents.as_bytes()) {
        return Ok(());
    }
    let parent = target.parent().context("integration path has no parent")?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    write_private(&target, contents.as_bytes())
        .with_context(|| format!("installing {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_terminal_variables_are_stripped() {
        assert!(is_stripped(OsStr::new("TMUX")));
        assert!(is_stripped(OsStr::new("PERILUNE_SESSION")));
        assert!(!is_stripped(OsStr::new("PATH")));
        assert!(!is_stripped(OsStr::new("PERILUNE_CONFIG")));
    }

    #[test]
    fn shells_are_detected_by_file_name() {
        assert!(is_shell(OsStr::new("/opt/homebrew/bin/fish"), "fish"));
        assert!(!is_shell(OsStr::new("/bin/zsh"), "fish"));
        assert!(is_shell(OsStr::new("/bin/zsh"), "zsh"));
        assert!(!is_shell(OsStr::new("/tmp/fishy"), "fish"));
    }

    #[test]
    fn integration_is_installed_once() {
        let root = tempfile_dir();
        install(&root, "fish/vendor_conf.d/p.fish", "echo hi").unwrap();
        let target = root.join("fish/vendor_conf.d/p.fish");
        assert_eq!(fs::read_to_string(&target).unwrap(), "echo hi");
        install(&root, "fish/vendor_conf.d/p.fish", "echo hi").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("perilune-shell-env-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("shell")
    }
}
