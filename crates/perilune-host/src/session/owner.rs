//! Who attached a session last, so a client coming back after its link dropped takes the
//! session only from that lost link, never from a client that attached since.

use perilune_proto::{AttachRequest, HostMessage, OwnerToken};

use super::Session;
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
