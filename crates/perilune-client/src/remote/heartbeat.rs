//! Keeping a remote link honest. TCP can sit silent for minutes after a network goes, so
//! after a quiet spell the host is asked something, and a link that stays silent is ended,
//! sooner after the machine wakes, when the network is likely gone.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use perilune_proto::{ClientMessage, encode};

use super::link::LinkState;
use super::outbox::Outbox;
use crate::wake::Wakes;

/// How often the link is looked at.
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// Silence after which the host is asked something.
    pub quiet: Duration,
    /// Silence after which the link is dead, the host having had as long as the rest of
    /// it to answer since the question went out.
    pub dead: Duration,
    /// How long after a wake the host has to answer.
    pub dead_after_wake: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(15),
            dead: Duration::from_secs(45),
            dead_after_wake: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Fine,
    Ask,
    Dead,
}

/// The question asked last: when it was queued, and when it went out to ssh, which may be
/// a while later behind a large paste on a slow link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    queued: Instant,
    sent: Option<Instant>,
}

/// What to do about a link last heard from at `heard`, on a machine that last woke at
/// `woke`. After a wake only an answer since counts. Otherwise the host has as long to
/// answer a question as the quiet spell before it was short of `dead`, counted from when
/// the question went out; one that never goes out ends the link after twice `dead`.
fn verdict(
    now: Instant,
    heard: Instant,
    asked: Option<Asked>,
    woke: Option<Instant>,
    timings: Timings,
) -> Verdict {
    if let Some(woke) = woke.filter(|woke| *woke > heard) {
        if now.saturating_duration_since(woke) >= timings.dead_after_wake {
            return Verdict::Dead;
        }
        return if asked.is_none_or(|asked| asked.queued < woke) {
            Verdict::Ask
        } else {
            Verdict::Fine
        };
    }
    if now.saturating_duration_since(heard) < timings.quiet {
        return Verdict::Fine;
    }
    let to_answer = timings.dead.saturating_sub(timings.quiet);
    match asked.filter(|asked| asked.queued >= heard) {
        None => Verdict::Ask,
        Some(Asked {
            sent: Some(sent), ..
        }) if now.saturating_duration_since(sent) >= to_answer => Verdict::Dead,
        Some(Asked { sent: None, queued })
            if now.saturating_duration_since(queued) >= timings.dead * 2 =>
        {
            Verdict::Dead
        }
        Some(_) => Verdict::Fine,
    }
}

/// Watches a link until it ends or nothing sends on it any more. Only weak handles are
/// held, so the watch never keeps a link open.
pub(crate) fn watch(
    outbox: Weak<Outbox>,
    link: Weak<LinkState>,
    timings: Timings,
    wakes: Arc<Wakes>,
) {
    std::thread::spawn(move || {
        let mut asked: Option<(u64, Asked)> = None;
        let mut woke = None;
        let mut seen = wakes.count();
        loop {
            if wakes.wait(seen, Instant::now() + TICK) {
                seen = wakes.count();
                woke = Some(Instant::now());
            }
            let (Some(outbox), Some(link)) = (outbox.upgrade(), link.upgrade()) else {
                return;
            };
            if link.process().has_exited() {
                return;
            }
            let now = Instant::now();
            if let Some((frame, question)) = &mut asked
                && question.sent.is_none()
                && outbox.written() >= *frame
            {
                question.sent = Some(now);
            }
            let question = asked.map(|(_, question)| question);
            match verdict(now, link.last_heard(), question, woke, timings) {
                Verdict::Fine => {}
                Verdict::Ask => {
                    let queued = encode(&ClientMessage::QueryInfo)
                        .map_err(crate::ClientError::from)
                        .and_then(|frame| outbox.send_counted(frame));
                    let Ok(frame) = queued else {
                        return;
                    };
                    let question = Asked {
                        queued: now,
                        sent: None,
                    };
                    asked = Some((frame, question));
                }
                Verdict::Dead => {
                    link.went_quiet();
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Timings = Timings {
        quiet: Duration::from_secs(15),
        dead: Duration::from_secs(45),
        dead_after_wake: Duration::from_secs(10),
    };

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    fn asked(queued: Instant, sent: Option<Instant>) -> Option<Asked> {
        Some(Asked { queued, sent })
    }

    #[test]
    fn a_quiet_link_is_asked_once_then_declared_dead() {
        let start = Instant::now();
        let heard = start;
        assert_eq!(verdict(at(start, 14), heard, None, None, T), Verdict::Fine);
        assert_eq!(verdict(at(start, 15), heard, None, None, T), Verdict::Ask);
        let question = asked(at(start, 15), Some(at(start, 15)));
        assert_eq!(
            verdict(at(start, 30), heard, question, None, T),
            Verdict::Fine,
            "asked once"
        );
        assert_eq!(
            verdict(at(start, 45), heard, question, None, T),
            Verdict::Dead
        );
    }

    #[test]
    fn the_host_has_its_time_from_when_the_question_went_out() {
        let start = Instant::now();
        let heard = start;
        // Behind a large paste on a slow link, the question left only at 70 s.
        let waiting = asked(at(start, 15), None);
        assert_eq!(
            verdict(at(start, 60), heard, waiting, None, T),
            Verdict::Fine
        );
        let sent = asked(at(start, 15), Some(at(start, 70)));
        assert_eq!(verdict(at(start, 99), heard, sent, None, T), Verdict::Fine);
        assert_eq!(verdict(at(start, 100), heard, sent, None, T), Verdict::Dead);
        assert_eq!(
            verdict(at(start, 105), heard, waiting, None, T),
            Verdict::Dead,
            "a question that never leaves ends the link after all"
        );
    }

    #[test]
    fn an_answer_starts_the_quiet_spell_over() {
        let start = Instant::now();
        let question = asked(at(start, 15), Some(at(start, 15)));
        let heard = at(start, 16);
        assert_eq!(
            verdict(at(start, 30), heard, question, None, T),
            Verdict::Fine
        );
        assert_eq!(
            verdict(at(start, 31), heard, question, None, T),
            Verdict::Ask
        );
    }

    #[test]
    fn after_a_wake_the_host_is_asked_at_once_and_given_less_time() {
        let start = Instant::now();
        let heard = start;
        let woke = Some(at(start, 2));
        assert_eq!(verdict(at(start, 2), heard, None, woke, T), Verdict::Ask);
        let question = asked(at(start, 2), None);
        assert_eq!(
            verdict(at(start, 11), heard, question, woke, T),
            Verdict::Fine
        );
        assert_eq!(
            verdict(at(start, 12), heard, question, woke, T),
            Verdict::Dead
        );
        let answered = at(start, 3);
        assert_eq!(
            verdict(at(start, 12), answered, question, woke, T),
            Verdict::Fine,
            "an answer since the wake clears it"
        );
    }
}
