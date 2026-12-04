//! Session host. One process per session, started by `peri` or the Perilune app.
//!
//! The host detaches from any terminal, owns the PTY, keeps a screen model for
//! reattach and serves exactly one socket. It exits when the shell exits.

mod agent;
mod agent_files;
mod connection;
mod files;
mod local_names;
#[cfg(target_os = "macos")]
mod locale;
mod notify;
mod session;
mod shell_env;
mod socket;

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;
use perilune_config::{Paths, Rgb, Theme};
use perilune_proto::{MarkKey, SessionId, SessionName, WinSize};

use crate::local_names::LocalNames;
use crate::session::QueryColors;

#[derive(Debug, Parser)]
#[command(
    name = "perilune-host",
    version,
    about = "Owns one Perilune session; started by peri or the app"
)]
struct Args {
    #[arg(long)]
    id: SessionId,
    #[arg(long, default_value_t = 80)]
    cols: u16,
    #[arg(long, default_value_t = 24)]
    rows: u16,
    #[arg(long)]
    cwd: Option<PathBuf>,
    #[arg(long)]
    name: Option<SessionName>,
    #[arg(long, default_value_t = 10_000)]
    scrollback: usize,
    #[arg(long)]
    login: bool,
    /// End the session when its client detaches or goes away.
    #[arg(long)]
    ephemeral: bool,
    /// Colors reported to programs that ask while no window is attached.
    #[arg(long, value_parser = parse_hex_color)]
    foreground: Option<[u8; 3]>,
    #[arg(long, value_parser = parse_hex_color)]
    background: Option<[u8; 3]>,
    /// The theme's 16 colours, comma-separated, for programs that ask with OSC 4.
    #[arg(long, value_parser = parse_palette)]
    palette: Option<[Rgb; 16]>,
    #[arg(last = true, required = true)]
    command: Vec<OsString>,
}

pub struct HostConfig {
    pub id: SessionId,
    pub name: Option<SessionName>,
    pub size: WinSize,
    pub cwd: PathBuf,
    pub scrollback: usize,
    pub login: bool,
    pub colors: QueryColors,
    pub command: Vec<OsString>,
    pub typed_command: Option<String>,
    pub paths: Paths,
    pub notifications: (bool, u64),
    pub detached_timeout: Option<std::time::Duration>,
    pub agents: perilune_config::AgentsConfig,
    pub ephemeral: bool,
    /// What the shell plugin adds to the commands it reports; none if the OS had no
    /// randomness to give, and then no command is trusted.
    pub mark_key: Option<MarkKey>,
    /// The machine's name as the shell will start under it.
    pub local_names: LocalNames,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match start(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("perilune-host: {err:#}");
            report_startup(&format!("error {err:#}"));
            ExitCode::FAILURE
        }
    }
}

fn start(args: Args) -> Result<()> {
    rustix::process::setsid()
        .context("could not start a new session (is this a process group leader?)")?;
    // Held until the host exits, so the app leaves the copy it runs from in place.
    let _lease = own_copy_lease();
    let paths = Paths::discover()?;
    paths.private_run_dir()?;
    redirect_stderr(&paths, &args.id)?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let config = HostConfig {
        id: args.id,
        name: args.name,
        size: WinSize::cells(args.cols, args.rows).clamped(),
        cwd: args.cwd.unwrap_or(home),
        scrollback: args.scrollback.min(1_000_000),
        login: args.login,
        ephemeral: args.ephemeral,
        colors: QueryColors {
            foreground: args.foreground.unwrap_or([0xd8, 0xd8, 0xd8]),
            background: args.background.unwrap_or([0x14, 0x14, 0x1c]),
            ansi: args
                .palette
                .unwrap_or_else(|| Theme::default_dark().palette.ansi()),
        },
        command: args.command,
        typed_command: std::env::var(shell_env::TYPED_COMMAND_ENV)
            .ok()
            .filter(|command| !command.is_empty()),
        notifications: notification_settings(&paths),
        detached_timeout: detached_timeout(&paths),
        agents: perilune_config::Config::load(&paths)
            .unwrap_or_default()
            .agents,
        mark_key: MarkKey::random()
            .inspect_err(|err| eprintln!("perilune-host: no mark key for this session: {err}"))
            .ok(),
        local_names: LocalNames::record(),
        paths,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the event loop")?
        .block_on(session::run(config))
}

/// The lease on the copy of the binaries this host runs from, when it runs from one.
fn own_copy_lease() -> Option<std::fs::File> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    perilune_config::hold_lease(exe.parent()?)
}

fn notification_settings(paths: &Paths) -> (bool, u64) {
    let settings = perilune_config::Config::load(paths)
        .unwrap_or_default()
        .app
        .notifications;
    (settings.enabled, settings.min_duration.0)
}

fn detached_timeout(paths: &Paths) -> Option<std::time::Duration> {
    let timeout = perilune_config::Config::load(paths)
        .unwrap_or_default()
        .session
        .detached_timeout;
    (!timeout.is_zero()).then(|| timeout.as_duration())
}

/// The first stdout line tells the spawning client whether the session is up.
fn report_startup(line: &str) {
    let mut stdout = std::io::stdout().lock();
    if writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        eprintln!("perilune-host: the spawning client went away before startup finished");
    }
}

fn redirect_stderr(paths: &Paths, id: &SessionId) -> Result<()> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(paths.host_log_path(id.as_str()))
        .context("could not open the host log")?;
    rustix::stdio::dup2_stderr(&log)?;
    Ok(())
}

fn parse_hex_color(text: &str) -> Result<[u8; 3], String> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("expected a #rrggbb color, got {text:?}"));
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("validated as hex");
    Ok([channel(0), channel(2), channel(4)])
}

fn parse_palette(text: &str) -> Result<[Rgb; 16], String> {
    let colors = text
        .split(',')
        .map(|color| color.parse::<Rgb>().map_err(|err| err.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let count = colors.len();
    colors
        .try_into()
        .map_err(|_| format!("expected 16 colours, got {count}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse() {
        assert_eq!(parse_hex_color("#1e1e2e"), Ok([0x1e, 0x1e, 0x2e]));
        assert_eq!(parse_hex_color("ffffff"), Ok([255, 255, 255]));
        assert!(parse_hex_color("#12345").is_err());
        assert!(parse_hex_color("#gggggg").is_err());
    }

    #[test]
    fn a_palette_is_sixteen_colours() {
        let sixteen = vec!["#000000"; 15].join(",") + ",#ff8000";
        let palette = parse_palette(&sixteen).expect("sixteen colours");
        assert_eq!(palette[15], Rgb(0xff, 0x80, 0x00));
        assert!(parse_palette(&vec!["#000000"; 15].join(",")).is_err());
        assert!(parse_palette(&sixteen.replace("#ff8000", "#ff80")).is_err());
    }
}
