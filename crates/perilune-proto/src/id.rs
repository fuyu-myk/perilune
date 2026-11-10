use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
const ID_LEN: usize = 8;
const MAX_NAME_CHARS: usize = 64;

/// Eight lowercase base32 characters. Safe to embed in socket file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId([u8; ID_LEN]);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("session ids are {ID_LEN} characters of a-z and 2-7")]
pub struct InvalidSessionId;

impl SessionId {
    pub fn random() -> Self {
        let mut raw = [0u8; ID_LEN];
        getrandom::fill(&mut raw).expect("the OS random source is available");
        Self(raw.map(|byte| ALPHABET[usize::from(byte & 31)]))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("ids only hold ASCII")
    }
}

impl FromStr for SessionId {
    type Err = InvalidSessionId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes: [u8; ID_LEN] = text.as_bytes().try_into().map_err(|_| InvalidSessionId)?;
        if bytes.iter().all(|byte| ALPHABET.contains(byte)) {
            Ok(Self(bytes))
        } else {
            Err(InvalidSessionId)
        }
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for SessionId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A user-chosen session label: printable, single line, at most 64 characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidName {
    #[error("session names cannot be empty")]
    Empty,
    #[error("session names are at most {MAX_NAME_CHARS} characters")]
    TooLong,
    #[error("session names cannot contain control or invisible formatting characters")]
    Control,
}

impl SessionName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for SessionName {
    type Err = InvalidName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(InvalidName::Empty);
        }
        if trimmed.chars().count() > MAX_NAME_CHARS {
            return Err(InvalidName::TooLong);
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() || is_invisible_format(c))
        {
            return Err(InvalidName::Control);
        }
        Ok(Self(trimmed.to_owned()))
    }
}

/// Zero-width and bidirectional formatting characters that change how text reads.
fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{061c}'
            | '\u{feff}'
    )
}

impl fmt::Display for SessionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for SessionName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SessionName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

const MAX_HOST_BYTES: usize = 253;

/// An ssh destination: a host name or ssh config alias, after an optional `user@`. Only
/// letters, digits, `.`, `_` and `-`, and never a leading `-`, so ssh cannot read it as
/// an option and a `ProxyCommand` that expands `%h` sees nothing a shell acts on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HostAlias(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidHost {
    #[error("type a host name, with user@ in front if you like")]
    Empty,
    #[error("host names are at most {MAX_HOST_BYTES} characters")]
    TooLong,
    #[error("host and user names cannot start with -")]
    LeadingDash,
    #[error("host and user names are letters, digits, '.', '_' and '-'")]
    Character,
}

impl HostAlias {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host name or alias, without the user.
    pub fn host(&self) -> &str {
        self.0.split_once('@').map_or(&self.0, |(_, host)| host)
    }
}

fn check_host_part(part: &str) -> Result<(), InvalidHost> {
    if part.is_empty() {
        return Err(InvalidHost::Empty);
    }
    if part.starts_with('-') {
        return Err(InvalidHost::LeadingDash);
    }
    if !part
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(InvalidHost::Character);
    }
    Ok(())
}

impl FromStr for HostAlias {
    type Err = InvalidHost;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(InvalidHost::Empty);
        }
        if text.len() > MAX_HOST_BYTES {
            return Err(InvalidHost::TooLong);
        }
        match text.split_once('@') {
            Some((user, host)) => {
                check_host_part(user)?;
                check_host_part(host)?;
            }
            None => check_host_part(text)?,
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for HostAlias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for HostAlias {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for HostAlias {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_ids_parse_back() {
        for _ in 0..100 {
            let id = SessionId::random();
            assert_eq!(id.as_str().parse::<SessionId>().unwrap(), id);
        }
    }

    #[test]
    fn ids_reject_path_tricks() {
        for bad in [
            "../../etc",
            "abcdefg",
            "abcdefghi",
            "ABCDEFGH",
            "abcdefg1",
            "abcd/fgh",
        ] {
            assert_eq!(bad.parse::<SessionId>(), Err(InvalidSessionId), "{bad}");
        }
    }

    #[test]
    fn deserializing_a_bad_id_fails() {
        let wire = postcard::to_stdvec("../escape").unwrap();
        assert!(postcard::from_bytes::<SessionId>(&wire).is_err());
    }

    #[test]
    fn names_are_validated() {
        assert_eq!(
            "  build  ".parse::<SessionName>().unwrap().as_str(),
            "build"
        );
        assert_eq!("".parse::<SessionName>(), Err(InvalidName::Empty));
        assert_eq!(
            "a\u{1b}[2J".parse::<SessionName>(),
            Err(InvalidName::Control)
        );
        assert_eq!(
            "build\u{202e}txt".parse::<SessionName>(),
            Err(InvalidName::Control)
        );
        assert_eq!(
            "x".repeat(65).parse::<SessionName>(),
            Err(InvalidName::TooLong)
        );
    }

    #[test]
    fn host_aliases_take_a_user_and_a_plain_host_name() {
        for good in [
            "devbox",
            "me@devbox",
            "build-01.example.com",
            "a_b",
            "10.0.0.7",
        ] {
            let host: HostAlias = good.parse().unwrap();
            assert_eq!(host.as_str(), good);
        }
        let host: HostAlias = "me@devbox".parse().unwrap();
        assert_eq!(host.host(), "devbox");
        assert_eq!("devbox".parse::<HostAlias>().unwrap().host(), "devbox");
    }

    #[test]
    fn host_aliases_refuse_what_ssh_or_a_shell_would_act_on() {
        for (bad, error) in [
            ("", InvalidHost::Empty),
            ("me@", InvalidHost::Empty),
            ("@devbox", InvalidHost::Empty),
            ("-x", InvalidHost::LeadingDash),
            ("-oProxyCommand=sh", InvalidHost::LeadingDash),
            ("me@-x", InvalidHost::LeadingDash),
            ("-me@devbox", InvalidHost::LeadingDash),
            ("a;b", InvalidHost::Character),
            ("a b", InvalidHost::Character),
            ("$(id)", InvalidHost::Character),
            ("a%h", InvalidHost::Character),
            ("a@b@c", InvalidHost::Character),
            ("dev\nbox", InvalidHost::Character),
            ("devbox\u{202e}", InvalidHost::Character),
        ] {
            assert_eq!(bad.parse::<HostAlias>(), Err(error), "{bad:?}");
        }
        assert_eq!(
            "a".repeat(253).parse::<HostAlias>().unwrap().as_str().len(),
            253
        );
        assert_eq!(
            "a".repeat(254).parse::<HostAlias>(),
            Err(InvalidHost::TooLong)
        );
    }

    #[test]
    fn deserializing_a_bad_host_fails() {
        let wire = postcard::to_stdvec("-oProxyCommand=sh").unwrap();
        assert!(postcard::from_bytes::<HostAlias>(&wire).is_err());
        let wire = postcard::to_stdvec("me@devbox").unwrap();
        let host: HostAlias = postcard::from_bytes(&wire).unwrap();
        assert_eq!(host.to_string(), "me@devbox");
    }
}
