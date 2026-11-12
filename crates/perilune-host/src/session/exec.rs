//! The session's shell replaced by `exec`, as the kernel tells of it on macOS, which
//! nothing a program prints can fake.

use perilune_proto::HostMessage;
use tokio::sync::mpsc;

use super::{Event, Session};

/// Tells the session each time its shell runs `exec`.
pub(super) fn watch(shell_pid: u32, events: mpsc::Sender<Event>) {
    let watched = perilune_pty::watch_exec(shell_pid, move || {
        events.blocking_send(Event::ShellReplaced).ok();
    });
    if let Err(err) = watched {
        eprintln!("perilune-host: a shell replaced by exec will go unnoticed: {err}");
    }
}

impl Session {
    /// The shell ran `exec`. The keyed command that ran it never ends of its own accord,
    /// as no plugin is left to say so, so it ends here unrecorded, and the session stays
    /// keyed. Clients are sent the plugin's own keyed end for it, with no status, then a
    /// prompt's start, as output, which every app and viewer already reads, an older one
    /// too: the block closes there, and what follows is not taken for its output.
    pub(super) async fn on_shell_replaced(&mut self) {
        if self.running.take().is_none() {
            return;
        }
        let Some(key) = self.mark_key.as_ref() else {
            return;
        };
        let end =
            format!("\x1b]133;D;perilune_key={}\x07\x1b]133;A\x07", key.as_str()).into_bytes();
        self.send_viewers(|| HostMessage::Output(end.clone()));
        self.send_attached(HostMessage::Output(end)).await;
    }
}
