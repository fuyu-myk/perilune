use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Hands one value from a worker thread to a caller that may give up waiting for it.
pub(crate) struct Slot<T> {
    value: Mutex<Option<T>>,
    filled: Condvar,
}

impl<T> Slot<T> {
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
            filled: Condvar::new(),
        }
    }

    pub fn fill(&self, value: T) {
        *self.lock() = Some(value);
        self.filled.notify_all();
    }

    /// The value, or `None` if it did not arrive by `deadline`.
    pub fn wait_until(&self, deadline: Instant) -> Option<T> {
        let mut value = self.lock();
        loop {
            if let Some(value) = value.take() {
                return Some(value);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            value = self
                .filled
                .wait_timeout(value, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<T>> {
        self.value.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn values_arrive_across_threads() {
        let slot = Arc::new(Slot::new());
        let filler = Arc::clone(&slot);
        thread::spawn(move || filler.fill(7));
        let soon = Instant::now() + Duration::from_secs(5);
        assert_eq!(slot.wait_until(soon), Some(7));
    }

    #[test]
    fn waiting_gives_up_at_the_deadline() {
        let slot: Slot<u8> = Slot::new();
        let started = Instant::now();
        assert_eq!(slot.wait_until(started + Duration::from_millis(20)), None);
        assert!(started.elapsed() >= Duration::from_millis(20));
    }
}
