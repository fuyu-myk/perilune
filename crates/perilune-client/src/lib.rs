//! Blocking session client used by the Perilune app and `peri`.

mod agents;
pub mod chat;
pub mod claude;
pub mod codex;
mod discovery;
pub mod gemini;
mod harness;
pub mod layout;
mod local_names;
mod remote;
mod spawn;
pub mod wake;

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use perilune_config::{PathError, Paths};
use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, FrameError, HostMessage, MarkKey, OwnerToken,
    PROTOCOL_VERSION, REFRESHABLE_ENV, SessionId, SessionInfo, SessionName, Viewers, WinSize,
    encode, read_frame, write_frame,
};

pub use agents::{
    Board, ExternalAgent, SessionAgent, ago, elsewhere, folder_name, history, in_sessions,
    status_of, still_running,
};
pub use discovery::{SessionEntry, list_sessions, live_sessions, prune_stale};
pub use harness::{Harness, Homes, ResumeCommand};
pub use remote::{RemoteError, SshSettings, Timings, ssh_hosts};
pub use spawn::{SpawnOptions, default_shell, host_binary, sibling_binary, spawn_host};

const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Paths(#[from] PathError),
    #[error("session {0} is not running")]
    NotRunning(SessionId),
    #[error(
        "session host speaks protocol {host}, this client speaks {PROTOCOL_VERSION}; restart the session or update Perilune"
    )]
    Incompatible { host: u16 },
    #[error("the session host sent an unexpected reply")]
    UnexpectedReply,
    #[error("the session host closed the connection")]
    Closed,
    #[error("another window or terminal took up the session since")]
    Taken,
    #[error("the session host predates attaching as an owner")]
    PredatesOwners,
    #[error("could not start a session: {0}")]
    Spawn(String),
    #[error("the session host declined: {0}")]
    Refused(String),
    #[error("this session's host is older than watching; restart the session to watch it")]
    CannotWatch,
    #[error(transparent)]
    Remote(#[from] RemoteError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, ClientError>;

/// A handshaken connection to one session host that is not yet attached.
pub struct Connection {
    link: Link,
    info: SessionInfo,
}

/// How a connection reaches its host: its socket on this machine, or ssh to another.
enum Link {
    Unix(UnixStream),
    Ssh(Box<remote::SshLink>),
}

impl Link {
    /// Says why a remote link ended, as only ssh can tell.
    fn explain(&self, err: ClientError) -> ClientError {
        match self {
            Link::Unix(_) => err,
            Link::Ssh(ssh) => ssh.explain(err),
        }
    }

    /// Whether the connection ended as a host from before owners ends it on an owner's
    /// attach: a socket here only the host closes, and the proxy says so over ssh.
    fn host_predates_owners(&self) -> bool {
        match self {
            Link::Unix(_) => true,
            Link::Ssh(ssh) => ssh.host_predates_owners(),
        }
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Link::Unix(stream) => stream.read(buf),
            Link::Ssh(ssh) => ssh.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Link::Unix(stream) => stream.write(buf),
            Link::Ssh(ssh) => ssh.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Link::Unix(stream) => stream.flush(),
            Link::Ssh(ssh) => ssh.flush(),
        }
    }
}

/// Says hello to the host at the other end of `link` and returns what it says it runs.
fn welcome(link: &mut Link) -> Result<SessionInfo> {
    write_frame(link, &ClientMessage::hello())?;
    match read_frame(link)? {
        Some(HostMessage::Welcome { info, .. }) => Ok(info),
        Some(HostMessage::Incompatible { version }) => {
            Err(ClientError::Incompatible { host: version })
        }
        Some(_) => Err(ClientError::UnexpectedReply),
        None => Err(ClientError::Closed),
    }
}

impl Connection {
    pub fn open(paths: &Paths, id: SessionId) -> Result<Self> {
        let socket = paths.private_run_dir()?.join(format!("{id}.sock"));
        let stream = match UnixStream::connect(&socket) {
            Ok(stream) => stream,
            Err(err) if is_gone(&err) => return Err(ClientError::NotRunning(id)),
            Err(err) => return Err(err.into()),
        };
        stream.set_read_timeout(Some(QUERY_TIMEOUT))?;
        let mut link = Link::Unix(stream);
        let info = welcome(&mut link)?;
        Ok(Self { link, info })
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    pub fn query_info(&mut self) -> Result<SessionInfo> {
        match self.request(&ClientMessage::QueryInfo)? {
            HostMessage::Info(info) => Ok(info),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    pub fn rename(&mut self, name: Option<SessionName>) -> Result<SessionInfo> {
        match self.request(&ClientMessage::Rename(name))? {
            HostMessage::Info(info) => Ok(info),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    /// The screen as it stands, without attaching: its size and a snapshot to replay.
    pub fn peek(&mut self) -> Result<(WinSize, Vec<u8>)> {
        match self.request(&ClientMessage::Peek)? {
            HostMessage::Screen { size, snapshot } => Ok((size, snapshot)),
            HostMessage::Error(reason) => Err(ClientError::Refused(reason)),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    pub fn last_output(&mut self) -> Result<Option<String>> {
        match self.request(&ClientMessage::QueryLastOutput)? {
            HostMessage::LastOutput(text) => Ok(text),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    /// The key the session's shell plugin marks its commands with. Hosts older than this
    /// end the connection, so this goes on a connection of its own.
    pub fn mark_key(&mut self) -> Result<Option<MarkKey>> {
        // A remote session's proxy asked for it on a connection of its own, so a host that
        // ends the connection on the question cannot end the link.
        if let Link::Ssh(ssh) = &self.link {
            return Ok(ssh.mark_key().cloned());
        }
        match self.request(&ClientMessage::QueryMarkKey)? {
            HostMessage::MarkKey(key) => Ok(key),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    /// The names the session's machine went by, which its shell may still report it by,
    /// tidied to compare with. Hosts older than this end the connection on the question,
    /// which reads as none, so ask it last on a connection of its own.
    pub fn local_names(&mut self) -> Result<Vec<String>> {
        // A remote session's proxy asked with the mark key, so the link never does.
        if let Link::Ssh(ssh) = &self.link {
            return Ok(ssh.local_names().to_vec());
        }
        match self.request(&ClientMessage::QueryLocalNames) {
            Ok(HostMessage::LocalNames(names)) => Ok(local_names::tidy(&names)),
            Ok(_) => Err(ClientError::UnexpectedReply),
            Err(ClientError::Closed) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    /// Types `bytes` into the session without attaching to it; with `group`, only while
    /// that process group holds its terminal.
    pub fn type_bytes(&mut self, group: Option<i32>, bytes: &[u8]) -> Result<()> {
        let message = ClientMessage::Type {
            group,
            bytes: bytes.to_vec(),
        };
        match self.request(&message)? {
            HostMessage::Typed => Ok(()),
            HostMessage::Error(reason) => Err(ClientError::Refused(reason)),
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    pub fn kill(mut self) -> Result<()> {
        write_frame(&mut self.link, &ClientMessage::Kill)?;
        if let Link::Ssh(ssh) = &mut self.link {
            ssh.close();
        }
        Ok(())
    }

    /// Who watches the session. Hosts older than viewers end the connection on the
    /// question, which reads as `CannotWatch`.
    pub fn viewers(&mut self) -> Result<Viewers> {
        match self.request(&ClientMessage::QueryViewers) {
            Ok(HostMessage::Viewers(viewers)) => Ok(viewers),
            Ok(_) => Err(ClientError::UnexpectedReply),
            Err(ClientError::Closed) => Err(ClientError::CannotWatch),
            Err(err) => Err(err),
        }
    }

    /// Watches the session at its owner's size without taking it over. `label` is how the
    /// owner sees this viewer, and `token` tells the owner it is the same viewer when it
    /// reconnects.
    pub fn view(
        mut self,
        label: &str,
        token: u64,
        replay_scrollback: bool,
    ) -> Result<(SessionSender, SessionReceiver)> {
        // Hosts older than viewers would read the attach as an owner's, so ask first.
        self.viewers()?;
        self.attach(AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback,
            role: Some(AttachRole::Viewer {
                label: label.to_owned(),
                token,
            }),
        })
    }

    /// Takes over the session, returning the halves used to drive it, or watches it when
    /// `request` says so.
    pub fn attach(mut self, request: AttachRequest) -> Result<(SessionSender, SessionReceiver)> {
        write_frame(&mut self.link, &ClientMessage::Attach(request))?;
        self.split()
    }

    /// Attaches as `owner`; unless `take`, only while no other client attached the session
    /// since `owner` last did, which is `Taken` otherwise. A host from before owners ends
    /// the connection rather than answer, which is `PredatesOwners`.
    pub fn attach_as(
        mut self,
        request: AttachRequest,
        owner: OwnerToken,
        take: bool,
    ) -> Result<(SessionSender, SessionReceiver)> {
        let asked = ClientMessage::AttachAs {
            owner,
            take,
            request,
        };
        match self.request(&asked) {
            Ok(HostMessage::Owned) => self.split(),
            Ok(HostMessage::Taken) => Err(ClientError::Taken),
            // The session ended just now; trying again finds it gone.
            Ok(HostMessage::Exited(_)) => Err(ClientError::Closed),
            Ok(_) => Err(ClientError::UnexpectedReply),
            Err(ClientError::Closed) if self.link.host_predates_owners() => {
                Err(ClientError::PredatesOwners)
            }
            Err(err) => Err(self.link.explain(err)),
        }
    }

    fn split(self) -> Result<(SessionSender, SessionReceiver)> {
        let (sink, source) = match self.link {
            Link::Unix(stream) => {
                // macOS refuses socket options once the host has hung up, though what it
                // sent first, such as why it refused, is still there to read.
                match stream.set_read_timeout(None) {
                    Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
                    other => other?,
                }
                let writer = stream.try_clone()?;
                (
                    Sink::Unix(Arc::new(Mutex::new(writer))),
                    Source::Unix(stream),
                )
            }
            Link::Ssh(ssh) => {
                let (outbox, reader) = ssh.split()?;
                (Sink::Ssh(Arc::new(outbox)), Source::Ssh(reader))
            }
        };
        Ok((
            SessionSender(sink),
            SessionReceiver {
                source,
                info: self.info,
            },
        ))
    }

    fn request(&mut self, message: &ClientMessage) -> Result<HostMessage> {
        write_frame(&mut self.link, message)?;
        read_frame(&mut self.link)?.ok_or(ClientError::Closed)
    }
}

/// Cloneable sending half of an attached session.
#[derive(Clone)]
pub struct SessionSender(Sink);

#[derive(Clone)]
enum Sink {
    Unix(Arc<Mutex<UnixStream>>),
    /// Queued, so a slow link never blocks the caller.
    Ssh(Arc<remote::Outbox>),
}

impl SessionSender {
    pub fn send(&self, message: &ClientMessage) -> Result<()> {
        match &self.0 {
            Sink::Unix(stream) => {
                let mut stream = stream.lock().map_err(|_| ClientError::Closed)?;
                write_frame(&mut *stream, message)?;
            }
            // What the host answers with `Info` is counted, so its answers tell how far it
            // has read.
            Sink::Ssh(outbox)
                if matches!(message, ClientMessage::QueryInfo | ClientMessage::Rename(_)) =>
            {
                outbox.ask(encode(message)?)?;
            }
            Sink::Ssh(outbox) => outbox.send(encode(message)?)?,
        }
        Ok(())
    }

    pub fn input(&self, bytes: &[u8]) -> Result<()> {
        let message = ClientMessage::Input(bytes.to_vec());
        match &self.0 {
            Sink::Ssh(outbox) => outbox.send_typing(encode(&message)?),
            Sink::Unix(_) => self.send(&message),
        }
    }

    /// Whether something was typed into a remote session that its host has not been
    /// heard to have, so it may be lost should the link have gone. Never so for a session
    /// here.
    pub fn typed_unheard(&self) -> bool {
        matches!(&self.0, Sink::Ssh(outbox) if outbox.typed_unheard())
    }

    pub fn resize(&self, size: WinSize) -> Result<()> {
        self.send(&ClientMessage::Resize(size))
    }

    /// Whether the session is on another machine, reached over ssh. Its link ends soon
    /// after the last sender is dropped.
    pub fn is_remote(&self) -> bool {
        matches!(self.0, Sink::Ssh(_))
    }

    /// Asks a remote host something after a quiet spell, and ends the link when it stays
    /// silent, so the receiving half says the host stopped answering. Nothing for a session
    /// on this machine, whose socket says at once when its host goes.
    pub fn watch(&self, timings: Timings, wakes: Arc<wake::Wakes>) {
        if let Sink::Ssh(outbox) = &self.0 {
            remote::watch(
                Arc::downgrade(outbox),
                Arc::downgrade(outbox.link()),
                timings,
                wakes,
            );
        }
    }

    /// Detaches and closes the connection; the session keeps running.
    pub fn detach(&self) -> Result<()> {
        let sent = self.send(&ClientMessage::Detach);
        match &self.0 {
            Sink::Unix(stream) => {
                sent?;
                let stream = stream.lock().map_err(|_| ClientError::Closed)?;
                stream
                    .shutdown(std::net::Shutdown::Both)
                    .or_else(ignore_not_connected)?;
            }
            Sink::Ssh(outbox) => {
                outbox.finish();
                sent?;
            }
        }
        Ok(())
    }
}

pub struct SessionReceiver {
    source: Source,
    info: SessionInfo,
}

enum Source {
    Unix(UnixStream),
    Ssh(remote::SshReader),
}

impl SessionReceiver {
    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    /// Blocks for the next message; `None` once the host closes the connection.
    /// A remote link that ends is an error instead, saying why it ended.
    pub fn recv(&mut self) -> Result<Option<HostMessage>> {
        match &mut self.source {
            Source::Unix(stream) => Ok(read_frame(stream)?),
            Source::Ssh(reader) => reader.recv(),
        }
    }
}

/// The refreshable variables of this process, sent on attach so the session sees fresh values.
pub fn refreshable_env() -> Vec<(String, String)> {
    REFRESHABLE_ENV
        .iter()
        .filter_map(|key| {
            std::env::var(key)
                .ok()
                .map(|value| ((*key).to_owned(), value))
        })
        .collect()
}

fn is_gone(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

fn ignore_not_connected(err: io::Error) -> io::Result<()> {
    if err.kind() == io::ErrorKind::NotConnected {
        Ok(())
    } else {
        Err(err)
    }
}

#[cfg(test)]
mod tests {
    use perilune_proto::ExitStatus;

    use super::*;

    fn some_info() -> SessionInfo {
        SessionInfo {
            id: SessionId::random(),
            name: None,
            host_pid: 1,
            shell_pid: 2,
            cwd: None,
            title: None,
            created_unix: 0,
            attached: false,
            foreground: None,
        }
    }

    /// A connection to a host that answers an attach as `answer` does, keeping its end
    /// open until the attach is done unless `answer` hangs up.
    fn attach_against(
        answer: impl FnOnce(UnixStream) -> Option<UnixStream> + Send + 'static,
    ) -> Result<(SessionSender, SessionReceiver)> {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let host = std::thread::spawn(move || {
            let asked: Option<ClientMessage> = read_frame(&mut theirs).unwrap();
            assert!(matches!(
                asked,
                Some(ClientMessage::AttachAs { take: false, .. })
            ));
            answer(theirs)
        });
        let connection = Connection {
            link: Link::Unix(ours),
            info: some_info(),
        };
        let request = AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let attached = connection.attach_as(request, OwnerToken::random().unwrap(), false);
        drop(host.join().unwrap());
        attached
    }

    fn answering(message: HostMessage) -> impl FnOnce(UnixStream) -> Option<UnixStream> {
        move |mut host| {
            write_frame(&mut host, &message).unwrap();
            Some(host)
        }
    }

    #[test]
    fn an_owner_hears_whether_it_may_come_back() {
        assert!(attach_against(answering(HostMessage::Owned)).is_ok());
        let taken = attach_against(answering(HostMessage::Taken));
        assert!(matches!(taken, Err(ClientError::Taken)));
        let ended = attach_against(answering(HostMessage::Exited(ExitStatus {
            code: Some(0),
            signal: None,
        })));
        assert!(
            matches!(ended, Err(ClientError::Closed)),
            "found gone on the next try"
        );
    }

    #[test]
    fn a_refusal_sent_before_the_host_hangs_up_is_still_read() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(QUERY_TIMEOUT)).unwrap();
        write_frame(&mut theirs, &HostMessage::Error("dismissed".into())).unwrap();
        drop(theirs);
        let connection = Connection {
            link: Link::Unix(ours),
            info: some_info(),
        };
        let (_, mut receiver) = connection.split().unwrap();
        assert!(
            matches!(receiver.recv().unwrap(), Some(HostMessage::Error(why)) if why == "dismissed")
        );
        assert!(receiver.recv().unwrap().is_none());
    }

    #[test]
    fn a_host_from_before_owners_is_told_by_how_it_hangs_up() {
        let old = attach_against(|_| None);
        assert!(matches!(old, Err(ClientError::PredatesOwners)));
    }

    /// A connection to a host that answers each question with the next of `answers`,
    /// then hangs up on the one after, as a host does on a question it cannot read.
    fn asking(answers: Vec<HostMessage>) -> (Connection, std::thread::JoinHandle<()>) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let host = std::thread::spawn(move || {
            for answer in answers {
                let _: ClientMessage = read_frame(&mut theirs).unwrap().unwrap();
                write_frame(&mut theirs, &answer).unwrap();
            }
            let _: Option<ClientMessage> = read_frame(&mut theirs).unwrap();
        });
        let connection = Connection {
            link: Link::Unix(ours),
            info: some_info(),
        };
        (connection, host)
    }

    #[test]
    fn a_host_from_before_local_names_hangs_up_and_names_none() {
        let (mut connection, host) = asking(vec![HostMessage::MarkKey(None)]);
        assert_eq!(connection.mark_key().unwrap(), None);
        assert_eq!(connection.local_names().unwrap(), Vec::<String>::new());
        host.join().unwrap();
    }

    #[test]
    fn a_host_s_local_names_are_tidied() {
        let names = vec!["cafe-12.example.net".into(), "evil\x1b[2Jbox".into()];
        let (mut connection, host) = asking(vec![HostMessage::LocalNames(names)]);
        assert_eq!(
            connection.local_names().unwrap(),
            ["cafe-12.example.net", "evilbox"]
        );
        drop(connection);
        host.join().unwrap();
    }

    #[test]
    fn another_answer_to_local_names_is_unexpected() {
        let (mut connection, host) = asking(vec![HostMessage::Typed]);
        assert!(matches!(
            connection.local_names(),
            Err(ClientError::UnexpectedReply)
        ));
        drop(connection);
        host.join().unwrap();
    }
}
