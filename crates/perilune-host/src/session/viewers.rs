//! Viewers: clients that watch at the owner's size without taking the session over. The
//! host holds them to watching, and to typing while the owner lends them control.

use std::time::Instant;

use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, MAX_VIEWER_LABEL, MAX_VIEWERS,
    OwnerToken, Viewer, ViewerId, Viewers, WinSize,
};
use perilune_term::sanitize_title;

use super::{Event, SLOW_CLIENT_GRACE, SNAPSHOT_CHUNK, Session};
use crate::connection::ConnId;

/// How many dismissed viewers are kept from coming back.
const DISMISSED_KEPT: usize = 64;

/// One viewer: its connection, how its owner sees it, and since when it is behind.
#[derive(Debug)]
pub(super) struct Watcher {
    pub(super) conn: ConnId,
    label: String,
    token: u64,
    /// Its queue filled, so it is skipped until it has room for the whole screen.
    pub(super) behind: Option<Instant>,
}

/// Who watches, in the order they came, and who holds control. Control is only ever held
/// while an owner is attached to lend it.
#[derive(Debug, Default)]
pub(super) struct Audience {
    pub(super) watchers: Vec<Watcher>,
    control: Option<ConnId>,
    /// The owner has yet to hear the latest of these.
    news: bool,
    /// Tokens of viewers the owner sent away, which may not come back.
    dismissed: Vec<u64>,
    /// A look at viewers that fell behind is on its way.
    pub(super) check_due: bool,
}

impl Audience {
    pub(super) fn is_viewer(&self, conn: ConnId) -> bool {
        self.watchers.iter().any(|watcher| watcher.conn == conn)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.watchers.is_empty()
    }

    pub(super) fn holds_control(&self, conn: ConnId) -> bool {
        self.control == Some(conn)
    }

    /// Whether a viewer types in the owner's place.
    pub(super) fn lent(&self) -> bool {
        self.control.is_some()
    }

    fn join(&mut self, conn: ConnId, label: String, token: u64) {
        match self
            .watchers
            .iter_mut()
            .find(|watcher| watcher.conn == conn)
        {
            Some(kept) => {
                kept.label = label;
                kept.token = token;
            }
            None => self.watchers.push(Watcher {
                conn,
                label,
                token,
                behind: None,
            }),
        }
    }

    /// Takes `conn` off the list; true if it was on it.
    pub(super) fn leave(&mut self, conn: ConnId) -> bool {
        if self.control == Some(conn) {
            self.control = None;
        }
        let before = self.watchers.len();
        self.watchers.retain(|watcher| watcher.conn != conn);
        self.watchers.len() != before
    }

    fn find(&self, id: ViewerId) -> Option<&Watcher> {
        self.watchers
            .iter()
            .find(|watcher| watcher.conn.number() == id.0)
    }

    pub(super) fn conns(&self) -> Vec<ConnId> {
        self.watchers.iter().map(|watcher| watcher.conn).collect()
    }

    fn dismiss(&mut self, token: u64) {
        if self.dismissed.len() >= DISMISSED_KEPT {
            self.dismissed.remove(0);
        }
        self.dismissed.push(token);
    }

    pub(super) fn list(&self) -> Viewers {
        Viewers {
            list: self
                .watchers
                .iter()
                .map(|watcher| Viewer {
                    id: ViewerId(watcher.conn.number()),
                    label: watcher.label.clone(),
                    token: watcher.token,
                })
                .collect(),
            control: self.control.map(|conn| ViewerId(conn.number())),
        }
    }
}

/// A label fit to show the owner: no control characters, and short.
fn clean_label(label: &str) -> String {
    let clean: String = sanitize_title(label)
        .chars()
        .take(MAX_VIEWER_LABEL)
        .collect();
    if clean.trim().is_empty() {
        "viewer".to_owned()
    } else {
        clean
    }
}

/// What a viewer's connection may ask: to look, to leave or attach again, and to type
/// while it holds control. Owner business, answers to queries and changes to the session
/// stay with the owner.
fn viewer_may(message: &ClientMessage, control: bool) -> bool {
    match message {
        ClientMessage::Hello { .. }
        | ClientMessage::Attach(_)
        | ClientMessage::AttachAs { .. }
        | ClientMessage::Detach
        | ClientMessage::QueryInfo
        | ClientMessage::QueryLastOutput
        | ClientMessage::Peek
        | ClientMessage::QueryMarkKey
        | ClientMessage::QueryLocalNames
        | ClientMessage::QueryViewers => true,
        ClientMessage::Input(_) | ClientMessage::Type { .. } => control,
        ClientMessage::Resize(_)
        | ClientMessage::Rename(_)
        | ClientMessage::Kill
        | ClientMessage::GrantControl(_)
        | ClientMessage::TakeControl
        | ClientMessage::DisconnectViewer(_)
        | ClientMessage::Reply(_) => false,
    }
}

/// The answer a refused request waits for, if it waits for one.
fn refusal(message: &ClientMessage) -> Option<HostMessage> {
    match message {
        ClientMessage::Type { .. } => Some(HostMessage::Error(
            "a viewer types only while the owner gives it control".into(),
        )),
        ClientMessage::Rename(_) => Some(HostMessage::Error(
            "only the session's owner can rename it".into(),
        )),
        _ => None,
    }
}

impl Session {
    /// Attaches `conn` as its request's role says. Only owners show a token, if `claim`
    /// carries one; a viewer never becomes the session's owner, whatever it shows.
    pub(super) async fn attach_as(
        &mut self,
        conn: ConnId,
        claim: Option<(OwnerToken, bool)>,
        request: AttachRequest,
    ) {
        match &request.role {
            Some(AttachRole::Viewer { label, token }) => {
                self.watch(conn, label, *token, request.replay_scrollback);
            }
            Some(AttachRole::Owner) | None => self.attach_owner(conn, claim, request).await,
        }
    }

    /// Whether `message` from `conn` counts: nothing does once the session let the client
    /// go, displaced or sent away, and from a viewer only what it may ask. A refused
    /// request waiting on an answer is told so.
    pub(super) fn heard(&self, conn: ConnId, message: &ClientMessage) -> bool {
        if !self.clients.contains_key(&conn) {
            return false;
        }
        if !self.audience.is_viewer(conn) || viewer_may(message, self.audience.holds_control(conn))
        {
            return true;
        }
        if let Some(refusal) = refusal(message) {
            self.reply(conn, refusal);
        }
        false
    }

    /// Attaches `conn` as a viewer: the owner's size, then the screen, then output as it
    /// comes. Nothing about the session changes, so full-screen programs get no nudge.
    fn watch(&mut self, conn: ConnId, label: &str, token: u64, replay_scrollback: bool) {
        if self.attached == Some(conn) {
            let refusal = "the owner cannot watch its own session; watch from another client";
            self.reply(conn, HostMessage::Error(refusal.into()));
            return;
        }
        let refusal = if self.audience.dismissed.contains(&token) {
            Some("the session's owner sent this viewer away".to_owned())
        } else if !self.audience.is_viewer(conn) && self.audience.watchers.len() >= MAX_VIEWERS {
            Some(format!("the session already has {MAX_VIEWERS} viewers"))
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.reply(conn, HostMessage::Error(refusal));
            // Its queue still flushes, then the connection ends.
            self.clients.remove(&conn);
            self.viewer_left(conn);
            return;
        }
        self.audience.join(conn, clean_label(label), token);
        self.send_screen(conn, replay_scrollback, false);
        self.tell_owner();
    }

    /// What a viewer needs to show the session as it stands: the owner's size, then the
    /// screen.
    /// `afresh` resets the viewer's terminal first, for one whose screen is out of date: a
    /// snapshot only turns modes on, and expects no alternate screen up.
    pub(super) fn send_screen(&mut self, conn: ConnId, scrollback: bool, afresh: bool) {
        let mut snapshot = if afresh {
            b"\x1bc".to_vec()
        } else {
            Vec::new()
        };
        snapshot.extend(self.snapshot(scrollback));
        self.send_viewer(conn, HostMessage::SessionSize(self.size));
        for chunk in snapshot.chunks(SNAPSHOT_CHUNK) {
            self.send_viewer(conn, HostMessage::Snapshot(chunk.to_vec()));
        }
        self.send_viewer(conn, HostMessage::SnapshotDone);
    }

    /// Owner business: lending control, taking it back, and sending viewers away.
    pub(super) fn on_owner_message(&mut self, conn: ConnId, message: ClientMessage) {
        if self.attached != Some(conn) {
            return;
        }
        match message {
            ClientMessage::GrantControl(id) => {
                let Some(viewer) = self.audience.find(id).map(|watcher| watcher.conn) else {
                    return;
                };
                if let Some(previous) = self.audience.control.replace(viewer)
                    && previous != viewer
                {
                    self.send_viewer(previous, HostMessage::Control(false));
                }
                self.send_viewer(viewer, HostMessage::Control(true));
            }
            ClientMessage::TakeControl => self.take_back_control(),
            ClientMessage::DisconnectViewer(id) => {
                let Some((viewer, token)) = self
                    .audience
                    .find(id)
                    .map(|watcher| (watcher.conn, watcher.token))
                else {
                    return;
                };
                self.audience.dismiss(token);
                // Told after what is queued, waiting for room as a slow owner would get;
                // then the connection ends.
                if let Some(handle) = self.clients.remove(&viewer) {
                    tokio::spawn(async move {
                        let dismissed = handle.outbox.send(HostMessage::Dismissed);
                        tokio::time::timeout(SLOW_CLIENT_GRACE, dismissed)
                            .await
                            .ok();
                    });
                }
                self.viewer_left(viewer);
            }
            _ => return,
        }
        self.tell_owner();
    }

    /// Control returns to the owner; the viewer that held it hears so.
    pub(super) fn take_back_control(&mut self) {
        if let Some(viewer) = self.audience.control.take() {
            self.send_viewer(viewer, HostMessage::Control(false));
        }
    }

    /// A viewer left or was dropped. With no owner, the last to go starts the countdown
    /// that ends sessions nobody comes back to; an ephemeral one keeps its own.
    pub(super) fn viewer_left(&mut self, conn: ConnId) {
        if !self.audience.leave(conn) {
            return;
        }
        self.tell_owner();
        if self.attached.is_none() && self.audience.is_empty() && !self.ephemeral {
            self.start_detached_countdown();
        }
    }

    /// A viewer detached: its connection is let go, so nothing more it sends counts.
    pub(super) fn viewer_detached(&mut self, conn: ConnId) {
        self.clients.remove(&conn);
        self.viewer_left(conn);
    }

    /// Whether nothing holds the session open: no owner, and for a session that is not
    /// ephemeral, no viewer either.
    pub(super) fn unattended(&self) -> bool {
        self.attached.is_none() && (self.ephemeral || self.audience.is_empty())
    }

    /// Starts the optional countdown that ends sessions nobody comes back to.
    pub(super) fn start_detached_countdown(&mut self) {
        self.detached_at = Some(Instant::now());
        let Some(timeout) = self.detached_timeout else {
            return;
        };
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            events.send(Event::DetachedCheck).await.ok();
        });
    }

    /// Notes that the owner should hear who watches now, once the event at hand is done.
    pub(super) fn tell_owner(&mut self) {
        self.audience.news = true;
    }

    /// Tells an owner that knows about viewers who watches, waiting for room as output
    /// does: news that went missing would leave its keys or its answers to queries off.
    pub(super) async fn flush_owner_news(&mut self) {
        if !std::mem::take(&mut self.audience.news) || !self.owner_hears {
            return;
        }
        let viewers = HostMessage::Viewers(self.audience.list());
        self.send_attached(viewers).await;
    }

    /// The owner's size, which viewers' screens keep too.
    pub(super) fn set_size(&mut self, size: WinSize) {
        self.size = size;
        self.apply_size(size);
        self.send_viewers(|| HostMessage::SessionSize(size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_lose_control_characters_and_length() {
        assert_eq!(clean_label("peri view"), "peri view");
        assert_eq!(clean_label("evil\x1b]0;x\x07"), "evil]0;x");
        assert_eq!(clean_label(&"x".repeat(200)).len(), MAX_VIEWER_LABEL);
        assert_eq!(clean_label("\x07 "), "viewer");
    }

    #[test]
    fn viewers_may_look_but_only_type_with_control_and_never_answer_queries() {
        let input = ClientMessage::Input(b"x".to_vec());
        assert!(!viewer_may(&input, false));
        assert!(viewer_may(&input, true));
        assert!(viewer_may(&ClientMessage::Peek, false));
        assert!(viewer_may(&ClientMessage::QueryLocalNames, false));
        for owner_only in [
            ClientMessage::Resize(WinSize::cells(10, 10)),
            ClientMessage::Kill,
            ClientMessage::Rename(None),
            ClientMessage::TakeControl,
            ClientMessage::GrantControl(ViewerId(1)),
            ClientMessage::DisconnectViewer(ViewerId(1)),
            ClientMessage::Reply(b"\x1b[?1;2c".to_vec()),
        ] {
            assert!(!viewer_may(&owner_only, true), "{owner_only:?}");
        }
    }

    #[test]
    fn leaving_returns_control() {
        let mut audience = Audience::default();
        let (first, second) = (ConnId::new(1), ConnId::new(2));
        audience.join(first, "a".into(), 10);
        audience.join(second, "b".into(), 20);
        audience.control = Some(second);
        assert!(audience.lent());
        assert!(audience.leave(second));
        assert!(!audience.lent());
        assert!(!audience.leave(second));
        assert_eq!(audience.list().list.len(), 1);
        assert_eq!(audience.list().list[0].token, 10);
        assert_eq!(
            audience.find(ViewerId(1)).map(|watcher| watcher.conn),
            Some(first)
        );
    }

    #[test]
    fn only_the_latest_dismissals_are_kept() {
        let mut audience = Audience::default();
        for token in 0..=DISMISSED_KEPT as u64 {
            audience.dismiss(token);
        }
        assert_eq!(audience.dismissed.len(), DISMISSED_KEPT);
        assert!(!audience.dismissed.contains(&0));
        assert!(audience.dismissed.contains(&(DISMISSED_KEPT as u64)));
    }
}
