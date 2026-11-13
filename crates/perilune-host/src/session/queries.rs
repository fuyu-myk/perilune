//! Terminal queries the owner was sent and has not answered. An owner whose link stalls
//! or drops never answers, and a program waiting on one stalls with it, so once that owner
//! goes the host answers them from its model, as it does with no owner.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use perilune_proto::ClientMessage;

use super::Session;

/// Answers kept at most; a program asks a few at a time.
const MAX_KEPT: usize = 32;
/// How long fish waits for an answer. A program that gave up sooner reads a later one as
/// typing, as it would a reply that came late over a slow link; fish, which draws its
/// prompt after asking and only then waits, cannot be told from one that gave up.
const STILL_WAITED_FOR: Duration = Duration::from_secs(10);
const ESC: u8 = 0x1b;

/// The host's own answers to what the owner was asked and has not answered, oldest first.
#[derive(Debug, Default)]
pub(super) struct Unanswered(VecDeque<(Instant, Vec<u8>)>);

impl Unanswered {
    /// Keeps the newest, since the query a program waits on is the last it asked.
    fn keep(&mut self, answer: Vec<u8>, now: Instant) {
        if self.0.len() == MAX_KEPT {
            self.0.pop_front();
        }
        self.0.push_back((now, answer));
    }

    fn answered_oldest(&mut self) {
        self.0.pop_front();
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    /// Takes the answers still waited for, oldest first.
    fn take(&mut self, now: Instant) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0)
            .into_iter()
            .filter(|(asked, _)| now.duration_since(*asked) < STILL_WAITED_FOR)
            .map(|(_, answer)| answer)
            .collect()
    }
}

impl Session {
    /// Answers a query now with no owner; otherwise the owner answers, and the host keeps
    /// its own answer should the owner go first.
    pub(super) fn answer_query(&mut self, answer: Vec<u8>) {
        if self.attached.is_none() {
            self.write_pty(answer);
        } else {
            self.unanswered.keep(answer, Instant::now());
        }
    }

    /// The app replies once to each query, in order. A client that answers as keys sends
    /// escapes, which settle everything asked so far, so nothing is answered twice; plain
    /// typing, as typed before a query arrived, settles nothing.
    pub(super) fn owner_sent(&mut self, message: &ClientMessage) {
        match message {
            ClientMessage::Reply(_) => self.unanswered.answered_oldest(),
            ClientMessage::Input(bytes) if bytes.contains(&ESC) => self.unanswered.clear(),
            _ => {}
        }
    }

    /// The owner went without answering what it was asked; the host answers instead.
    pub(super) fn answer_for_lost_owner(&mut self) {
        for answer in self.unanswered.take(Instant::now()) {
            self.write_pty(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_out_oldest_first_and_only_once() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        unanswered.keep(b"first".to_vec(), now);
        unanswered.keep(b"second".to_vec(), now);
        assert_eq!(
            unanswered.take(now),
            [b"first".to_vec(), b"second".to_vec()]
        );
        assert!(unanswered.take(now).is_empty());
    }

    #[test]
    fn a_reply_settles_the_oldest_only() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        unanswered.keep(b"first".to_vec(), now);
        unanswered.keep(b"second".to_vec(), now);
        unanswered.answered_oldest();
        assert_eq!(unanswered.take(now), [b"second".to_vec()]);
    }

    #[test]
    fn a_query_nobody_still_waits_for_is_not_answered() {
        let mut unanswered = Unanswered::default();
        let asked = Instant::now();
        unanswered.keep(b"stale".to_vec(), asked);
        unanswered.keep(b"fresh".to_vec(), asked + STILL_WAITED_FOR);
        let later = asked + STILL_WAITED_FOR + Duration::from_millis(1);
        assert_eq!(unanswered.take(later), [b"fresh".to_vec()]);
    }

    #[test]
    fn the_newest_are_kept() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        for n in 0..MAX_KEPT + 5 {
            unanswered.keep(n.to_string().into_bytes(), now);
        }
        let kept = unanswered.take(now);
        assert_eq!(kept.len(), MAX_KEPT);
        assert_eq!(kept.last(), Some(&(MAX_KEPT + 4).to_string().into_bytes()));
    }
}
