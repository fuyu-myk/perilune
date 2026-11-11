//! Noticing that the machine slept. `Instant` stops while it sleeps on macOS and Linux and
//! the wall clock does not, so the wall clock running ahead means a sleep. Waiters are told
//! through a count and a condition variable, so a link checks itself and a pane waiting to
//! reconnect tries again at once.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// How far the wall clock must run ahead of `Instant` to count as a sleep.
const SLEEP_GAP: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// Time on a clock that runs on through sleep and never jumps: CLOCK_MONOTONIC on macOS,
/// CLOCK_BOOTTIME on Linux, where CLOCK_MONOTONIC stops during sleep.
pub fn since_boot() -> Duration {
    #[cfg(target_os = "linux")]
    let clock = rustix::time::ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    let clock = rustix::time::ClockId::Monotonic;
    let now = rustix::time::clock_gettime(clock);
    let seconds = u64::try_from(now.tv_sec).unwrap_or(0);
    let nanos = u32::try_from(now.tv_nsec).unwrap_or(0);
    Duration::new(seconds, nanos)
}

/// How many times the machine has woken, for waiters to notice.
#[derive(Default)]
pub struct Wakes {
    count: Mutex<u64>,
    woke: Condvar,
}

impl Wakes {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn count(&self) -> u64 {
        *self.lock()
    }

    /// Tells every waiter the machine woke.
    pub fn signal(&self) {
        *self.lock() += 1;
        self.woke.notify_all();
    }

    /// Waits until `deadline`, or until a wake after the `seen`th; true when it woke.
    pub fn wait(&self, seen: u64, deadline: Instant) -> bool {
        let mut count = self.lock();
        while *count == seen {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            count = self
                .woke
                .wait_timeout(count, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// This machine's wakes, watched from the first call on.
pub fn global() -> Arc<Wakes> {
    static WAKES: OnceLock<Arc<Wakes>> = OnceLock::new();
    Arc::clone(WAKES.get_or_init(|| {
        let wakes = Arc::new(Wakes::new());
        let watched = Arc::clone(&wakes);
        std::thread::spawn(move || watch(&watched));
        wakes
    }))
}

fn watch(wakes: &Wakes) {
    let mut before = (Instant::now(), SystemTime::now());
    loop {
        std::thread::sleep(CHECK_EVERY);
        let now = (Instant::now(), SystemTime::now());
        if slept(before, now) {
            wakes.signal();
        }
        before = now;
    }
}

/// Whether the machine slept between two readings of both clocks. A wall clock set back
/// counts as no time passing.
fn slept(before: (Instant, SystemTime), after: (Instant, SystemTime)) -> bool {
    let awake = after.0.saturating_duration_since(before.0);
    let wall = after.1.duration_since(before.1).unwrap_or_default();
    wall.saturating_sub(awake) > SLEEP_GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(awake: u64, wall: u64) -> ((Instant, SystemTime), (Instant, SystemTime)) {
        let start = (
            Instant::now(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(1000),
        );
        let end = (
            start.0 + Duration::from_secs(awake),
            start.1 + Duration::from_secs(wall),
        );
        (start, end)
    }

    #[test]
    fn the_wall_clock_running_ahead_means_a_sleep() {
        let (before, after) = readings(2, 2);
        assert!(!slept(before, after), "both clocks moved together");
        let (before, after) = readings(2, 6);
        assert!(!slept(before, after), "a small gap is drift");
        let (before, after) = readings(2, 3600);
        assert!(slept(before, after), "an hour passed on the wall only");
        let (before, mut after) = readings(2, 0);
        after.1 = before.1 - Duration::from_secs(60);
        assert!(!slept(before, after), "a clock set back is no sleep");
    }

    #[test]
    fn waiters_learn_of_a_wake_at_once() {
        let wakes = Arc::new(Wakes::new());
        let seen = wakes.count();
        assert!(!wakes.wait(seen, Instant::now() + Duration::from_millis(30)));
        let signalled = Arc::clone(&wakes);
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            signalled.signal();
        });
        assert!(wakes.wait(seen, Instant::now() + Duration::from_secs(10)));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            wakes.wait(seen, Instant::now()),
            "a wake already counted is seen"
        );
    }
}
