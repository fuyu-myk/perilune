//! The key a session's shell plugin adds to the command it reports, so the terminal can
//! tell the shell's own report from output that only copies its form.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const KEY_BYTES: usize = 16;
const KEY_LEN: usize = KEY_BYTES * 2;

/// 128 random bits as 32 lowercase hex characters. Its `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct MarkKey(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("mark keys are {KEY_LEN} lowercase hex characters")]
pub struct InvalidMarkKey;

impl MarkKey {
    pub fn random() -> Result<Self, getrandom::Error> {
        let mut raw = [0u8; KEY_BYTES];
        getrandom::fill(&mut raw)?;
        Ok(Self(raw.iter().map(|byte| format!("{byte:02x}")).collect()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `claimed` is this key, in time that does not depend on where they differ.
    pub fn matches(&self, claimed: &str) -> bool {
        claimed.len() == self.0.len()
            && claimed
                .bytes()
                .zip(self.0.bytes())
                .fold(0, |differs, (a, b)| differs | (a ^ b))
                == 0
    }
}

impl fmt::Debug for MarkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MarkKey(..)")
    }
}

impl FromStr for MarkKey {
    type Err = InvalidMarkKey;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let well_formed = text.len() == KEY_LEN
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        well_formed
            .then(|| Self(text.to_owned()))
            .ok_or(InvalidMarkKey)
    }
}

impl Serialize for MarkKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for MarkKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_keys_are_32_hex_characters_and_parse_back() {
        let key = MarkKey::random().unwrap();
        assert_eq!(key.as_str().len(), 32);
        assert!(key.as_str().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(key.as_str().parse::<MarkKey>().unwrap(), key);
        assert_ne!(MarkKey::random().unwrap(), key);
    }

    #[test]
    fn only_well_formed_keys_parse() {
        for bad in ["", "abc", &"g".repeat(32), &"A".repeat(32), &"a".repeat(33)] {
            assert!(bad.parse::<MarkKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_key_matches_only_itself_and_never_shows_in_debug_output() {
        let key = MarkKey::random().unwrap();
        assert!(key.matches(key.as_str()));
        assert!(!key.matches(&"0".repeat(32)));
        assert!(!key.matches(""));
        assert!(!format!("{key:?}").contains(key.as_str()));
    }
}
