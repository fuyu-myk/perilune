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
    /// Silence after which the link is dead.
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

/// What to do about a link last heard from at `heard`, asked last at `asked`, on a machine
/// that last woke at `woke`. After a wake only an answer since counts.
fn verdict(
    now: Instant,
    heard: Instant,
    asked: Option<Instant>,
    woke: Option<Instant>,
    timings: Timings,
) -> Verdict {
    if let Some(woke) = woke.filter(|woke| *woke > heard) {
        if now.saturating_duration_since(woke) >= timings.dead_after_wake {
            return Verdict::Dead;
        }
        return if asked.is_none_or(|asked| asked < woke) {
            Verdict::Ask
        } else {
            Verdict::Fine
        };
    }
    let silent = now.saturating_duration_since(heard);
    if silent >= timings.dead {
        Verdict::Dead
    } else if silent >= timings.quiet && asked.is_none_or(|asked| asked < heard) {
        Verdict::Ask
    } else {
        Verdict::Fine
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
        let mut asked = None;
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
            match verdict(now, link.last_heard(), asked, woke, timings) {
                Verdict::Fine => {}
                Verdict::Ask => {
                    let sent = encode(&ClientMessage::QueryInfo)
                        .map_err(crate::ClientError::from)
                        .and_then(|frame| outbox.send(frame));
                    if sent.is_err() {
                        return;
                    }
                    asked = Some(now);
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

    #[test]
    fn a_quiet_link_is_asked_once_then_declared_dead() {
        let start = Instant::now();
        let heard = start;
        assert_eq!(verdict(at(start, 14), heard, None, None, T), Verdict::Fine);
        assert_eq!(verdict(at(start, 15), heard, None, None, T), Verdict::Ask);
        let asked = Some(at(start, 15));
        assert_eq!(
            verdict(at(start, 30), heard, asked, None, T),
            Verdict::Fine,
            "asked once"
        );
        assert_eq!(verdict(at(start, 45), heard, asked, None, T), Verdict::Dead);
    }

    #[test]
    fn an_answer_starts_the_quiet_spell_over() {
        let start = Instant::now();
        let asked = Some(at(start, 15));
        let heard = at(start, 16);
        assert_eq!(verdict(at(start, 30), heard, asked, None, T), Verdict::Fine);
        assert_eq!(verdict(at(start, 31), heard, asked, None, T), Verdict::Ask);
    }

    #[test]
    fn after_a_wake_the_host_is_asked_at_once_and_given_less_time() {
        let start = Instant::now();
        let heard = start;
        let woke = Some(at(start, 2));
        assert_eq!(verdict(at(start, 2), heard, None, woke, T), Verdict::Ask);
        let asked = Some(at(start, 2));
        assert_eq!(verdict(at(start, 11), heard, asked, woke, T), Verdict::Fine);
        assert_eq!(verdict(at(start, 12), heard, asked, woke, T), Verdict::Dead);
        let answered = at(start, 3);
        assert_eq!(
            verdict(at(start, 12), answered, asked, woke, T),
            Verdict::Fine,
            "an answer since the wake clears it"
        );
    }
}
