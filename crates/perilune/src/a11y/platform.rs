//! A window's reader on each platform: adding it, sending it trees, and taking it away.
//! The reader calls back from inside the platform's own code, so those callbacks only
//! note that they were called and pass the news on as an event.

use std::sync::atomic::{AtomicBool, Ordering};

use iced::{Task, window};
use perilune_a11y::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};

use super::{AccessEvent, AccessMessage};
use crate::app::Message;
use crate::events::{self, AppEvent};

/// macOS can only add a reader to a window not yet on screen, so windows open hidden
/// there and show once it is added.
pub const ATTACH_BEFORE_SHOWING: bool = cfg!(target_os = "macos");

/// Adds a reader to `window` under `key`, saying so once it has run. Failing leaves the
/// window as it was, with a log line.
pub fn attach(window: window::Id, key: u64) -> Task<Message> {
    window::run(window, move |handle| {
        let activation = Activation::new(window);
        let actions = Actions { window };
        if let Err(err) = perilune_macos::access::attach(&handle, key, activation, actions) {
            eprintln!("perilune: screen readers cannot read this window: {err}");
        }
    })
    .map(move |()| Message::Access(AccessMessage::Attached(window, key)))
}

pub fn update(key: u64, build: impl FnOnce() -> TreeUpdate) {
    if let Err(err) = perilune_macos::access::update(key, build) {
        eprintln!("perilune: could not update what screen readers see: {err}");
    }
}

pub fn focus(key: u64, focused: bool) {
    if let Err(err) = perilune_macos::access::focus(key, focused) {
        eprintln!("perilune: could not tell screen readers about focus: {err}");
    }
}

/// News each time VoiceOver turns on or off, as events, until the watch is dropped.
pub fn watch_voiceover() -> Option<perilune_macos::voiceover::VoiceOverWatch> {
    perilune_macos::voiceover::watch_voiceover(|| {
        events::send(AppEvent::Access(AccessEvent::VoiceOverChanged));
    })
    .inspect_err(|err| eprintln!("perilune: VoiceOver turning off will go unnoticed: {err}"))
    .ok()
}

pub fn voiceover_on() -> bool {
    perilune_macos::voiceover::voiceover_on()
}

pub fn detach(key: u64) {
    if let Err(err) = perilune_macos::access::detach(key) {
        eprintln!("perilune: could not take a window's reader away: {err}");
    }
}

/// Hands a screen reader the placeholder at once, and asks the app for the real tree.
struct Activation {
    window: window::Id,
    asked: AtomicBool,
}

impl Activation {
    fn new(window: window::Id) -> Self {
        Self {
            window,
            asked: AtomicBool::new(false),
        }
    }
}

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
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
        let mut activation = Activation::new(window::Id::unique());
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
        assert_eq!(
            activation
                .request_initial_tree()
                .map(|again| again.nodes.len()),
            Some(1),
            "asked again, it hands over the same"
        );
    }
}
