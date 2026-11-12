//! `peri proxy`: what a remote tab runs on the far side of ssh. It greets the app, starts
//! or finds the session the app asks for, then copies bytes between ssh and the session's
//! socket until either side ends.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use perilune_client::{
    ClientError, Connection, SpawnOptions, default_shell, host_binary, live_sessions,
    refreshable_env, spawn_host,
};
use perilune_config::Paths;
use perilune_proto::{
    ClientMessage, FrameError, MarkKey, PROTOCOL_VERSION, PROXY_EXIT_NO_OWNERS, PROXY_MAGIC,
    PROXY_VERSION, ProxyHello, ProxyReply, ProxyRequest, RemoteSpawn, SessionId, SessionName,
    Viewers, decode_client, read_frame, read_payload, write_frame,
};

/// Longest directory or command the app may ask a new session for.
const MAX_REQUEST_TEXT: usize = 4096;

pub fn run(paths: &Paths) -> Result<ExitCode> {
    // Straight to the descriptors: Rust's stdout holds lines back, and its stdin reads
    // ahead into bytes that belong to the session.
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    output.write_all(&PROXY_MAGIC)?;
    write_frame(&mut output, &hello(paths))?;
    let request: ProxyRequest =
        read_frame(&mut input)?.context("the app left before asking for a session")?;
    let (reply, found) = match answer(paths, request) {
        Ok(Some(found)) => {
            let (mark_key, local_names) = vouched(paths, found.id);
            let ready = ProxyReply::Ready {
                id: found.id,
                mark_key,
                local_names,
            };
            (ready, Some(found))
        }
        Ok(None) => (ProxyReply::NoSession, None),
        Err(err) => (ProxyReply::Error(format!("{err:#}")), None),
    };
    if let Err(err) = write_frame(&mut output, &reply) {
        if let Some(found) = found.filter(|found| found.started) {
            end_session(paths, found.id);
        }
        return Err(err.into());
    }
    match found {
        Some(found) => relay(input, output, found, paths),
        None => Ok(ExitCode::FAILURE),
    }
}

/// The session a request named or started, connected.
struct Found {
    id: SessionId,
    socket: UnixStream,
    /// Started for this request, so nobody else has seen it.
    started: bool,
}

/// The session's mark key, then the names its machine went by, asked on a connection of
/// their own, so a host older than either, which ends the connection on the question,
/// ends only that one.
fn vouched(paths: &Paths, id: SessionId) -> (Option<MarkKey>, Vec<String>) {
    let mut connection = match Connection::open(paths, id) {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("peri proxy: could not ask session {id} its mark key: {err}");
            return (None, Vec::new());
        }
    };
    let mark_key = match connection.mark_key() {
        Ok(key) => key,
        Err(err) => {
            // Its commands still run; none can be copied.
            eprintln!("peri proxy: no mark key from session {id}: {err}");
            return (None, Vec::new());
        }
    };
    let local_names = connection.local_names().unwrap_or_else(|err| {
        eprintln!("peri proxy: session {id} named no machine: {err}");
        Vec::new()
    });
    (mark_key, local_names)
}

/// How often, and how far apart, ending a session is tried before giving up: a host
/// busy enough to miss the three seconds a query waits must not keep a session nobody
/// saw running.
const END_TRIES: u32 = 4;
const END_BACKOFF: std::time::Duration = std::time::Duration::from_millis(500);

fn end_session(paths: &Paths, id: SessionId) {
    end_unless(paths, id, |connection| Ok(Some(connection)));
}

/// Ends session `id` through the connection `unused` hands back, asked on each try just
/// before, so a client that attaches between tries keeps the session. Only a host too
/// busy to answer in time is tried again; anything else would fail the same way.
fn end_unless(
    paths: &Paths,
    id: SessionId,
    unused: impl Fn(Connection) -> perilune_client::Result<Option<Connection>>,
) {
    for attempt in 1..=END_TRIES {
        let tried = Connection::open(paths, id)
            .and_then(&unused)
            .and_then(|connection| connection.map_or(Ok(()), Connection::kill));
        match tried {
            Ok(()) | Err(ClientError::NotRunning(_)) => return,
            Err(err) if timed_out(&err) && attempt < END_TRIES => {
                std::thread::sleep(END_BACKOFF * attempt);
            }
            Err(err) => {
                eprintln!("peri proxy: could not end session {id}: {err}");
                return;
            }
        }
    }
}

/// Whether a session is watched, as its host answered who watches: `None` from a host
/// older than viewers, which has none. Any other failure leaves it unknown, so the
/// session is left running.
fn watched(answer: perilune_client::Result<Viewers>) -> perilune_client::Result<Option<bool>> {
    match answer {
        Ok(viewers) => Ok(Some(viewers.count() > 0)),
        Err(ClientError::CannotWatch) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The host did not answer within the time a query waits.
fn timed_out(err: &ClientError) -> bool {
    let (ClientError::Io(err) | ClientError::Frame(FrameError::Io(err))) = err else {
        return false;
    };
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// A session the proxy started, which ends unless the app attaches it, whichever way the
/// link ends first.
struct Unseen {
    paths: Paths,
    id: SessionId,
    attached: AtomicBool,
    ended: AtomicBool,
}

impl Unseen {
    /// Ends the session unless this app attached it, or another client has since, to own
    /// it or to watch.
    fn end_unless_attached(&self) {
        if self.attached.load(Ordering::Acquire) || self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        end_unless(&self.paths, self.id, |mut connection| {
            if self.attached.load(Ordering::Acquire) || connection.info().attached {
                return Ok(None);
            }
            match watched(connection.viewers())? {
                Some(true) => Ok(None),
                Some(false) => Ok(Some(connection)),
                // A host older than viewers ends the connection on the question, so the
                // session is ended through another.
                None => Connection::open(&self.paths, self.id).map(Some),
            }
        });
    }
}

fn hello(paths: &Paths) -> ProxyHello {
    ProxyHello {
        peri_version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol: PROTOCOL_VERSION,
        proxy_version: PROXY_VERSION,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        hostname: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
        host_found: host_binary().is_some(),
        env: refreshable_env(),
        linger_warning: crate::linger::sessions_end_at_logout(paths),
    }
}

/// The session the request names, connected; `None` when it is not running.
fn answer(paths: &Paths, request: ProxyRequest) -> Result<Option<Found>> {
    match request {
        ProxyRequest::Attach { id, or_spawn } => match (connect(paths, id)?, or_spawn) {
            (Some(socket), _) => Ok(Some(Found {
                id,
                socket,
                started: false,
            })),
            (None, Some(spawn)) => start(paths, spawn),
            (None, None) => Ok(None),
        },
        ProxyRequest::Spawn(spawn) => start(paths, spawn),
        ProxyRequest::Open { name, spawn } => open(paths, name, spawn),
    }
}

/// The running session called `name`, or one started under it. Opens wait on each other
/// from looking the name up until its session runs, so two at once start one session. One
/// started is left running should the app go before attaching it, as another open may
/// have found it meanwhile, and the next open of the name attaches it.
fn open(paths: &Paths, name: SessionName, spawn: RemoteSpawn) -> Result<Option<Found>> {
    let lock =
        File::create(paths.private_run_dir()?.join("open.lock")).context("creating open.lock")?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)
        .context("locking open.lock")?;
    let found = match named(paths, &name)? {
        Some(id) => connect(paths, id)?.map(|socket| Found {
            id,
            socket,
            started: false,
        }),
        None => None,
    };
    match found {
        Some(found) => Ok(Some(found)),
        None => {
            let named = RemoteSpawn {
                name: Some(name),
                ..spawn
            };
            let started = start(paths, named)?;
            Ok(started.map(|found| Found {
                started: false,
                ..found
            }))
        }
    }
}

/// The running session called `name`, if there is one and only one.
fn named(paths: &Paths, name: &SessionName) -> Result<Option<SessionId>> {
    let named: Vec<SessionId> = live_sessions(paths)?
        .into_iter()
        .filter(|info| info.name.as_ref() == Some(name))
        .map(|info| info.id)
        .collect();
    match named.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(*only)),
        _ => anyhow::bail!(
            "{} sessions are named {:?}; rename or end all but one first",
            named.len(),
            name.as_str()
        ),
    }
}

fn start(paths: &Paths, spawn: RemoteSpawn) -> Result<Option<Found>> {
    let id = spawn_host(paths, &spawn_options(spawn)?)?;
    let socket = connect(paths, id).inspect_err(|_| end_session(paths, id))?;
    let Some(socket) = socket else {
        end_session(paths, id);
        return Ok(None);
    };
    Ok(Some(Found {
        id,
        socket,
        started: true,
    }))
}

/// Connects only within the private sessions directory, which must be the user's own.
fn connect(paths: &Paths, id: SessionId) -> Result<Option<UnixStream>> {
    let socket = paths.private_run_dir()?.join(format!("{id}.sock"));
    match UnixStream::connect(socket) {
        Ok(socket) => Ok(Some(socket)),
        Err(err) if is_gone(&err) => Ok(None),
        Err(err) => Err(err).with_context(|| format!("could not reach session {id}")),
    }
}

fn spawn_options(spawn: RemoteSpawn) -> Result<SpawnOptions> {
    let too_long = |text: &Option<String>| {
        text.as_ref()
            .is_some_and(|text| text.len() > MAX_REQUEST_TEXT)
    };
    anyhow::ensure!(
        !too_long(&spawn.cwd) && !too_long(&spawn.typed_command),
        "the directory or command asked for is too long"
    );
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let cwd = spawn.cwd.map(|cwd| from_home(&cwd, home.as_deref()));
    anyhow::ensure!(
        cwd.as_ref().is_none_or(|cwd| cwd.is_absolute()),
        "a session's directory must be an absolute path"
    );
    let mut options = SpawnOptions::new(spawn.size.clamped());
    options.command = vec![default_shell().into_os_string()];
    options.cwd = cwd.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    options.name = spawn.name;
    options.typed_command = spawn.typed_command;
    options.scrollback = usize::try_from(spawn.scrollback).unwrap_or(usize::MAX);
    if let Some(colors) = spawn.colors {
        options.foreground = Some(hex(colors.foreground));
        options.background = Some(hex(colors.background));
    }
    Ok(options)
}

/// `cwd` with a leading ~ standing for `home`, as a layout's folders on a host may.
fn from_home(cwd: &str, home: Option<&std::path::Path>) -> PathBuf {
    match (cwd, home) {
        ("~", Some(home)) => home.to_path_buf(),
        (cwd, Some(home)) if cwd.starts_with("~/") => home.join(&cwd[2..]),
        (cwd, _) => PathBuf::from(cwd),
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Copies both ways until either side ends. A session started for the app is ended if the
/// app goes before attaching it, as then nobody has seen it.
fn relay(mut input: File, mut output: File, found: Found, paths: &Paths) -> Result<ExitCode> {
    let mut upstream = found.socket.try_clone()?;
    let unseen = found.started.then(|| {
        Arc::new(Unseen {
            paths: paths.clone(),
            id: found.id,
            attached: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        })
    });
    let theirs = unseen.clone();
    let as_owner = Arc::new(AtomicBool::new(false));
    let owner = Arc::clone(&as_owner);
    std::thread::spawn(move || {
        let attached = theirs.as_ref().map(|unseen| &unseen.attached);
        match forward_until_attach(&mut input, &mut upstream, attached, &owner) {
            Ok(true) => {
                if let Err(err) = io::copy(&mut input, &mut upstream) {
                    eprintln!("peri proxy: reading from ssh failed: {err}");
                }
            }
            Ok(false) => {}
            Err(err) => eprintln!("peri proxy: reading from ssh failed: {err}"),
        }
        if let Some(unseen) = &theirs {
            unseen.end_unless_attached();
        }
        // The app is gone; ending the socket ends the copy below, then the proxy.
        if let Err(err) = upstream.shutdown(std::net::Shutdown::Both) {
            eprintln!("peri proxy: {err}");
        }
    });
    let mut downstream = Answers {
        socket: found.socket,
        asked: &as_owner,
        answered: false,
    };
    let copied = io::copy(&mut downstream, &mut output);
    // The proxy may end here, before the thread above, so this side ends it too.
    if let Some(unseen) = &unseen {
        unseen.end_unless_attached();
    }
    match copied {
        // A host from before owners hangs up on an owner's attach, which the app hears
        // this way rather than as the link failing.
        Ok(_) if downstream.unanswered() => Ok(ExitCode::from(PROXY_EXIT_NO_OWNERS)),
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
        Err(err) => Err(err).context("writing to ssh failed"),
    }
}

/// Passes the app's frames on unchanged until one attaches; false when the link ends
/// first. `attached` is set before the attaching frame goes, so a session is never ended
/// once its app may have attached it, and `as_owner` when it attaches as an owner.
fn forward_until_attach(
    input: &mut impl Read,
    upstream: &mut impl Write,
    attached: Option<&AtomicBool>,
    as_owner: &AtomicBool,
) -> Result<bool> {
    loop {
        let Some(payload) = read_payload(input)? else {
            return Ok(false);
        };
        // Read as the host reads it, so an attach from an app before roles still counts.
        let message = decode_client(&payload);
        let owner = matches!(message, Ok(ClientMessage::AttachAs { .. }));
        let attaching = owner || matches!(message, Ok(ClientMessage::Attach(_)));
        if attaching && let Some(attached) = attached {
            attached.store(true, Ordering::Release);
        }
        if owner {
            as_owner.store(true, Ordering::Release);
        }
        let len = u32::try_from(payload.len()).context("a frame too long to pass on")?;
        upstream.write_all(&len.to_be_bytes())?;
        upstream.write_all(&payload)?;
        if attaching {
            return Ok(true);
        }
    }
}

/// The session's side of the link, noting whether the host sent anything once an owner's
/// attach went to it.
struct Answers<'a> {
    socket: UnixStream,
    asked: &'a AtomicBool,
    answered: bool,
}

impl Answers<'_> {
    fn unanswered(&self) -> bool {
        self.asked.load(Ordering::Acquire) && !self.answered
    }
}

impl Read for Answers<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.socket.read(buf)?;
        if read > 0 && self.asked.load(Ordering::Acquire) {
            self.answered = true;
        }
        Ok(read)
    }
}

fn is_gone(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_host_older_than_viewers_is_taken_as_unwatched() {
        let none = perilune_proto::Viewers {
            list: Vec::new(),
            control: None,
        };
        assert!(matches!(super::watched(Ok(none)), Ok(Some(false))));
        assert!(matches!(
            super::watched(Err(ClientError::CannotWatch)),
            Ok(None)
        ));
        assert!(super::watched(Err(ClientError::Closed)).is_err());
        assert!(super::watched(Err(ClientError::UnexpectedReply)).is_err());
    }

    #[test]
    fn only_a_host_too_busy_to_answer_is_tried_again() {
        let io = |kind| io::Error::from(kind);
        assert!(super::timed_out(&ClientError::Io(io(
            io::ErrorKind::WouldBlock
        ))));
        assert!(super::timed_out(&ClientError::Frame(
            perilune_proto::FrameError::Io(io(io::ErrorKind::TimedOut))
        )));
        let id: SessionId = "abcdefgh".parse().expect("a session id");
        for err in [
            ClientError::NotRunning(id),
            ClientError::Closed,
            ClientError::Io(io(io::ErrorKind::PermissionDenied)),
        ] {
            assert!(!super::timed_out(&err), "{err}");
        }
    }

    use super::*;
    use perilune_proto::{AttachRequest, SpawnColors, WinSize, encode};

    #[test]
    fn frames_pass_on_unchanged_until_one_attaches() {
        let attach = ClientMessage::Attach(AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        });
        let mut wire = Vec::new();
        for message in [ClientMessage::hello(), ClientMessage::QueryInfo, attach] {
            wire.extend(encode(&message).unwrap());
        }
        wire.extend(b"raw bytes after attaching");
        let mut input = wire.as_slice();
        let mut passed = Vec::new();
        let attached = AtomicBool::new(false);
        let owner = AtomicBool::new(false);
        assert!(forward_until_attach(&mut input, &mut passed, Some(&attached), &owner).unwrap());
        assert!(!owner.load(Ordering::Acquire), "a plain attach");
        assert!(attached.load(Ordering::Acquire));
        assert_eq!(passed, wire[..wire.len() - 25]);
        assert_eq!(input, b"raw bytes after attaching");

        let hello = encode(&ClientMessage::hello()).unwrap();
        let mut passed = Vec::new();
        let attached = AtomicBool::new(false);
        let mut input = hello.as_slice();
        let owner = AtomicBool::new(false);
        assert!(!forward_until_attach(&mut input, &mut passed, Some(&attached), &owner).unwrap());
        assert!(!attached.load(Ordering::Acquire));
        assert_eq!(passed, hello);
    }

    #[test]
    fn an_attach_from_an_app_before_roles_still_counts() {
        // The attach as apps from before roles wrote it, after its tag: its size,
        // environment and scrollback flag, and no role.
        let old = (
            WinSize::cells(80, 24),
            Vec::<(String, String)>::new(),
            false,
        );
        let mut payload = vec![1u8];
        payload.extend(&encode(&old).unwrap()[4..]);
        let mut wire = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        wire.extend(&payload);
        let (attached, owner) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut passed = Vec::new();
        let mut input = wire.as_slice();
        assert!(forward_until_attach(&mut input, &mut passed, Some(&attached), &owner).unwrap());
        assert!(attached.load(Ordering::Acquire));
        assert_eq!(passed, wire);

        // And an owner's, as apps from before roles but after owner tokens send it.
        let token = perilune_proto::OwnerToken::random().unwrap();
        let mut payload = vec![12u8];
        payload.extend(&encode(&(token, false, old)).unwrap()[4..]);
        let mut wire = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        wire.extend(&payload);
        let (attached, owner) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut passed = Vec::new();
        let mut input = wire.as_slice();
        assert!(forward_until_attach(&mut input, &mut passed, Some(&attached), &owner).unwrap());
        assert!(attached.load(Ordering::Acquire) && owner.load(Ordering::Acquire));
        assert_eq!(passed, wire);
    }

    #[test]
    fn an_owner_s_attach_is_passed_on_and_a_host_that_hangs_up_on_it_is_told() {
        let attach = ClientMessage::AttachAs {
            request: AttachRequest {
                size: WinSize::cells(80, 24),
                env: Vec::new(),
                replay_scrollback: false,
                role: Some(perilune_proto::AttachRole::Owner),
            },
            owner: perilune_proto::OwnerToken::random().unwrap(),
            take: false,
        };
        let wire = encode(&attach).unwrap();
        let (mut passed, owner) = (Vec::new(), AtomicBool::new(false));
        assert!(forward_until_attach(&mut wire.as_slice(), &mut passed, None, &owner).unwrap());
        assert!(owner.load(Ordering::Acquire));
        assert_eq!(passed, wire);

        let (host, socket) = UnixStream::pair().unwrap();
        drop(host);
        let mut hung_up = Answers {
            socket,
            asked: &owner,
            answered: false,
        };
        io::copy(&mut hung_up, &mut io::sink()).unwrap();
        assert!(hung_up.unanswered());

        let (mut host, socket) = UnixStream::pair().unwrap();
        host.write_all(b"owned").unwrap();
        drop(host);
        let mut answered = Answers {
            socket,
            asked: &owner,
            answered: false,
        };
        io::copy(&mut answered, &mut io::sink()).unwrap();
        assert!(!answered.unanswered());
    }

    fn spawn() -> RemoteSpawn {
        RemoteSpawn {
            cwd: Some("/srv/app".into()),
            name: Some("build".parse().unwrap()),
            typed_command: Some("make".into()),
            size: WinSize::cells(0, 9000),
            scrollback: 500,
            colors: Some(SpawnColors {
                foreground: [0xd8, 0xd8, 0xd8],
                background: [0x14, 0x15, 0x1f],
            }),
        }
    }

    #[test]
    fn a_spawn_request_becomes_options_for_the_remote_s_own_shell() {
        let options = spawn_options(spawn()).unwrap();
        assert_eq!(options.cwd, Some(PathBuf::from("/srv/app")));
        assert_eq!(
            options.name.map(|name| name.to_string()),
            Some("build".into())
        );
        assert_eq!(options.typed_command.as_deref(), Some("make"));
        assert_eq!((options.size.cols, options.size.rows), (2, 500));
        assert_eq!(options.scrollback, 500);
        assert_eq!(options.foreground.as_deref(), Some("#d8d8d8"));
        assert_eq!(options.background.as_deref(), Some("#14151f"));
        assert_eq!(options.command, vec![default_shell().into_os_string()]);
        assert!(options.login);
    }

    #[test]
    fn a_spawn_request_needs_an_absolute_directory_and_sane_lengths() {
        let relative = RemoteSpawn {
            cwd: Some("../etc".into()),
            ..spawn()
        };
        assert!(spawn_options(relative).is_err());
        let long = RemoteSpawn {
            typed_command: Some("x".repeat(MAX_REQUEST_TEXT + 1)),
            ..spawn()
        };
        assert!(spawn_options(long).is_err());
    }

    #[test]
    fn a_folder_from_home_is_found_in_the_home_here() {
        let home = std::path::Path::new("/home/me");
        assert_eq!(from_home("~", Some(home)), home);
        assert_eq!(from_home("~/srv/api", Some(home)), home.join("srv/api"));
        assert_eq!(from_home("/srv", Some(home)), PathBuf::from("/srv"));
        assert_eq!(from_home("~other", Some(home)), PathBuf::from("~other"));
        assert_eq!(
            from_home("~/x", None),
            PathBuf::from("~/x"),
            "refused as relative"
        );
    }
}
