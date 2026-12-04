//! `peri config`: where the config lives, whether it is valid, and what it binds.

use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::Subcommand;
use perilune_config::{Config, Paths};

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the config file location.
    Path,
    /// Check the config file and report the first problem with its line and column.
    Check,
    /// Print the JSON Schema for config.toml, for editor completion.
    Schema,
    /// Print the JSON Schema for theme files.
    ThemeSchema,
    /// Print the JSON Schema for layout files.
    LayoutSchema,
    /// List every key binding and whether it comes from you or the defaults.
    Keys,
    /// Write a config file with every setting at its default, to edit from.
    Init {
        /// Replace an existing config file.
        #[arg(long)]
        force: bool,
    },
}

pub fn run(paths: &Paths, command: ConfigCommand) -> Result<ExitCode> {
    match command {
        ConfigCommand::Path => println!("{}", paths.config_file.display()),
        ConfigCommand::Check => match Config::load_reporting(paths) {
            Ok(loaded) => {
                for skipped in &loaded.skipped {
                    eprintln!("{}", skipped.error);
                }
                if !loaded.skipped.is_empty() {
                    bail!(
                        "{}: this version can't read {} of its settings",
                        paths.config_file.display(),
                        loaded.skipped.len()
                    );
                }
                if let Err(err) = perilune_fetch::validate_config(&loaded.config.fetch) {
                    bail!("{}: {err}", paths.config_file.display());
                }
                println!("{} is valid", paths.config_file.display());
            }
            Err(err) => bail!("{err}"),
        },
        ConfigCommand::Schema => println!("{}", Config::json_schema()),
        ConfigCommand::ThemeSchema => println!("{}", Config::theme_json_schema()),
        ConfigCommand::LayoutSchema => {
            println!("{}", perilune_config::layouts::Layout::json_schema())
        }
        ConfigCommand::Init { force } => {
            if paths.config_file.exists() && !force {
                bail!(
                    "{} already exists; pass --force to replace it",
                    paths.config_file.display()
                );
            }
            if let Some(parent) = paths.config_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&paths.config_file, default_config_text())?;
            println!("Wrote {}", paths.config_file.display());
        }
        ConfigCommand::Keys => {
            let config = Config::load(paths)?;
            println!("App shortcuts:");
            for (chord, action) in config.keys.app_bindings() {
                let origin = if config.keys.app.contains_key(&chord) {
                    "config"
                } else {
                    "default"
                };
                println!("  {:<18} {:<20} {origin}", chord.to_string(), action.id());
            }
            println!("Shell widgets:");
            for (chord, action) in config.keys.shell_bindings() {
                let origin = if config.keys.shell.contains_key(&chord) {
                    "config"
                } else {
                    "default"
                };
                println!("  {:<18} {:<20} {origin}", chord.to_string(), action.id());
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn default_config_text() -> String {
    let body = toml::to_string_pretty(&Config::default()).expect("the default config serializes");
    format!(
        "# Perilune settings. Every key is optional; delete what you do not change.\n\
         # Editors can validate this file with the schema from: peri config schema\n\
         # Changes apply as soon as you save.\n\n{body}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_file_is_valid_and_equals_the_defaults() {
        let text = default_config_text();
        let parsed = Config::parse(&text, std::path::Path::new("config.toml")).unwrap();
        assert_eq!(parsed, Config::default());
        assert!(text.contains("[prompt]"));
    }
}
