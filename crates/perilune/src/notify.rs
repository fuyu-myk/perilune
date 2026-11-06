//! Desktop notifications for long commands that finish out of sight.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use perilune_proto::CommandRecord;
use perilune_safety::text::strip;

use crate::app::App;
use crate::chrome::truncate;
use crate::pane::PaneId;

const MIN_GAP: Duration = Duration::from_secs(2);

impl App {
    pub fn maybe_notify(&mut self, pane: PaneId, record: &CommandRecord) {
        let settings = self.config.app.notifications;
        if !settings.enabled || record.duration_ms < settings.min_duration.0 {
            return;
        }
        let visible = crate::workspace::find_window(self.windows.iter(), pane)
            .and_then(|(window, tab)| {
                self.windows
                    .get(&window)
                    .map(|state| state.focused && state.active == tab)
            })
            .unwrap_or(false);
        if visible
            || self
                .last_notification
                .is_some_and(|at| at.elapsed() < MIN_GAP)
        {
            return;
        }
        self.last_notification = Some(Instant::now());
        let title = match record.exit_code {
            Some(0) | None => "Command finished".to_owned(),
            Some(code) => format!("Command failed with status {code}"),
        };
        let command = record
            .command
            .as_deref()
            .map(|command| truncate(&strip(command), 120))
            .unwrap_or_default();
        let body = format!("{command} ({})", human_duration(record.duration_ms));
        show(&title, body.trim_start());
    }
}

fn human_duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m{:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h{:02}m", seconds / 3600, (seconds % 3600) / 60),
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
            .spawn()
    };
    if let Err(err) = spawned {
        eprintln!("perilune: could not show a notification: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(human_duration(12_400), "12s");
        assert_eq!(human_duration(125_000), "2m05s");
        assert_eq!(human_duration(7_260_000), "2h01m");
    }
}
