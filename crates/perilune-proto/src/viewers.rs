//! Watching a session without taking it over.
//!
//! Postcard cannot default a field missing from the end of a message, so an `Attach` or
//! `AttachAs` from a client that predates roles is read by [`decode_client`] instead. Hosts that predate
//! viewers read a role as trailing bytes and ignore it, so a viewer asks with
//! [`ClientMessage::QueryViewers`] first, which those hosts end the connection on.

use serde::{Deserialize, Serialize};

use crate::{AttachRequest, ClientMessage, FrameError, OwnerToken, WinSize};

/// Longest label a viewer is shown by.
pub const MAX_VIEWER_LABEL: usize = 64;
/// Most viewers a session takes, which keeps news of them well inside one frame.
pub const MAX_VIEWERS: usize = 32;

/// Who an attach is for. The owner types and sets the size, and a new owner displaces
/// the last. A viewer watches at the owner's size and types only while it holds control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttachRole {
    Owner,
    /// `token` stays the same when the viewer reconnects, so it is not news twice.
    Viewer {
        label: String,
        token: u64,
    },
}

/// A viewer's number, unique within its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ViewerId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    pub id: ViewerId,
    pub label: String,
    /// The same across the viewer's reconnects.
    pub token: u64,
}

/// Who watches a session, in the order they came, and who types in the owner's place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewers {
    pub list: Vec<Viewer>,
    pub control: Option<ViewerId>,
}

impl Viewers {
    pub fn count(&self) -> usize {
        self.list.len()
    }

    pub fn label_of(&self, id: ViewerId) -> Option<&str> {
        self.list
            .iter()
            .find(|viewer| viewer.id == id)
            .map(|viewer| viewer.label.as_str())
    }
}

/// An attach request as clients sent it before roles.
#[derive(Deserialize)]
struct RolelessAttach {
    size: WinSize,
    env: Vec<(String, String)>,
    replay_scrollback: bool,
}

impl RolelessAttach {
    fn owners(self) -> AttachRequest {
        AttachRequest {
            size: self.size,
            env: self.env,
            replay_scrollback: self.replay_scrollback,
            role: None,
        }
    }
}

/// An `AttachAs` as clients sent it before roles.
#[derive(Deserialize)]
struct RolelessAttachAs {
    owner: OwnerToken,
    take: bool,
    request: RolelessAttach,
}

/// `Attach` and `AttachAs` are the 2nd and 13th variants of [`ClientMessage`], so their
/// tags are the varints 1 and 12.
const ATTACH_TAG: u8 = 1;
const ATTACH_AS_TAG: u8 = 12;

/// Reads a client's message, taking an `Attach` or `AttachAs` without a role as an
/// owner's from a client that predates roles.
pub fn decode_client(payload: &[u8]) -> Result<ClientMessage, FrameError> {
    let err = match crate::decode::<ClientMessage>(payload) {
        Ok(message) => return Ok(message),
        Err(err) => err,
    };
    let whole = |rest: &[u8]| rest.is_empty();
    let old = match payload.split_first() {
        Some((&ATTACH_TAG, rest)) => postcard::take_from_bytes::<RolelessAttach>(rest)
            .ok()
            .filter(|(_, rest)| whole(rest))
            .map(|(old, _)| ClientMessage::Attach(old.owners())),
        Some((&ATTACH_AS_TAG, rest)) => postcard::take_from_bytes::<RolelessAttachAs>(rest)
            .ok()
            .filter(|(_, rest)| whole(rest))
            .map(|(old, _)| ClientMessage::AttachAs {
                owner: old.owner,
                take: old.take,
                request: old.request.owners(),
            }),
        _ => None,
    };
    old.ok_or(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostMessage, MAGIC, encode};

    /// The messages as clients from before roles wrote them.
    #[derive(Serialize)]
    enum OldClientMessage {
        #[allow(dead_code)]
        Hello {
            magic: [u8; 4],
            version: u16,
        },
        Attach(OldAttach),
    }

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct OldAttach {
        size: WinSize,
        env: Vec<(String, String)>,
        replay_scrollback: bool,
    }

    fn old_attach() -> OldAttach {
        OldAttach {
            size: WinSize::cells(90, 30),
            env: vec![("TERM_PROGRAM".into(), "x".into())],
            replay_scrollback: true,
        }
    }

    fn payload<T: Serialize>(message: &T) -> Vec<u8> {
        encode(message).unwrap()[4..].to_vec()
    }

    #[test]
    fn an_attach_without_a_role_reads_as_an_owner_from_before_roles() {
        let message = decode_client(&payload(&OldClientMessage::Attach(old_attach()))).unwrap();
        assert_eq!(
            message,
            ClientMessage::Attach(AttachRequest {
                size: WinSize::cells(90, 30),
                env: vec![("TERM_PROGRAM".into(), "x".into())],
                replay_scrollback: true,
                role: None,
            })
        );
    }

    #[test]
    fn attaches_with_roles_and_new_messages_round_trip() {
        let messages = [
            ClientMessage::Attach(AttachRequest {
                size: WinSize::cells(80, 24),
                env: Vec::new(),
                replay_scrollback: false,
                role: Some(AttachRole::Viewer {
                    label: "peri view".into(),
                    token: 9,
                }),
            }),
            ClientMessage::GrantControl(ViewerId(7)),
            ClientMessage::Reply(b"\x1b[?1;2c".to_vec()),
            ClientMessage::TakeControl,
            ClientMessage::DisconnectViewer(ViewerId(7)),
            ClientMessage::QueryViewers,
            ClientMessage::Hello {
                magic: MAGIC,
                version: 1,
            },
        ];
        for message in messages {
            assert_eq!(decode_client(&payload(&message)).unwrap(), message);
        }
        let viewers = HostMessage::Viewers(Viewers {
            list: vec![Viewer {
                id: ViewerId(3),
                label: "Perilune window".into(),
                token: 11,
            }],
            control: Some(ViewerId(3)),
        });
        assert_eq!(
            crate::decode::<HostMessage>(&payload(&viewers)).unwrap(),
            viewers
        );
    }

    #[test]
    fn hosts_from_before_roles_read_a_role_as_trailing_bytes() {
        let viewer = ClientMessage::Attach(AttachRequest {
            size: WinSize::cells(90, 30),
            env: vec![("TERM_PROGRAM".into(), "x".into())],
            replay_scrollback: true,
            role: Some(AttachRole::Viewer {
                label: "peri view".into(),
                token: 9,
            }),
        });
        let bytes = payload(&viewer);
        assert_eq!(bytes[0], ATTACH_TAG);
        let read: OldAttach = postcard::from_bytes(&bytes[1..]).unwrap();
        assert_eq!(read, old_attach(), "which is why viewers ask first");
    }

    /// An `AttachAs` as clients from before roles wrote it, after its tag.
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct OldAttachAs {
        owner: OwnerToken,
        take: bool,
        request: OldAttach,
    }

    fn attach_as(owner: OwnerToken, role: Option<AttachRole>) -> ClientMessage {
        ClientMessage::AttachAs {
            owner,
            take: true,
            request: AttachRequest {
                size: WinSize::cells(90, 30),
                env: vec![("TERM_PROGRAM".into(), "x".into())],
                replay_scrollback: true,
                role,
            },
        }
    }

    #[test]
    fn an_attach_as_without_a_role_reads_as_an_owner_from_before_roles() {
        let owner = OwnerToken::random().unwrap();
        let old = OldAttachAs {
            owner,
            take: true,
            request: old_attach(),
        };
        let mut bytes = vec![ATTACH_AS_TAG];
        bytes.extend(payload(&old));
        assert_eq!(decode_client(&bytes).unwrap(), attach_as(owner, None));
    }

    #[test]
    fn an_attach_as_with_a_role_round_trips_and_hosts_before_roles_skip_it() {
        let owner = OwnerToken::random().unwrap();
        for role in [Some(AttachRole::Owner), None] {
            let message = attach_as(owner, role);
            let bytes = payload(&message);
            assert_eq!(bytes[0], ATTACH_AS_TAG);
            assert_eq!(decode_client(&bytes).unwrap(), message);
            let read: OldAttachAs = postcard::from_bytes(&bytes[1..]).unwrap();
            assert_eq!(read.request, old_attach());
        }
    }

    #[test]
    fn garbage_after_a_roleless_attach_is_still_malformed() {
        let mut bytes = payload(&OldClientMessage::Attach(old_attach()));
        bytes.extend_from_slice(&[9, 9]);
        assert!(matches!(
            decode_client(&bytes),
            Err(FrameError::Malformed(_))
        ));
        assert!(decode_client(&[0xff]).is_err());
        assert!(decode_client(&[]).is_err());
    }
}
