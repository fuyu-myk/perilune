//! What screen readers such as VoiceOver read: each window's tree of accessible nodes.
//! Until an assistive app asks for a window's tree, nothing here does any work: the hooks
//! the app calls check one flag and return. Once one has asked, whether a screen reader
//! or any other app reading the accessibility tree, that window's tree follows its
//! focused pane for as long as the window is open.

mod pane;
mod platform;
mod speak;
#[cfg(test)]
mod tests;
mod tree;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::{Subscription, Task, keyboard, time, window};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;
use perilune_a11y::text::Runs;
use perilune_a11y::throttle::Recent;

use crate::app::{App, Message};
use crate::pane::PaneId;
use pane::PaneText;
use perilune_a11y::accesskit::{Node, NodeId};
use perilune_proto::CommandRecord;
use tree::Scene;

pub use platform::ATTACH_BEFORE_SHOWING;

/// How often trees catch up with changes, at most.
const TICK: Duration = Duration::from_millis(100);
/// How long after a key, or a command ending, the caret follows the cursor.
const CARET_FOLLOWS: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub enum AccessEvent {
    /// A screen reader asked for `window`'s tree for the first time.
    Activated(window::Id),
}

#[derive(Debug, Clone)]
pub enum AccessMessage {
    /// Time to send what changed.
    Tick,
    /// The reader for `window` was added under the key.
    Attached(window::Id, u64),
}

#[derive(Debug)]
pub struct A11y {
    /// The key each window's reader is kept under.
    keys: HashMap<window::Id, u64>,
    next_key: u64,
    /// Windows a screen reader has asked about.
    live: HashMap<window::Id, Live>,
    /// A focused pane may have changed since the trees were last sent.
    dirty: bool,
    /// Keys typed or commands ended lately, while carets follow cursors.
    moved: Recent,
    /// The last announcement's number; each is a node of its own.
    announced: u64,
}

impl Default for A11y {
    fn default() -> Self {
        Self {
            keys: HashMap::new(),
            next_key: 0,
            live: HashMap::new(),
            dirty: false,
            moved: Recent::new(CARET_FOLLOWS),
            announced: 0,
        }
    }
}

impl A11y {
    /// Whether a screen reader listens to any window.
    pub fn on(&self) -> bool {
        !self.live.is_empty()
    }

    fn key_for(&mut self, window: window::Id) -> u64 {
        self.next_key += 1;
        self.keys.insert(window, self.next_key);
        self.next_key
    }
}

/// A window a screen reader listens to.
#[derive(Debug, Default)]
struct Live {
    /// What it was last sent.
    cache: TreeCache,
    /// The focused pane's text, kept while that pane stays focused.
    text: Option<(PaneId, PaneText)>,
    /// What the tree was last built from, besides the focused pane's text.
    scene: Option<Scene>,
    /// The latest announcement, kept until the next replaces it.
    announcement: Option<(NodeId, Node)>,
}

impl Live {
    fn reads(&self) -> Option<PaneId> {
        focused_pane(self.scene.as_ref())
    }
}

fn focused_pane(scene: Option<&Scene>) -> Option<PaneId> {
    scene?.focused.as_ref().map(|placed| placed.pane)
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
                app.a11y.live.insert(window, Live::default());
                push(app, window);
            }
        }
    }
    Task::none()
}

pub fn on_message(app: &mut App, message: AccessMessage) -> Task<Message> {
    match message {
        AccessMessage::Tick => {
            app.a11y.dirty = false;
            let windows: Vec<window::Id> = app.a11y.live.keys().copied().collect();
            for window in windows {
                push(app, window);
            }
        }
        // A window closed before its reader was added leaves it to be taken away here.
        AccessMessage::Attached(window, key) => {
            if app.a11y.keys.get(&window) != Some(&key) {
                platform::detach(key);
            }
        }
    }
    Task::none()
}

/// Trees catch up on a timer, only while one may be behind.
pub fn subscription(app: &App) -> Subscription<Message> {
    if app.a11y.on() && app.a11y.dirty {
        time::every(TICK).map(|_| Message::Access(AccessMessage::Tick))
    } else {
        Subscription::none()
    }
}

/// Before a message is handled: keys let the caret follow the cursor for a moment.
pub fn note(app: &mut App, message: &Message) {
    if !app.a11y.on() {
        return;
    }
    let typed = matches!(
        message,
        Message::Keyboard(_, keyboard::Event::KeyPressed { .. })
            | Message::TypeText(..)
            | Message::Paste(..)
    );
    if typed {
        app.a11y.moved.note(Instant::now());
    }
}

/// After a message is handled: a window whose focused pane changed is sent its tree at
/// once, and one whose title, layout or names changed on the next tick.
pub fn follow(app: &mut App) {
    if !app.a11y.on() {
        return;
    }
    let windows: Vec<window::Id> = app.a11y.live.keys().copied().collect();
    for window in windows {
        let now = tree::scene(app, window);
        let Some(live) = app.a11y.live.get(&window) else {
            continue;
        };
        if live.reads() != focused_pane(now.as_ref()) {
            push(app, window);
        } else if live.scene != now {
            app.a11y.dirty = true;
        }
    }
}

/// Output reached `pane`; only a pane a screen reader is reading matters.
pub fn dirty(app: &mut App, pane: PaneId) {
    if !app.a11y.on() {
        return;
    }
    let read = app
        .a11y
        .live
        .values()
        .any(|live| live.reads() == Some(pane));
    if read {
        app.a11y.dirty = true;
    }
}

/// A command ended in `pane`: the caret may follow its cursor again, and a screen reader
/// in view of the pane hears how it went, from the session's record alone.
pub fn finished(app: &mut App, pane: PaneId, record: &CommandRecord) {
    if !app.a11y.on() {
        return;
    }
    app.a11y.moved.note(Instant::now());
    let Some(window) = crate::workspace::window_of(app.windows.iter(), pane) else {
        return;
    };
    let Some(state) = app.windows.get(&window) else {
        return;
    };
    let body = app.body_bounds(window, state);
    let Some(heard) = speak::heard(state, body, pane) else {
        return;
    };
    let Some(live) = app.a11y.live.get_mut(&window) else {
        return;
    };
    app.a11y.announced += 1;
    let words = speak::words(heard, record);
    live.announcement = Some((
        ids::announcement(app.a11y.announced),
        perilune_a11y::speech::announcement(&words),
    ));
    push(app, window);
}

/// Builds `window`'s tree and sends what changed. The cache only changes inside the
/// reader's call, which skips it when nothing listens, so the two never disagree.
fn push(app: &mut App, window: window::Id) {
    let Some(key) = app.a11y.keys.get(&window).copied() else {
        return;
    };
    let Some(mut live) = app.a11y.live.remove(&window) else {
        return;
    };
    let scene = tree::scene(app, window);
    if let Some(scene) = &scene {
        let follow = app.a11y.moved.within(Instant::now());
        let runs = refresh_text(app, &mut live.text, scene.focused.as_ref(), follow);
        let built = tree::build(scene, runs, live.announcement.as_ref());
        let cache = &mut live.cache;
        platform::update(key, move || {
            cache.update(ids::WINDOW, built.focus, built.nodes)
        });
    }
    live.scene = scene;
    app.a11y.live.insert(window, live);
}

/// The focused pane's runs, read again where they may have changed.
fn refresh_text<'a>(
    app: &App,
    kept: &'a mut Option<(PaneId, PaneText)>,
    focused: Option<&tree::Placed>,
    follow: bool,
) -> &'a Runs {
    static NONE: Runs = Runs {
        nodes: Vec::new(),
        caret: None,
    };
    let Some(placed) = focused else {
        *kept = None;
        return &NONE;
    };
    let mut text = match kept.take() {
        Some((pane, text)) if pane == placed.pane => text,
        _ => PaneText::default(),
    };
    if let Some(pane) = app.panes.get(&placed.pane) {
        text.refresh(pane, placed.grid, follow);
    }
    &kept.insert((placed.pane, text)).1.runs
}
