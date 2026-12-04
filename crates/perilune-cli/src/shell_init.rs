//! `peri init fish`: the settings the fish plugin reads, generated from config.toml.
//!
//! Only fixed function names, validated key chords and quoted paths are emitted, so
//! nothing from the config file can inject shell code.

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::UNIX_EPOCH;

use anyhow::{Result, bail};
use perilune_config::{Chord, Config, Paths, ShellAction};

/// With `settings_only`, prints just what the fish plugin reloads when config.toml changes.
pub fn run(
    paths: &Paths,
    shell: &str,
    settings_only: bool,
    cli: clap::Command,
) -> Result<ExitCode> {
    // Read before the file, so a change made meanwhile still looks new to the shell.
    let modified = modified_secs(&paths.config_file);
    if shell == "fish" && settings_only {
        print!("{}", refreshed_settings(paths, modified));
        return Ok(ExitCode::SUCCESS);
    }
    let config = Config::load(paths).unwrap_or_default();
    let hooks = crate::hook_cmd::markers_dir(paths);
    match shell {
        "fish" => print!(
            "{}set -g __perilune_hooks {}\nset -g __perilune_config {}\n{}{FISH_SESSION_COMPLETIONS}",
            fish_init(&config, modified),
            crate::hook_cmd::quoted(&hooks, true),
            crate::hook_cmd::quoted(&paths.config_file, true),
            completions(clap_complete::Shell::Fish, cli)
        ),
        "zsh" => println!(
            "{}typeset -g __perilune_hooks={}",
            zsh_init(&config),
            crate::hook_cmd::quoted(&hooks, false)
        ),
        "bash" => println!(
            "{}__perilune_hooks={}",
            bash_init(&config),
            crate::hook_cmd::quoted(&hooks, false)
        ),
        other => bail!("{other:?} is not supported; use fish, zsh or bash"),
    }
    Ok(ExitCode::SUCCESS)
}

/// What a running fish reloads: the settings, or only the file's time when config.toml
/// can't be read at all, so the shell keeps the settings it has until the file changes.
fn refreshed_settings(paths: &Paths, modified: Option<u64>) -> String {
    match Config::load(paths) {
        Ok(config) => fish_settings(&config, modified),
        Err(err) => {
            eprintln!("perilune: {err}; this shell keeps its settings");
            config_time(modified)
        }
    }
}

/// Whole seconds, as fish's `path mtime` reports them.
fn modified_secs(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
}

/// Session ids for the commands that take one, which static completions cannot know.
const FISH_SESSION_COMPLETIONS: &str = "complete -c peri -n '__fish_seen_subcommand_from attach view kill rename last-output' -f -a '(peri list --ids 2>/dev/null)'\n";

pub fn completions(shell: clap_complete::Shell, mut cli: clap::Command) -> String {
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut cli, "peri", &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

pub fn zsh_init(config: &Config) -> String {
    posix_init(config, "typeset -g ")
}

/// The plugin evaluates these at the top level, where plain assignments are global.
pub fn bash_init(config: &Config) -> String {
    posix_init(config, "")
}

fn posix_init(config: &Config, declare: &str) -> String {
    format!(
        "{declare}__perilune_transient={}\n{declare}__perilune_safety={}\n{declare}__perilune_history={}\n{declare}__perilune_fetch={}\n",
        flag(config.prompt.transient),
        flag(config.safety.enabled),
        flag(config.history.enabled),
        flag(config.fetch.on_new_session),
    )
}

fn flag(on: bool) -> u8 {
    u8::from(on)
}

/// The settings and key bindings the fish plugin loads when the shell starts.
pub fn fish_init(config: &Config, modified: Option<u64>) -> String {
    let mut out = fish_settings(config, modified);
    for (chord, action) in config.keys.shell_bindings() {
        let function = match action {
            ShellAction::History => "__perilune_history_widget",
            ShellAction::Files => "__perilune_files_widget",
            ShellAction::Directories => "__perilune_dirs_widget",
            ShellAction::Unbound => continue,
        };
        let Some(key) = fish_key(&chord) else {
            continue;
        };
        for mode in ["default", "insert"] {
            if writeln!(out, "bind -M {mode} {key} {function}").is_err() {
                break;
            }
        }
    }
    out
}

/// The settings alone, which a running shell reloads when config.toml changes, with the
/// file's time when they were read. Binding nothing, they never take a key from you.
pub fn fish_settings(config: &Config, modified: Option<u64>) -> String {
    let settings = [
        ("__perilune_transient", flag(config.prompt.transient)),
        ("__perilune_safety", flag(config.safety.enabled)),
        ("__perilune_trash", flag(config.safety.trash)),
        ("__perilune_history", flag(config.history.enabled)),
        ("__perilune_fetch", flag(config.fetch.on_new_session)),
        (
            "__perilune_tab_accepts",
            flag(config.keys.tab_accepts_suggestion),
        ),
    ];
    let mut out = String::new();
    for (name, value) in settings {
        out.push_str(&format!("set -g {name} {value}\n"));
    }
    out.push_str(&config_time(modified));
    out
}

fn config_time(modified: Option<u64>) -> String {
    let modified = modified.map_or_else(|| "''".to_owned(), |secs| secs.to_string());
    format!("set -g __perilune_config_mtime {modified}\n")
}

/// Fish key notation for a chord; command chords never reach a terminal program.
fn fish_key(chord: &Chord) -> Option<String> {
    if chord.modifiers.cmd {
        return None;
    }
    let safe = chord.key.chars().all(|c| c.is_ascii_alphanumeric())
        || matches!(chord.key.as_str(), "," | "." | "/" | "[" | "]" | "-" | "=");
    if !safe {
        return None;
    }
    let mut key = String::new();
    for (on, name) in [
        (chord.modifiers.ctrl, "ctrl-"),
        (chord.modifiers.alt, "alt-"),
        (chord.modifiers.shift, "shift-"),
    ] {
        if on {
            key.push_str(name);
        }
    }
    key.push_str(&chord.key);
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_bind_the_three_widgets_in_both_modes() {
        let init = fish_init(&Config::default(), None);
        assert!(init.contains("bind -M default ctrl-r __perilune_history_widget"));
        assert!(init.contains("bind -M insert alt-c __perilune_dirs_widget"));
        assert!(init.contains("set -g __perilune_transient 1"));
    }

    #[test]
    fn tab_is_a_setting_the_plugin_reads_rather_than_a_binding() {
        let mut config = Config::default();
        assert!(fish_settings(&config, None).contains("set -g __perilune_tab_accepts 1\n"));
        config.keys.tab_accepts_suggestion = false;
        let init = fish_init(&config, None);
        assert!(init.contains("set -g __perilune_tab_accepts 0\n"));
        assert!(
            !init.contains(" tab "),
            "the plugin binds Tab where nothing else has"
        );
    }

    #[test]
    fn settings_carry_the_config_time_they_were_read_at_and_bind_nothing() {
        let config = Config::default();
        assert!(fish_settings(&config, Some(42)).contains("set -g __perilune_config_mtime 42\n"));
        let unwritten = fish_settings(&config, None);
        assert!(unwritten.contains("set -g __perilune_config_mtime ''\n"));
        assert!(!unwritten.contains("bind "), "{unwritten}");
    }

    #[test]
    fn a_running_shell_keeps_its_settings_while_config_toml_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        let paths = Paths::from_lookup(|name| match name {
            "PERILUNE_CONFIG" => Some(file.clone()),
            "HOME" => Some(dir.path().to_path_buf()),
            _ => None,
        })
        .unwrap();
        let newer = "[keys]\ntab_accepts_suggestion = false\n[app]\nchecks_later = true\n";
        std::fs::write(&file, newer).unwrap();
        let settings = refreshed_settings(&paths, Some(7));
        assert!(
            settings.contains("set -g __perilune_tab_accepts 0\n"),
            "{settings}"
        );
        std::fs::write(&file, "[keys\n").unwrap();
        assert_eq!(
            refreshed_settings(&paths, Some(8)),
            "set -g __perilune_config_mtime 8\n"
        );
    }

    #[test]
    fn the_fetch_flag_follows_on_new_session() {
        let mut config = Config::default();
        assert!(fish_init(&config, None).contains("set -g __perilune_fetch 0\n"));
        assert!(zsh_init(&config).contains("typeset -g __perilune_fetch=0\n"));
        config.fetch.on_new_session = true;
        assert!(fish_init(&config, None).contains("set -g __perilune_fetch 1\n"));
        assert!(zsh_init(&config).contains("typeset -g __perilune_fetch=1\n"));
    }

    #[test]
    fn bash_settings_are_plain_assignments() {
        let mut config = Config::default();
        config.safety.enabled = false;
        let init = bash_init(&config);
        assert!(init.contains("__perilune_safety=0\n"), "{init}");
        assert!(init.contains("__perilune_transient=1\n"), "{init}");
        assert!(!init.contains("typeset"), "{init}");
    }

    #[test]
    fn command_chords_and_odd_keys_are_skipped() {
        assert_eq!(fish_key(&"cmd-r".parse().unwrap()), None);
        assert_eq!(fish_key(&"ctrl-;".parse().unwrap()), None);
        assert_eq!(
            fish_key(&"ctrl-alt-x".parse().unwrap()).as_deref(),
            Some("ctrl-alt-x")
        );
    }
}
