//! `peri plugin`: install, inspect and run sandboxed WASM plugins.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use perilune_config::{Config, Paths, Roles, Style};
use perilune_plugin::{PluginHost, SegmentRequest};
use perilune_prompt::{Format, FormatItem, SegmentProvider, StyledText};

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Review a plugin's capabilities and install it from a local directory.
    Install {
        dir: PathBuf,
        #[arg(long)]
        yes: bool,
    },
    /// Uninstall a plugin and revoke its approval.
    Remove { name: String },
    /// Installed plugins and whether their approvals still match.
    List,
    /// Run one of a plugin's commands.
    Run {
        plugin: String,
        command: String,
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
}

/// Tells the shells which events plugins now want. A failure leaves the plugin installed
/// but its hooks unheard, which is said rather than failing the install.
fn refresh_hooks(paths: &Paths) {
    if let Err(err) = crate::hook_cmd::refresh_markers(paths) {
        eprintln!("warning: shells may not report events to plugins: {err:#}");
    }
}

pub fn run(paths: &Paths, command: PluginCommand) -> Result<ExitCode> {
    match command {
        PluginCommand::Install { dir, yes } => {
            let plan = perilune_plugin::inspect(&dir, paths)?;
            println!("{}", plan.capability_summary());
            if plan.needs_approval() && !yes && !confirm("Install with these capabilities?")? {
                bail!("nothing was installed");
            }
            perilune_plugin::install(&plan, paths)?;
            println!(
                "Installed {} {}",
                plan.manifest().name,
                plan.manifest().version
            );
            refresh_hooks(paths);
        }
        PluginCommand::Remove { name } => {
            perilune_plugin::remove(&name, paths)?;
            println!("Removed {name}");
            refresh_hooks(paths);
        }
        PluginCommand::List => {
            let (plugins, warnings) = perilune_plugin::list(paths)?;
            for plugin in plugins {
                let state = match (plugin.approved, plugin.hash_matches) {
                    (true, true) => "approved",
                    (true, false) => "changed since approval",
                    (false, _) => "not approved",
                };
                println!(
                    "{:<20} {:<10} {state}",
                    plugin.manifest.name, plugin.manifest.version
                );
            }
            for warning in warnings {
                eprintln!("warning: {}", warning.message);
            }
        }
        PluginCommand::Run {
            plugin,
            command,
            args,
        } => {
            let config = Config::load(paths)?;
            let (host, warnings) = PluginHost::load(paths, &config.plugins)?;
            for warning in warnings {
                eprintln!("warning: {}", warning.message);
            }
            let cwd = std::env::current_dir().context("reading the current directory")?;
            let output = host.run_command(&plugin, &command, &args, &cwd)?;
            print!("{}", output.stdout);
            eprint!("{}", output.stderr);
            return Ok(ExitCode::from(u8::try_from(output.status).unwrap_or(1)));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("run this in a terminal to review it, or pass --yes");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// Prompt segments served by plugins, loaded only when the format asks for one.
pub struct PluginSegments<'a> {
    host: Option<PluginHost>,
    request: SegmentRequest,
    roles: &'a Roles,
}

impl<'a> PluginSegments<'a> {
    pub fn load(paths: &Paths, config: &Config, request: SegmentRequest, roles: &'a Roles) -> Self {
        let uses_plugins = |format: &str| {
            Format::parse_lenient(format)
                .items()
                .iter()
                .any(|item| matches!(item, FormatItem::Plugin { .. }))
        };
        let wanted =
            uses_plugins(&config.prompt.format) || uses_plugins(&config.prompt.right_format);
        let host = wanted
            .then(|| {
                PluginHost::load(paths, &config.plugins)
                    .ok()
                    .map(|(host, _)| host)
            })
            .flatten();
        Self {
            host,
            request,
            roles,
        }
    }

    fn style(&self, name: Option<&str>) -> Style {
        let Some(name) = name else {
            return Style::plain();
        };
        let roles = self.roles;
        match name {
            "accent" => roles.accent,
            "muted" => roles.muted,
            "warning" => roles.warning,
            "danger" => roles.danger,
            "path" => roles.path,
            "success" => roles.prompt_success,
            other => other.parse().unwrap_or_else(|_| Style::plain()),
        }
    }
}

impl SegmentProvider for PluginSegments<'_> {
    fn segment(&self, plugin: &str, name: &str) -> Option<Vec<StyledText>> {
        let host = self.host.as_ref()?;
        let pieces = host.segment(plugin, name, &self.request).ok()??;
        Some(
            pieces
                .into_iter()
                .map(|piece| StyledText {
                    style: self.style(piece.style.as_deref()),
                    text: piece.text,
                })
                .collect(),
        )
    }
}
