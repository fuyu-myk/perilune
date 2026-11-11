//! Desktop notifications for long commands that finish out of sight.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use perilune_proto::{CommandRecord, HostAlias};
use perilune_safety::text::strip;

use crate::agents::Notice;
use crate::app::App;
use crate::chrome::truncate;
use crate::pane::PaneId;

/// The least time between any two notifications.
pub const MIN_GAP: Duration = Duration::from_secs(2);

impl App {
    /// Whether the pane's tab is in front in a focused window.
    pub fn in_sight(&self, pane: PaneId) -> bool {
        crate::workspace::find_window(self.windows.iter(), pane)
            .and_then(|(window, tab)| {
                self.windows
                    .get(&window)
                    .map(|state| state.focused && state.active == tab)
            })
            .unwrap_or(false)
    }

    /// One notification for agents in tabs out of sight. False when one went out moments
    /// ago, so the caller can keep them for later.
    pub fn notify_agents(&mut self, notices: &[Notice]) -> bool {
        if self
            .last_notification
            .is_some_and(|at| at.elapsed() < MIN_GAP)
        {
            return false;
        }
        let out_of_sight: Vec<&Notice> = notices
            .iter()
            .filter(|notice| self.panes.contains_key(&notice.pane) && !self.in_sight(notice.pane))
            .collect();
        let (title, body) = match out_of_sight.as_slice() {
            [] => return true,
            [notice] => {
                let label = self
                    .panes
                    .get(&notice.pane)
                    .map(crate::pane::Pane::label)
                    .unwrap_or_default();
                (
                    format!("{} in {}", strip(&notice.title), strip(&label)),
                    strip(&notice.body),
                )
            }
            many => (
                format!("{} agents need a look", many.len()),
                many.iter()
                    .map(|notice| strip(&notice.title))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        };
        self.last_notification = Some(Instant::now());
        show(&title, &truncate(&body, 120));
        true
    }

    pub fn maybe_notify(&mut self, pane: PaneId, record: &CommandRecord) {
        let settings = self.config.app.notifications;
        if !settings.enabled || record.duration_ms < settings.min_duration.0 {
            return;
        }
        if self.in_sight(pane)
            || self
                .last_notification
                .is_some_and(|at| at.elapsed() < MIN_GAP)
        {
            return;
        }
        self.last_notification = Some(Instant::now());
        let host = self.panes.get(&pane).and_then(crate::pane::Pane::host);
        let title = finished_title(record.exit_code, host);
        let command = record
            .command
            .as_deref()
            .map(|command| truncate(&strip(command), 120))
            .unwrap_or_default();
        let body = format!("{command} ({})", human_duration(record.duration_ms));
        show(&title, body.trim_start());
    }
}

/// What a notification for a finished command is titled, naming the host of a remote pane.
fn finished_title(exit_code: Option<i32>, host: Option<&HostAlias>) -> String {
    match (exit_code, host) {
        (Some(0) | None, None) => "Command finished".to_owned(),
        (Some(code), None) => format!("Command failed with status {code}"),
        (Some(0) | None, Some(host)) => format!("Finished on {host}"),
        (Some(code), Some(host)) => format!("Failed on {host} with status {code}"),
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
pub fn show(title: &str, body: &str) {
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
    fn a_remote_pane_s_command_is_said_to_finish_on_its_host() {
        let host: HostAlias = "devbox".parse().unwrap();
        assert_eq!(finished_title(Some(0), None), "Command finished");
        assert_eq!(
            finished_title(Some(2), None),
            "Command failed with status 2"
        );
        assert_eq!(finished_title(None, Some(&host)), "Finished on devbox");
        assert_eq!(
            finished_title(Some(2), Some(&host)),
            "Failed on devbox with status 2"
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(human_duration(12_400), "12s");
        assert_eq!(human_duration(125_000), "2m05s");
        assert_eq!(human_duration(7_260_000), "2h01m");
    }
}
