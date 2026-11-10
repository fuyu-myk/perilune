//! One ssh process carrying one session: its pipes, what it said on stderr, and its end.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use perilune_proto::{HostAlias, PROXY_MAGIC};

use super::{RemoteError, SshSettings};
use crate::{ClientError, Result};

/// ssh is killed if the proxy has not answered and the session been attached by then.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(20);
/// Text a remote's startup files print before the proxy's greeting, at most.
const MAX_SKIPPED: usize = 64 * 1024;
const STDERR_KEPT: usize = 8 * 1024;
/// Typing and resizes waiting for a slow link, at most.
const MAX_QUEUED: usize = 4 * 1024 * 1024;
/// How long ssh has to leave on its own once its input is closed.
const GRACE: Duration = Duration::from_secs(2);

/// The ssh child, killed and reaped once nothing holds it.
pub(crate) struct Process {
    child: Mutex<Option<Child>>,
}

impl Process {
    fn new(child: Child) -> Self {
        Self {
            child: Mutex::new(Some(child)),
        }
    }

    fn child(&self) -> MutexGuard<'_, Option<Child>> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kill(&self) {
        if let Some(child) = self.child().as_mut() {
            kill(child);
        }
    }

    fn has_exited(&self) -> bool {
        self.child()
            .as_mut()
            .is_none_or(|child| matches!(child.try_wait(), Ok(Some(_))))
    }

    /// The exit code, waiting up to `patience` for ssh to leave.
    fn exit_code(&self, patience: Duration) -> Option<i32> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(child) = self.child().as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                return status.code();
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Gives ssh `GRACE` to leave once its input is closed, then kills it.
    fn end_soon(self: &Arc<Self>) {
        let process = Arc::clone(self);
        std::thread::spawn(move || {
            let deadline = Instant::now() + GRACE;
            while !process.has_exited() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            process.kill();
        });
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let slot = self.child.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(mut child) = slot.take() {
            kill(&mut child);
            // Reaped off this thread, which may be the UI's.
            std::thread::spawn(move || {
                if let Err(err) = child.wait() {
                    eprintln!("perilune: could not reap ssh: {err}");
                }
            });
        }
    }
}

fn kill(child: &mut Child) {
    if let Err(err) = child.kill() {
        eprintln!("perilune: could not stop ssh: {err}");
    }
}

/// The last of what ssh wrote to stderr, where it explains failures.
#[derive(Clone, Default)]
struct StderrTail(Arc<Mutex<VecDeque<u8>>>);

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
                Ok(read) => {
                    let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                    kept.extend(&chunk[..read]);
                    let excess = kept.len().saturating_sub(STDERR_KEPT);
                    kept.drain(..excess);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }

    fn text(&self) -> String {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&kept.iter().copied().collect::<Vec<_>>()).into_owned()
    }
}

/// A started ssh before its session is attached: reads and writes go straight to its pipes.
pub(crate) struct SshLink {
    host: HostAlias,
    process: Arc<Process>,
    reader: BufReader<ChildStdout>,
    writer: Option<ChildStdin>,
    stderr: StderrTail,
    stderr_closed: mpsc::Receiver<()>,
    /// Dropped to call off the deadline.
    deadline: Option<mpsc::Sender<()>>,
    timed_out: Arc<AtomicBool>,
}

impl SshLink {
    pub(crate) fn start(settings: &SshSettings, host: &HostAlias) -> Result<Self> {
        let mut child = Command::new(settings.program())
            .args(settings.arguments(host))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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
        let timed_out = Arc::new(AtomicBool::new(false));
        let deadline = arm_deadline(Arc::downgrade(&process), Arc::clone(&timed_out));
        Ok(Self {
            host: host.clone(),
            process,
            reader: BufReader::new(stdout),
            writer: Some(writer),
            stderr,
            stderr_closed,
            deadline: Some(deadline),
            timed_out,
        })
    }

    pub(crate) fn host(&self) -> &HostAlias {
        &self.host
    }

    /// Skips what the remote's startup files printed, up to the proxy's greeting.
    pub(crate) fn skip_to_greeting(&mut self) -> Result<()> {
        match find_magic(&mut self.reader, MAX_SKIPPED) {
            Ok(true) => Ok(()),
            Ok(false) => Err(RemoteError::NoGreeting {
                host: self.host.clone(),
            }
            .into()),
            Err(err) => Err(self.explain(err.into())),
        }
    }

    /// Turns a failed read or write into what went wrong with ssh, where that is known.
    pub(crate) fn explain(&self, err: ClientError) -> ClientError {
        if self.timed_out.load(Ordering::Acquire) {
            return RemoteError::Timeout {
                host: self.host.clone(),
            }
            .into();
        }
        if !is_link_end(&err) {
            return err;
        }
        let code = self.process.exit_code(GRACE);
        // What ssh said last, once it has said all of it.
        if self.stderr_closed.recv_timeout(GRACE / 4).is_err() {
            eprintln!("perilune: ssh to {} left stderr open", self.host);
        }
        RemoteError::Ended {
            host: self.host.clone(),
            code,
            stderr: self.stderr.text(),
        }
        .into()
    }

    /// Closes ssh's input, so the proxy ends, and kills ssh if it lingers.
    pub(crate) fn close(&mut self) {
        self.writer = None;
        self.process.end_soon();
    }

    /// The halves an attached session uses; the deadline is called off.
    pub(crate) fn split(mut self) -> Result<(Outbox, SshReader)> {
        self.deadline = None;
        let writer = self.writer.take().ok_or(ClientError::Closed)?;
        let outbox = Outbox::start(writer, Arc::clone(&self.process));
        let reader = SshReader {
            reader: self.reader,
            _process: self.process,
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

fn is_link_end(err: &ClientError) -> bool {
    use perilune_proto::FrameError;
    matches!(
        err,
        ClientError::Closed | ClientError::Io(_) | ClientError::Frame(FrameError::Io(_))
    )
}

/// Kills ssh unless the sender is dropped first.
fn arm_deadline(process: Weak<Process>, timed_out: Arc<AtomicBool>) -> mpsc::Sender<()> {
    let (disarm, disarmed) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if disarmed.recv_timeout(HANDSHAKE_DEADLINE) == Err(RecvTimeoutError::Timeout)
            && let Some(process) = process.upgrade()
        {
            timed_out.store(true, Ordering::Release);
            process.kill();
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

/// The receiving half of an attached remote session.
pub(crate) struct SshReader {
    reader: BufReader<ChildStdout>,
    _process: Arc<Process>,
}

impl Read for SshReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

/// Frames for ssh, written by a thread of their own so a stalled link never blocks the
/// caller. Closing it, or dropping the last handle, closes ssh's input.
pub(crate) struct Outbox {
    queue: Arc<Queue>,
    process: Arc<Process>,
}

#[derive(Default)]
struct Queue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

#[derive(Default)]
struct QueueState {
    frames: VecDeque<Vec<u8>>,
    bytes: usize,
    closed: bool,
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// True when this call closed it.
    fn close(&self) -> bool {
        let mut state = self.state();
        let was_open = !state.closed;
        state.closed = true;
        self.ready.notify_all();
        was_open
    }

    fn next(&self) -> Option<Vec<u8>> {
        let mut state = self.state();
        loop {
            if let Some(frame) = state.frames.pop_front() {
                state.bytes -= frame.len();
                return Some(frame);
            }
            if state.closed {
                return None;
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Writes frames in order until closed and empty, or until ssh stops taking them.
    fn write_out(&self, mut writer: impl Write) {
        while let Some(frame) = self.next() {
            if writer
                .write_all(&frame)
                .and_then(|()| writer.flush())
                .is_err()
            {
                // The link is gone; the reader sees it end and reports it.
                let mut state = self.state();
                state.closed = true;
                state.frames.clear();
                state.bytes = 0;
                return;
            }
        }
    }
}

impl Outbox {
    fn start(writer: impl Write + Send + 'static, process: Arc<Process>) -> Self {
        let queue = Arc::new(Queue::default());
        let writing = Arc::clone(&queue);
        std::thread::spawn(move || writing.write_out(writer));
        Self { queue, process }
    }

    pub(crate) fn send(&self, frame: Vec<u8>) -> Result<()> {
        let mut state = self.queue.state();
        if state.closed {
            return Err(ClientError::Closed);
        }
        if state.bytes + frame.len() > MAX_QUEUED {
            // Sending on after dropping this would leave a gap in what was typed, so the
            // link ends instead.
            state.closed = true;
            state.frames.clear();
            state.bytes = 0;
            self.queue.ready.notify_all();
            drop(state);
            self.process.kill();
            return Err(RemoteError::Backlog.into());
        }
        state.bytes += frame.len();
        state.frames.push_back(frame);
        self.queue.ready.notify_one();
        Ok(())
    }

    /// Sends what is queued, then closes ssh's input and ends ssh soon after.
    pub(crate) fn finish(&self) {
        if self.queue.close() {
            self.process.end_soon();
        }
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        self.finish();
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

    fn piped(program: &str, args: &[&str]) -> (Arc<Process>, ChildStdin, ChildStdout) {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        (Arc::new(Process::new(child)), stdin, stdout)
    }

    #[test]
    fn frames_go_out_in_order_and_finishing_closes_the_input() {
        let (process, stdin, mut stdout) = piped("cat", &[]);
        let outbox = Outbox::start(stdin, Arc::clone(&process));
        for frame in [b"one ".to_vec(), b"two ".to_vec(), b"three".to_vec()] {
            outbox.send(frame).unwrap();
        }
        outbox.finish();
        assert!(matches!(
            outbox.send(b"late".to_vec()),
            Err(ClientError::Closed)
        ));
        let mut seen = String::new();
        stdout.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "one two three");
        assert_eq!(process.exit_code(GRACE), Some(0));
    }

    #[test]
    fn a_stalled_link_ends_once_its_queue_is_full_instead_of_blocking() {
        let (process, stdin, _stdout) = piped("sleep", &["30"]);
        let outbox = Outbox::start(stdin, Arc::clone(&process));
        let chunk = vec![0u8; 64 * 1024];
        let started = Instant::now();
        let refused = (0..200).find_map(|_| outbox.send(chunk.clone()).err());
        assert!(matches!(
            refused,
            Some(ClientError::Remote(RemoteError::Backlog))
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
        // Nothing after a gap may go out, or a command could run with part of it missing.
        assert!(matches!(
            outbox.send(b"\r".to_vec()),
            Err(ClientError::Closed)
        ));
        assert!(process.exit_code(GRACE * 2).is_none_or(|code| code != 0));
        assert!(process.has_exited());
    }

    #[test]
    fn the_last_handle_kills_the_child() {
        let (process, stdin, mut stdout) = piped("sleep", &["30"]);
        drop(stdin);
        let started = Instant::now();
        drop(process);
        let mut rest = Vec::new();
        stdout.read_to_end(&mut rest).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
