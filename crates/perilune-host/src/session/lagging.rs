//! Viewers that fall behind. A viewer is never waited for: when its queue fills it is
//! skipped, and once it has room again it gets the whole screen afresh. Only one that
//! stays behind longer than a slow owner would be allowed is let go.

use std::time::{Duration, Instant};

use perilune_proto::HostMessage;
use tokio::sync::mpsc::error::TrySendError;

use super::{Event, SLOW_CLIENT_GRACE, Session};
use crate::connection::ConnId;

/// How often viewers that fell behind are looked at.
const CATCH_UP_CHECK: Duration = Duration::from_millis(50);

/// What became of a message for a viewer.
enum Sent {
    Queued,
    /// Its queue was full, or it was already behind.
    Skipped,
    Gone,
}

impl Session {
    /// Sends to every viewer without waiting.
    pub(super) fn send_viewers(&mut self, message: impl Fn() -> HostMessage) {
        for conn in self.audience.conns() {
            self.send_viewer(conn, message());
        }
    }

    /// Queues `message` for viewer `conn` without waiting. One whose queue is full falls
    /// behind and is skipped until it can take the whole screen again.
    pub(super) fn send_viewer(&mut self, conn: ConnId, message: HostMessage) {
        let Some(watcher) = self
            .audience
            .watchers
            .iter_mut()
            .find(|watcher| watcher.conn == conn)
        else {
            return;
        };
        let sent = match (watcher.behind, self.clients.get(&conn)) {
            (Some(_), Some(_)) => Sent::Skipped,
            (None, Some(handle)) => match handle.outbox.try_send(message) {
                Ok(()) => Sent::Queued,
                Err(TrySendError::Full(_)) => {
                    watcher.behind = Some(Instant::now());
                    Sent::Skipped
                }
                Err(TrySendError::Closed(_)) => Sent::Gone,
            },
            (_, None) => Sent::Gone,
        };
        match sent {
            Sent::Queued => {}
            Sent::Skipped => self.schedule_catch_up(),
            Sent::Gone => {
                self.clients.remove(&conn);
                self.viewer_left(conn);
            }
        }
    }

    /// Catches up each viewer that fell behind and now has room for half its queue, and
    /// lets go of those behind for longer than the grace.
    pub(super) fn catch_up_viewers(&mut self) {
        self.audience.check_due = false;
        let behind: Vec<(ConnId, Instant)> = self
            .audience
            .watchers
            .iter()
            .filter_map(|watcher| Some((watcher.conn, watcher.behind?)))
            .collect();
        for (conn, since) in behind {
            let room = self
                .clients
                .get(&conn)
                .map(|handle| handle.outbox.capacity() * 2 >= handle.outbox.max_capacity());
            match room {
                Some(true) => {
                    if let Some(watcher) = self
                        .audience
                        .watchers
                        .iter_mut()
                        .find(|watcher| watcher.conn == conn)
                    {
                        watcher.behind = None;
                    }
                    // What it missed may have changed whether it types, too.
                    self.send_screen(conn, false, true);
                    let held = self.audience.holds_control(conn);
                    self.send_viewer(conn, HostMessage::Control(held));
                }
                Some(false) if since.elapsed() < SLOW_CLIENT_GRACE => {}
                _ => {
                    eprintln!("perilune-host: dropping a viewer that stayed behind");
                    self.clients.remove(&conn);
                    self.viewer_left(conn);
                }
            }
        }
        if self
            .audience
            .watchers
            .iter()
            .any(|watcher| watcher.behind.is_some())
        {
            self.schedule_catch_up();
        }
    }

    fn schedule_catch_up(&mut self) {
        if std::mem::replace(&mut self.audience.check_due, true) {
            return;
        }
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(CATCH_UP_CHECK).await;
            events.send(Event::CatchUpViewers).await.ok();
        });
    }
}
