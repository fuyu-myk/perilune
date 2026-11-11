//! What screen readers such as VoiceOver read: each window's tree of accessible nodes.
//! Until an assistive app asks for a window's tree, nothing here does any work: the hooks
//! the app calls check one flag and return. Once one has asked, whether a screen reader
//! or any other app reading the accessibility tree, that window's tree follows its tabs
//! and panes for as long as the window is open.

mod actions;
mod extras;
mod overlays;
mod pane;
mod platform;
mod scene;
mod speak;
#[cfg(test)]
mod tests;
mod tree;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::{Subscription, Task, keyboard, time, window};
use perilune_a11y::accesskit::{ActionRequest, Live, Node, NodeId};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;
use perilune_a11y::throttle::Recent;
use perilune_proto::CommandRecord;

use crate::app::{App, Message};
use crate::events::AppEvent;
use crate::pane::PaneId;
use pane::PaneText;
use scene::Scene;

pub use platform::ATTACH_BEFORE_SHOWING;

/// How often trees catch up with changes, at most.
const TICK: Duration = Duration::from_millis(100);
/// How long after a key, or a command ending, the caret follows the cursor.
const CARET_FOLLOWS: Duration = Duration::from_millis(500);
/// Announcements are at least this far apart; a newer one waiting replaces an older.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub enum AccessEvent {
    /// A screen reader asked for `window`'s tree for the first time.
    Activated(window::Id),
    /// A screen reader asked for something to be done in `window`.
    Action(window::Id, ActionRequest),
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
    reading: HashMap<window::Id, Reading>,
    /// A pane in view may have changed since the trees were last sent.
    dirty: bool,
    /// A message since the last look may have changed a window's tabs or layout.
    check: bool,
    /// Keys typed or commands ended lately, while carets follow cursors.
    moved: Recent,
    /// A key was typed and the focused pane's screen has not changed since, so its caret
    /// follows the cursor whenever it does.
    awaiting: bool,
    /// The last announcement's number; each is a node of its own.
    announced: u64,
    /// When the last announcement went out.
    announced_at: Option<Instant>,
    /// The block each pane's command ending was last said for.
    said: HashMap<PaneId, u64>,
}

impl Default for A11y {
    fn default() -> Self {
        Self {
            keys: HashMap::new(),
            next_key: 0,
            reading: HashMap::new(),
            dirty: false,
            check: false,
            moved: Recent::new(CARET_FOLLOWS),
            awaiting: false,
            announced: 0,
            announced_at: None,
            said: HashMap::new(),
        }
    }
}

impl A11y {
    /// Whether a screen reader listens to any window.
    pub fn on(&self) -> bool {
        !self.reading.is_empty()
    }

    fn key_for(&mut self, window: window::Id) -> u64 {
        self.next_key += 1;
        self.keys.insert(window, self.next_key);
        self.next_key
    }
}

/// A window a screen reader reads.
#[derive(Debug, Default)]
struct Reading {
    /// What it was last sent.
    cache: TreeCache,
    /// Each pane in view's text, kept while it stays in view.
    texts: HashMap<PaneId, PaneText>,
    /// What the tree was last built from, besides the panes' text.
    scene: Option<Scene>,
    /// The announcement last sent, taken away with the next update.
    announcement: Option<(NodeId, Node)>,
    /// The latest announcement waiting to go out.
    pending: Option<(NodeId, Node)>,
    /// New lines said as they come, where there are no marks.
    lines: speak::Lines,
    /// The notice and each pane card's news last said, so each is said once.
    heard_notice: Option<String>,
    heard_cards: HashMap<PaneId, String>,
}

impl Reading {
    fn focus(&self) -> Option<PaneId> {
        self.scene.as_ref().and_then(|scene| scene.focused)
    }

    fn shows(&self, pane: PaneId) -> bool {
        self.scene.as_ref().is_some_and(|scene| scene.shows(pane))
    }

    fn announce(&mut self, sequence: u64, words: &str, live: Live) {
        self.pending = Some((
            ids::announcement(sequence),
            perilune_a11y::speech::announcement(words, live),
        ));
    }
}

/// A window finished opening. Its reader is added before anything else runs, `before`
/// readies the window, and a window that opened hidden for the reader shows after both,
/// whatever came of them. A window closed while it opened is closed again, as the close
/// may have come before the window was made.
pub fn opened(
    app: &mut App,
    window: window::Id,
    before: Task<Message>,
    then: Task<Message>,
) -> Task<Message> {
    if !app.windows.contains_key(&window) {
        return then.chain(window::close(window));
    }
    let key = app.a11y.key_for(window);
    // The quick terminal opens hidden of its own accord, and shows once placed.
    let show = if ATTACH_BEFORE_SHOWING && !app.quick.is(window) {
        window::set_mode(window, window::Mode::Windowed)
    } else {
        Task::none()
    };
    platform::attach(window, key)
        .chain(before)
        .chain(show)
        .chain(then)
}

/// The window is closing: its reader goes with it.
pub fn closed(app: &mut App, window: window::Id) {
    app.a11y.reading.remove(&window);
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
                app.a11y.reading.insert(window, Reading::default());
                push(app, window);
            }
            Task::none()
        }
        AccessEvent::Action(window, request) => actions::perform(app, window, &request),
    }
}

pub fn on_message(app: &mut App, message: AccessMessage) -> Task<Message> {
    match message {
        AccessMessage::Tick => {
            app.a11y.dirty = false;
            let windows: Vec<window::Id> = app.a11y.reading.keys().copied().collect();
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

/// Before a message is handled. Keys let the caret follow the cursor, and Return marks the
/// line typed, not to be said again. Keys, the pointer, folds, search and actions can
/// change a screen with no output, so the trees catch up after them, and anything but
/// the most frequent messages may change a window's tabs or layout.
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
        app.a11y.awaiting = true;
    }
    let changes_screens = matches!(
        message,
        Message::Pointer(..)
            | Message::Block(..)
            | Message::Overlay(..)
            | Message::Action(..)
            | Message::Event(AppEvent::Menu(_))
    );
    if typed || changes_screens {
        app.a11y.dirty = true;
    }
    let frequent = matches!(
        message,
        Message::Event(AppEvent::Dirty(_))
            | Message::Pointer(..)
            | Message::PointerLeft(_)
            | Message::TabPointer(..)
            | Message::Blink
            | Message::Redraw
            | Message::AgentsTick
            | Message::Access(AccessMessage::Tick)
    );
    if !frequent {
        app.a11y.check = true;
    }
    if let Message::Keyboard(
        window,
        keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Enter),
            ..
        },
    ) = message
        && !app.overlays.contains_key(window)
        && let Some(reading) = app.a11y.reading.get_mut(window)
    {
        // Return in the palette or a rename box types nothing at the shell.
        reading.lines.returned = true;
    }
}

/// After a message that may have changed a window's tabs or layout: a window whose
/// focused pane changed is sent its tree at once, and one whose title, tabs or layout
/// changed on the next tick.
pub fn follow(app: &mut App) {
    if !app.a11y.on() || !std::mem::take(&mut app.a11y.check) {
        return;
    }
    let windows: Vec<window::Id> = app.a11y.reading.keys().copied().collect();
    for window in windows {
        let now = scene::scene(app, window);
        let Some(reading) = app.a11y.reading.get(&window) else {
            continue;
        };
        if reading.focus() != now.as_ref().and_then(|scene| scene.focused) {
            push(app, window);
        } else if reading.scene != now {
            app.a11y.dirty = true;
        }
    }
}

/// Output reached `pane`; only a pane a screen reader can see matters.
pub fn dirty(app: &mut App, pane: PaneId) {
    if !app.a11y.on() {
        return;
    }
    if app.a11y.reading.values().any(|reading| reading.shows(pane)) {
        app.a11y.dirty = true;
    }
}

/// A command ended in `pane`. When the pane's own marks trusted it, a screen reader in
/// view of the pane hears how it went, assertively, so the prompt coming back cannot
/// cut it short, and the caret may follow the cursor again. It goes out on a tick,
/// however fast ends are claimed.
pub fn finished(app: &mut App, pane: PaneId, record: &CommandRecord) {
    if !app.a11y.on() {
        return;
    }
    let last = app
        .panes
        .get(&pane)
        .and_then(|pane| pane.marks().last_command());
    let last = last.as_ref().map(|last| (last.block, last.name.as_deref()));
    let Some(block) = speak::trusted(record, last, app.a11y.said.get(&pane).copied()) else {
        return;
    };
    app.a11y.said.retain(|said, _| app.panes.contains_key(said));
    app.a11y.said.insert(pane, block);
    app.a11y.moved.note(Instant::now());
    app.a11y.awaiting = true;
    app.a11y.dirty = true;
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
    let Some(reading) = app.a11y.reading.get_mut(&window) else {
        return;
    };
    app.a11y.announced += 1;
    let words = speak::words(heard, record);
    reading.announce(app.a11y.announced, &words, Live::Assertive);
}

/// Builds `window`'s tree and sends what changed. The cache only changes inside the
/// reader's call, which skips it when nothing listens, so the two never disagree.
fn push(app: &mut App, window: window::Id) {
    let Some(key) = app.a11y.keys.get(&window).copied() else {
        return;
    };
    let Some(mut reading) = app.a11y.reading.remove(&window) else {
        return;
    };
    let scene = scene::scene(app, window);
    if let Some(scene) = &scene {
        let now = Instant::now();
        let follow = app.a11y.awaiting || app.a11y.moved.within(now);
        // Lines are said only in the focused pane of the window with the keyboard.
        let said = scene
            .focused
            .filter(|pane| scene.keyboard && scene.shows(*pane));
        if refresh_texts(app, &mut reading.texts, scene, follow, said) {
            app.a11y.awaiting = false;
        }
        let screen = said
            .and_then(|pane| reading.texts.get(&pane))
            .and_then(|text| text.screen.as_ref());
        let limit = app.config.session.scrollback;
        // Lines wait while a command ending waits, rather than take its place.
        let ending = reading
            .pending
            .as_ref()
            .is_some_and(|(_, node)| node.live() == Some(Live::Assertive));
        if !ending {
            let lines = reading.lines.look(said, screen, limit, now);
            let news = scene.keyboard.then(|| news(&mut reading, scene)).flatten();
            let words: Vec<String> = [news, lines].into_iter().flatten().collect();
            if !words.is_empty() {
                app.a11y.announced += 1;
                reading.announce(app.a11y.announced, &words.join("\n"), Live::Polite);
            }
        }
        let due = app
            .a11y
            .announced_at
            .is_none_or(|at| now.saturating_duration_since(at) >= ANNOUNCE_EVERY);
        let announced = deliver(&mut reading, scene, due, |cache, built| {
            platform::update(key, move || {
                cache.update(ids::WINDOW, built.focus, built.nodes)
            });
        });
        if announced {
            app.a11y.announced_at = Some(now);
        }
        // Lines or an announcement still to say, or one to take away, need another tick.
        let more =
            reading.lines.waiting() || reading.pending.is_some() || reading.announcement.is_some();
        if more {
            app.a11y.dirty = true;
        }
    }
    reading.scene = scene;
    app.a11y.reading.insert(window, reading);
}

/// A notice that appeared, and pane cards whose news changed, said once each. A card's
/// countdown is not news.
fn news(reading: &mut Reading, scene: &Scene) -> Option<String> {
    let extras = &scene.extras;
    let mut said = Vec::new();
    let notice = extras.notice.as_ref().map(|notice| notice.text.clone());
    if notice.is_some() && notice != reading.heard_notice {
        said.extend(notice.clone());
    }
    reading.heard_notice = notice;
    reading
        .heard_cards
        .retain(|pane, _| extras.cards.iter().any(|card| card.pane == *pane));
    for card in &extras.cards {
        if reading.heard_cards.get(&card.pane) != Some(&card.news) {
            reading.heard_cards.insert(card.pane, card.news.clone());
            said.push(card.news.clone());
        }
    }
    (!said.is_empty()).then(|| {
        said.iter()
            .map(|words| perilune_a11y::speech::sanitise(words))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Sends `scene`'s tree through `send`, taking away the announcement sent last time. A
/// waiting announcement, once `due`, follows in an update of its own, so it is raised
/// after the caret and text changes it would otherwise come before, which a screen reader
/// would read over it. Returns whether one went out.
fn deliver(
    reading: &mut Reading,
    scene: &Scene,
    due: bool,
    mut send: impl FnMut(&mut TreeCache, tree::Built),
) -> bool {
    reading.announcement = None;
    send(&mut reading.cache, tree::build(scene, &reading.texts, None));
    if !due {
        return false;
    }
    let Some(next) = reading.pending.take() else {
        return false;
    };
    let built = tree::build(scene, &reading.texts, Some(&next));
    reading.announcement = Some(next);
    send(&mut reading.cache, built);
    true
}

/// Reads again the text of each pane in view where it may have changed, forgetting panes
/// gone from view. The pane whose new lines are said keeps its screen as text too.
/// Returns whether the focused pane's screen changed.
fn refresh_texts(
    app: &App,
    texts: &mut HashMap<PaneId, PaneText>,
    scene: &Scene,
    follow: bool,
    said: Option<PaneId>,
) -> bool {
    texts.retain(|pane, _| scene.shows(*pane));
    let mut focused_changed = false;
    for placed in scene.panes() {
        let Some(pane) = app.panes.get(&placed.pane) else {
            continue;
        };
        let lines = said == Some(placed.pane);
        let changed =
            texts
                .entry(placed.pane)
                .or_default()
                .refresh(pane, placed.grid, follow, lines);
        if scene.focused == Some(placed.pane) {
            focused_changed = changed;
        }
    }
    focused_changed
}
