//! The quick terminal: a window that drops down from the top of the screen on a global
//! shortcut, over whatever app is in front, and goes away on the same shortcut or once
//! something else takes the keyboard. Its tabs are ordinary sessions, saved with the
//! layout apart from the other windows.

use std::time::{Duration, Instant};

use iced::{Rectangle, Size, Task, window};
use perilune_proto::SessionId;

use crate::app::{App, Message};
use crate::hotkey::GlobalShortcut;
use crate::layout::capture;
use crate::workspace::WindowState;

/// On X11 the shortcut's own key grab takes the keyboard from the window just before the
/// shortcut arrives, which must not bring the window straight back.
const GRAB_GRACE: Duration = Duration::from_millis(250);
/// How long after showing the window it is placed and focused once more, for window
/// managers that ignore both until a window is on screen.
const SETTLE_DELAY: Duration = Duration::from_millis(150);

/// Where the quick terminal stands between its window and the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Hidden,
    /// Its window is being made, to show once open.
    Opening,
    /// Asked onto the screen, waiting for the keyboard.
    Showing,
    /// On screen with the keyboard.
    Focused,
}

/// What the app should do with the quick terminal's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Make the window; it shows once open.
    Open,
    /// Put it at the top of the screen and give it the keyboard.
    Show(window::Id),
    /// Take it off the screen. With `refocus`, the app in front before gets the keyboard
    /// back; without, something else already took it.
    Hide { window: window::Id, refocus: bool },
    /// Close the window, keeping its tabs for when the quick terminal is back on.
    Close(window::Id),
}

#[derive(Debug, Default)]
pub struct QuickTerminal {
    window: Option<window::Id>,
    phase: Phase,
    /// When losing the keyboard last put it away.
    blurred_at: Option<Instant>,
}

impl QuickTerminal {
    pub fn window(&self) -> Option<window::Id> {
        self.window
    }

    pub fn is(&self, window: window::Id) -> bool {
        self.window == Some(window)
    }

    /// Whether `window` is the quick terminal out of sight, which menus look past.
    pub fn hidden(&self, window: window::Id) -> bool {
        self.is(window) && matches!(self.phase, Phase::Hidden | Phase::Opening)
    }

    /// Whether `window` is still meant to come onto the screen.
    pub fn showing(&self, window: window::Id) -> bool {
        self.is(window) && self.phase == Phase::Showing
    }

    /// Whether `window` is the quick terminal on screen.
    pub fn on_screen(&self, window: window::Id) -> bool {
        self.is(window) && matches!(self.phase, Phase::Showing | Phase::Focused)
    }

    /// The shortcut was pressed.
    pub fn toggle(&mut self, now: Instant) -> Option<Step> {
        let Some(window) = self.window else {
            return Some(Step::Open);
        };
        let just_blurred = self
            .blurred_at
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) < GRAB_GRACE);
        match self.phase {
            Phase::Opening => None,
            Phase::Hidden if just_blurred => None,
            Phase::Hidden => {
                self.phase = Phase::Showing;
                Some(Step::Show(window))
            }
            Phase::Showing | Phase::Focused => {
                self.phase = Phase::Hidden;
                Some(Step::Hide {
                    window,
                    refocus: true,
                })
            }
        }
    }

    /// The window [`Step::Open`] asked for is on its way.
    pub fn opening(&mut self, window: window::Id) {
        self.window = Some(window);
        self.phase = Phase::Opening;
    }

    /// A window finished opening. One turned off meanwhile closes again.
    pub fn opened(&mut self, window: window::Id) -> Option<Step> {
        if !self.is(window) {
            return None;
        }
        if self.phase != Phase::Opening {
            return Some(Step::Close(window));
        }
        self.phase = Phase::Showing;
        Some(Step::Show(window))
    }

    /// A window gained or lost the keyboard. Losing it puts the quick terminal away, but
    /// only once it had it, so the moment before it arrives does not count.
    pub fn focus(&mut self, window: window::Id, focused: bool, now: Instant) -> Option<Step> {
        if !self.is(window) {
            return None;
        }
        match (self.phase, focused) {
            (Phase::Showing, true) => {
                self.phase = Phase::Focused;
                None
            }
            (Phase::Focused, false) => {
                self.phase = Phase::Hidden;
                self.blurred_at = Some(now);
                Some(Step::Hide {
                    window,
                    refocus: false,
                })
            }
            _ => None,
        }
    }

    /// The quick terminal was turned off: its window closes, once open if it is opening.
    pub fn disable(&mut self) -> Option<Step> {
        let window = self.window?;
        if self.phase == Phase::Opening {
            self.phase = Phase::Hidden;
            return None;
        }
        Some(Step::Close(window))
    }

    /// A window closed. Returns whether it was the quick terminal on screen, in which
    /// case the app in front before should get the keyboard back.
    pub fn closed(&mut self, window: window::Id) -> bool {
        if !self.is(window) {
            return false;
        }
        let shown = self.on_screen(window);
        *self = Self::default();
        shown
    }
}

/// The quick terminal's frame: the top `share` of `area`, across all of its width.
pub fn drop_frame(area: Rectangle, share: f32) -> Rectangle {
    Rectangle {
        height: (area.height * share).round(),
        ..area
    }
}

#[derive(Debug, Clone)]
pub enum QuickMessage {
    /// The window took its place at the top of the screen, at `frame` when that is known.
    Placed(window::Id, Option<Rectangle>),
    /// A moment after showing, the window is placed and focused again where that did
    /// not take.
    Settle(window::Id, Option<Rectangle>),
}

impl App {
    /// A global shortcut fired.
    pub fn on_shortcut(&mut self, id: u32) -> Task<Message> {
        if !self
            .shortcut
            .as_ref()
            .is_some_and(|shortcut| shortcut.fired(id))
        {
            return Task::none();
        }
        let step = self.quick.toggle(Instant::now());
        if matches!(step, Some(Step::Open | Step::Show(_))) {
            self.quick_previous = perilune_macos::frontmost_other_app();
        }
        self.quick_step(step)
    }

    /// A window gained or lost the keyboard.
    pub fn quick_focus(&mut self, window: window::Id, focused: bool) -> Task<Message> {
        let step = self.quick.focus(window, focused, Instant::now());
        self.quick_step(step)
    }

    pub fn quick_step(&mut self, step: Option<Step>) -> Task<Message> {
        match step {
            None => Task::none(),
            Some(Step::Open) => self.open_quick_window(),
            Some(Step::Show(window)) => place(window, self.config.quick_terminal.height),
            Some(Step::Hide { window, refocus }) => {
                let hide = window::set_mode(window, window::Mode::Hidden);
                match self.quick_previous.take().filter(|_| refocus) {
                    Some(previous) => {
                        hide.chain(window::run(window, move |_| refocus_app(&previous)).discard())
                    }
                    None => hide,
                }
            }
            Some(Step::Close(window)) => {
                let saved = self
                    .windows
                    .get(&window)
                    .filter(|state| !state.tabs.is_empty())
                    .map(|state| capture(state, &|pane| self.pane_seed(pane)));
                if saved.is_some() {
                    self.pending_quick = saved;
                }
                self.close_window(window)
            }
        }
    }

    pub fn on_quick(&mut self, message: QuickMessage) -> Task<Message> {
        match message {
            QuickMessage::Placed(window, frame) => {
                if !self.quick.showing(window) {
                    return Task::none();
                }
                let Some(state) = self.windows.get_mut(&window) else {
                    return Task::none();
                };
                if let Some(frame) = frame {
                    state.size = frame.size();
                }
                // Filled only now, so its sessions start at the size they show at.
                if state.tabs.is_empty() {
                    self.fill_quick(window);
                }
                let settle = Task::perform(tokio::time::sleep(SETTLE_DELAY), move |()| {
                    Message::Quick(QuickMessage::Settle(window, frame))
                });
                window::set_mode(window, window::Mode::Windowed)
                    .chain(window::gain_focus(window))
                    .chain(settle)
            }
            QuickMessage::Settle(window, frame) => {
                if !self.quick.on_screen(window) {
                    return Task::none();
                }
                let place = frame.map_or_else(Task::none, |frame| set_frame(window, frame));
                if self.quick.showing(window) {
                    place.chain(window::gain_focus(window))
                } else {
                    place
                }
            }
        }
    }

    /// Restores the quick terminal's saved tabs, reattaching only the sessions still
    /// running and not shown anywhere else by now, which may be long after launch.
    fn fill_quick(&mut self, window: window::Id) {
        let saved = self.pending_quick.take();
        let detached: Vec<SessionId> = match saved {
            Some(_) => perilune_client::live_sessions(&self.paths)
                .inspect_err(|err| eprintln!("perilune: could not list sessions: {err}"))
                .unwrap_or_default()
                .into_iter()
                .filter(|info| !info.attached)
                .map(|info| info.id)
                .collect(),
            None => Vec::new(),
        };
        self.fill_window(window, saved, &detached);
        self.save_layout();
    }

    /// Hands the keyboard back to the app in front before the quick terminal, which
    /// closed while it showed.
    pub fn quick_closed(&mut self, window: window::Id) {
        let shown = self.quick.closed(window);
        if let Some(previous) = self.quick_previous.take().filter(|_| shown) {
            refocus_app(&previous);
        }
    }

    /// Sets the global shortcut to match the config, and closes the quick terminal when
    /// it is turned off.
    pub fn sync_quick_terminal(&mut self) -> Task<Message> {
        let settings = &self.config.quick_terminal;
        let chord = settings.enabled.then(|| settings.hotkey.clone());
        if self.shortcut.is_none() && chord.is_some() {
            match GlobalShortcut::new() {
                Ok(shortcut) => self.shortcut = Some(shortcut),
                Err(err) => {
                    self.notice =
                        Some(format!("The quick terminal is unavailable: {err:#}").into());
                }
            }
        }
        if let Some(shortcut) = self.shortcut.as_mut()
            && let Err(err) = shortcut.set(chord.as_ref())
        {
            self.notice = Some(format!("The quick terminal's shortcut is not set: {err:#}").into());
        }
        if chord.is_some() {
            return Task::none();
        }
        // With nothing else open, a window takes its place, so the app is never left
        // running with nothing to click.
        let replacement = if self.regular_windows().next().is_none() {
            self.open_window()
        } else {
            Task::none()
        };
        let step = self.quick.disable();
        Task::batch([replacement, self.quick_step(step)])
    }

    /// Whether the app keeps running with no windows open, for the quick terminal's
    /// shortcut. Only on macOS, where apps usually do and the shortcut always works.
    pub fn runs_without_windows(&self) -> bool {
        cfg!(target_os = "macos") && self.shortcut.as_ref().is_some_and(GlobalShortcut::is_set)
    }

    /// Windows other than the quick terminal.
    pub fn regular_windows(&self) -> impl Iterator<Item = window::Id> + '_ {
        self.windows
            .keys()
            .copied()
            .filter(|window| !self.quick.is(*window))
    }

    fn open_quick_window(&mut self) -> Task<Message> {
        let (id, opened) = window::open(crate::identity::apply(window::Settings {
            size: Size::new(960.0, 400.0),
            visible: false,
            decorations: false,
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            transparent: cfg!(target_os = "macos") || self.config.app.opacity < 1.0,
            ..window::Settings::default()
        }));
        let state = WindowState {
            titlebar: 0.0,
            ..WindowState::new()
        };
        self.windows.insert(id, state);
        self.quick.opening(id);
        self.refresh_cells();
        opened.map(Message::WindowOpened)
    }
}

fn refocus_app(app: &perilune_macos::ForegroundApp) {
    if !app.activate() {
        eprintln!("perilune: the app in front before the quick terminal has gone");
    }
}

/// Moves the window to the top of the screen, then reports where it went.
fn place(window: window::Id, share: f32) -> Task<Message> {
    work_area(window).then(move |area| {
        let frame = area.map(|area| drop_frame(area, share));
        let placed = Task::done(Message::Quick(QuickMessage::Placed(window, frame)));
        match frame {
            Some(frame) => set_frame(window, frame).chain(placed),
            None => placed,
        }
    })
}

fn set_frame(window: window::Id, frame: Rectangle) -> Task<Message> {
    // Sized first: on macOS a position is worked out from the window's height then.
    window::resize(window, frame.size()).chain(window::move_to(window, frame.position()))
}

#[cfg(target_os = "macos")]
fn work_area(window: window::Id) -> Task<Option<Rectangle>> {
    window::run(window, |handle| {
        if let Err(err) = perilune_macos::follow_active_space(&handle) {
            eprintln!("perilune: the quick terminal stays on its own Space: {err}");
        }
        perilune_macos::work_area(&handle)
            .inspect_err(|err| eprintln!("perilune: could not find the screen in use: {err}"))
            .ok()
            .map(|area| Rectangle {
                x: area.x as f32,
                y: area.y as f32,
                width: area.width as f32,
                height: area.height as f32,
            })
    })
}

#[cfg(not(target_os = "macos"))]
fn work_area(window: window::Id) -> Task<Option<Rectangle>> {
    window::monitor_size(window)
        .map(|size| size.map(|size| Rectangle::new(iced::Point::ORIGIN, size)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> (QuickTerminal, window::Id) {
        let mut quick = QuickTerminal::default();
        assert_eq!(quick.toggle(Instant::now()), Some(Step::Open));
        let window = window::Id::unique();
        quick.opening(window);
        (quick, window)
    }

    fn focused() -> (QuickTerminal, window::Id) {
        let (mut quick, window) = opened();
        quick.opened(window);
        quick.focus(window, true, Instant::now());
        (quick, window)
    }

    #[test]
    fn the_first_press_opens_a_window_that_shows_once_open() {
        let (mut quick, window) = opened();
        assert!(quick.hidden(window));
        assert_eq!(quick.toggle(Instant::now()), None, "pressed while it opens");
        assert_eq!(quick.opened(window::Id::unique()), None, "another window");
        assert_eq!(quick.opened(window), Some(Step::Show(window)));
        assert!(quick.showing(window) && quick.on_screen(window));
        assert!(!quick.hidden(window));
    }

    #[test]
    fn the_same_shortcut_hides_it_and_gives_the_keyboard_back() {
        let (mut quick, window) = focused();
        assert!(quick.on_screen(window) && !quick.showing(window));
        let hide = Step::Hide {
            window,
            refocus: true,
        };
        assert_eq!(quick.toggle(Instant::now()), Some(hide));
        assert!(quick.hidden(window));
        assert_eq!(quick.toggle(Instant::now()), Some(Step::Show(window)));
        assert_eq!(
            quick.toggle(Instant::now()),
            Some(hide),
            "before the keyboard arrived"
        );
    }

    #[test]
    fn losing_the_keyboard_hides_it_once_it_had_it() {
        let (mut quick, window) = opened();
        quick.opened(window);
        let now = Instant::now();
        assert_eq!(quick.focus(window, false, now), None, "not focused yet");
        assert!(quick.showing(window));
        assert_eq!(quick.focus(window::Id::unique(), true, now), None);
        quick.focus(window, true, now);
        assert_eq!(
            quick.focus(window, false, now),
            Some(Step::Hide {
                window,
                refocus: false
            }),
            "whatever took the keyboard keeps it"
        );
        assert_eq!(quick.focus(window, false, now), None, "lost once more");
        assert_eq!(quick.focus(window, true, now), None, "focused while hidden");
        assert!(quick.hidden(window));
    }

    #[test]
    fn a_press_right_after_the_shortcut_took_the_keyboard_only_hides_it() {
        let (mut quick, window) = focused();
        let grabbed = Instant::now();
        quick.focus(window, false, grabbed);
        assert_eq!(quick.toggle(grabbed + Duration::from_millis(50)), None);
        assert!(quick.hidden(window));
        assert_eq!(
            quick.toggle(grabbed + Duration::from_millis(60)),
            Some(Step::Show(window)),
            "the next press shows it"
        );
        quick.focus(window, true, grabbed);
        let clicked_away = Instant::now();
        quick.focus(window, false, clicked_away);
        assert_eq!(
            quick.toggle(clicked_away + GRAB_GRACE),
            Some(Step::Show(window)),
            "a press of its own, later"
        );
    }

    #[test]
    fn turning_it_off_closes_its_window_even_one_still_opening() {
        let (mut quick, window) = opened();
        assert_eq!(quick.disable(), None);
        assert!(quick.hidden(window));
        assert_eq!(quick.opened(window), Some(Step::Close(window)));
        let (mut shown, window) = focused();
        assert_eq!(shown.disable(), Some(Step::Close(window)));
        assert_eq!(QuickTerminal::default().disable(), None);
    }

    #[test]
    fn closing_its_window_starts_over_and_says_whether_it_showed() {
        let (mut quick, window) = opened();
        quick.opened(window);
        assert!(!quick.closed(window::Id::unique()));
        assert!(quick.closed(window));
        assert_eq!(quick.window(), None);
        assert_eq!(quick.toggle(Instant::now()), Some(Step::Open));
        let (mut hidden, window) = opened();
        assert!(!hidden.closed(window));
    }

    #[test]
    fn it_takes_the_top_of_the_screen_across_its_whole_width() {
        let area = Rectangle {
            x: -200.0,
            y: 40.0,
            width: 1512.0,
            height: 862.0,
        };
        let frame = drop_frame(area, 0.4);
        assert_eq!((frame.x, frame.y, frame.width), (-200.0, 40.0, 1512.0));
        assert_eq!(frame.height, 345.0);
        assert_eq!(drop_frame(area, 1.0), area);
    }
}
