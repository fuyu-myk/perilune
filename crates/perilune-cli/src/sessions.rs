use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use perilune_client::{Connection, SpawnOptions, live_sessions, prune_stale, spawn_host};
use perilune_config::Paths;
use perilune_proto::{MarkKey, SessionId, SessionInfo, WinSize};
use perilune_safety::text::reveal_line;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::attach;

/// Resolves an id, a name, or an unambiguous id prefix to a running session.
pub fn resolve(paths: &Paths, target: &str) -> Result<SessionInfo> {
    let sessions = live_sessions(paths)?;
    if let Some(found) = sessions.iter().find(|info| info.id.as_str() == target) {
        return Ok(found.clone());
    }
    let named: Vec<_> = sessions
        .iter()
        .filter(|info| {
            info.name
                .as_ref()
                .is_some_and(|name| name.as_str() == target)
        })
        .collect();
    if let [only] = named.as_slice() {
        return Ok((*only).clone());
    }
    let prefixed: Vec<_> = sessions
        .iter()
        .filter(|info| info.id.as_str().starts_with(target))
        .collect();
    match (named.len(), prefixed.as_slice()) {
        (0, [only]) => Ok((*only).clone()),
        (0, []) => bail!("no session matches {target:?}; see `peri list`"),
        _ => bail!("{target:?} matches several sessions; use the full id"),
    }
}

pub fn current_session() -> Option<SessionId> {
    std::env::var("PERILUNE_SESSION").ok()?.parse().ok()
}

/// This session's mark key, which vouches for what peri asks Perilune; none outside a
/// session, or in one whose host has none.
pub fn own_key(paths: &Paths) -> Result<Option<MarkKey>> {
    let Some(session) = current_session() else {
        return Ok(None);
    };
    let mut connection = Connection::open(paths, session)?;
    Ok(connection.mark_key()?)
}

/// Asks the Perilune showing this pane to show session `id`, vouched for by `key`, which a
/// pane on another machine needs.
pub fn open_request(id: SessionId, key: Option<&MarkKey>) -> String {
    match key {
        Some(key) => format!("\x1b]5379;open;{id};{}\x1b\\", key.as_str()),
        None => format!("\x1b]5379;open;{id}\x1b\\"),
    }
}

/// A session running the configured shell, sized like this terminal.
pub fn shell_options(paths: &Paths) -> SpawnOptions {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut options = SpawnOptions::new(WinSize::cells(cols, rows));
    let session = perilune_config::Config::load(paths)
        .unwrap_or_default()
        .session;
    if !session.shell.trim().is_empty() {
        options.command = std::iter::once(OsString::from(&session.shell))
            .chain(session.shell_args.iter().map(OsString::from))
            .collect();
    }
    options.login = session.login;
    options.scrollback = session.scrollback;
    options
}

/// Starts a detached session with the configured shell in `cwd`.
pub fn spawn_shell(paths: &Paths, cwd: Option<PathBuf>) -> Result<SessionId> {
    let mut options = shell_options(paths);
    options.cwd = cwd;
    Ok(spawn_host(paths, &options)?)
}

pub fn new(
    paths: &Paths,
    name: Option<String>,
    cwd: Option<PathBuf>,
    detached: bool,
    command: Vec<OsString>,
) -> Result<ExitCode> {
    let mut options = shell_options(paths);
    options.name = name.map(|name| name.parse()).transpose()?;
    options.cwd = Some(match cwd {
        Some(dir) => dir,
        None => std::env::current_dir().context("reading the current directory")?,
    });
    if !command.is_empty() {
        options.command = command;
        options.login = false;
    }
    let id = spawn_host(paths, &options)?;
    if detached {
        println!("{id}");
        return Ok(ExitCode::SUCCESS);
    }
    attach::attach_id(paths, id, false)
}

pub fn list(paths: &Paths, ids_only: bool) -> Result<ExitCode> {
    let sessions = live_sessions(paths)?;
    if ids_only {
        for info in &sessions {
            println!("{}", info.id);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if sessions.is_empty() {
        println!("No sessions are running.");
        return Ok(ExitCode::SUCCESS);
    }
    let current = current_session();
    println!(
        "{:<10} {:<16} {:<9} {:<7} {:<8} {:<12} DIRECTORY",
        "ID", "NAME", "STATE", "VIEWERS", "AGE", "RUNNING"
    );
    for info in &sessions {
        let marker = if Some(info.id) == current { "*" } else { " " };
        let viewers = Connection::open(paths, info.id)
            .and_then(|mut connection| connection.viewers())
            .map(|viewers| viewers.count());
        println!(
            "{marker}{:<9} {:<16} {:<9} {:<7} {:<8} {:<12} {}",
            info.id,
            truncate(
                &reveal_line(info.name.as_ref().map_or("", |name| name.as_str())),
                16
            ),
            if info.attached {
                "attached"
            } else {
                "detached"
            },
            viewer_count(viewers.ok()),
            age(info.created_unix),
            truncate(&reveal_line(info.foreground.as_deref().unwrap_or("")), 12),
            reveal_line(&info.cwd.as_deref().map(shorten_home).unwrap_or_default()),
        );
    }
    Ok(ExitCode::SUCCESS)
}

pub fn rename(paths: &Paths, target: &str, name: Option<String>) -> Result<ExitCode> {
    let info = resolve(paths, target)?;
    let name = name.map(|name| name.parse()).transpose()?;
    let renamed = Connection::open(paths, info.id)?.rename(name)?;
    println!("{} is now {}", renamed.id, renamed.label());
    Ok(ExitCode::SUCCESS)
}

pub fn kill(paths: &Paths, target: &str) -> Result<ExitCode> {
    let info = resolve(paths, target)?;
    Connection::open(paths, info.id)?.kill()?;
    println!("Ended {}", info.label());
    Ok(ExitCode::SUCCESS)
}

pub fn prune(paths: &Paths) -> Result<ExitCode> {
    let removed = prune_stale(paths)?;
    match removed.len() {
        0 => println!("Nothing to prune."),
        count => println!(
            "Removed {count} stale session{}.",
            if count == 1 { "" } else { "s" }
        ),
    }
    Ok(ExitCode::SUCCESS)
}

pub fn last_output(paths: &Paths, target: Option<&str>) -> Result<ExitCode> {
    let id = match target {
        Some(target) => resolve(paths, target)?.id,
        None => current_session().context("not inside a Perilune session; name one")?,
    };
    match Connection::open(paths, id)?.last_output()? {
        Some(text) => {
            println!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        None => bail!("no command has finished in this session yet"),
    }
}

/// `text` in at most `width` columns, ending in an ellipsis when cut.
pub(crate) fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut short = String::new();
    let mut used = 0;
    for c in text.chars() {
        let columns = c.width().unwrap_or(0);
        if used + columns >= width {
            break;
        }
        used += columns;
        short.push(c);
    }
    if width > 0 {
        short.push('…');
    }
    short
}

/// How many watch a session; a dash for hosts too old to say.
fn viewer_count(count: Option<usize>) -> String {
    count.map_or_else(|| "-".to_owned(), |count| count.to_string())
}

fn shorten_home(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

fn age(created_unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let seconds = now.saturating_sub(created_unix);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_truncated_with_an_ellipsis() {
        assert_eq!(truncate("short", 8), "short");
        assert_eq!(truncate("a-very-long-name", 8), "a-very-…");
        assert_eq!(
            truncate("中文中文", 6),
            "中文…",
            "wide characters count twice"
        );
        assert_eq!(truncate("name", 0), "");
    }

    #[test]
    fn viewer_counts_show_a_dash_for_hosts_that_cannot_say() {
        assert_eq!(viewer_count(Some(2)), "2");
        assert_eq!(viewer_count(Some(0)), "0");
        assert_eq!(viewer_count(None), "-");
    }

    #[test]
    fn ages_use_the_largest_unit() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(age(now - 5), "5s");
        assert_eq!(age(now - 120), "2m");
        assert_eq!(age(now - 7200), "2h");
        assert_eq!(age(now - 3 * 86_400), "3d");
    }
}
