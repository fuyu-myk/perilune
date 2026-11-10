//! Viewers: clients that watch at the owner's size without taking the session over. The
//! host holds them to watching, and to typing while the owner lends them control.

use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, MAX_VIEWER_LABEL, OwnerToken, Viewer,
    ViewerId, Viewers, WinSize,
};
use perilune_term::sanitize_title;

use super::{SNAPSHOT_CHUNK, Session};
use crate::connection::ConnId;

/// Who watches, in the order they came, and who holds control. Control is only ever held
/// while an owner is attached to lend it.
#[derive(Debug, Default)]
pub(super) struct Audience {
    viewers: Vec<(ConnId, String)>,
    control: Option<ConnId>,
    /// The owner has yet to hear the latest of these.
    news: bool,
}

impl Audience {
    pub(super) fn is_viewer(&self, conn: ConnId) -> bool {
        self.viewers.iter().any(|(viewer, _)| *viewer == conn)
    }

    pub(super) fn holds_control(&self, conn: ConnId) -> bool {
        self.control == Some(conn)
    }

    /// Whether a viewer types in the owner's place.
    pub(super) fn lent(&self) -> bool {
        self.control.is_some()
    }

    fn join(&mut self, conn: ConnId, label: String) {
        match self.viewers.iter_mut().find(|(viewer, _)| *viewer == conn) {
            Some((_, kept)) => *kept = label,
            None => self.viewers.push((conn, label)),
        }
    }

    /// Takes `conn` off the list; true if it was on it.
    pub(super) fn leave(&mut self, conn: ConnId) -> bool {
        if self.control == Some(conn) {
            self.control = None;
        }
        let before = self.viewers.len();
        self.viewers.retain(|(viewer, _)| *viewer != conn);
        self.viewers.len() != before
    }

    fn conn_of(&self, id: ViewerId) -> Option<ConnId> {
        self.viewers
            .iter()
            .map(|(conn, _)| *conn)
            .find(|conn| conn.number() == id.0)
    }

    fn conns(&self) -> Vec<ConnId> {
        self.viewers.iter().map(|(conn, _)| *conn).collect()
    }

    pub(super) fn list(&self) -> Viewers {
        Viewers {
            list: self
                .viewers
                .iter()
                .map(|(conn, label)| Viewer {
                    id: ViewerId(conn.number()),
                    label: label.clone(),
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
/// while it holds control. Owner business and changes to the session stay with the owner.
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
        | ClientMessage::QueryViewers => true,
        ClientMessage::Input(_) | ClientMessage::Type { .. } => control,
        ClientMessage::Resize(_)
        | ClientMessage::Rename(_)
        | ClientMessage::Kill
        | ClientMessage::GrantControl(_)
        | ClientMessage::TakeControl
        | ClientMessage::DisconnectViewer(_) => false,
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
            Some(AttachRole::Viewer { label }) => {
                self.watch(conn, label, request.replay_scrollback);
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
    fn watch(&mut self, conn: ConnId, label: &str, replay_scrollback: bool) {
        if self.attached == Some(conn) {
            self.became_detached();
        }
        self.audience.join(conn, clean_label(label));
        let snapshot = self.snapshot(replay_scrollback);
        let mut messages = vec![HostMessage::SessionSize(self.size)];
        messages.extend(
            snapshot
                .chunks(SNAPSHOT_CHUNK)
                .map(|chunk| HostMessage::Snapshot(chunk.to_vec())),
        );
        messages.push(HostMessage::SnapshotDone);
        for message in messages {
            if !self.send_viewer(conn, message) {
                break;
            }
        }
        self.tell_owner();
    }

    /// Owner business: lending control, taking it back, and sending viewers away.
    pub(super) fn on_owner_message(&mut self, conn: ConnId, message: ClientMessage) {
        if self.attached != Some(conn) {
            return;
        }
        match message {
            ClientMessage::GrantControl(id) => {
                let Some(viewer) = self.audience.conn_of(id) else {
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
                let Some(viewer) = self.audience.conn_of(id) else {
                    return;
                };
                self.audience.leave(viewer);
                self.reply(viewer, HostMessage::Dismissed);
                // Its queue still flushes, then the connection ends.
                self.clients.remove(&viewer);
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

    /// A viewer left or was dropped.
    pub(super) fn viewer_left(&mut self, conn: ConnId) {
        if self.audience.leave(conn) {
            self.tell_owner();
        }
    }

    /// A viewer detached: its connection is let go, so nothing more it sends counts.
    pub(super) fn viewer_detached(&mut self, conn: ConnId) {
        self.clients.remove(&conn);
        self.viewer_left(conn);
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

    /// Sends to every viewer without waiting: one that stopped reading is dropped rather
    /// than holding up the session.
    pub(super) fn send_viewers(&mut self, message: impl Fn() -> HostMessage) {
        for conn in self.audience.conns() {
            self.send_viewer(conn, message());
        }
    }

    /// False when the viewer was dropped for not keeping up.
    fn send_viewer(&mut self, conn: ConnId, message: HostMessage) -> bool {
        let sent = self
            .clients
            .get(&conn)
            .is_some_and(|handle| handle.outbox.try_send(message).is_ok());
        if !sent {
            eprintln!("perilune-host: dropping a viewer that stopped reading");
            self.clients.remove(&conn);
            self.viewer_left(conn);
        }
        sent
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
    fn viewers_may_look_but_only_type_with_control() {
        let input = ClientMessage::Input(b"x".to_vec());
        assert!(!viewer_may(&input, false));
        assert!(viewer_may(&input, true));
        assert!(viewer_may(&ClientMessage::Peek, false));
        for owner_only in [
            ClientMessage::Resize(WinSize::cells(10, 10)),
            ClientMessage::Kill,
            ClientMessage::Rename(None),
            ClientMessage::TakeControl,
            ClientMessage::GrantControl(ViewerId(1)),
            ClientMessage::DisconnectViewer(ViewerId(1)),
        ] {
            assert!(!viewer_may(&owner_only, true), "{owner_only:?}");
        }
    }

    #[test]
    fn leaving_returns_control() {
        let mut audience = Audience::default();
        let (first, second) = (ConnId::new(1), ConnId::new(2));
        audience.join(first, "a".into());
        audience.join(second, "b".into());
        audience.control = Some(second);
        assert!(audience.lent());
        assert!(audience.leave(second));
        assert!(!audience.lent());
        assert!(!audience.leave(second));
        assert_eq!(audience.list().list.len(), 1);
        assert_eq!(audience.conn_of(ViewerId(1)), Some(first));
    }
}
