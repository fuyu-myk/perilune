//! Bringing a remote pane back when its link drops: when to try again, when to stop, and
//! taking its session back only from the pane's own lost link.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use perilune_client::wake::Wakes;
use perilune_client::{
    ClientError, Connection, RemoteError, SessionReceiver, SessionSender, SshSettings,
};
use perilune_proto::{AttachRequest, HostAlias, OwnerToken, ProxyHello, ProxyRequest, SessionId};

use super::reader::{Attached, Reader};
use super::remote::RemoteOrigin;
use crate::events::{self, AppEvent};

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
    /// Another client took up the session since, so only Reattach takes it back.
    Elsewhere,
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
        ClientError::Taken => Next::Elsewhere,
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

/// What a pane's buttons ask of its reader: Retry Now and Reconnect try at once, while
/// Reattach alone takes the session from another client, so no other press can.
#[derive(Default)]
pub struct Nudge {
    asks: Mutex<Asks>,
    nudged: Condvar,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Asks {
    retries: u64,
    reattaches: u64,
}

impl Nudge {
    fn lock(&self) -> MutexGuard<'_, Asks> {
        self.asks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asks(&self) -> Asks {
        *self.lock()
    }

    pub fn retry(&self) {
        self.lock().retries += 1;
        self.nudged.notify_all();
    }

    pub fn reattach(&self) {
        self.lock().reattaches += 1;
        self.nudged.notify_all();
    }
}

/// The wakes and presses already acted on.
struct Seen {
    wakes: u64,
    asks: Asks,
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
    /// The pane's token as its session's owner, so coming back takes the session over only
    /// from the pane's own lost link. None once its host proves older than owners.
    owner: Option<OwnerToken>,
    /// Whether the next attach takes the session from whoever has it: the first, when a
    /// program in the host's own session asked for it by id, and the one after Reattach.
    take: bool,
    /// Whether the first attach takes the session when nobody has it attached: one
    /// opened by name, or restored, with a token its host has not seen, as no lost link
    /// of this pane's can be told from another client that left.
    take_if_free: bool,
}

impl Way {
    pub(super) fn new(remote: &RemoteOrigin) -> Self {
        Self {
            host: remote.host.clone(),
            shared: remote.ssh.clone(),
            ssh: remote.ssh.clone(),
            request: remote.request.clone(),
            timeouts: 0,
            owner: remote.owner,
            // A pane restored at launch comes back only from its own lost link, a layout's
            // named session attached elsewhere waits for Reattach, and a new session has
            // nobody else to take it from.
            take: matches!(remote.request, ProxyRequest::Attach { or_spawn: None, .. }),
            take_if_free: !remote.known_owner
                && matches!(
                    remote.request,
                    ProxyRequest::Open { .. }
                        | ProxyRequest::Attach {
                            or_spawn: Some(_),
                            ..
                        }
                ),
        }
    }

    /// Once a session shows, coming back means attaching it, or learning it has ended.
    pub(super) fn shown(&mut self, id: SessionId) {
        self.request = ProxyRequest::Attach { id, or_spawn: None };
    }

    /// Starts ssh and the proxy at the far end, asking it for the pane's session.
    pub(super) fn reach(&self) -> Result<(Connection, ProxyHello), ClientError> {
        Connection::remote(&self.ssh, &self.host, self.request.clone())
    }

    /// Attaches the session as the pane's owner, if its host knows owners.
    pub(super) fn attach(
        &mut self,
        connection: Connection,
        request: AttachRequest,
    ) -> Result<(SessionSender, SessionReceiver), ClientError> {
        let take = self.take_for(connection.info().attached);
        match self.owner {
            Some(owner) => connection.attach_as(request, owner, take),
            None => connection.attach(request),
        }
    }

    /// Whether this attach takes the session over: once asked, it is used up, whatever
    /// comes of it, so only Reattach asks again.
    fn take_now(&mut self) -> bool {
        std::mem::take(&mut self.take)
    }

    /// Whether this attach takes the session over, which is attached elsewhere or not.
    fn take_for(&mut self, attached: bool) -> bool {
        let free = std::mem::take(&mut self.take_if_free) && !attached;
        self.take_now() || free
    }

    /// The session's host ended the connection rather than answer an owner, as hosts from
    /// before owners do. A session keeps its host, so from now on it is attached plainly.
    pub(super) fn without_owners(&mut self) {
        self.owner = None;
    }

    /// After a full master connection, handshakes that keep timing out, or a link that
    /// went silent, this pane goes without the master. Should the host then want keys only
    /// the master had, which a host with passwords or a second factor does, it goes back to
    /// the master; true then, as the try is worth making again whatever the error said.
    pub(super) fn learn(&mut self, err: &ClientError) -> bool {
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
        // A link that went silent may have gone through a master that has died.
        let silent = matches!(remote, RemoteError::Silent { .. });
        if silent || remote.shared_connection_refused() || self.timeouts >= TIMEOUTS_BEFORE_ALONE {
            self.ssh = self.shared.alone();
        }
        false
    }
}

/// What a pane does once its first try failed.
#[derive(Debug, PartialEq, Eq)]
enum First {
    /// Another client has the session, so the pane waits for Reattach.
    Reattach,
    /// A pane coming back after a relaunch keeps trying.
    Retry,
    /// A new pane says why; one a program opened is dropped when its session is not there.
    Fail,
}

fn first_step(next: &Next, comes_back: bool) -> First {
    match next {
        Next::Elsewhere => First::Reattach,
        Next::Retry if comes_back => First::Retry,
        _ => First::Fail,
    }
}

/// How a remote pane lost its session.
pub(super) enum Lost {
    /// Its link dropped, saying why.
    Link(String),
    /// Another client attached the session, so only Reattach takes it back.
    Elsewhere,
}

/// The tries since the pane last had its session, or since Reconnect or Reattach.
#[derive(Default)]
struct Tries {
    failed: u32,
    /// When the host's name began failing to resolve, in this unbroken run of such tries.
    unresolved: Option<Instant>,
    /// Why the last one failed.
    reason: String,
}

impl Tries {
    /// What follows `err`, a failed try along `way`, counting it if it is retried.
    fn judge(&mut self, way: &mut Way, err: &ClientError, now: Instant) -> Next {
        self.unresolved = match err {
            ClientError::Remote(remote) if remote.name_unresolved() => {
                self.unresolved.or(Some(now))
            }
            _ => None,
        };
        let next = if way.learn(err) {
            Next::Retry
        } else {
            after_failure(err, &way.host, self.unresolved, now)
        };
        if next == Next::Retry {
            self.failed += 1;
            self.reason = err.to_string();
        }
        next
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
            match self.connect_remote(way, false) {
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
        let comes_back = matches!(
            way.request,
            ProxyRequest::Attach {
                or_spawn: Some(_),
                ..
            }
        );
        let next = after_failure(&err, &way.host, None, Instant::now());
        match first_step(&next, comes_back) {
            First::Reattach => self.reconnect(way, Lost::Elsewhere),
            First::Retry => self.reconnect(way, Lost::Link(err.to_string())),
            First::Fail => {
                events::send(AppEvent::Failed {
                    pane: self.id,
                    error: err.to_string(),
                });
                None
            }
        }
    }

    /// Tries `way` again and again, waiting longer each time, until the session is back
    /// or the pane goes. When retrying stops, or another client has the session, the
    /// pane is told and waits for Reconnect or Reattach.
    pub(super) fn reconnect(&self, way: &mut Way, lost: Lost) -> Option<Attached> {
        let wakes = perilune_client::wake::global();
        // Counted from here, so a wake or Retry Now during a try counts after it.
        let mut seen = Seen {
            wakes: wakes.count(),
            asks: self.nudge.asks(),
        };
        let mut tries = Tries::default();
        let mut wait = match lost {
            Lost::Link(reason) => {
                tries.reason = reason;
                true
            }
            Lost::Elsewhere => {
                self.until_asked(way, Next::Elsewhere, &mut tries, &mut seen)?;
                false
            }
        };
        loop {
            if wait {
                let next = Instant::now() + delay(tries.failed, jitter());
                self.say_reconnecting(&tries, next);
                match self.wait_to_retry(next, &wakes, &mut seen) {
                    Waited::Released => {
                        self.went();
                        return None;
                    }
                    // Every pane on a host wakes at once, so each waits its own short
                    // while, and sshd's limit on new connections turns none away.
                    Waited::Woke => {
                        tries.failed = 0;
                        continue;
                    }
                    Waited::Due => {}
                }
            }
            self.say_reconnecting(&tries, Instant::now());
            let err = match self.connect_remote(way, false) {
                Ok(attached) => return Some(attached),
                Err(err) => err,
            };
            if self.released.load(Ordering::Acquire) {
                self.went();
                return None;
            }
            wait = match tries.judge(way, &err, Instant::now()) {
                Next::Retry => true,
                stopped => {
                    self.until_asked(way, stopped, &mut tries, &mut seen)?;
                    false
                }
            };
        }
    }

    /// Tells the pane retrying stopped, or that another client has its session, and waits
    /// for Reconnect or Reattach; None when the pane goes first.
    fn until_asked(
        &self,
        way: &mut Way,
        stopped: Next,
        tries: &mut Tries,
        seen: &mut Seen,
    ) -> Option<()> {
        let reattach = stopped == Next::Elsewhere;
        let (event, resumed) = match stopped {
            Next::Retry => return Some(()),
            Next::Stop(why) => {
                let event = AppEvent::Disconnected {
                    pane: self.id,
                    reason: Some(why),
                };
                (event, "trying again as asked")
            }
            Next::Elsewhere => (AppEvent::Taken { pane: self.id }, "taking the session back"),
        };
        // Only a press made once the pane says so counts.
        seen.asks = self.nudge.asks();
        events::send(event);
        if !self.wait_to_reconnect(seen, reattach) {
            self.went();
            return None;
        }
        way.take |= reattach;
        *tries = Tries {
            reason: resumed.to_owned(),
            ..Tries::default()
        };
        Some(())
    }

    fn say_reconnecting(&self, tries: &Tries, next: Instant) {
        events::send(AppEvent::Reconnecting {
            pane: self.id,
            attempt: tries.failed + 1,
            next,
            reason: tries.reason.clone(),
        });
    }

    /// Waits for Reconnect, or Reattach when `reattach`; false when the pane goes.
    fn wait_to_reconnect(&self, seen: &mut Seen, reattach: bool) -> bool {
        let mut asks = self.nudge.lock();
        loop {
            if self.released.load(Ordering::Acquire) {
                return false;
            }
            let pressed = if reattach {
                asks.reattaches != seen.asks.reattaches
            } else {
                asks.retries != seen.asks.retries
            };
            if pressed {
                seen.asks = *asks;
                return true;
            }
            asks = self
                .nudge
                .nudged
                .wait_timeout(asks, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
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
        let mut asks = self.nudge.lock();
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
            if asks.retries != seen.asks.retries {
                seen.asks = *asks;
                return Waited::Due;
            }
            if left.is_zero() {
                return Waited::Due;
            }
            asks = self
                .nudge
                .nudged
                .wait_timeout(asks, left.min(POLL))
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

    fn way(request: ProxyRequest) -> Way {
        way_known(request, true)
    }

    fn way_known(request: ProxyRequest, known_owner: bool) -> Way {
        let host: HostAlias = "devbox".parse().unwrap();
        Way::new(&RemoteOrigin {
            ssh: SshSettings::new(&perilune_config::RemoteConfig::default(), &host),
            host,
            request,
            owner: perilune_proto::OwnerToken::random().ok(),
            known_owner,
        })
    }

    fn restored() -> ProxyRequest {
        ProxyRequest::Attach {
            id: SessionId::random(),
            or_spawn: Some(perilune_proto::RemoteSpawn {
                cwd: None,
                name: None,
                typed_command: None,
                size: perilune_proto::WinSize::cells(80, 24),
                scrollback: 100,
                colors: None,
            }),
        }
    }

    #[test]
    fn a_session_taken_up_elsewhere_waits_for_reattach() {
        let host: HostAlias = "devbox".parse().unwrap();
        let now = Instant::now();
        assert_eq!(
            after_failure(&ClientError::Taken, &host, None, now),
            Next::Elsewhere
        );
        let mut tries = Tries::default();
        assert_eq!(
            tries.judge(&mut way(restored()), &ClientError::Taken, now),
            Next::Elsewhere
        );
        assert_eq!(tries.failed, 0, "not a failed try");
    }

    #[test]
    fn only_an_asked_for_session_and_reattach_take_it_over_and_only_once() {
        let mut back = way(restored());
        assert!(
            !back.take_now(),
            "a pane restored at launch comes from its own link alone"
        );
        let open = ProxyRequest::Open {
            name: "api".parse().unwrap(),
            spawn: perilune_proto::RemoteSpawn {
                cwd: None,
                name: None,
                typed_command: None,
                size: perilune_proto::WinSize::cells(80, 24),
                scrollback: 100,
                colors: None,
            },
        };
        assert!(
            !way(open).take_now(),
            "a layout's named session waits for Reattach"
        );
        let id = SessionId::random();
        let mut opened = way(ProxyRequest::Attach { id, or_spawn: None });
        assert!(
            opened.take_now(),
            "a session its host's program asked for by id"
        );
        assert!(!opened.take_now(), "the next try takes nothing over");
        back.take = true;
        assert!(back.take_now());
        assert!(
            !back.take_now(),
            "Reattach counts for one try, whatever came of it"
        );
        back.without_owners();
        assert!(
            back.owner.is_none(),
            "a host from before owners is attached plainly"
        );
    }

    #[test]
    fn a_new_token_takes_a_session_only_while_nobody_has_it() {
        let mut opened = way_known(open_api(), false);
        assert!(
            opened.take_for(false),
            "the layout's session, left detached"
        );
        assert!(!opened.take_for(false), "only on the first try");
        assert!(
            !way_known(open_api(), false).take_for(true),
            "attached elsewhere"
        );
        assert!(
            way_known(restored(), false).take_for(false),
            "restored from before tokens"
        );
        assert!(
            !way_known(restored(), true).take_for(false),
            "restored with its token, it comes back from its own link alone"
        );
    }

    fn open_api() -> ProxyRequest {
        ProxyRequest::Open {
            name: "api".parse().unwrap(),
            spawn: perilune_proto::RemoteSpawn {
                cwd: None,
                name: None,
                typed_command: None,
                size: perilune_proto::WinSize::cells(80, 24),
                scrollback: 100,
                colors: None,
            },
        }
    }

    #[test]
    fn a_first_try_that_finds_the_session_taken_waits_for_reattach() {
        assert_eq!(first_step(&Next::Elsewhere, true), First::Reattach);
        assert_eq!(first_step(&Next::Elsewhere, false), First::Reattach);
        assert_eq!(first_step(&Next::Retry, true), First::Retry);
        assert_eq!(first_step(&Next::Retry, false), First::Fail);
        assert_eq!(first_step(&Next::Stop("gone".into()), true), First::Fail);
    }

    #[test]
    fn a_silent_link_tries_next_without_the_master_connection() {
        let mut way = way(restored());
        let host = way.host.clone();
        let mut tries = Tries::default();
        let silent = remote(RemoteError::Silent { host });
        assert_eq!(tries.judge(&mut way, &silent, Instant::now()), Next::Retry);
        assert_eq!(way.ssh, way.shared.alone());
        assert_eq!(
            (tries.failed, tries.reason.as_str()),
            (1, silent.to_string().as_str())
        );
    }
}
