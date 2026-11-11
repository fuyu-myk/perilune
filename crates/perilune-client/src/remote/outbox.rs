//! Frames for ssh, written by a thread of their own so a stalled link never blocks the
//! caller.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use super::RemoteError;
use super::link::LinkState;
use crate::{ClientError, Result};

/// Typing and resizes waiting for a slow link, at most.
const MAX_QUEUED: usize = 4 * 1024 * 1024;
/// How long ssh has to leave on its own once its input is closed. It leaves as soon as the
/// proxy ends, which sees the input end only after ssh has sent all it holds, so a kill
/// queued behind a large paste on a slow link still goes out.
const BACKSTOP: Duration = Duration::from_secs(30);

/// Closing it, or dropping the last handle, sends what is queued and then closes ssh's
/// input, so the proxy on the other side ends.
pub(crate) struct Outbox {
    queue: Arc<Queue>,
    link: Arc<LinkState>,
    /// The latest frame of typing, by number.
    typed: AtomicU64,
    questions: Mutex<Questions>,
}

/// The questions the host answers with `Info`. The host takes a link's frames in order,
/// so the answer to one shows it has had every frame up to the question.
#[derive(Default)]
struct Questions {
    /// Asked and not yet answered, by frame number, oldest first.
    out: VecDeque<u64>,
    /// Answers already matched to their question.
    matched: u64,
    /// The frame up to which the host has had everything.
    had: u64,
    /// The latest question.
    last: u64,
}

#[derive(Default)]
struct Queue {
    state: Mutex<QueueState>,
    ready: Condvar,
    /// How many frames have gone out to ssh so far.
    written: AtomicU64,
}

#[derive(Default)]
struct QueueState {
    frames: VecDeque<Vec<u8>>,
    bytes: usize,
    closed: bool,
    /// How many frames have been queued so far.
    queued: u64,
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

    /// Closes it, dropping what was waiting.
    fn abandon(&self) {
        let mut state = self.state();
        state.closed = true;
        state.frames.clear();
        state.bytes = 0;
        self.ready.notify_all();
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

    /// Writes frames in order until closed and empty, then closes ssh's input and leaves
    /// ssh to end once the proxy has, with a backstop counted from there.
    fn write_out(&self, mut writer: impl Write, link: Weak<LinkState>) {
        while let Some(frame) = self.next() {
            if writer
                .write_all(&frame)
                .and_then(|()| writer.flush())
                .is_err()
            {
                // The link is gone; the reader sees it end and says why.
                self.abandon();
                return;
            }
            self.written.fetch_add(1, Ordering::AcqRel);
        }
        drop(writer);
        if let Some(link) = link.upgrade() {
            link.process().stop_after(BACKSTOP);
        }
    }
}

impl Outbox {
    pub(crate) fn start(writer: impl Write + Send + 'static, link: Arc<LinkState>) -> Self {
        let queue = Arc::new(Queue::default());
        let writing = Arc::clone(&queue);
        let watched = Arc::downgrade(&link);
        std::thread::spawn(move || writing.write_out(writer, watched));
        Self {
            queue,
            link,
            typed: AtomicU64::new(0),
            questions: Mutex::default(),
        }
    }

    pub(crate) fn send(&self, frame: Vec<u8>) -> Result<()> {
        self.send_counted(frame).map(drop)
    }

    /// Queues a frame of typing.
    pub(crate) fn send_typing(&self, frame: Vec<u8>) -> Result<()> {
        let number = self.send_counted(frame)?;
        self.typed.fetch_max(number, Ordering::AcqRel);
        Ok(())
    }

    /// Queues a frame the host answers with `Info`, and says which one it is.
    pub(crate) fn ask(&self, frame: Vec<u8>) -> Result<u64> {
        let mut questions = self.questions();
        let number = self.send_counted(frame)?;
        questions.out.push_back(number);
        questions.last = number;
        Ok(number)
    }

    fn questions(&self) -> MutexGuard<'_, Questions> {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The frame up to which the host has had everything, by the answers come so far.
    fn had(&self) -> u64 {
        let mut questions = self.questions();
        let answers = self.link.answers();
        while questions.matched < answers {
            questions.matched += 1;
            if let Some(asked) = questions.out.pop_front() {
                questions.had = asked;
            }
        }
        questions.had
    }

    /// Whether typing went out that the host has not been heard to have, so it may be
    /// lost should the link have gone.
    pub(crate) fn typed_unheard(&self) -> bool {
        self.typed.load(Ordering::Acquire) > self.had()
    }

    /// Whether typing was queued since the latest question, so only a question after it
    /// can show the host had it.
    pub(crate) fn typed_since_asked(&self) -> bool {
        self.typed.load(Ordering::Acquire) > self.questions().last
    }

    /// How many frames have gone out to ssh so far.
    pub(crate) fn written(&self) -> u64 {
        self.queue.written.load(Ordering::Acquire)
    }

    /// Queues `frame` and says which one it is: it has gone out once `written` reaches it.
    pub(crate) fn send_counted(&self, frame: Vec<u8>) -> Result<u64> {
        let mut state = self.queue.state();
        if state.closed {
            return Err(ClientError::Closed);
        }
        if state.bytes + frame.len() > MAX_QUEUED {
            // Sending on after dropping this would leave a gap in what was typed, so the
            // link ends instead, and says why.
            drop(state);
            self.queue.abandon();
            self.link.fell_behind();
            return Err(RemoteError::Backlog.into());
        }
        state.bytes += frame.len();
        state.frames.push_back(frame);
        state.queued += 1;
        let number = state.queued;
        self.queue.ready.notify_one();
        Ok(number)
    }

    pub(crate) fn link(&self) -> &Arc<LinkState> {
        &self.link
    }

    /// Sends what is queued, then closes ssh's input. A link that has stopped taking what
    /// is queued is ended after the backstop all the same.
    pub(crate) fn finish(&self) {
        if self.queue.close() {
            self.link.process().stop_after(BACKSTOP);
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
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{ChildStdin, ChildStdout, Command, Stdio};
    use std::time::Instant;

    use super::*;

    const GRACE: Duration = Duration::from_secs(2);

    fn piped(program: &str, args: &[&str]) -> (Arc<LinkState>, ChildStdin, ChildStdout) {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        (LinkState::for_test(child), stdin, stdout)
    }

    #[test]
    fn frames_are_counted_as_they_go_out() {
        let (link, stdin, mut stdout) = piped("cat", &[]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
        let first = outbox.send_counted(b"a".to_vec()).unwrap();
        let second = outbox.send_counted(b"b".to_vec()).unwrap();
        assert_eq!((first, second), (1, 2));
        let mut seen = [0u8; 2];
        stdout.read_exact(&mut seen).unwrap();
        let out = Instant::now() + Duration::from_secs(5);
        while outbox.written() < second {
            assert!(Instant::now() < out);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn typing_counts_as_had_once_a_question_after_it_is_answered() {
        let (link, stdin, _stdout) = piped("cat", &[]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
        assert!(!outbox.typed_unheard(), "nothing typed");
        outbox.ask(b"q".to_vec()).unwrap();
        outbox.send_typing(b"ls".to_vec()).unwrap();
        assert!(outbox.typed_since_asked());
        link.answered();
        assert!(
            outbox.typed_unheard(),
            "the answer was to a question from before"
        );
        outbox.ask(b"q".to_vec()).unwrap();
        assert!(!outbox.typed_since_asked());
        assert!(outbox.typed_unheard(), "not answered yet");
        link.answered();
        assert!(!outbox.typed_unheard());
    }

    #[test]
    fn frames_go_out_in_order_and_finishing_closes_the_input() {
        let (link, stdin, mut stdout) = piped("cat", &[]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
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
        assert_eq!(link.process().exit_code(GRACE), Some(0));
    }

    #[test]
    fn a_stalled_link_ends_once_its_queue_is_full_instead_of_blocking() {
        let (link, stdin, _stdout) = piped("sleep", &["30"]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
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
        assert_eq!(link.process().exit_code(GRACE * 2), None);
        assert!(link.process().has_exited());
        let why = link.explain(ClientError::Closed);
        assert!(
            matches!(why, ClientError::Remote(RemoteError::Backlog)),
            "{why:?}"
        );
    }

    #[test]
    fn ssh_is_left_to_leave_on_its_own_once_its_input_closes() {
        // Still sending what it holds well after its input closed, as over a slow link.
        let (link, stdin, mut stdout) =
            piped("/bin/sh", &["-c", "cat >/dev/null; sleep 3; echo sent"]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
        outbox.send(b"kill".to_vec()).unwrap();
        outbox.finish();
        let mut seen = String::new();
        stdout.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "sent\n", "ssh was not cut short");
        assert_eq!(link.process().exit_code(GRACE), Some(0));
    }

    #[test]
    fn the_grace_counts_from_when_the_queue_has_gone_out() {
        // Takes its input only after longer than the grace, as a slow link does.
        let (link, stdin, mut stdout) = piped("/bin/sh", &["-c", "sleep 3; cat"]);
        let outbox = Outbox::start(stdin, Arc::clone(&link));
        let typing = vec![b'x'; 1024 * 1024];
        outbox.send(typing.clone()).unwrap();
        outbox.send(b"end".to_vec()).unwrap();
        outbox.finish();
        let mut seen = Vec::new();
        stdout.read_to_end(&mut seen).unwrap();
        assert_eq!(seen.len(), typing.len() + 3);
        assert!(seen.ends_with(b"end"), "the last frame went out too");
        assert_eq!(link.process().exit_code(GRACE), Some(0));
    }
}
