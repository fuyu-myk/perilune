//! One ssh process carrying one session: its pipes, what it said on stderr, and why it
//! ended.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use perilune_proto::{
    FrameError, HostAlias, HostMessage, MarkKey, PROXY_EXIT_NO_OWNERS, PROXY_MAGIC, read_frame,
};

use super::outbox::Outbox;
use super::process::Process;
use super::{RemoteError, SshSettings};
use crate::{ClientError, Result};

/// ssh is stopped if the proxy has not answered and the session been attached by then.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(20);
/// Text a remote's startup files print before the proxy's greeting, at most.
const MAX_SKIPPED: usize = 64 * 1024;
const STDERR_KEPT: usize = 8 * 1024;
/// How long ssh has to leave on its own once its input is closed.
const GRACE: Duration = Duration::from_secs(2);
/// How long ssh has once a link goes before its session is attached: as long as the proxy
/// may spend ending the session nobody saw, which it tries again while the host is too
/// busy to answer. Stopping ssh can stop the proxy with it.
const UNSEEN_GRACE: Duration = Duration::from_secs(20);

/// The last of what ssh wrote to stderr, where it explains failures.
#[derive(Clone, Default)]
struct StderrTail(Arc<Mutex<Tail>>);

#[derive(Default)]
struct Tail {
    kept: VecDeque<u8>,
    /// Every byte ever written, of which `kept` holds the last.
    total: usize,
    /// How much had been written when the proxy greeted; what came before, such as a
    /// profile's complaints, says nothing about why the link later ended.
    greeted: Option<usize>,
}

impl StderrTail {
    fn keep(stderr: ChildStderr) -> (Self, mpsc::Receiver<()>) {
        let tail = Self::default();
        let (done, finished) = mpsc::channel();
        let kept = tail.clone();
        std::thread::spawn(move || {
            kept.drain(stderr);
            done.send(()).ok();
        });
        (tail, finished)
    }

    /// Reads until ssh closes stderr; a full pipe would otherwise stall ssh.
    fn drain(&self, mut stderr: ChildStderr) {
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => self.push(&chunk[..read]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }

    fn tail(&self) -> MutexGuard<'_, Tail> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, bytes: &[u8]) {
        let mut tail = self.tail();
        tail.kept.extend(bytes);
        tail.total += bytes.len();
        let excess = tail.kept.len().saturating_sub(STDERR_KEPT);
        tail.kept.drain(..excess);
    }

    fn greeted(&self) {
        let mut tail = self.tail();
        tail.greeted = Some(tail.total);
    }

    /// What is kept, from the greeting on once there was one.
    fn text(&self) -> String {
        let tail = self.tail();
        let first_kept = tail.total - tail.kept.len();
        let skip = tail
            .greeted
            .map_or(0, |greeted| greeted.saturating_sub(first_kept));
        let bytes: Vec<u8> = tail.kept.iter().skip(skip).copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// What a link's halves share: the ssh process, and what tells why the link ended, both
/// before the session is attached and after.
pub(crate) struct LinkState {
    host: HostAlias,
    process: Arc<Process>,
    stderr: StderrTail,
    stderr_closed: Mutex<mpsc::Receiver<()>>,
    timed_out: AtomicBool,
    backlogged: AtomicBool,
    /// When the host last sent anything.
    heard: Mutex<Instant>,
    /// The host stopped answering, so the link was ended.
    silent: AtomicBool,
    /// How many `Info` answers have arrived.
    answers: AtomicU64,
}

impl LinkState {
    pub(crate) fn last_heard(&self) -> Instant {
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn heard_now(&self) {
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// How many `Info` answers have arrived.
    pub(crate) fn answers(&self) -> u64 {
        self.answers.load(Ordering::Acquire)
    }

    pub(crate) fn answered(&self) {
        self.answers.fetch_add(1, Ordering::AcqRel);
    }

    /// The host stopped answering, so the link is ended, and says why.
    pub(crate) fn went_quiet(&self) {
        self.silent.store(true, Ordering::Release);
        self.process.stop();
    }

    pub(crate) fn process(&self) -> &Arc<Process> {
        &self.process
    }

    /// Too much waited to go out, so the link is ended rather than sent with a gap.
    pub(crate) fn fell_behind(&self) {
        self.backlogged.store(true, Ordering::Release);
        self.process.stop();
    }

    /// Turns a failed read or write into what went wrong with ssh, where that is known.
    pub(crate) fn explain(&self, err: ClientError) -> ClientError {
        let host = self.host.clone();
        if self.timed_out.load(Ordering::Acquire) {
            return RemoteError::Timeout { host }.into();
        }
        if self.backlogged.load(Ordering::Acquire) {
            return RemoteError::Backlog.into();
        }
        if self.silent.load(Ordering::Acquire) {
            return RemoteError::Silent { host }.into();
        }
        if !is_link_end(&err) {
            return err;
        }
        let code = self.process.exit_code(GRACE);
        // What ssh said last, once it has said all of it. Its end is told only once, after
        // which the channel says it has gone.
        let closed = self
            .stderr_closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv_timeout(GRACE / 4);
        if closed == Err(RecvTimeoutError::Timeout) {
            eprintln!("perilune: ssh to {host} left stderr open");
        }
        RemoteError::ended(host, code, &self.stderr.text()).into()
    }

    #[cfg(test)]
    pub(crate) fn for_test(child: std::process::Child) -> Arc<Self> {
        let (_, closed) = mpsc::channel();
        Arc::new(Self {
            host: "test".parse().expect("a valid host"),
            process: Arc::new(Process::new(child)),
            stderr: StderrTail::default(),
            stderr_closed: Mutex::new(closed),
            timed_out: AtomicBool::new(false),
            backlogged: AtomicBool::new(false),
            heard: Mutex::new(Instant::now()),
            silent: AtomicBool::new(false),
            answers: AtomicU64::new(0),
        })
    }
}

/// A started ssh before its session is attached: reads and writes go straight to its pipes.
pub(crate) struct SshLink {
    state: Arc<LinkState>,
    reader: BufReader<ChildStdout>,
    writer: Option<ChildStdin>,
    /// Dropped to call off the deadline.
    deadline: Option<mpsc::Sender<()>>,
    /// The session's mark key, which the proxy asked its host for.
    mark_key: Option<MarkKey>,
    /// The names the session's machine went by, which the proxy asked with the key.
    local_names: Vec<String>,
    /// Last, so it acts once the input above has closed.
    closer: Closer,
}

/// Ends ssh gently when a link goes before its session is attached: with its input closed
/// the proxy can end a session nobody saw, and only then is ssh stopped if it lingers.
struct Closer {
    state: Arc<LinkState>,
    armed: bool,
}

impl Drop for Closer {
    fn drop(&mut self) {
        if self.armed {
            self.state.process.stop_after(UNSEEN_GRACE);
        }
    }
}

impl SshLink {
    pub(crate) fn start(settings: &SshSettings, host: &HostAlias) -> Result<Self> {
        let mut child = Command::new(settings.program())
            .args(settings.arguments(host))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|source| RemoteError::Spawn {
                program: settings.program().display().to_string(),
                source,
            })?;
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let process = Arc::new(Process::new(child));
        let (Some(writer), Some(stdout), Some(stderr)) = pipes else {
            return Err(ClientError::Spawn("ssh started without its pipes".into()));
        };
        let (stderr, stderr_closed) = StderrTail::keep(stderr);
        let state = Arc::new(LinkState {
            host: host.clone(),
            process,
            stderr,
            stderr_closed: Mutex::new(stderr_closed),
            timed_out: AtomicBool::new(false),
            backlogged: AtomicBool::new(false),
            heard: Mutex::new(Instant::now()),
            silent: AtomicBool::new(false),
            answers: AtomicU64::new(0),
        });
        let deadline = arm_deadline(Arc::downgrade(&state));
        Ok(Self {
            closer: Closer {
                state: Arc::clone(&state),
                armed: true,
            },
            state,
            reader: BufReader::new(stdout),
            writer: Some(writer),
            deadline: Some(deadline),
            mark_key: None,
            local_names: Vec::new(),
        })
    }

    pub(crate) fn host(&self) -> &HostAlias {
        &self.state.host
    }

    pub(crate) fn mark_key(&self) -> Option<&MarkKey> {
        self.mark_key.as_ref()
    }

    pub(crate) fn set_mark_key(&mut self, key: Option<MarkKey>) {
        self.mark_key = key;
    }

    pub(crate) fn local_names(&self) -> &[String] {
        &self.local_names
    }

    pub(crate) fn set_local_names(&mut self, names: Vec<String>) {
        self.local_names = names;
    }

    /// Skips what the remote's startup files printed, up to the proxy's greeting.
    pub(crate) fn skip_to_greeting(&mut self) -> Result<()> {
        match find_magic(&mut self.reader, MAX_SKIPPED) {
            Ok(true) => {
                self.state.stderr.greeted();
                Ok(())
            }
            Ok(false) => Err(RemoteError::NoGreeting {
                host: self.host().clone(),
            }
            .into()),
            Err(err) => Err(self.explain(err.into())),
        }
    }

    pub(crate) fn explain(&self, err: ClientError) -> ClientError {
        self.state.explain(err)
    }

    /// Whether the proxy said the session's host hung up on an owner's attach without
    /// answering, as hosts from before owners do, rather than the link failing.
    pub(crate) fn host_predates_owners(&self) -> bool {
        self.state.process().exit_code(GRACE) == Some(i32::from(PROXY_EXIT_NO_OWNERS))
    }

    /// Closes ssh's input, so the proxy ends, and stops ssh if it lingers.
    pub(crate) fn close(&mut self) {
        self.writer = None;
        self.closer.armed = false;
        self.state.process.stop_after(GRACE);
    }

    /// The halves an attached session uses; the deadline is called off.
    pub(crate) fn split(mut self) -> Result<(Outbox, SshReader)> {
        self.deadline = None;
        let writer = self.writer.take().ok_or(ClientError::Closed)?;
        // The outbox ends ssh from here on, once what it was given has gone out.
        self.closer.armed = false;
        let outbox = Outbox::start(writer, Arc::clone(&self.state));
        let reader = SshReader {
            reader: self.reader,
            state: self.state,
        };
        Ok((outbox, reader))
    }
}

impl Read for SshLink {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Write for SshLink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.writer {
            Some(writer) => writer.write(buf),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.writer {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }
}

/// The receiving half of an attached remote session, which says why its link ended.
pub(crate) struct SshReader {
    reader: BufReader<ChildStdout>,
    state: Arc<LinkState>,
}

impl SshReader {
    /// The next message. The link ending is always an error, saying why it ended.
    pub(crate) fn recv(&mut self) -> Result<Option<HostMessage>> {
        let mut heard = Heard {
            reader: &mut self.reader,
            state: &self.state,
        };
        match read_frame(&mut heard) {
            Ok(Some(message)) => {
                if matches!(message, HostMessage::Info(_)) {
                    self.state.answered();
                }
                Ok(Some(message))
            }
            Ok(None) => Err(self.state.explain(ClientError::Closed)),
            Err(err) => Err(self.state.explain(err.into())),
        }
    }
}

/// Notes each read that brings anything, as the host is heard from while a long frame
/// arrives over a slow link, not only once it is whole.
struct Heard<'a> {
    reader: &'a mut BufReader<ChildStdout>,
    state: &'a LinkState,
}

impl Read for Heard<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(buf)?;
        if read > 0 {
            self.state.heard_now();
        }
        Ok(read)
    }
}

fn is_link_end(err: &ClientError) -> bool {
    matches!(
        err,
        ClientError::Closed | ClientError::Io(_) | ClientError::Frame(FrameError::Io(_))
    )
}

/// Stops ssh unless the sender is dropped first.
fn arm_deadline(state: Weak<LinkState>) -> mpsc::Sender<()> {
    let (disarm, disarmed) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if disarmed.recv_timeout(HANDSHAKE_DEADLINE) == Err(RecvTimeoutError::Timeout)
            && let Some(state) = state.upgrade()
        {
            state.timed_out.store(true, Ordering::Release);
            state.process.stop();
        }
    });
    disarm
}

/// Reads up to and past `PROXY_MAGIC`. False when `limit` bytes pass without it.
fn find_magic(reader: &mut impl BufRead, limit: usize) -> io::Result<bool> {
    let mut matched = 0;
    let mut seen = 0;
    loop {
        let buffer = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if buffer.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut used = 0;
        let mut found = None;
        for byte in buffer {
            used += 1;
            matched = if *byte == PROXY_MAGIC[matched] {
                matched + 1
            } else {
                // The magic's first byte appears nowhere else in it.
                usize::from(*byte == PROXY_MAGIC[0])
            };
            if matched == PROXY_MAGIC.len() {
                found = Some(true);
                break;
            }
            if seen + used >= limit + PROXY_MAGIC.len() {
                found = Some(false);
                break;
            }
        }
        reader.consume(used);
        seen += used;
        if let Some(found) = found {
            return Ok(found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn magic_after(junk: &[u8]) -> Vec<u8> {
        let mut wire = junk.to_vec();
        wire.extend_from_slice(&PROXY_MAGIC);
        wire.extend_from_slice(b"rest");
        wire
    }

    #[test]
    fn what_was_said_before_the_greeting_does_not_explain_a_later_end() {
        let tail = StderrTail::default();
        tail.push(b"bash: /home/me/.profile: Permission denied\n");
        assert!(tail.text().contains("Permission denied"));
        tail.greeted();
        tail.push(b"Connection closed by 10.0.0.7 port 22\n");
        assert_eq!(tail.text(), "Connection closed by 10.0.0.7 port 22\n");
        tail.push(&vec![b'x'; STDERR_KEPT * 2]);
        assert_eq!(tail.text().len(), STDERR_KEPT, "the greeting scrolled away");
    }

    #[test]
    fn startup_text_before_the_greeting_is_skipped() {
        let junk = b"Welcome to devbox\n\0PERI almost\0PERIPX\0\0PERIPXY".to_vec();
        let wire = magic_after(&junk);
        let mut reader = BufReader::with_capacity(7, wire.as_slice());
        assert!(find_magic(&mut reader, MAX_SKIPPED).unwrap());
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        // The magic hidden in the junk counts, so its copy is what follows.
        assert_eq!(rest, [&PROXY_MAGIC[..], b"rest"].concat());
    }

    #[test]
    fn the_greeting_must_come_within_the_limit() {
        let wire = magic_after(&[b'x'; 100]);
        assert!(!find_magic(&mut BufReader::new(wire.as_slice()), 50).unwrap());
        assert!(find_magic(&mut BufReader::new(wire.as_slice()), 100).unwrap());
    }

    #[test]
    fn an_end_before_the_greeting_is_an_error() {
        let err = find_magic(&mut BufReader::new(&b"motd\0PERI"[..]), MAX_SKIPPED).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// A wrapper set as `remote.ssh` that runs ssh without exec, so both hold the link.
    fn wrapper_settings(dir: &std::path::Path) -> SshSettings {
        let script = dir.join("ssh");
        std::fs::write(&script, "#!/bin/sh\necho 'what it said' >&2\nsleep 60\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&script, mode).unwrap();
        let config = perilune_config::RemoteConfig {
            ssh: script,
            ..perilune_config::RemoteConfig::default()
        };
        SshSettings::new(&config, &"devbox".parse().unwrap())
    }

    #[test]
    fn an_ended_link_says_why_after_the_session_is_attached() {
        let dir = tempfile::tempdir().unwrap();
        let settings = wrapper_settings(dir.path());
        let link = SshLink::start(&settings, &"devbox".parse().unwrap()).unwrap();
        let (outbox, mut reader) = link.split().unwrap();
        let said = std::time::Instant::now() + Duration::from_secs(10);
        while reader.state.stderr.text().is_empty() {
            assert!(std::time::Instant::now() < said, "the wrapper never spoke");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Stopping reaches the wrapper's child too, which otherwise holds the link open.
        reader.state.process().stop();
        let err = reader.recv().unwrap_err();
        let ClientError::Remote(RemoteError::Ended { stderr, .. }) = err else {
            panic!("{err:?}");
        };
        assert!(stderr.contains("what it said"), "{stderr}");
        drop(outbox);
    }
}
