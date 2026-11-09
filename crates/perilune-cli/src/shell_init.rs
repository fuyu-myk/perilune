//! `peri init fish`: the settings the fish plugin reads, generated from config.toml.
//!
//! Only fixed function names, validated key chords and quoted paths are emitted, so
//! nothing from the config file can inject shell code.

use std::fmt::Write as _;
use std::process::ExitCode;

use anyhow::{Result, bail};
use perilune_config::{Chord, Config, Paths, ShellAction};

pub fn run(paths: &Paths, shell: &str, cli: clap::Command) -> Result<ExitCode> {
    let config = Config::load(paths).unwrap_or_default();
    let hooks = crate::hook_cmd::markers_dir(paths);
    match shell {
        "fish" => print!(
            "{}set -g __perilune_hooks {}\n{}{FISH_SESSION_COMPLETIONS}",
            fish_init(&config),
            crate::hook_cmd::quoted(&hooks, true),
            completions(clap_complete::Shell::Fish, cli)
        ),
        "zsh" => println!(
            "{}typeset -g __perilune_hooks={}",
            zsh_init(&config),
            crate::hook_cmd::quoted(&hooks, false)
        ),
        other => bail!("{other:?} is not supported; use fish or zsh"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Session ids for the commands that take one, which static completions cannot know.
const FISH_SESSION_COMPLETIONS: &str = "complete -c peri -n '__fish_seen_subcommand_from attach kill rename last-output' -f -a '(peri list --ids 2>/dev/null)'\n";

pub fn completions(shell: clap_complete::Shell, mut cli: clap::Command) -> String {
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut cli, "peri", &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

pub fn zsh_init(config: &Config) -> String {
    format!(
        "typeset -g __perilune_transient={}\ntypeset -g __perilune_safety={}\ntypeset -g __perilune_history={}\ntypeset -g __perilune_fetch={}\n",
        flag(config.prompt.transient),
        flag(config.safety.enabled),
        flag(config.history.enabled),
        flag(config.fetch.on_new_session),
    )
}

fn flag(on: bool) -> u8 {
    u8::from(on)
}

pub fn fish_init(config: &Config) -> String {
    let mut out = String::new();
    let settings = [
        (
            "__perilune_transient",
            flag(config.prompt.transient).to_string(),
        ),
        ("__perilune_safety", flag(config.safety.enabled).to_string()),
        ("__perilune_trash", flag(config.safety.trash).to_string()),
        (
            "__perilune_history",
            flag(config.history.enabled).to_string(),
        ),
        (
            "__perilune_fetch",
            flag(config.fetch.on_new_session).to_string(),
        ),
    ];
    for (name, value) in settings {
        out.push_str(&format!("set -g {name} {value}\n"));
    }
    if config.keys.tab_accepts_suggestion {
        out.push_str("bind -M default tab __perilune_tab\nbind -M insert tab __perilune_tab\n");
    }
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
        let init = fish_init(&Config::default());
        assert!(init.contains("bind -M default ctrl-r __perilune_history_widget"));
        assert!(init.contains("bind -M insert alt-c __perilune_dirs_widget"));
        assert!(init.contains("set -g __perilune_transient 1"));
    }

    #[test]
    fn tab_takes_the_suggestion_unless_turned_off() {
        let mut config = Config::default();
        let init = fish_init(&config);
        assert!(init.contains("bind -M default tab __perilune_tab\n"));
        assert!(init.contains("bind -M insert tab __perilune_tab\n"));
        config.keys.tab_accepts_suggestion = false;
        assert!(!fish_init(&config).contains("__perilune_tab"));
    }

    #[test]
    fn the_fetch_flag_follows_on_new_session() {
        let mut config = Config::default();
        assert!(fish_init(&config).contains("set -g __perilune_fetch 0\n"));
        assert!(zsh_init(&config).contains("typeset -g __perilune_fetch=0\n"));
        config.fetch.on_new_session = true;
        assert!(fish_init(&config).contains("set -g __perilune_fetch 1\n"));
        assert!(zsh_init(&config).contains("typeset -g __perilune_fetch=1\n"));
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
