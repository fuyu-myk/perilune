//! A window's reader on each platform: adding it, sending it trees, and taking it away.
//! The reader calls back from inside the platform's own code, so those callbacks only
//! note that they were called and pass the news on as an event.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use iced::{Task, window};
#[cfg(target_os = "linux")]
use perilune_a11y::accesskit::DeactivationHandler;
use perilune_a11y::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
#[cfg(not(target_os = "linux"))]
use perilune_macos::access;

use super::{AccessEvent, AccessMessage};
use crate::app::Message;
use crate::events::{self, AppEvent};

#[cfg(target_os = "linux")]
use super::unix as access;

/// macOS can only add a reader to a window not yet on screen, so windows open hidden
/// there and show once it is added.
pub const ATTACH_BEFORE_SHOWING: bool = cfg!(target_os = "macos");

/// Adds a reader to `window` under `key`, saying so once it has run. Failing leaves the
/// window as it was, with a log line.
/// Each reader's flag that it was handed a placeholder since the app last sent a tree,
/// by key, so the next tree goes whole rather than as changes to one it no longer has.
static FRESH: LazyLock<Mutex<HashMap<u64, Arc<AtomicBool>>>> = LazyLock::new(Mutex::default);

fn fresh_flag(key: u64) -> Arc<AtomicBool> {
    let mut flags = FRESH.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(flags.entry(key).or_default())
}

/// Whether the reader under `key` was handed a placeholder since this was last asked.
/// Asked inside the tree a reader is sent, where the reader cannot be activated anew.
pub fn take_fresh(key: u64) -> bool {
    fresh_flag(key).swap(false, Ordering::AcqRel)
}

pub fn attach(window: window::Id, key: u64) -> Task<Message> {
    let attached = move |()| Message::Access(AccessMessage::Attached(window, key));
    #[cfg(not(target_os = "linux"))]
    let task = window::run(window, move |handle| {
        let activation = Activation::new(window, fresh_flag(key));
        let actions = Actions { window };
        if let Err(err) = access::attach(&handle, key, activation, actions) {
            eprintln!("perilune: screen readers cannot read this window: {err}");
        }
    });
    // AT-SPI needs nothing of the window itself.
    #[cfg(target_os = "linux")]
    let task = {
        let activation = Activation::new(window, fresh_flag(key));
        let deactivation = Deactivation {
            window,
            asked: Arc::clone(&activation.asked),
        };
        if let Err(err) = access::attach(key, activation, Actions { window }, deactivation) {
            eprintln!("perilune: screen readers cannot read this window: {err}");
        }
        Task::done(())
    };
    task.map(attached)
}

pub fn update(key: u64, build: impl FnOnce() -> TreeUpdate) {
    if let Err(err) = access::update(key, build) {
        eprintln!("perilune: could not update what screen readers see: {err}");
    }
}

pub fn focus(key: u64, focused: bool) {
    if let Err(err) = access::focus(key, focused) {
        eprintln!("perilune: could not tell screen readers about focus: {err}");
    }
}

/// News each time VoiceOver turns on or off, as events, until the watch is dropped. On
/// Linux each window's reader says when one starts and stops listening instead.
#[cfg(target_os = "linux")]
pub fn watch_voiceover() -> Option<perilune_macos::voiceover::VoiceOverWatch> {
    None
}

/// News each time VoiceOver turns on or off, as events, until the watch is dropped.
#[cfg(not(target_os = "linux"))]
pub fn watch_voiceover() -> Option<perilune_macos::voiceover::VoiceOverWatch> {
    perilune_macos::voiceover::watch_voiceover(|| {
        events::send(AppEvent::Access(AccessEvent::VoiceOverChanged));
    })
    .inspect_err(|err| eprintln!("perilune: VoiceOver turning off will go unnoticed: {err}"))
    .ok()
}

/// Whether a screen reader listens: VoiceOver on macOS, any reader of a window on Linux.
pub fn voiceover_on() -> bool {
    #[cfg(target_os = "linux")]
    return access::listening();
    #[cfg(not(target_os = "linux"))]
    return perilune_macos::voiceover::voiceover_on();
}

pub fn detach(key: u64) {
    FRESH
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key);
    if let Err(err) = access::detach(key) {
        eprintln!("perilune: could not take a window's reader away: {err}");
    }
}

/// Hands a screen reader the placeholder at once, and asks the app for the real tree.
struct Activation {
    window: window::Id,
    /// Whether the app was asked, which a reader that stops listening undoes, so the app
    /// hears of the next one.
    asked: Arc<AtomicBool>,
    /// Set with each placeholder handed over, for the next tree to go whole.
    fresh: Arc<AtomicBool>,
}

impl Activation {
    fn new(window: window::Id, fresh: Arc<AtomicBool>) -> Self {
        Self {
            window,
            asked: Arc::new(AtomicBool::new(false)),
            fresh,
        }
    }
}

/// A reader stopped listening: the app stops building the window's tree, and hears of
/// the next reader to come.
#[cfg(target_os = "linux")]
struct Deactivation {
    window: window::Id,
    asked: Arc<AtomicBool>,
}

#[cfg(target_os = "linux")]
impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        self.asked.store(false, Ordering::Release);
        events::send(AppEvent::Access(AccessEvent::Deactivated(self.window)));
    }
}

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.fresh.store(true, Ordering::Release);
        if !self.asked.swap(true, Ordering::AcqRel) {
            events::send(AppEvent::Access(AccessEvent::Activated(self.window)));
        }
        Some(perilune_a11y::placeholder())
    }
}

/// Passes a screen reader's requests on as events, to be done in turn like any other.
struct Actions {
    window: window::Id,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        events::send(AppEvent::Access(AccessEvent::Action(self.window, request)));
    }
}

#[cfg(test)]
mod tests {
    use perilune_a11y::accesskit::Role;

    use super::*;

    #[test]
    fn activation_hands_over_the_placeholder_window_and_asks_for_the_tree_once() {
        let fresh = Arc::new(AtomicBool::new(false));
        let mut activation = Activation::new(window::Id::unique(), Arc::clone(&fresh));
        let tree = activation.request_initial_tree().expect("a tree at once");
        let root = tree.tree.as_ref().expect("a whole tree").root;
        let (_, window) = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == root)
            .expect("the root is sent");
        assert_eq!(window.role(), Role::Window);
        assert_eq!(tree.focus, root);
        assert!(activation.asked.load(Ordering::Acquire));
        assert!(fresh.load(Ordering::Acquire), "the next tree goes whole");
        assert_eq!(
            activation
                .request_initial_tree()
                .map(|again| again.nodes.len()),
            Some(1),
            "asked again, it hands over the same"
        );
    }
}
