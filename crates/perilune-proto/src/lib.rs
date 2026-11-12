//! Wire protocol shared by session hosts and their clients.
//!
//! Every frame is a 4-byte big-endian length followed by a postcard payload.
//! A connection starts with [`ClientMessage::Hello`]; nothing a client sends
//! grants more power than typing at the keyboard.

mod agent;
mod frame;
mod id;
mod mark_key;
mod owner;
mod proxy;
mod viewers;

pub use agent::{AgentRun, AgentState, AgentStatus};
pub use frame::{FrameError, MAX_FRAME_LEN, decode, encode, read_frame, read_payload, write_frame};
#[cfg(feature = "tokio")]
pub use frame::{read_frame_async, read_payload_async, write_frame_async};
pub use id::{HostAlias, InvalidHost, InvalidName, InvalidSessionId, SessionId, SessionName};
pub use mark_key::{InvalidMarkKey, MarkKey};
pub use owner::OwnerToken;
pub use proxy::{
    PROXY_EXIT_NO_OWNERS, PROXY_MAGIC, PROXY_VERSION, ProxyHello, ProxyReply, ProxyRequest,
    ProxyVersions, RemoteSpawn, SpawnColors, decode_proxy_reply,
};
pub use viewers::{
    AttachRole, MAX_VIEWER_LABEL, MAX_VIEWERS, Viewer, ViewerId, Viewers, decode_client,
};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAGIC: [u8; 4] = *b"PERI";

/// Environment variables a client may refresh inside a session on attach.
pub const REFRESHABLE_ENV: &[&str] = &[
    "SSH_AUTH_SOCK",
    "SSH_CONNECTION",
    "SSH_CLIENT",
    "SSH_TTY",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "COLORTERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinSize {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl WinSize {
    pub const fn cells(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    /// Pixels per cell, or zero when the terminal did not report its pixel size.
    pub fn cell_pixels(&self) -> (u32, u32) {
        let per = |pixels: u16, cells: u16| u32::from(pixels.checked_div(cells).unwrap_or(0));
        (
            per(self.pixel_width, self.cols),
            per(self.pixel_height, self.rows),
        )
    }

    pub fn clamped(self) -> Self {
        Self {
            cols: self.cols.clamp(2, 1000),
            rows: self.rows.clamp(1, 500),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachRequest {
    pub size: WinSize,
    pub env: Vec<(String, String)>,
    pub replay_scrollback: bool,
    /// Clients from before roles send none: they own the session and hear nothing about
    /// viewers. Hosts from before roles ignore it.
    pub role: Option<AttachRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMessage {
    Hello {
        magic: [u8; 4],
        version: u16,
    },
    Attach(AttachRequest),
    Input(Vec<u8>),
    Resize(WinSize),
    Detach,
    Rename(Option<SessionName>),
    Kill,
    QueryInfo,
    QueryLastOutput,
    /// A look at the screen without attaching. Hosts older than this end the connection.
    Peek,
    /// Keystrokes for the session from a client that is not attached, such as `peri agents`
    /// sending an agent a message. With `group`, they are typed only while that process
    /// group holds the terminal, so text meant for an agent never reaches the shell after
    /// it. Answered with `Typed` or `Error`; hosts older than this end the connection.
    Type {
        group: Option<i32>,
        bytes: Vec<u8>,
    },
    /// The key the session's shell plugin marks its commands with. Answered with
    /// `MarkKey`; hosts older than this end the connection, so ask on a connection of
    /// its own.
    QueryMarkKey,
    // Variants from here on were added later, each after those before it, so older peers
    // read the rest as before. Any added later come after these.
    /// Attaches as `owner`. Unless `take`, only a session nobody has attached yet, or one
    /// `owner` attached last, so a client coming back after its link dropped never takes
    /// the session from one that took it up meanwhile. Answered with `Owned`, then as
    /// `Attach` is, or with `Taken`; hosts older than this end the connection. The request
    /// comes last, as it may gain fields. A request in a viewer's role is watched, as with
    /// `Attach`, and answered neither way, as a viewer names no owner.
    AttachAs {
        owner: OwnerToken,
        take: bool,
        request: AttachRequest,
    },
    /// Who watches the session, answered with `Viewers`. Hosts older than this end the
    /// connection, which tells a viewer it cannot watch there.
    QueryViewers,
    /// The owner lets a viewer type in its place.
    GrantControl(ViewerId),
    /// The owner types again.
    TakeControl,
    /// The owner stops a viewer watching.
    DisconnectViewer(ViewerId),
    /// The owner's answer to a terminal query, which counts even while a viewer types.
    /// Hosts older than viewers end the connection, so send it only after hearing
    /// `Viewers` on the same connection.
    Reply(Vec<u8>),
    /// The names the session's machine went by, answered with `LocalNames`. Hosts older
    /// than this end the connection, so ask it last on a connection of its own.
    QueryLocalNames,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostMessage {
    Welcome {
        version: u16,
        info: SessionInfo,
    },
    Incompatible {
        version: u16,
    },
    Snapshot(Vec<u8>),
    SnapshotDone,
    Output(Vec<u8>),
    Info(SessionInfo),
    LastOutput(Option<String>),
    CommandFinished(CommandRecord),
    AttachedElsewhere,
    Exited(ExitStatus),
    Error(String),
    /// The screen as it stands, to replay on a terminal of `size`, for a preview.
    Screen {
        size: WinSize,
        snapshot: Vec<u8>,
    },
    /// What a `Type` asked for was typed.
    Typed,
    /// The session's mark key, if it has one.
    MarkKey(Option<MarkKey>),
    // Added later, after those before them; any added later come after these.
    /// An `AttachAs` went ahead.
    Owned,
    /// An `AttachAs` was turned down, as another client attached since.
    Taken,
    /// Who watches, sent to an owner that attached with a role whenever it changes.
    Viewers(Viewers),
    /// The owner's size, which a viewer's screen keeps; sent before the snapshot and on
    /// every resize.
    SessionSize(WinSize),
    /// Whether this viewer may type.
    Control(bool),
    /// The owner stopped this viewer watching.
    Dismissed,
    /// The machine's name when the session started, which its shell keeps, then the one
    /// it has now if another.
    LocalNames(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: Option<SessionName>,
    pub host_pid: u32,
    pub shell_pid: u32,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub created_unix: u64,
    pub attached: bool,
    pub foreground: Option<String>,
}

impl SessionInfo {
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.to_string(),
            None => self.id.to_string(),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.foreground.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRecord {
    pub command: Option<String>,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitStatus {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl ClientMessage {
    pub fn hello() -> Self {
        Self::Hello {
            magic: MAGIC,
            version: PROTOCOL_VERSION,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_through_frames() {
        let messages = vec![
            ClientMessage::hello(),
            ClientMessage::Input(b"ls -la\r".to_vec()),
            ClientMessage::Resize(WinSize::cells(120, 40)),
            ClientMessage::Rename(Some("build".parse().unwrap())),
        ];
        let mut wire = Vec::new();
        for message in &messages {
            write_frame(&mut wire, message).unwrap();
        }
        let mut reader = wire.as_slice();
        for expected in &messages {
            let got: ClientMessage = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(&got, expected);
        }
        assert!(
            read_frame::<_, ClientMessage>(&mut reader)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_mark_key_query_and_answer_round_trip() {
        let key = MarkKey::random().unwrap();
        let mut wire = Vec::new();
        write_frame(&mut wire, &ClientMessage::QueryMarkKey).unwrap();
        write_frame(&mut wire, &HostMessage::MarkKey(Some(key.clone()))).unwrap();
        let mut reader = wire.as_slice();
        let query: ClientMessage = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(query, ClientMessage::QueryMarkKey);
        let answer: HostMessage = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(answer, HostMessage::MarkKey(Some(key)));
    }

    #[test]
    fn attaching_as_an_owner_leaves_older_messages_as_they_were() {
        // Older peers read these by their place in the enum, so new ones come last.
        assert_eq!(encode(&ClientMessage::QueryMarkKey).unwrap()[4], 11);
        assert_eq!(encode(&HostMessage::MarkKey(None)).unwrap()[4], 13);
        let owner = OwnerToken::random().unwrap();
        let attach = ClientMessage::AttachAs {
            owner,
            take: true,
            request: AttachRequest {
                size: WinSize::cells(80, 24),
                env: Vec::new(),
                replay_scrollback: true,
                role: Some(AttachRole::Owner),
            },
        };
        let wire = encode(&attach).unwrap();
        assert_eq!(wire[4], 12);
        // The request comes last, so fields it gains stay at the end.
        let token = &encode(&owner).unwrap()[4..];
        assert_eq!(&wire[5..5 + token.len()], token);
        assert_eq!(wire[5 + token.len()], 1, "take");
        assert_eq!(decode::<ClientMessage>(&wire[4..]).unwrap(), attach);
        for (answer, place) in [(HostMessage::Owned, 14), (HostMessage::Taken, 15)] {
            let wire = encode(&answer).unwrap();
            assert_eq!(wire[4], place);
            assert_eq!(decode::<HostMessage>(&wire[4..]).unwrap(), answer);
        }
    }

    #[test]
    fn viewer_messages_come_after_owner_tokens() {
        use crate::{ViewerId, Viewers};

        let client = [
            (ClientMessage::QueryViewers, 13),
            (ClientMessage::GrantControl(ViewerId(1)), 14),
            (ClientMessage::TakeControl, 15),
            (ClientMessage::DisconnectViewer(ViewerId(1)), 16),
            (ClientMessage::Reply(Vec::new()), 17),
        ];
        for (message, place) in client {
            assert_eq!(encode(&message).unwrap()[4], place, "{message:?}");
        }
        let host = [
            (HostMessage::Viewers(Viewers::default()), 16),
            (HostMessage::SessionSize(WinSize::cells(80, 24)), 17),
            (HostMessage::Control(true), 18),
            (HostMessage::Dismissed, 19),
        ];
        for (message, place) in host {
            assert_eq!(encode(&message).unwrap()[4], place, "{message:?}");
        }
    }

    #[test]
    fn local_names_come_after_viewers() {
        let query = ClientMessage::QueryLocalNames;
        assert_eq!(encode(&query).unwrap()[4], 18);
        let answer = HostMessage::LocalNames(vec!["cafe-12.example.net".into()]);
        assert_eq!(encode(&answer).unwrap()[4], 20);
        assert_eq!(decode_client(&encode(&query).unwrap()[4..]).unwrap(), query);
        let wire = encode(&answer).unwrap();
        assert_eq!(decode::<HostMessage>(&wire[4..]).unwrap(), answer);
    }

    #[test]
    fn hosts_from_before_local_names_cannot_read_the_question() {
        /// The messages as hosts before local names knew them, by their place.
        #[derive(Deserialize, Debug)]
        #[allow(dead_code)]
        enum Older {
            Hello {
                magic: [u8; 4],
                version: u16,
            },
            Attach(AttachRequest),
            Input(Vec<u8>),
            Resize(WinSize),
            Detach,
            Rename(Option<SessionName>),
            Kill,
            QueryInfo,
            QueryLastOutput,
            Peek,
            Type {
                group: Option<i32>,
                bytes: Vec<u8>,
            },
            QueryMarkKey,
            AttachAs {
                owner: OwnerToken,
                take: bool,
                request: AttachRequest,
            },
            QueryViewers,
            GrantControl(crate::ViewerId),
            TakeControl,
            DisconnectViewer(crate::ViewerId),
            Reply(Vec<u8>),
        }
        let wire = encode(&ClientMessage::QueryLocalNames).unwrap();
        assert!(decode::<Older>(&wire[4..]).is_err(), "so they hang up");
        let wire = encode(&ClientMessage::QueryMarkKey).unwrap();
        assert!(matches!(
            decode::<Older>(&wire[4..]),
            Ok(Older::QueryMarkKey)
        ));
    }

    #[test]
    fn winsize_is_clamped_to_sane_bounds() {
        let size = WinSize::cells(0, 9999).clamped();
        assert_eq!((size.cols, size.rows), (2, 500));
    }
}
