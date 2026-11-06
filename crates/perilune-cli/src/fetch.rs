//! `peri fetch`: a summary of this machine beside the configured art.

use std::io::Write;
use std::process::ExitCode;

use anyhow::{Result, anyhow};
use clap::Args;
use perilune_config::{Config, Paths, Theme, Variant};

use crate::prompt::Appearance;

#[derive(Debug, Args)]
pub struct FetchArgs {
    /// The terminal background, which picks the dark or light theme.
    #[arg(long, value_enum)]
    appearance: Option<Appearance>,
}

pub fn run(paths: &Paths, args: FetchArgs) -> Result<ExitCode> {
    let config = Config::load(paths)?;
    perilune_fetch::validate_config(&config.fetch)
        .map_err(|err| anyhow!("{}: {err}", paths.config_file.display()))?;
    let variant = match args.appearance {
        Some(Appearance::Light) => Variant::Light,
        _ => Variant::Dark,
    };
    let theme = config.theme_for(variant, paths).unwrap_or_else(|err| {
        eprintln!("peri: {err}; using the default theme");
        match variant {
            Variant::Dark => Theme::default_dark(),
            Variant::Light => Theme::default_light(),
        }
    });
    let info = perilune_fetch::gather(&paths.cache_dir.join("fetch"));
    let lines = perilune_fetch::render(&config.fetch, &info, &theme);
    let text = if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        lines.iter().map(|line| line.text() + "\n").collect()
    } else {
        perilune_fetch::to_ansi(&lines)
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}
