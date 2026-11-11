//! What screen readers such as VoiceOver read: each window's tree of accessible nodes,
//! kept up to date once a reader asks for it. Until one does, nothing here does any work.

mod platform;

use std::collections::{HashMap, HashSet};

use iced::{Task, window};

use crate::app::{App, Message};

pub use platform::ATTACH_BEFORE_SHOWING;

#[derive(Debug, Clone)]
pub enum AccessEvent {
    /// A screen reader asked for `window`'s tree for the first time.
    Activated(window::Id),
}

#[derive(Debug, Default)]
pub struct A11y {
    /// The key each window's reader is kept under.
    keys: HashMap<window::Id, u64>,
    next_key: u64,
    /// Windows a screen reader has asked about.
    live: HashSet<window::Id>,
}

impl A11y {
    fn key_for(&mut self, window: window::Id) -> u64 {
        self.next_key += 1;
        self.keys.insert(window, self.next_key);
        self.next_key
    }
}

/// A window finished opening. Its reader is added before anything else runs, and a
/// window that opened hidden for it shows straight after, whatever came of that. A window
/// closed while it opened gets neither, as it is closing.
pub fn opened(app: &mut App, window: window::Id, then: Task<Message>) -> Task<Message> {
    if !app.windows.contains_key(&window) {
        return then;
    }
    let key = app.a11y.key_for(window);
    // The quick terminal opens hidden of its own accord, and shows once placed.
    let show = if ATTACH_BEFORE_SHOWING && !app.quick.is(window) {
        window::set_mode(window, window::Mode::Windowed)
    } else {
        Task::none()
    };
    platform::attach(window, key).chain(show).chain(then)
}

/// The window is closing: its reader goes with it.
pub fn closed(app: &mut App, window: window::Id) {
    app.a11y.live.remove(&window);
    if let Some(key) = app.a11y.keys.remove(&window) {
        platform::detach(key);
    }
}

/// The reader learns of focus even before a screen reader asks, so it starts out right.
pub fn window_focus(app: &App, window: window::Id, focused: bool) {
    if let Some(key) = app.a11y.keys.get(&window) {
        platform::focus(*key, focused);
    }
}

pub fn on_event(app: &mut App, event: AccessEvent) -> Task<Message> {
    match event {
        AccessEvent::Activated(window) => {
            if app.a11y.keys.contains_key(&window) {
                app.a11y.live.insert(window);
            }
        }
    }
    Task::none()
}
