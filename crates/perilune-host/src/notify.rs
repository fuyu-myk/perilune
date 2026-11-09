//! Desktop notifications for long commands that finish while nobody is attached.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use perilune_proto::CommandRecord;
use perilune_safety::text::strip;

const MIN_GAP: Duration = Duration::from_secs(2);
const MAX_COMMAND_CHARS: usize = 120;

pub struct Notifier {
    enabled: bool,
    min_duration_ms: u64,
    last: Option<Instant>,
}

impl Notifier {
    pub fn new(enabled: bool, min_duration_ms: u64) -> Self {
        Self {
            enabled,
            min_duration_ms,
            last: None,
        }
    }

    pub fn command_finished(&mut self, session: &str, record: &CommandRecord) {
        if !self.enabled
            || record.duration_ms < self.min_duration_ms
            || self.last.is_some_and(|at| at.elapsed() < MIN_GAP)
        {
            return;
        }
        self.last = Some(Instant::now());
        let title = match record.exit_code {
            Some(0) | None => format!("Finished in {session}"),
            Some(code) => format!("Failed with status {code} in {session}"),
        };
        let command: String = record
            .command
            .as_deref()
            .map(strip)
            .unwrap_or_default()
            .chars()
            .take(MAX_COMMAND_CHARS)
            .collect();
        show(&title, &command);
    }
}

impl Notifier {
    /// An agent wants attention: it asked for input, or it ended.
    pub fn agent(&mut self, title: &str, detail: &str) {
        if !self.enabled || self.last.is_some_and(|at| at.elapsed() < MIN_GAP) {
            return;
        }
        self.last = Some(Instant::now());
        let detail: String = strip(detail).chars().take(MAX_COMMAND_CHARS).collect();
        show(&strip(title), &detail);
    }
}

/// Text travels as arguments, never inside the script, so it cannot inject AppleScript.
fn show(title: &str, body: &str) {
    let spawned = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
            ])
            .args([title, body])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    } else {
        Command::new("notify-send")
            .args(["--", title, body])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait().ok());
        }
        Err(err) => eprintln!("perilune-host: could not show a notification: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_commands_and_disabled_notifiers_stay_quiet() {
        let record = CommandRecord {
            command: Some("sleep 1".into()),
            exit_code: Some(0),
            duration_ms: 1_000,
        };
        let mut notifier = Notifier::new(true, 10_000);
        notifier.command_finished("abc", &record);
        assert!(notifier.last.is_none());
        let mut disabled = Notifier::new(false, 0);
        disabled.command_finished("abc", &record);
        assert!(disabled.last.is_none());
    }
}
