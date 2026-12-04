//! `peri doctor`: one report on permissions, config, PATH hygiene and the terminal.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::Result;
use perilune_client::{SessionEntry, list_sessions};
use perilune_config::{Config, Paths, Variant, ensure_private_dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Ok,
    Warn,
    Fail,
}

struct Report {
    findings: Vec<(Level, String)>,
    quiet: bool,
}

impl Report {
    fn add(&mut self, level: Level, message: impl Into<String>) {
        self.findings.push((level, message.into()));
    }

    fn print(&self) {
        for (level, message) in &self.findings {
            if self.quiet && *level == Level::Ok {
                continue;
            }
            let mark = match level {
                Level::Ok => "ok  ",
                Level::Warn => "warn",
                Level::Fail => "FAIL",
            };
            println!("{mark}  {message}");
        }
    }

    fn worst(&self) -> Level {
        self.findings
            .iter()
            .map(|(level, _)| *level)
            .max()
            .unwrap_or(Level::Ok)
    }
}

pub fn run(paths: &Paths, path_only: bool, quiet: bool, brief: bool) -> Result<ExitCode> {
    let mut report = Report {
        findings: Vec::new(),
        quiet,
    };
    check_path(&mut report);
    if brief {
        let warnings = report
            .findings
            .iter()
            .filter(|(level, _)| *level != Level::Ok)
            .count();
        if warnings > 0 {
            println!(
                "perilune: {warnings} PATH entr{} look risky; run `peri doctor` for details",
                if warnings == 1 { "y" } else { "ies" }
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !path_only {
        check_directories(&mut report, paths);
        check_config(&mut report, paths);
        check_sessions(&mut report, paths);
        check_linger(&mut report, paths);
        check_binaries(&mut report);
        check_terminal(&mut report);
    }
    report.print();
    Ok(if report.worst() == Level::Fail {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn check_directories(report: &mut Report, paths: &Paths) {
    if let Err(err) = paths.check_socket_length() {
        report.add(Level::Fail, err.to_string());
    }
    for (label, dir) in [
        ("sessions", &paths.run_dir),
        ("data", &paths.data_dir),
        ("cache", &paths.cache_dir),
    ] {
        match ensure_private_dir(dir) {
            Ok(()) => report.add(
                Level::Ok,
                format!("{label} directory is private: {}", dir.display()),
            ),
            Err(err) => report.add(Level::Fail, err.to_string()),
        }
    }
}

fn check_config(report: &mut Report, paths: &Paths) {
    let config = match Config::load_reporting(paths) {
        Ok(loaded) => {
            let origin = if paths.config_file.exists() {
                paths.config_file.display().to_string()
            } else {
                "defaults (no config file)".into()
            };
            if loaded.skipped.is_empty() {
                report.add(Level::Ok, format!("config is valid: {origin}"));
            }
            for skipped in &loaded.skipped {
                report.add(
                    Level::Warn,
                    format!(
                        "config: left out, as this version can't read it: {}",
                        skipped.error
                    ),
                );
            }
            loaded.config
        }
        Err(err) => {
            report.add(Level::Fail, format!("config: {err}"));
            return;
        }
    };
    match perilune_prompt::validate_config(&config.prompt) {
        Ok(()) => report.add(Level::Ok, "prompt format is valid"),
        Err(err) => report.add(Level::Fail, format!("prompt: {err}")),
    }
    if let Err(err) = perilune_fetch::validate_config(&config.fetch) {
        report.add(Level::Fail, format!("config: {err}"));
    }
    for variant in [Variant::Dark, Variant::Light] {
        if let Err(err) = config.theme_for(variant, paths) {
            report.add(Level::Fail, format!("theme: {err}"));
        }
    }
}

/// Sessions this machine keeps for remote tabs end when logind removes the runtime
/// directory at the last logout, unless the user lingers.
fn check_linger(report: &mut Report, paths: &Paths) {
    if crate::linger::sessions_end_at_logout(paths) {
        report.add(
            Level::Warn,
            "sessions end when you log out of this machine everywhere; run \
             `loginctl enable-linger` to keep them",
        );
    }
}

fn check_sessions(report: &mut Report, paths: &Paths) {
    match list_sessions(paths) {
        Ok(entries) => {
            let stale = entries
                .iter()
                .filter(|entry| matches!(entry, SessionEntry::Stale(_)))
                .count();
            for entry in &entries {
                if let SessionEntry::Unreachable { id, reason } = entry {
                    report.add(
                        Level::Warn,
                        format!("session {id} did not answer properly: {reason}"),
                    );
                }
            }
            let live = entries
                .iter()
                .filter(|entry| matches!(entry, SessionEntry::Live(_)))
                .count();
            report.add(
                Level::Ok,
                format!("{live} session{} running", if live == 1 { "" } else { "s" }),
            );
            if stale > 0 {
                report.add(
                    Level::Warn,
                    format!(
                        "{stale} crashed session{} left files behind; run `peri prune`",
                        if stale == 1 { "" } else { "s" }
                    ),
                );
            }
        }
        Err(err) => report.add(Level::Fail, format!("sessions: {err}")),
    }
}

fn check_binaries(report: &mut Report) {
    match perilune_client::sibling_binary("perilune-host") {
        Some(path) => report.add(Level::Ok, format!("session host found: {}", path.display())),
        None => report.add(
            Level::Warn,
            "perilune-host is not next to peri; sessions will look for it on PATH",
        ),
    }
    let fish = perilune_client::default_shell();
    let version = Command::new(&fish)
        .arg("--version")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    match version {
        Some(version) if fish.ends_with("fish") => {
            let modern =
                fish_version(&version).is_some_and(|(major, minor)| (major, minor) >= (4, 1));
            let level = if modern { Level::Ok } else { Level::Warn };
            let note = if modern {
                ""
            } else {
                " (4.1 or newer is needed for transient prompts)"
            };
            report.add(level, format!("{version}{note}"));
        }
        _ => report.add(
            Level::Warn,
            format!("fish was not found; sessions start {}", fish.display()),
        ),
    }
}

fn fish_version(text: &str) -> Option<(u32, u32)> {
    let version = text.rsplit(' ').next()?;
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??))
}

fn check_terminal(report: &mut Report) {
    let term = std::env::var("TERM").unwrap_or_default();
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    let program = std::env::var("TERM_PROGRAM").unwrap_or_else(|_| "an unknown terminal".into());
    report.add(Level::Ok, format!("running in {program}, TERM={term}"));
    if !matches!(colorterm.as_str(), "truecolor" | "24bit") {
        report.add(
            Level::Warn,
            "COLORTERM does not advertise truecolor; themes fall back to 256 colors",
        );
    }
    if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        report.add(
            Level::Ok,
            "NO_COLOR is set; the prompt is drawn without color",
        );
    }
}

/// Entries that let someone else, or the current directory, choose which program runs.
fn check_path(report: &mut Report) {
    let Some(path) = std::env::var_os("PATH") else {
        report.add(Level::Warn, "PATH is not set");
        return;
    };
    let mut clean = true;
    for entry in std::env::split_paths(&path) {
        if let Some(problem) = path_problem(&entry) {
            clean = false;
            report.add(
                Level::Warn,
                format!("PATH entry {:?} {problem}", entry.display().to_string()),
            );
        }
    }
    if clean {
        report.add(
            Level::Ok,
            "PATH has no relative, shared-writable or broken entries",
        );
    }
}

fn path_problem(entry: &Path) -> Option<&'static str> {
    if entry.as_os_str().is_empty() || entry == Path::new(".") {
        return Some("is the current directory, so any folder you cd into can shadow commands");
    }
    if entry.is_relative() {
        return Some("is relative, so its meaning changes with the current directory");
    }
    let meta = std::fs::metadata(entry).ok()?;
    if !meta.is_dir() {
        return Some("is not a directory");
    }
    let mode = meta.permissions().mode();
    let sticky = mode & 0o1000 != 0;
    if mode & 0o002 != 0 && !sticky {
        return Some("can be written by every user on this machine");
    }
    if meta.uid() != 0 && meta.uid() != rustix::process::geteuid().as_raw() {
        return Some("is owned by another user");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risky_path_entries_are_named() {
        assert!(path_problem(Path::new(".")).is_some());
        assert!(path_problem(Path::new("bin")).is_some());
        assert!(path_problem(Path::new("/usr/bin")).is_none());
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(path_problem(dir.path()).is_some());
        let file = dir.path().join("tool");
        std::fs::write(&file, "").unwrap();
        assert_eq!(path_problem(&file), Some("is not a directory"));
    }

    #[test]
    fn fish_versions_parse() {
        assert_eq!(fish_version("fish, version 4.9.3"), Some((4, 9)));
        assert_eq!(fish_version("nonsense"), None);
    }
}
