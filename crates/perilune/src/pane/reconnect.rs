//! Bringing a remote pane back when its link drops: when to try again, when to stop, and
//! what is typed meanwhile.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use perilune_client::wake::Wakes;
use perilune_client::{ClientError, RemoteError, SshSettings};
use perilune_proto::{HostAlias, ProxyRequest, SessionId};

use super::Origin;
use super::reader::{Attached, Reader};
use super::remote::RemoteOrigin;
use crate::events::{self, AppEvent};

/// Typing held while a pane reconnects, at most.
pub const MAX_HELD: usize = 64 * 1024;
/// Seconds before each try in turn, and before every one after them.
const DELAYS: [u64; 5] = [1, 2, 4, 8, 16];
const LONGEST: u64 = 30;
/// How far each wait is spread, so panes on one host do not all try at once.
const SPREAD: f64 = 0.2;
/// A host whose name has not resolved for this long while awake is given up on. `Instant`
/// stops while the machine sleeps, so sleep does not count.
const UNRESOLVED_LIMIT: Duration = Duration::from_secs(600);
/// Handshakes that time out before a pane stops using the user's master connection.
const TIMEOUTS_BEFORE_ALONE: u32 = 2;
const POLL: Duration = Duration::from_millis(250);

/// How long to wait before the try after `failed` failed ones, spread by `jitter`, from -1
/// to 1, by up to a fifth.
pub fn delay(failed: u32, jitter: f64) -> Duration {
    let base = usize::try_from(failed)
        .ok()
        .and_then(|failed| DELAYS.get(failed))
        .copied()
        .unwrap_or(LONGEST);
    Duration::from_secs_f64(base as f64 * (1.0 + SPREAD * jitter.clamp(-1.0, 1.0)))
}

/// From -1 to 1, different each call.
fn jitter() -> f64 {
    let bits = RandomState::new().build_hasher().finish();
    (bits as f64 / u64::MAX as f64) * 2.0 - 1.0
}

/// What follows a failed try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Retry,
    /// Retrying stops, saying why.
    Stop(String),
}

/// What follows a failed try at reaching `host` again. `unresolved_since` is when its name
/// began failing to resolve, in this unbroken run of such failures.
pub fn after_failure(
    err: &ClientError,
    host: &HostAlias,
    unresolved_since: Option<Instant>,
    now: Instant,
) -> Next {
    match err {
        ClientError::Remote(RemoteError::NoSession { .. }) => {
            Next::Stop(format!("the session ended on {host} while disconnected"))
        }
        ClientError::Remote(remote) if remote.name_unresolved() => {
            let given_up = unresolved_since
                .is_some_and(|since| now.saturating_duration_since(since) >= UNRESOLVED_LIMIT);
            if given_up {
                Next::Stop(format!("{remote}, for ten minutes now"))
            } else {
                Next::Retry
            }
        }
        ClientError::Remote(remote) if remote.retryable() => Next::Retry,
        ClientError::Io(_) | ClientError::Closed | ClientError::Frame(_) => Next::Retry,
        other => Next::Stop(other.to_string()),
    }
}

/// What is typed while a pane reconnects, sent once it is back. Typing with a gap in it
/// could run something else, so once more comes than is held, none of it is sent.
#[derive(Debug, Default)]
pub struct Held {
    bytes: Vec<u8>,
    dropped: bool,
}

impl Held {
    pub fn hold(&mut self, input: &[u8]) {
        if self.dropped {
            return;
        }
        if self.bytes.len() + input.len() > MAX_HELD {
            self.bytes = Vec::new();
            self.dropped = true;
        } else {
            self.bytes.extend_from_slice(input);
        }
    }

    /// What to send now, and whether typing was dropped instead.
    pub fn take(&mut self) -> (Vec<u8>, bool) {
        let dropped = std::mem::take(&mut self.dropped);
        (std::mem::take(&mut self.bytes), dropped)
    }

    pub fn dropped(&self) -> bool {
        self.dropped
    }
}

/// A pane's Retry Now, which cuts the wait before the next try short.
#[derive(Default)]
pub struct Nudge {
    count: Mutex<u64>,
    nudged: Condvar,
}

impl Nudge {
    fn lock(&self) -> MutexGuard<'_, u64> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self) -> u64 {
        *self.lock()
    }

    pub fn nudge(&self) {
        *self.lock() += 1;
        self.nudged.notify_all();
    }
}

/// The wakes and Retry Nows already acted on.
struct Seen {
    wakes: u64,
    nudges: u64,
}

/// How a wait before the next try ended.
#[derive(Debug, PartialEq, Eq)]
enum Waited {
    Due,
    /// The machine woke, so the backoff starts over.
    Woke,
    /// The pane went.
    Released,
}

/// How a remote pane reaches its session again.
pub(super) struct Way {
    host: HostAlias,
    /// The user's own settings, which share their master connection when there is one.
    shared: SshSettings,
    ssh: SshSettings,
    request: ProxyRequest,
    timeouts: u32,
}

impl Way {
    pub(super) fn of(origin: &Origin) -> Option<Self> {
        let Origin::Remote(remote) = origin else {
            return None;
        };
        Some(Self {
            host: remote.host.clone(),
            shared: remote.ssh.clone(),
            ssh: remote.ssh.clone(),
            request: remote.request.clone(),
            timeouts: 0,
        })
    }

    /// Once a session shows, coming back means attaching it, or learning it has ended.
    pub(super) fn shown(&mut self, id: SessionId) {
        self.request = ProxyRequest::Attach { id, or_spawn: None };
    }

    fn origin(&self) -> RemoteOrigin {
        RemoteOrigin {
            host: self.host.clone(),
            ssh: self.ssh.clone(),
            request: self.request.clone(),
        }
    }

    /// After a full master connection or handshakes that keep timing out, this pane goes
    /// without the master. Should the host then want keys only the master had, which a
    /// host with passwords or a second factor does, it goes back to the master; true then,
    /// as the try is worth making again whatever the error said.
    fn learn(&mut self, err: &ClientError) -> bool {
        let ClientError::Remote(remote) = err else {
            return false;
        };
        let alone = self.ssh != self.shared;
        if alone
            && matches!(
                remote,
                RemoteError::Auth { .. } | RemoteError::HostKey { .. }
            )
        {
            self.ssh = self.shared.clone();
            self.timeouts = 0;
            return true;
        }
        if matches!(remote, RemoteError::Timeout { .. }) {
            self.timeouts += 1;
        }
        if remote.shared_connection_refused() || self.timeouts >= TIMEOUTS_BEFORE_ALONE {
            self.ssh = self.shared.alone();
        }
        false
    }
}

impl Reader {
    /// The first try at a remote pane failed. A master connection that refused it is
    /// passed over once at once; then a pane coming back to a session it had keeps trying,
    /// while a new one says why at once.
    pub(super) fn first_failure(&self, way: &mut Way, err: ClientError) -> Option<Attached> {
        let mut err = err;
        if matches!(&err, ClientError::Remote(remote) if remote.shared_connection_refused()) {
            way.learn(&err);
            match self.connect_remote(way.origin(), false) {
                Ok(attached) => return Some(attached),
                // Without the master the host wanted what only the master had, so what the
                // master said is the news.
                Err(again) if way.learn(&again) => {}
                Err(again) => err = again,
            }
        }
        if self.released.load(Ordering::Acquire) {
            self.went();
            return None;
        }
        // Only a pane coming back after a relaunch keeps trying; one a program opened is
        // dropped when its session is not there.
        let comes_back = matches!(
            way.request,
            ProxyRequest::Attach {
                or_spawn: Some(_),
                ..
            }
        );
        let now = Instant::now();
        if comes_back && after_failure(&err, &way.host, None, now) == Next::Retry {
            return self.reconnect(way, err.to_string());
        }
        events::send(AppEvent::Failed {
            pane: self.id,
            error: err.to_string(),
        });
        None
    }

    /// Tries `way` again and again, waiting longer each time, until the session is back,
    /// retrying stops, which the pane is told, or the pane goes.
    pub(super) fn reconnect(&self, way: &mut Way, reason: String) -> Option<Attached> {
        let wakes = perilune_client::wake::global();
        // Counted from here, so a wake or Retry Now during a try counts after it.
        let mut seen = Seen {
            wakes: wakes.count(),
            nudges: self.nudge.count(),
        };
        let mut reason = reason;
        let mut failed = 0;
        let mut unresolved = None;
        loop {
            let next = Instant::now() + delay(failed, jitter());
            events::send(AppEvent::Reconnecting {
                pane: self.id,
                attempt: failed + 1,
                next,
                reason: reason.clone(),
            });
            match self.wait_to_retry(next, &wakes, &mut seen) {
                Waited::Released => {
                    self.went();
                    return None;
                }
                Waited::Woke => failed = 0,
                Waited::Due => {}
            }
            let err = match self.connect_remote(way.origin(), false) {
                Ok(attached) => return Some(attached),
                Err(err) => err,
            };
            if self.released.load(Ordering::Acquire) {
                self.went();
                return None;
            }
            let now = Instant::now();
            unresolved = match &err {
                ClientError::Remote(remote) if remote.name_unresolved() => unresolved.or(Some(now)),
                _ => None,
            };
            let decision = if way.learn(&err) {
                Next::Retry
            } else {
                after_failure(&err, &way.host, unresolved, now)
            };
            match decision {
                Next::Retry => {
                    failed += 1;
                    reason = err.to_string();
                }
                Next::Stop(why) => {
                    events::send(AppEvent::Disconnected {
                        pane: self.id,
                        reason: Some(why),
                    });
                    return None;
                }
            }
        }
    }

    /// The pane went while reconnecting, so the app can forget what it kept for it.
    fn went(&self) {
        events::send(AppEvent::Disconnected {
            pane: self.id,
            reason: None,
        });
    }

    /// Waits until `next`, or less on Retry Now, a wake or the pane going, counting each
    /// wake and Retry Now in `seen` once.
    fn wait_to_retry(&self, next: Instant, wakes: &Wakes, seen: &mut Seen) -> Waited {
        let mut nudges = self.nudge.lock();
        loop {
            if self.released.load(Ordering::Acquire) {
                return Waited::Released;
            }
            let woke = wakes.count();
            if woke != seen.wakes {
                seen.wakes = woke;
                return Waited::Woke;
            }
            let left = next.saturating_duration_since(Instant::now());
            if *nudges != seen.nudges {
                seen.nudges = *nudges;
                return Waited::Due;
            }
            if left.is_zero() {
                return Waited::Due;
            }
            nudges = self
                .nudge
                .nudged
                .wait_timeout(nudges, left.min(POLL))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_to_sixteen_seconds_then_stay_at_thirty() {
        let waits: Vec<u64> = (0..8).map(|failed| delay(failed, 0.0).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(delay(u32::MAX, 0.0), Duration::from_secs(30));
    }

    #[test]
    fn each_wait_is_spread_by_up_to_a_fifth() {
        assert_eq!(delay(5, 1.0), Duration::from_secs(36));
        assert_eq!(delay(5, -1.0), Duration::from_secs(24));
        assert_eq!(delay(5, 7.0), Duration::from_secs(36), "clamped");
        for _ in 0..100 {
            let spread = jitter();
            assert!((-1.0..=1.0).contains(&spread), "{spread}");
        }
    }

    fn remote(err: RemoteError) -> ClientError {
        ClientError::Remote(err)
    }

    #[test]
    fn retrying_stops_on_what_waiting_cannot_change() {
        let host: HostAlias = "devbox".parse().unwrap();
        let now = Instant::now();
        let id: SessionId = "abcdefgh".parse().unwrap();
        let gone = remote(RemoteError::NoSession {
            host: host.clone(),
            id,
        });
        assert_eq!(
            after_failure(&gone, &host, None, now),
            Next::Stop("the session ended on devbox while disconnected".into())
        );
        for stops in [
            RemoteError::Auth { host: host.clone() },
            RemoteError::HostKey { host: host.clone() },
            RemoteError::HostMissing { host: host.clone() },
            RemoteError::TooOld { host: host.clone() },
        ] {
            let err = remote(stops);
            assert!(
                matches!(after_failure(&err, &host, None, now), Next::Stop(_)),
                "{err}"
            );
        }
        for retries in [
            remote(RemoteError::Silent { host: host.clone() }),
            remote(RemoteError::Timeout { host: host.clone() }),
            ClientError::Closed,
        ] {
            assert_eq!(
                after_failure(&retries, &host, None, now),
                Next::Retry,
                "{retries}"
            );
        }
    }

    #[test]
    fn a_name_that_stays_unresolved_for_ten_minutes_awake_is_given_up() {
        let host: HostAlias = "devbox".parse().unwrap();
        let err = remote(RemoteError::Unreachable {
            host: host.clone(),
            said: "ssh: Could not resolve hostname devbox: Name or service not known".into(),
        });
        let since = Instant::now();
        let later = |secs| since + Duration::from_secs(secs);
        assert_eq!(
            after_failure(&err, &host, Some(since), later(599)),
            Next::Retry
        );
        assert!(matches!(
            after_failure(&err, &host, Some(since), later(600)),
            Next::Stop(_)
        ));
        let refused = remote(RemoteError::Unreachable {
            host: host.clone(),
            said: "ssh: connect to host devbox port 22: Connection refused".into(),
        });
        assert_eq!(
            after_failure(&refused, &host, Some(since), later(6000)),
            Next::Retry
        );
    }

    #[test]
    fn typing_is_held_whole_or_not_at_all() {
        let mut held = Held::default();
        held.hold(&vec![b'a'; MAX_HELD - 1]);
        held.hold(b"b");
        assert!(!held.dropped());
        let (typed, dropped) = held.take();
        assert_eq!((typed.len(), dropped), (MAX_HELD, false));
        assert!(typed.ends_with(b"ab"));

        held.hold(b"cat > notes.md <<EOF\r");
        held.hold(&vec![b'x'; MAX_HELD]);
        held.hold(b"EOF\r");
        assert!(held.dropped());
        assert_eq!(held.take(), (Vec::new(), true), "nothing with a gap in it");
        assert_eq!(held.take(), (Vec::new(), false));
    }
}
