//! Whether a screen reader listens to any window, where readers can come and go: AT-SPI
//! wakes a window's adapter when one starts and puts it back to sleep when it quits.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use perilune_a11y::accesskit::{ActivationHandler, DeactivationHandler, TreeUpdate};

/// How many windows a screen reader listens to now.
#[derive(Debug)]
pub struct Listeners(AtomicUsize);

impl Listeners {
    pub const fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    pub fn any(&self) -> bool {
        self.0.load(Ordering::Acquire) > 0
    }

    /// Notes window `listened` as listened to, once however often it is told.
    fn start(&self, listened: &AtomicBool) {
        if !listened.swap(true, Ordering::AcqRel) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Notes window `listened` as no longer listened to.
    fn stop(&self, listened: &AtomicBool) {
        if listened.swap(false, Ordering::AcqRel) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// `activation` and `deactivation` for one window, counting it while a reader listens
    /// and until the adapter lets them go, on its own thread, as the window closes.
    pub fn wrap<A, D>(&'static self, activation: A, deactivation: D) -> (Counted<A>, Uncounted<D>) {
        let listened = Arc::new(AtomicBool::new(false));
        (
            Counted {
                inner: activation,
                listeners: self,
                listened: Arc::clone(&listened),
            },
            Uncounted {
                inner: deactivation,
                listeners: self,
                listened,
            },
        )
    }
}

/// A window's activation, counted before it is passed on, so the app hears of it with the
/// count already right.
pub struct Counted<A> {
    inner: A,
    listeners: &'static Listeners,
    listened: Arc<AtomicBool>,
}

impl<A: ActivationHandler> ActivationHandler for Counted<A> {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.listeners.start(&self.listened);
        self.inner.request_initial_tree()
    }
}

impl<A> Drop for Counted<A> {
    fn drop(&mut self) {
        self.listeners.stop(&self.listened);
    }
}

/// A window's deactivation, uncounted before it is passed on.
pub struct Uncounted<D> {
    inner: D,
    listeners: &'static Listeners,
    listened: Arc<AtomicBool>,
}

impl<D: DeactivationHandler> DeactivationHandler for Uncounted<D> {
    fn deactivate_accessibility(&mut self) {
        self.listeners.stop(&self.listened);
        self.inner.deactivate_accessibility();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// What the wrapped handlers saw, and whether a reader listened as they did.
    #[derive(Default)]
    struct Seen(Mutex<Vec<(&'static str, bool)>>);

    struct Activation(&'static Seen, &'static Listeners);
    impl ActivationHandler for Activation {
        fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
            self.0.0.lock().unwrap().push(("activated", self.1.any()));
            None
        }
    }

    struct Deactivation(&'static Seen, &'static Listeners);
    impl DeactivationHandler for Deactivation {
        fn deactivate_accessibility(&mut self) {
            self.0.0.lock().unwrap().push(("deactivated", self.1.any()));
        }
    }

    fn leak<T: Default>() -> &'static T {
        Box::leak(Box::default())
    }

    fn listeners() -> &'static Listeners {
        Box::leak(Box::new(Listeners::new()))
    }

    #[test]
    fn a_reader_is_counted_while_it_listens_and_the_app_hears_after() {
        let listeners = listeners();
        let seen: &'static Seen = leak();
        let (mut one, mut quiet) =
            listeners.wrap(Activation(seen, listeners), Deactivation(seen, listeners));
        let (mut two, mut two_quiet) =
            listeners.wrap(Activation(seen, listeners), Deactivation(seen, listeners));
        assert!(!listeners.any());
        one.request_initial_tree();
        one.request_initial_tree();
        two.request_initial_tree();
        quiet.deactivate_accessibility();
        assert!(listeners.any(), "the other window is still listened to");
        two_quiet.deactivate_accessibility();
        two_quiet.deactivate_accessibility();
        assert!(!listeners.any(), "counted once each, however often told");
        assert_eq!(
            *seen.0.lock().unwrap(),
            [
                ("activated", true),
                ("activated", true),
                ("activated", true),
                ("deactivated", true),
                ("deactivated", false),
                ("deactivated", false),
            ]
        );
        one.request_initial_tree();
        assert!(listeners.any(), "a reader that comes back is counted again");
    }

    #[test]
    fn a_window_closed_while_listened_to_is_no_longer_counted() {
        let listeners = listeners();
        let seen: &'static Seen = leak();
        let (mut activation, deactivation) =
            listeners.wrap(Activation(seen, listeners), Deactivation(seen, listeners));
        activation.request_initial_tree();
        drop(deactivation);
        assert!(listeners.any());
        drop(activation);
        assert!(!listeners.any(), "let go as the adapter goes");
    }
}
