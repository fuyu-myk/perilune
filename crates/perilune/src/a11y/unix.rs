//! The reader screen readers such as Orca use on Linux: AccessKit's AT-SPI adapter, one
//! per window, kept by a key the app chooses. It reaches the session bus on a thread of
//! its own and calls its handlers from there. Without a session bus it simply never
//! wakes. Window positions are not given, which Wayland keeps from apps anyway.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use accesskit_unix::Adapter;
use perilune_a11y::accesskit::{ActionHandler, ActivationHandler, DeactivationHandler, TreeUpdate};

use super::listening::Listeners;

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("the window already has a reader")]
    Attached,
}

static ADAPTERS: LazyLock<Mutex<HashMap<u64, Adapter>>> = LazyLock::new(Mutex::default);
static LISTENERS: Listeners = Listeners::new();

fn adapters() -> MutexGuard<'static, HashMap<u64, Adapter>> {
    ADAPTERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds a reader for the window `key` names. `activation` hands a reader its first tree,
/// `actions` takes what it asks, and `deactivation` hears it stop listening; all three
/// are called on the adapter's own thread.
pub fn attach(
    key: u64,
    activation: impl ActivationHandler + Send + 'static,
    actions: impl ActionHandler + Send + 'static,
    deactivation: impl DeactivationHandler + Send + 'static,
) -> Result<(), AccessError> {
    let mut adapters = adapters();
    if adapters.contains_key(&key) {
        return Err(AccessError::Attached);
    }
    let (activation, deactivation) = LISTENERS.wrap(activation, deactivation);
    adapters.insert(key, Adapter::new(activation, actions, deactivation));
    Ok(())
}

/// Sends the tree `build` makes, which it is asked for only while a reader listens.
pub fn update(key: u64, build: impl FnOnce() -> TreeUpdate) -> Result<(), AccessError> {
    if let Some(adapter) = adapters().get_mut(&key) {
        adapter.update_if_active(build);
    }
    Ok(())
}

/// Tells the reader whether its window has the keyboard.
pub fn focus(key: u64, focused: bool) -> Result<(), AccessError> {
    if let Some(adapter) = adapters().get_mut(&key) {
        adapter.update_window_focus_state(focused);
    }
    Ok(())
}

/// Takes the reader away. Its window stops counting as listened to once the adapter's
/// thread lets its handlers go, after anything it was still doing.
pub fn detach(key: u64) -> Result<(), AccessError> {
    let removed = adapters().remove(&key);
    // Dropped outside the registry's lock.
    drop(removed);
    Ok(())
}

/// Whether a screen reader listens to any window.
pub fn listening() -> bool {
    LISTENERS.any()
}

#[cfg(test)]
mod tests {
    use perilune_a11y::accesskit::ActionRequest;

    use super::*;

    struct Quiet;
    impl ActivationHandler for Quiet {
        fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
            None
        }
    }
    impl ActionHandler for Quiet {
        fn do_action(&mut self, _request: ActionRequest) {}
    }
    impl DeactivationHandler for Quiet {
        fn deactivate_accessibility(&mut self) {}
    }

    /// No test here has a reader listening, so trees are never asked for.
    #[test]
    fn a_window_has_one_reader_until_it_is_taken_away() {
        let key = u64::MAX - 7;
        attach(key, Quiet, Quiet, Quiet).expect("a reader");
        assert!(matches!(
            attach(key, Quiet, Quiet, Quiet),
            Err(AccessError::Attached)
        ));
        update(key, || unreachable!("no reader listens")).expect("nothing to send");
        focus(key, true).expect("focus noted");
        detach(key).expect("taken away");
        attach(key, Quiet, Quiet, Quiet).expect("a new reader once the old one went");
        detach(key).expect("taken away");
        assert!(!listening());
    }
}
