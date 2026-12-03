use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use perilune_config::{Paths, command_dir, ensure_private_dir, integration};
use perilune_proto::MarkKey;
use perilune_pty::ShellCommand;

use crate::HostConfig;
use crate::files::write_private;

const DEFAULT_XDG_DATA_DIRS: &str = "/usr/local/share:/usr/share";

/// The command a host types at the first prompt; the shell never sees it.
pub const TYPED_COMMAND_ENV: &str = "PERILUNE_TYPED_COMMAND";

/// The session's mark key, which the shell plugin keeps and unsets at once.
const MARK_KEY_ENV: &str = "PERILUNE_MARK_KEY";

/// Marks the fish a session starts, which loads the plugin and erases it at once, so no
/// other fish takes itself for the session's shell.
const FISH_SHELL_ENV: &str = "PERILUNE_FISH_SHELL";

/// Variables a fresh session must not inherit from whoever started its host.
const STRIPPED: &[&str] = &[
    TYPED_COMMAND_ENV,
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
    MARK_KEY_ENV,
    "PERILUNE_SOCKET",
    "PERILUNE_ENV_FILE",
    "PERILUNE_BIN",
    "PERILUNE_SHELL_PID",
    FISH_SHELL_ENV,
    "PERILUNE_ZDOTDIR",
    "PERILUNE_ZSH_PLUGIN",
    "PERILUNE_BASH_PLUGIN",
    "PERILUNE_BASH_LOGIN",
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
    #[cfg(target_os = "macos")]
    if let Some(lang) = crate::locale::lang_for_shell(
        |key| std::env::var_os(key),
        Path::new(crate::locale::LOCALES),
        crate::locale::system_locale,
    ) {
        command = command.env("LANG", lang);
    }
    if let Some(peri) = sibling_binary("peri") {
        if let Some(path) = peri_on_path(&peri) {
            command = command.env("PATH", path);
        }
        command = command.env("PERILUNE_BIN", peri);
    }
    let data_dirs = data_dirs_without(&config.paths.shell_integration_dir());
    if is_shell(program, "fish") {
        command = with_fish_integration(command, &config.paths, data_dirs)?;
        command = with_mark_key(command, config.mark_key.as_ref());
    } else {
        match data_dirs {
            Some(dirs) if dirs.is_empty() => command.env_remove.push("XDG_DATA_DIRS".into()),
            Some(dirs) => command = command.env("XDG_DATA_DIRS", dirs),
            None => {}
        }
        if is_shell(program, "zsh") {
            command = with_zsh_integration(command, &config.paths)?;
            command = with_mark_key(command, config.mark_key.as_ref());
        } else if is_shell(program, "bash") {
            command = with_bash_integration(command, &config.paths, config.mark_key.as_ref())?;
        }
    }
    Ok(command)
}

/// Only shells whose plugin takes the key out of the environment are given it.
fn with_mark_key(command: ShellCommand, key: Option<&MarkKey>) -> ShellCommand {
    match key {
        Some(key) => command.env(MARK_KEY_ENV, key.as_str()),
        None => command,
    }
}

/// `PATH` with the folder that holds only this host's `peri` first, so `peri` runs as a
/// command and matches the host. Hosts run from a build folder add nothing.
fn peri_on_path(peri: &Path) -> Option<OsString> {
    let copy = peri.parent()?;
    let dir = command_dir(copy)
        .inspect_err(|err| eprintln!("perilune-host: peri is not on PATH in this session: {err}"))
        .ok()??;
    path_with(&dir, std::env::var_os("PATH").as_deref())
}

/// `current` with `dir` at its front, and nowhere else.
fn path_with(dir: &Path, current: Option<&OsStr>) -> Option<OsString> {
    let rest = current
        .map(|path| std::env::split_paths(path).collect::<Vec<_>>())
        .unwrap_or_default();
    let others = rest.into_iter().filter(|entry| entry != dir);
    std::env::join_paths(std::iter::once(dir.to_owned()).chain(others)).ok()
}

fn is_stripped(key: &OsStr) -> bool {
    STRIPPED.contains(&key.to_string_lossy().as_ref())
}

/// Whether Perilune's integration marks the prompts of the shell `command` runs.
pub fn marks_prompts(command: &[OsString]) -> bool {
    command
        .first()
        .is_some_and(|program| is_shell(program, "zsh") || is_shell(program, "fish"))
}

fn is_shell(program: &OsStr, name: &str) -> bool {
    Path::new(program).file_name() == Some(OsStr::new(name))
}

fn sibling_binary(name: &str) -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let candidate = exe.parent()?.join(name);
    candidate.is_file().then_some(candidate)
}

/// `XDG_DATA_DIRS` as inherited, without the folder holding the fish plugin, which a
/// session started from a fish session would otherwise hand every shell, nor relative
/// entries, which fish would read from wherever a session starts; `None` when nothing
/// was inherited.
fn data_dirs_without(root: &Path) -> Option<OsString> {
    std::env::var_os("XDG_DATA_DIRS").and_then(|dirs| dirs_without(&dirs, root))
}

fn dirs_without(dirs: &OsStr, root: &Path) -> Option<OsString> {
    std::env::join_paths(std::env::split_paths(dirs).filter(|dir| dir.is_absolute() && dir != root))
        .ok()
}

/// Puts the fish plugin on `XDG_DATA_DIRS` so fish loads it from `vendor_conf.d`
/// without touching the user's own config, and marks the session's fish as the one to
/// load it. It stays there, so a fish `exec` puts in the session shell's place loads the
/// plugin too, by its pid; any other fish does not.
fn with_fish_integration(
    command: ShellCommand,
    paths: &Paths,
    inherited: Option<OsString>,
) -> Result<ShellCommand> {
    let root = paths.shell_integration_dir();
    install(&root, integration::FISH_RELATIVE_PATH, integration::FISH)?;
    let others = inherited.filter(|dirs| !dirs.is_empty());
    let mut dirs = root.into_os_string();
    dirs.push(":");
    dirs.push(
        others
            .as_deref()
            .unwrap_or(OsStr::new(DEFAULT_XDG_DATA_DIRS)),
    );
    Ok(command.env("XDG_DATA_DIRS", dirs).env(FISH_SHELL_ENV, "1"))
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

/// Starts bash with Perilune's `bashrc`, which reads your own startup files and then loads
/// the plugin. A login shell would ignore `--rcfile`, so a login session starts as an
/// ordinary interactive shell that reads the login files itself. bash given anything more
/// than `-i` or `-l`, such as a script, runs as it is.
fn with_bash_integration(
    mut command: ShellCommand,
    paths: &Paths,
    key: Option<&MarkKey>,
) -> Result<ShellCommand> {
    let Some(login) = bash_login(&command.args) else {
        return Ok(command);
    };
    let root = paths.shell_integration_dir();
    install(
        &root,
        &format!("{}/bashrc", integration::BASH_DIR),
        integration::BASH_RC,
    )?;
    install(
        &root,
        &format!("{}/perilune.bash", integration::BASH_DIR),
        integration::BASH_PLUGIN,
    )?;
    let bash_dir = root.join(integration::BASH_DIR);
    let login = login || command.login;
    command.login = false;
    command.args = vec!["--rcfile".into(), bash_dir.join("bashrc").into_os_string()];
    command = command.env("PERILUNE_BASH_PLUGIN", bash_dir.join("perilune.bash"));
    if login {
        command = command.env("PERILUNE_BASH_LOGIN", "1");
    }
    Ok(with_mark_key(command, key))
}

/// Whether bash's arguments ask for a login shell, or `None` when they ask for more than
/// an interactive or login shell.
fn bash_login(args: &[OsString]) -> Option<bool> {
    args.iter()
        .try_fold(false, |login, arg| match arg.to_str()? {
            "-l" | "--login" => Some(true),
            "-i" => Some(login),
            _ => None,
        })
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
    fn the_fish_plugins_folder_is_never_passed_on() {
        let root = Path::new("/tmp/perilune-integration");
        let inherited =
            std::env::join_paths([root, Path::new("/usr/share"), Path::new("share"), root])
                .unwrap();
        assert_eq!(
            dirs_without(&inherited, root).as_deref(),
            Some(OsStr::new("/usr/share"))
        );
        assert_eq!(
            dirs_without(root.as_os_str(), root).as_deref(),
            Some(OsStr::new(""))
        );
        assert!(is_stripped(OsStr::new(FISH_SHELL_ENV)));
        assert!(is_stripped(OsStr::new("PERILUNE_SHELL_PID")));
    }

    #[test]
    fn the_typed_command_stays_with_the_host() {
        assert!(is_stripped(OsStr::new(TYPED_COMMAND_ENV)));
    }

    #[test]
    fn zsh_and_fish_prompts_are_marked() {
        let marked = |program: &str| marks_prompts(&[OsString::from(program)]);
        assert!(marked("/bin/zsh"));
        assert!(marked("/opt/homebrew/bin/fish"));
        assert!(!marked("/bin/sh"));
        assert!(!marks_prompts(&[]));
    }

    #[test]
    fn the_shell_gets_its_session_mark_key_and_never_an_inherited_one() {
        assert!(is_stripped(OsStr::new(MARK_KEY_ENV)));
        let key = perilune_proto::MarkKey::random().unwrap();
        let command = with_mark_key(ShellCommand::new("/bin/zsh", "/"), Some(&key));
        let value = command
            .env
            .iter()
            .find(|(name, _)| name == MARK_KEY_ENV)
            .map(|(_, value)| value.clone());
        assert_eq!(value, Some(OsString::from(key.as_str())));
        let without = with_mark_key(ShellCommand::new("/bin/zsh", "/"), None);
        assert!(without.env.iter().all(|(name, _)| name != MARK_KEY_ENV));
    }

    #[test]
    fn inherited_terminal_variables_are_stripped() {
        assert!(is_stripped(OsStr::new("TMUX")));
        assert!(is_stripped(OsStr::new("PERILUNE_SESSION")));
        assert!(!is_stripped(OsStr::new("PATH")));
        assert!(!is_stripped(OsStr::new("PERILUNE_CONFIG")));
    }

    #[test]
    fn peri_comes_first_on_path_once() {
        let dir = Path::new("/data/bin/abc/path");
        assert_eq!(
            path_with(dir, Some(OsStr::new("/usr/bin:/bin"))),
            Some(OsString::from("/data/bin/abc/path:/usr/bin:/bin"))
        );
        assert_eq!(
            path_with(dir, Some(OsStr::new("/usr/bin:/data/bin/abc/path"))),
            Some(OsString::from("/data/bin/abc/path:/usr/bin")),
            "already there, it moves to the front"
        );
        assert_eq!(
            path_with(dir, None),
            Some(OsString::from("/data/bin/abc/path"))
        );
    }

    #[test]
    fn shells_are_detected_by_file_name() {
        assert!(is_shell(OsStr::new("/opt/homebrew/bin/fish"), "fish"));
        assert!(!is_shell(OsStr::new("/bin/zsh"), "fish"));
        assert!(is_shell(OsStr::new("/bin/zsh"), "zsh"));
        assert!(!is_shell(OsStr::new("/tmp/fishy"), "fish"));
    }

    #[test]
    fn bash_takes_the_plugin_only_when_it_will_be_interactive() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(bash_login(&args(&[])), Some(false));
        assert_eq!(bash_login(&args(&["-i"])), Some(false));
        assert_eq!(bash_login(&args(&["-l"])), Some(true));
        assert_eq!(bash_login(&args(&["--login", "-i"])), Some(true));
        assert_eq!(bash_login(&args(&["-c", "echo hi"])), None);
        assert_eq!(bash_login(&args(&["script.sh"])), None);
        assert_eq!(bash_login(&args(&["--norc"])), None);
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
