//! What screen readers such as VoiceOver read: each window's tree of accessible nodes.
//! Until an assistive app asks for a window's tree, nothing here does any work: the hooks
//! the app calls check one flag and return. Once one has asked, whether a screen reader
//! or any other app reading the accessibility tree, that window's tree follows its tabs
//! and panes: always while VoiceOver or Switch Control is on, otherwise for a while after
//! an app last asked or acted.

mod actions;
mod extras;
mod focus;
mod overlays;
mod pane;
mod platform;
mod scene;
mod selection;
mod speak;
#[cfg(test)]
mod tests;
mod tree;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::{Subscription, Task, keyboard, time, window};
use perilune_a11y::accesskit::{ActionRequest, Node, NodeId};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;

use crate::app::{App, Message};
use crate::events::AppEvent;
use crate::marks::LastCommand;
use crate::pane::PaneId;
use pane::PaneText;
use scene::Scene;

pub use platform::ATTACH_BEFORE_SHOWING;

/// How often trees catch up with changes, at most, for VoiceOver or Switch Control.
const TICK: Duration = Duration::from_millis(100);
/// How often for other assistive apps, such as Voice Control or Zoom, which need the tree
/// fresh but nothing said.
const LIGHT_TICK: Duration = Duration::from_secs(1);
/// How long trees keep up for other assistive apps after one last asked for a window,
/// acted in one, or VoiceOver or Switch Control turned off. Window managers and launchers
/// ask too, and nothing tells when an app stops reading; after this, trees rest until
/// one of those happens again.
const LIGHT_IDLE: Duration = Duration::from_secs(10 * 60);
/// Announcements are at least this far apart; a newer one waiting replaces an older.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(1);
/// How long after focus moves an announcement waits: a screen reader says where focus
/// went, a click's included, and that would cut the announcement short. Focus moving
/// this soon after one went out cuts that one short, so it is said again.
const FOCUS_SETTLES: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub enum AccessEvent {
    /// A screen reader asked for `window`'s tree for the first time.
    Activated(window::Id),
    /// A screen reader asked for something to be done in `window`.
    Action(window::Id, ActionRequest),
    /// VoiceOver or Switch Control turned on or off; how they stand now is read here, on
    /// the main thread, as news from AppKit's threads can come out of order.
    VoiceOverChanged,
}

#[derive(Debug, Clone)]
pub enum AccessMessage {
    /// Time to send what changed.
    Tick,
    /// The reader for `window` was added under the key.
    Attached(window::Id, u64),
}

#[derive(Default)]
pub struct A11y {
    /// VoiceOver or Switch Control is on: trees keep up ten times a second and endings
    /// and lines are said. Otherwise trees keep up once a second for whatever assistive
    /// app asked, saying nothing.
    full: bool,
    /// News of VoiceOver or Switch Control turning on or off, from the first tree asked
    /// for on.
    voiceover: Option<perilune_macos::voiceover::VoiceOverWatch>,
    /// The key each window's reader is kept under.
    keys: HashMap<window::Id, u64>,
    next_key: u64,
    /// Windows a screen reader has asked about.
    reading: HashMap<window::Id, Reading>,
    /// A pane in view may have changed since the trees were last sent.
    dirty: bool,
    /// A message since the last look may have changed a window's tabs or layout.
    check: bool,
    /// Which panes' carets follow their cursors.
    carets: pane::Carets,
    /// The last announcement's number; each is a node of its own.
    announced: u64,
    /// When the last announcement went out.
    announced_at: Option<Instant>,
    /// When an assistive app last asked for a window, acted in one, or the mode changed.
    asked_at: Option<Instant>,
}

impl A11y {
    /// Whether a screen reader listens to any window.
    pub fn on(&self) -> bool {
        !self.reading.is_empty()
    }

    /// Whether trees keep up now: always for VoiceOver or Switch Control, and for a while
    /// after another assistive app last asked or acted.
    fn keeping_up(&self, now: Instant) -> bool {
        self.full
            || self
                .asked_at
                .is_some_and(|at| now.saturating_duration_since(at) < LIGHT_IDLE)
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
    /// Endings last said, and when, to say once more should focus moving cut them short.
    said: Option<(Instant, speak::Pending)>,
    /// What waits to be said: endings gathered, or the latest words.
    pending: Option<speak::Pending>,
    /// The node focus was last sent on, and when it last moved, which a screen reader
    /// says and an announcement waits for.
    focus_sent: Option<NodeId>,
    focus_moved_at: Option<Instant>,
    /// Where focus last landed of its own accord, and when that moved: a move the user
    /// made, not one to a pane's text area or an ending's status.
    landed: Option<NodeId>,
    landed_at: Option<Instant>,
    /// How focus lands on a pane.
    style: focus::Style,
    /// When a key was last typed at the focused pane.
    typed: Option<Instant>,
    /// An ending holding focus.
    held: Option<focus::Held>,
    /// New lines said as they come, where there are no marks.
    lines: speak::Lines,
    /// The notice and each pane card's news last said, so each is said once.
    heard_notice: Option<String>,
    heard_cards: HashMap<PaneId, String>,
    /// Which commands' endings each pane in view has said.
    endings: speak::Endings,
}

impl Reading {
    fn focus(&self) -> Option<PaneId> {
        self.scene.as_ref().and_then(|scene| scene.focused)
    }

    fn shows(&self, pane: PaneId) -> bool {
        self.scene.as_ref().is_some_and(|scene| scene.shows(pane))
    }

    /// After a change of mode: what was said or waited to be said is old news, and so is
    /// the notice and the cards that show now. What the tree was last sent, and the
    /// panes' text, still hold.
    fn resume(&mut self) {
        self.pending = None;
        self.said = None;
        self.lines = speak::Lines::default();
        let extras = self.scene.as_ref().map(|scene| &scene.extras);
        self.heard_notice = extras
            .and_then(|extras| extras.notice.as_ref())
            .map(|notice| notice.text.clone());
        self.heard_cards = extras
            .map(|extras| {
                extras
                    .cards
                    .iter()
                    .map(|card| (card.pane, card.news.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.endings = speak::Endings::default();
    }

    /// Commands that ended, said with any endings still waiting.
    fn announce_endings(&mut self, sequence: u64, ended: Vec<(PaneId, LastCommand)>) {
        let mut all = match self.pending.take() {
            Some(speak::Pending {
                saying: speak::Saying::Endings(waiting),
                ..
            }) => waiting,
            _ => Vec::new(),
        };
        all.extend(ended);
        self.pending = Some(speak::Pending {
            sequence,
            saying: speak::Saying::Endings(all),
            again: false,
        });
    }

    /// New lines or news, in place of any waiting.
    fn announce_words(&mut self, sequence: u64, words: String) {
        self.pending = Some(speak::Pending {
            sequence,
            saying: speak::Saying::Words(words),
            again: false,
        });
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
            if !app.a11y.keys.contains_key(&window) {
                return Task::none();
            }
            if app.a11y.voiceover.is_none() {
                app.a11y.voiceover = platform::watch_voiceover();
            }
            app.a11y.asked_at = Some(Instant::now());
            // The mode first, so the new window is sent its tree once.
            switch_mode(app, platform::voiceover_on());
            let reading = Reading {
                style: focus::style(),
                ..Reading::default()
            };
            app.a11y.reading.insert(window, reading);
            push(app, window);
            Task::none()
        }
        AccessEvent::VoiceOverChanged => {
            switch_mode(app, platform::voiceover_on());
            Task::none()
        }
        AccessEvent::Action(window, request) => {
            app.a11y.asked_at = Some(Instant::now());
            app.a11y.dirty = true;
            actions::perform(app, window, &request)
        }
    }
}

/// VoiceOver or Switch Control came or went. What was waiting to be said, and how lines
/// stood, is old news either way, so every window starts afresh rather than say it all
/// at once; what each was last sent, and its panes' text, still hold.
fn switch_mode(app: &mut App, full: bool) {
    if app.a11y.full == full {
        return;
    }
    app.a11y.full = full;
    app.a11y.asked_at = Some(Instant::now());
    let windows: Vec<window::Id> = app.a11y.reading.keys().copied().collect();
    for window in windows {
        if let Some(reading) = app.a11y.reading.get_mut(&window) {
            reading.resume();
        }
        push(app, window);
    }
}

pub fn on_message(app: &mut App, message: AccessMessage) -> Task<Message> {
    match message {
        AccessMessage::Tick => {
            app.a11y.dirty = false;
            let open = &app.panes;
            app.a11y.carets.retain(|pane| open.contains_key(&pane));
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
    if app.a11y.on() && app.a11y.dirty && app.a11y.keeping_up(Instant::now()) {
        let every = if app.a11y.full { TICK } else { LIGHT_TICK };
        time::every(every).map(|_| Message::Access(AccessMessage::Tick))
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
    // Keys that reach a pane's shell: not modifiers alone, as VoiceOver's Control is, nor
    // shortcuts, nor keys a prompt over the window or the files sidebar takes.
    let typed_at = match message {
        Message::Keyboard(window, keyboard::Event::KeyPressed { key, modifiers, .. })
            if !modifiers.logo() && !is_modifier(key) && !app.overlays.contains_key(window) =>
        {
            app.windows
                .get(window)
                .filter(|state| !state.files.as_ref().is_some_and(|files| files.focused))
                .and_then(crate::workspace::WindowState::focused_pane)
        }
        Message::TypeText(pane, _) | Message::Paste(pane, _) => Some(*pane),
        _ => None,
    };
    if let Some(pane) = typed_at {
        app.a11y.carets.typed(pane, Instant::now());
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
            | Message::TabPointer(_, crate::tab_drag::TabPointer::Moved(_))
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

fn is_modifier(key: &keyboard::Key) -> bool {
    use keyboard::key::Named;
    matches!(
        key,
        keyboard::Key::Named(
            Named::Control
                | Named::Shift
                | Named::Alt
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::CapsLock
                | Named::Fn
        )
    )
}

/// After a message that may have changed a window's tabs or layout: a window whose
/// focused pane changed is sent its tree at once, and one whose title, tabs or layout
/// changed on the next tick.
pub fn follow(app: &mut App) {
    if !app.a11y.on()
        || !std::mem::take(&mut app.a11y.check)
        || !app.a11y.keeping_up(Instant::now())
    {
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

/// The session said a command ended in `pane`: its caret alone may follow its cursor
/// again, and the trees catch up, where its pane's own marks say whether it really ended.
pub fn finished(app: &mut App, pane: PaneId) {
    if !app.a11y.on() {
        return;
    }
    app.a11y.carets.moves(pane, Instant::now());
    app.a11y.dirty = true;
}

/// Commands that ended in the panes heard in `scene` since they were last looked at,
/// as their own marks say: the shell plugin's keyed end, which output cannot print.
fn endings(app: &App, reading: &mut Reading, scene: &Scene) -> Vec<(PaneId, LastCommand)> {
    let mut ended = Vec::new();
    for placed in scene.panes() {
        let last = app
            .panes
            .get(&placed.pane)
            .and_then(|pane| pane.marks().last_ended());
        if let Some(command) = reading.endings.take(placed.pane, last)
            && speak::heard(scene, placed.pane).is_some()
        {
            ended.push((placed.pane, command));
        }
    }
    reading.endings.retain(|pane| scene.shows(pane));
    ended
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
        // Lines are said only in the focused pane of the window with the keyboard, and
        // nothing is said at all but for VoiceOver or Switch Control.
        let full = app.a11y.full;
        let said = scene
            .focused
            .filter(|pane| full && scene.keyboard && scene.shows(*pane));
        for pane in refresh_texts(app, &mut reading.texts, scene, now, said) {
            app.a11y.carets.changed(pane);
        }
        let ended = if full {
            endings(app, &mut reading, scene)
        } else {
            Vec::new()
        };
        if !ended.is_empty() {
            app.a11y.announced += 1;
            reading.announce_endings(app.a11y.announced, ended);
        }
        let text = said.and_then(|pane| reading.texts.get(&pane));
        let screen = text.and_then(|text| text.screen.as_ref());
        let block = text.and_then(|text| text.block);
        let limit = app.config.session.scrollback;
        // Lines wait while a command ending waits, rather than take its place.
        let ending = reading
            .pending
            .as_ref()
            .is_some_and(speak::Pending::is_ending);
        if full && !ending {
            let lines = reading.lines.look(said, block, screen, limit, now);
            let news = scene.keyboard.then(|| news(&mut reading, scene)).flatten();
            let words: Vec<String> = [news, lines].into_iter().flatten().collect();
            if !words.is_empty() {
                app.a11y.announced += 1;
                reading.announce_words(app.a11y.announced, words.join("\n"));
            }
        }
        reading.typed = scene
            .focused
            .and_then(|pane| app.a11y.carets.typed_at(pane));
        let announced_at = app.a11y.announced_at;
        let announced = deliver(&mut reading, scene, now, announced_at, |cache, built| {
            platform::update(key, move || {
                cache.update(ids::WINDOW, built.focus, built.nodes)
            });
        });
        if announced {
            app.a11y.announced_at = Some(now);
        }
        // Lines or an announcement still to say, or one to take away, need another tick.
        let more = reading.lines.waiting()
            || reading.pending.is_some()
            || reading.announcement.is_some()
            || reading.held.is_some();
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
    // What shows as a reader first looks is not news.
    let first = reading.scene.is_none();
    let extras = &scene.extras;
    let mut said = Vec::new();
    let notice = extras.notice.as_ref().map(|notice| notice.text.clone());
    if notice.is_some() && notice != reading.heard_notice && !first {
        said.extend(notice.clone());
    }
    reading.heard_notice = notice;
    reading
        .heard_cards
        .retain(|pane, _| extras.cards.iter().any(|card| card.pane == *pane));
    for card in &extras.cards {
        if reading.heard_cards.get(&card.pane) != Some(&card.news) {
            reading.heard_cards.insert(card.pane, card.news.clone());
            if !first {
                said.push(card.news.clone());
            }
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
/// waiting announcement follows in an update of its own, so it is raised after the caret
/// and text changes it would otherwise come before, which a screen reader would read over
/// it. It waits a second after the one `announced_at`, and until focus has stayed put
/// a moment, however focus moved: what a screen reader says of focus moving would cut it
/// short too, so endings focus moved soon after are said once more unless something
/// newer waits. Endings are worded for where focus is as they go out. In the hold style
/// an ending does not wait for focus: it takes focus as a status, and hands it back after
/// a moment or a key. Returns whether one went out.
fn deliver(
    reading: &mut Reading,
    scene: &Scene,
    now: Instant,
    announced_at: Option<Instant>,
    mut send: impl FnMut(&mut TreeCache, tree::Built),
) -> bool {
    reading.announcement = None;
    let grouped = reading.style == focus::Style::Group;
    let mut built = tree::build_as(scene, &reading.texts, None, grouped);
    let natural = built.focus;
    // The first focus sent is where a screen reader starts, not a move.
    if reading
        .landed
        .replace(natural)
        .is_some_and(|landed| landed != natural)
    {
        reading.landed_at = Some(now);
        reading.held = None;
        let cut = reading
            .said
            .take()
            .filter(|(at, _)| now.saturating_duration_since(*at) < FOCUS_SETTLES);
        if reading.pending.is_none() {
            reading.pending = cut.map(|(_, said)| said);
        }
    }
    let typed_after = |at: Instant| reading.typed.is_some_and(|typed| typed > at);
    if reading.held.as_ref().is_some_and(|held| {
        now.saturating_duration_since(held.since) >= focus::HOLD || typed_after(held.since)
    }) {
        reading.held = None;
    }
    let typed = reading
        .typed
        .is_some_and(|typed| reading.landed_at.is_none_or(|at| typed > at));
    let placed = focus::place(reading.style, natural, typed);
    if let Some(held) = &reading.held {
        built = tree::build_as(scene, &reading.texts, Some(&held.status), grouped);
        built.focus = held.status.0;
        send_tree(reading, built, now, &mut send);
        return false;
    }
    built.focus = placed;
    send_tree(reading, built, now, &mut send);
    let since = |at: Option<Instant>, wait: Duration| {
        at.is_none_or(|at| now.saturating_duration_since(at) >= wait)
    };
    if !since(announced_at, ANNOUNCE_EVERY) {
        return false;
    }
    let settled = since(reading.focus_moved_at, FOCUS_SETTLES);
    let hold = reading.style == focus::Style::Hold
        && reading
            .pending
            .as_ref()
            .is_some_and(speak::Pending::is_ending);
    if !settled && !hold {
        return false;
    }
    let Some(next) = reading.pending.take() else {
        return false;
    };
    let Some((words, live)) = next.words(scene) else {
        return false;
    };
    reading.said = (next.is_ending() && !next.again).then(|| {
        let again = speak::Pending {
            again: true,
            ..next.clone()
        };
        (now, again)
    });
    let id = ids::announcement(next.sequence);
    if !settled {
        let status = focus::status(id, &words);
        let mut built = tree::build_as(scene, &reading.texts, Some(&status), grouped);
        built.focus = id;
        reading.held = Some(focus::Held { since: now, status });
        send_tree(reading, built, now, &mut send);
        return true;
    }
    let node = (id, perilune_a11y::speech::announcement(&words, live));
    let mut built = tree::build_as(scene, &reading.texts, Some(&node), grouped);
    built.focus = placed;
    reading.announcement = Some(node);
    send_tree(reading, built, now, &mut send);
    true
}

/// Sends a tree, noting when the focus a screen reader is told of moves.
fn send_tree(
    reading: &mut Reading,
    built: tree::Built,
    now: Instant,
    send: &mut impl FnMut(&mut TreeCache, tree::Built),
) {
    if reading
        .focus_sent
        .replace(built.focus)
        .is_some_and(|sent| sent != built.focus)
    {
        reading.focus_moved_at = Some(now);
    }
    send(&mut reading.cache, built);
}

/// Reads again the text of each pane in view where it may have changed, forgetting panes
/// gone from view. Only a pane typed at, or whose command ended, has its caret follow its
/// cursor, so nothing in another pane moves a screen reader along. The pane whose new
/// lines are said keeps its screen as text too. Returns the panes whose screen changed.
fn refresh_texts(
    app: &App,
    texts: &mut HashMap<PaneId, PaneText>,
    scene: &Scene,
    now: Instant,
    said: Option<PaneId>,
) -> Vec<PaneId> {
    texts.retain(|pane, _| scene.shows(*pane));
    let mut changed = Vec::new();
    for placed in scene.panes() {
        let Some(pane) = app.panes.get(&placed.pane) else {
            continue;
        };
        let look = pane::Look {
            follow: app.a11y.carets.follows(placed.pane, now),
            lines: said == Some(placed.pane),
            typed: app.a11y.carets.typed_at(placed.pane),
            now,
        };
        if texts
            .entry(placed.pane)
            .or_default()
            .refresh(pane, placed.grid, look)
        {
            changed.push(placed.pane);
        }
    }
    changed
}
