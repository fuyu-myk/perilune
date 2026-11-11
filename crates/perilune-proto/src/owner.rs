//! Who attached a session last, so a client coming back after its link dropped takes the
//! session over only from that lost link, never from a client that took it up meanwhile.

use std::fmt;

use serde::{Deserialize, Serialize};

/// 128 random bits a client picks once and shows each time it attaches the same session.
/// It names a client, and grants nothing: any client may still take a session over.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerToken([u8; 16]);

impl OwnerToken {
    pub fn random() -> Result<Self, getrandom::Error> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw)?;
        Ok(Self(raw))
    }
}

impl fmt::Debug for OwnerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OwnerToken(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_differ_and_round_trip() {
        let token = OwnerToken::random().unwrap();
        assert_ne!(token, OwnerToken::random().unwrap());
        let wire = crate::encode(&token).unwrap();
        assert_eq!(crate::decode::<OwnerToken>(&wire[4..]).unwrap(), token);
    }
}
