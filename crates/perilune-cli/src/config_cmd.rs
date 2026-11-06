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
    /// List every key binding and whether it comes from you or the defaults.
    Keys,
}

pub fn run(paths: &Paths, command: ConfigCommand) -> Result<ExitCode> {
    match command {
        ConfigCommand::Path => println!("{}", paths.config_file.display()),
        ConfigCommand::Check => match Config::load(paths) {
            Ok(_) => println!("{} is valid", paths.config_file.display()),
            Err(err) => bail!("{err}"),
        },
        ConfigCommand::Schema => println!("{}", Config::json_schema()),
        ConfigCommand::ThemeSchema => println!("{}", Config::theme_json_schema()),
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
