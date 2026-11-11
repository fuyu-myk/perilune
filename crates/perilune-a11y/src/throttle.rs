//! Spacing in time for what a screen reader is told.

use std::time::{Duration, Instant};

/// Whether something happened lately: within `span` of the last time it was noted.
#[derive(Debug, Clone, Copy)]
pub struct Recent {
    span: Duration,
    at: Option<Instant>,
}

impl Recent {
    pub const fn new(span: Duration) -> Self {
        Self { span, at: None }
    }

    pub fn note(&mut self, now: Instant) {
        self.at = Some(now);
    }

    pub fn within(&self, now: Instant) -> bool {
        self.at
            .is_some_and(|at| now.saturating_duration_since(at) <= self.span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_holds_for_its_span_after_each_note() {
        let start = Instant::now();
        let mut recent = Recent::new(Duration::from_millis(500));
        assert!(!recent.within(start), "nothing noted yet");
        recent.note(start);
        assert!(recent.within(start + Duration::from_millis(500)));
        assert!(!recent.within(start + Duration::from_millis(501)));
        recent.note(start + Duration::from_secs(2));
        assert!(recent.within(start + Duration::from_secs(2)));
    }
}
