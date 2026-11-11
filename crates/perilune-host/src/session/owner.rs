//! Who attached a session last, so a client coming back after its link dropped takes the
//! session only from that lost link, never from a client that attached since.

use perilune_proto::OwnerToken;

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
