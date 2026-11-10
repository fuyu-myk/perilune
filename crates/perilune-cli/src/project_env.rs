//! `peri env`: shell code that applies a trusted directory's `[env]` and undoes it on leaving.
//!
//! Names are validated environment variable names and values are quoted, so the output
//! is safe to evaluate.

use std::collections::BTreeMap;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::ValueEnum;
use perilune_config::Paths;
use perilune_trust::{LocalConfig, TrustStore, validate_env_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Fish,
    Zsh,
    Bash,
}

pub fn run(paths: &Paths, shell: Shell, applied: &[String]) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let wanted = TrustStore::load(paths)
        .ok()
        .and_then(|store| LocalConfig::load_trusted(&store, &cwd).ok().flatten())
        .map(|(_, config)| config.env)
        .unwrap_or_default();
    print!("{}", script(shell, &wanted, applied));
    Ok(ExitCode::SUCCESS)
}

fn script(shell: Shell, wanted: &BTreeMap<String, String>, applied: &[String]) -> String {
    let mut out = String::new();
    let leaving = applied
        .iter()
        .filter(|key| validate_env_name(key).is_ok() && !wanted.contains_key(*key));
    for key in leaving {
        out.push_str(&restore(shell, key));
    }
    for (key, value) in wanted
        .iter()
        .filter(|(key, _)| validate_env_name(key).is_ok())
    {
        if !applied.contains(key) {
            out.push_str(&save(shell, key));
        }
        out.push_str(&assign(shell, key, value));
    }
    let keys: Vec<&str> = wanted
        .keys()
        .map(String::as_str)
        .filter(|key| validate_env_name(key).is_ok())
        .collect();
    out.push_str(&match shell {
        Shell::Fish => format!("set -g __perilune_env_keys {}\n", keys.join(" ")),
        Shell::Zsh => format!("typeset -ga __perilune_env_keys=({})\n", keys.join(" ")),
        Shell::Bash => format!("__perilune_env_keys=({})\n", keys.join(" ")),
    });
    out
}

fn save(shell: Shell, key: &str) -> String {
    match shell {
        Shell::Fish => format!("set -q {key}; and set -g __perilune_saved_{key} ${key}\n"),
        Shell::Zsh => {
            format!("(( ${{+{key}}} )) && typeset -g __perilune_saved_{key}=\"${key}\"\n")
        }
        Shell::Bash => {
            format!("[[ -n \"${{{key}+set}}\" ]] && __perilune_saved_{key}=\"${key}\"\n")
        }
    }
}

fn restore(shell: Shell, key: &str) -> String {
    match shell {
        Shell::Fish => format!(
            "if set -q __perilune_saved_{key}; set -gx {key} $__perilune_saved_{key}; set -e __perilune_saved_{key}; else; set -e {key}; end\n"
        ),
        Shell::Zsh => format!(
            "if (( ${{+__perilune_saved_{key}}} )); then export {key}=\"$__perilune_saved_{key}\"; unset __perilune_saved_{key}; else unset {key}; fi\n"
        ),
        Shell::Bash => format!(
            "if [[ -n \"${{__perilune_saved_{key}+set}}\" ]]; then export {key}=\"$__perilune_saved_{key}\"; unset __perilune_saved_{key}; else unset {key}; fi\n"
        ),
    }
}

fn assign(shell: Shell, key: &str, value: &str) -> String {
    match shell {
        Shell::Fish => format!("set -gx {key} {}\n", fish_quote(value)),
        Shell::Zsh | Shell::Bash => format!("export {key}={}\n", posix_quote(value)),
    }
}

fn fish_quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn entering_saves_and_sets_with_quoting() {
        let out = script(
            Shell::Fish,
            &env(&[("RUST_LOG", "debug'; rm -rf ~; echo '")]),
            &[],
        );
        assert!(out.contains("set -q RUST_LOG; and set -g __perilune_saved_RUST_LOG $RUST_LOG"));
        assert!(out.contains("set -gx RUST_LOG 'debug\\'; rm -rf ~; echo \\''"));
        assert!(out.ends_with("set -g __perilune_env_keys RUST_LOG\n"));
    }

    #[test]
    fn leaving_restores_previous_values() {
        let out = script(
            Shell::Zsh,
            &BTreeMap::new(),
            &["NODE_ENV".to_owned(), "bad;name".to_owned()],
        );
        assert!(out.contains("export NODE_ENV=\"$__perilune_saved_NODE_ENV\""));
        assert!(!out.contains("bad;name"));
        assert!(out.ends_with("typeset -ga __perilune_env_keys=()\n"));
    }

    #[test]
    fn bash_saves_sets_and_restores_with_its_own_syntax() {
        let entering = script(Shell::Bash, &env(&[("NODE_ENV", "it's")]), &[]);
        assert!(
            entering.contains(
                "[[ -n \"${NODE_ENV+set}\" ]] && __perilune_saved_NODE_ENV=\"$NODE_ENV\"\n"
            )
        );
        assert!(entering.contains("export NODE_ENV='it'\\''s'\n"));
        assert!(entering.ends_with("__perilune_env_keys=(NODE_ENV)\n"));
        let leaving = script(Shell::Bash, &BTreeMap::new(), &["NODE_ENV".to_owned()]);
        assert!(leaving.contains("if [[ -n \"${__perilune_saved_NODE_ENV+set}\" ]]; then export NODE_ENV=\"$__perilune_saved_NODE_ENV\"; unset __perilune_saved_NODE_ENV; else unset NODE_ENV; fi\n"));
        assert!(leaving.ends_with("__perilune_env_keys=()\n"));
    }

    #[test]
    fn posix_quoting_survives_single_quotes() {
        assert_eq!(posix_quote("it's"), "'it'\\''s'");
    }
}
