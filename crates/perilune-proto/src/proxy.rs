//! What `peri proxy` and the app say before a remote link carries a session's frames.
//!
//! The proxy writes [`PROXY_MAGIC`] and a [`ProxyHello`] frame, reads one
//! [`ProxyRequest`] frame and answers with a [`ProxyReply`], read with
//! [`decode_proxy_reply`]. After `Ready` it copies bytes unchanged between the link and
//! the session's socket.

use serde::{Deserialize, Serialize};

use crate::{FrameError, MarkKey, SessionId, SessionName, WinSize};

/// Starts the proxy's output. Text a shell's startup files print comes before it, and the
/// leading NUL never appears in such text.
pub const PROXY_MAGIC: [u8; 8] = *b"\0PERIPXY";

/// The shape of the messages in this module. Both ends must agree, save for fields added
/// at the end of `Ready`, which [`decode_proxy_reply`] reads either way.
pub const PROXY_VERSION: u16 = 6;

/// What the proxy exits with when the session's host hangs up on an `AttachAs` without
/// answering, as hosts from before owners do.
pub const PROXY_EXIT_NO_OWNERS: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyHello {
    pub peri_version: String,
    pub protocol: u16,
    pub proxy_version: u16,
    pub os: String,
    pub arch: String,
    pub hostname: String,
    /// perilune-host was found beside peri or on PATH.
    pub host_found: bool,
    /// The refreshable variables of the proxy's environment, sent on attach in place of
    /// the app's own.
    pub env: Vec<(String, String)>,
    /// Logging out of the host everywhere would end its sessions, as systemd removes the
    /// runtime directory unless lingering is on.
    pub linger_warning: bool,
}

/// The first fields of a [`ProxyHello`], which every version keeps, so a peer of another
/// version can be named instead of misread.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProxyVersions {
    pub peri_version: String,
    pub protocol: u16,
    pub proxy_version: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyRequest {
    /// Connect to a session that is running, or with `or_spawn`, start one in its place
    /// when it has ended, as a pane coming back after a relaunch does.
    Attach {
        id: SessionId,
        or_spawn: Option<RemoteSpawn>,
    },
    /// Start a session with the remote's default shell.
    Spawn(RemoteSpawn),
    /// Connect to the running session called `name`, or start it, as a layout's named
    /// pane does.
    Open {
        name: SessionName,
        spawn: RemoteSpawn,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSpawn {
    pub cwd: Option<String>,
    pub name: Option<SessionName>,
    /// Typed into the shell once its first prompt appears.
    pub typed_command: Option<String>,
    pub size: WinSize,
    pub scrollback: u32,
    pub colors: Option<SpawnColors>,
}

/// Colors reported to programs that ask while no window is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnColors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyReply {
    /// The link now carries this session's frames, starting with the client's `Hello`.
    /// The proxy asks the session's mark key on a connection of its own, since a host older
    /// than keys ends the connection on the question.
    Ready {
        id: SessionId,
        mark_key: Option<MarkKey>,
        /// The names the session's machine went by, asked with its mark key. Added last,
        /// so apps from before them read the rest and skip them.
        local_names: Vec<String>,
    },
    NoSession,
    Error(String),
}

/// A `Ready` as proxies sent it before local names.
#[derive(Deserialize)]
enum ReadyBeforeNames {
    Ready {
        id: SessionId,
        mark_key: Option<MarkKey>,
    },
}

/// Reads a proxy's reply, taking a `Ready` from a proxy before local names as naming none.
pub fn decode_proxy_reply(payload: &[u8]) -> Result<ProxyReply, FrameError> {
    let err = match crate::decode::<ProxyReply>(payload) {
        Ok(reply) => return Ok(reply),
        Err(err) => err,
    };
    match postcard::take_from_bytes::<ReadyBeforeNames>(payload) {
        Ok((ReadyBeforeNames::Ready { id, mark_key }, [])) => Ok(ProxyReply::Ready {
            id,
            mark_key,
            local_names: Vec::new(),
        }),
        _ => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode, encode, read_frame, read_payload, write_frame};

    fn hello() -> ProxyHello {
        ProxyHello {
            peri_version: "0.1.1".into(),
            protocol: crate::PROTOCOL_VERSION,
            proxy_version: PROXY_VERSION,
            os: "linux".into(),
            arch: "x86_64".into(),
            hostname: "devbox".into(),
            host_found: true,
            env: vec![("SSH_AUTH_SOCK".into(), "/tmp/agent".into())],
            linger_warning: true,
        }
    }

    #[test]
    fn the_magic_has_a_byte_no_text_starts_with() {
        assert_eq!(PROXY_MAGIC[0], 0);
        assert!(!PROXY_MAGIC[1..].contains(&0));
    }

    #[test]
    fn the_handshake_round_trips() {
        let request = ProxyRequest::Spawn(RemoteSpawn {
            cwd: Some("/srv/app".into()),
            name: Some("build".parse().unwrap()),
            typed_command: Some("make".into()),
            size: crate::WinSize::cells(120, 40),
            scrollback: 10_000,
            colors: Some(SpawnColors {
                foreground: [1, 2, 3],
                background: [4, 5, 6],
            }),
        });
        let id: crate::SessionId = "abcdefgh".parse().unwrap();
        let mut wire = Vec::new();
        write_frame(&mut wire, &hello()).unwrap();
        write_frame(&mut wire, &request).unwrap();
        let ready = ProxyReply::Ready {
            id,
            mark_key: None,
            local_names: vec!["devbox.lan".into()],
        };
        write_frame(&mut wire, &ready).unwrap();
        let mut reader = wire.as_slice();
        assert_eq!(
            read_frame::<_, ProxyHello>(&mut reader).unwrap(),
            Some(hello())
        );
        assert_eq!(read_frame(&mut reader).unwrap(), Some(request));
        assert_eq!(read_frame(&mut reader).unwrap(), Some(ready));
    }

    #[test]
    fn versions_read_from_a_hello_of_another_shape() {
        #[derive(serde::Serialize)]
        struct Older {
            peri_version: String,
            protocol: u16,
            proxy_version: u16,
            something_else: Vec<u8>,
        }
        let older = Older {
            peri_version: "0.0.9".into(),
            protocol: 0,
            proxy_version: 7,
            something_else: vec![9; 40],
        };
        let mut wire = encode(&older).unwrap();
        let payload = read_payload(&mut wire.as_slice()).unwrap().unwrap();
        let versions: ProxyVersions = decode(&payload).unwrap();
        assert_eq!(
            versions,
            ProxyVersions {
                peri_version: "0.0.9".into(),
                protocol: 0,
                proxy_version: 7,
            }
        );
        wire.truncate(4);
        assert!(read_payload(&mut wire.as_slice()).is_err());
    }

    /// The replies as proxies before local names wrote them.
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    enum OlderReply {
        Ready {
            id: SessionId,
            mark_key: Option<MarkKey>,
        },
        NoSession,
        Error(String),
    }

    fn payload<T: Serialize>(message: &T) -> Vec<u8> {
        encode(message).unwrap()[4..].to_vec()
    }

    #[test]
    fn apps_before_local_names_read_a_ready_and_skip_them() {
        let id: SessionId = "abcdefgh".parse().unwrap();
        let mark_key = Some(MarkKey::random().unwrap());
        let ready = ProxyReply::Ready {
            id,
            mark_key: mark_key.clone(),
            local_names: vec!["devbox.lan".into(), "devbox-old.lan".into()],
        };
        let bytes = payload(&ready);
        assert_eq!(decode_proxy_reply(&bytes).unwrap(), ready);
        assert_eq!(
            decode::<OlderReply>(&bytes).unwrap(),
            OlderReply::Ready { id, mark_key }
        );
    }

    #[test]
    fn a_ready_from_a_proxy_before_local_names_names_none() {
        let id: SessionId = "abcdefgh".parse().unwrap();
        for mark_key in [None, Some(MarkKey::random().unwrap())] {
            let older = OlderReply::Ready {
                id,
                mark_key: mark_key.clone(),
            };
            assert_eq!(
                decode_proxy_reply(&payload(&older)).unwrap(),
                ProxyReply::Ready {
                    id,
                    mark_key,
                    local_names: Vec::new(),
                }
            );
        }
        let refused = OlderReply::Error("no".into());
        assert_eq!(
            decode_proxy_reply(&payload(&refused)).unwrap(),
            ProxyReply::Error("no".into())
        );
        assert_eq!(
            decode_proxy_reply(&payload(&OlderReply::NoSession)).unwrap(),
            ProxyReply::NoSession
        );
    }

    #[test]
    fn a_cut_short_ready_is_still_malformed() {
        let id: SessionId = "abcdefgh".parse().unwrap();
        let bytes = payload(&OlderReply::Ready { id, mark_key: None });
        assert!(decode_proxy_reply(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode_proxy_reply(&[]).is_err());
        assert!(decode_proxy_reply(&[9]).is_err());
    }

    #[test]
    fn a_bad_session_id_in_a_request_fails_to_decode() {
        #[derive(serde::Serialize)]
        enum Forged {
            Attach { id: String, or_spawn: Option<u8> },
        }
        let wire = postcard::to_stdvec(&Forged::Attach {
            id: "../../x".into(),
            or_spawn: None,
        })
        .unwrap();
        assert!(postcard::from_bytes::<ProxyRequest>(&wire).is_err());
    }
}
