//! The owner: who attached a session last, so a client coming back after its link dropped
//! takes the session only from that lost link, never from a client that attached since.

use perilune_proto::{AttachRequest, HostMessage, OwnerToken};
use perilune_term::alacritty_terminal::term::TermMode;

use super::{SNAPSHOT_CHUNK, Session};
use crate::connection::ConnId;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// Nobody has attached the session yet.
    #[default]
    Nobody,
    /// A client that gave no token attached last, as older clients and `peri attach` do.
    Unnamed,
    Named(OwnerToken),
}

impl Owner {
    /// Whether `owner` may attach: on taking over, to a session nobody has attached yet,
    /// or to one `owner` attached last.
    pub(super) fn admits(self, owner: OwnerToken, take: bool) -> bool {
        take || self == Owner::Nobody || self == Owner::Named(owner)
    }
}

impl Session {
    /// An owner's attach. A plain `Attach` names no owner; one with a token goes ahead only
    /// as `admits` says, and one turned down changes nothing, its viewers included.
    pub(super) async fn attach_owner(
        &mut self,
        conn: ConnId,
        claim: Option<(OwnerToken, bool)>,
        request: AttachRequest,
    ) {
        match claim {
            None => self.owner = Owner::Unnamed,
            Some((owner, take)) if self.owner.admits(owner, take) => {
                self.owner = Owner::Named(owner);
                self.reply(conn, HostMessage::Owned);
            }
            Some(_) => {
                self.reply(conn, HostMessage::Taken);
                return;
            }
        }
        self.attach(conn, request).await;
    }

    /// Attaches `conn` as the owner, displacing the last one. Viewers stay, but control
    /// lent by an owner that is gone comes back.
    async fn attach(&mut self, conn: ConnId, request: AttachRequest) {
        if self.attached.is_some_and(|previous| previous != conn) {
            self.take_back_control();
        }
        if let Some(previous) = self.attached.filter(|&previous| previous != conn) {
            // What an unfinished synchronized update holds was sent to the owner going.
            self.screen.flush_sync();
            self.handle_term_events();
            self.answer_for_lost_owner();
            if let Some(handle) = self.clients.remove(&previous) {
                handle.outbox.try_send(HostMessage::AttachedElsewhere).ok();
            }
        }
        // Owner first, so a viewer turning owner starts no countdown as it leaves.
        self.attached = Some(conn);
        self.viewer_left(conn);
        self.owner_hears = request.role.is_some();
        self.detached_at = None;
        self.write_env_file(&request.env);
        let size = request.size.clamped();
        if size != self.size {
            self.set_size(size);
        }

        let snapshot = self.snapshot(request.replay_scrollback);
        for chunk in snapshot.chunks(SNAPSHOT_CHUNK) {
            self.send_attached(HostMessage::Snapshot(chunk.to_vec()))
                .await;
        }
        self.send_attached(HostMessage::SnapshotDone).await;
        self.tell_owner();

        if self.screen.term().mode().contains(TermMode::ALT_SCREEN) {
            self.nudge_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_owner_comes_back_without_taking_over() {
        let pane = OwnerToken::random().unwrap();
        let other = OwnerToken::random().unwrap();
        assert!(Owner::Nobody.admits(pane, false), "a new session");
        assert!(Owner::Named(pane).admits(pane, false), "its own lost link");
        assert!(!Owner::Named(other).admits(pane, false));
        assert!(!Owner::Unnamed.admits(pane, false), "peri attach took it");
        assert!(Owner::Unnamed.admits(pane, true), "Reattach takes it back");
    }
}
