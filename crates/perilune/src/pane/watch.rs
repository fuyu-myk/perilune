//! Viewer panes: they watch a session at its owner's size, and type into it only while
//! the owner gives them control.

use std::cell::Cell;
use std::sync::atomic::Ordering;

use iced::Size;
use perilune_client::{ClientError, Connection};
use perilune_config::Paths;
use perilune_proto::{SessionId, WinSize};
use perilune_term::TermSize;
use perilune_term::alacritty_terminal::grid::Dimensions;

use super::Pane;
use super::reader::{Attached, Reader};
use crate::events::{self, AppEvent};
use crate::viewers::fit::{Fit, FitKey, fit};

/// How the owner sees a viewer pane.
const LABEL: &str = "Perilune window";

#[derive(Debug)]
pub struct Watching {
    pub session: SessionId,
    /// Told to the session each time this pane connects, so its owner knows it again.
    pub token: u64,
    /// The owner lets this pane type.
    pub control: bool,
    /// The room the pane had when last laid out.
    pub available: Option<Size>,
    /// The fit last worked out, until what it depends on changes.
    fitted: Cell<Option<(FitKey, Fit)>>,
}

impl Watching {
    pub fn new(session: SessionId) -> Self {
        let token = std::hash::BuildHasher::hash_one(
            &std::collections::hash_map::RandomState::new(),
            session,
        );
        Self {
            session,
            token,
            control: false,
            available: None,
            fitted: Cell::new(None),
        }
    }

    /// The fit for `key`, measured with `measure` only when it changed.
    pub fn fit(&self, key: FitKey, measure: impl Fn(f32) -> Size) -> Fit {
        if let Some((kept, fitted)) = self.fitted.get()
            && kept == key
        {
            return fitted;
        }
        let fitted = fit(key, measure);
        self.fitted.set(Some((key, fitted)));
        fitted
    }

    /// The fit the pane was last drawn with.
    pub fn last_fit(&self) -> Option<Fit> {
        self.fitted.get().map(|(_, fitted)| fitted)
    }
}

impl Pane {
    /// Whether keys typed here reach the session: an owner's do unless it lent control,
    /// and a viewer's only while it holds control. The host holds both to this too.
    pub fn may_type(&self) -> bool {
        match &self.watching {
            Some(watching) => watching.control,
            None => self.viewers.control.is_none(),
        }
    }

    /// The session a viewer pane watches.
    pub fn watched_session(&self) -> Option<SessionId> {
        self.watching.as_ref().map(|watching| watching.session)
    }
}

impl Reader {
    pub(super) fn connect_watch(
        &self,
        paths: &Paths,
        session: SessionId,
        replay_scrollback: bool,
    ) -> Result<Attached, ClientError> {
        let connection = Connection::open(paths, session)?;
        let info = connection.info().clone();
        self.trust(paths, info.id);
        let (sender, receiver) = connection.view(LABEL, self.token, replay_scrollback)?;
        Ok(Attached {
            reattach: Some(info.id),
            info,
            sender,
            receiver,
            arrival: None,
        })
    }

    /// Takes on the owner's size, before any output drawn at it.
    pub(super) fn take_size(&self, size: WinSize) {
        let size = size.clamped();
        *self
            .size
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = size;
        let mut screen = self
            .screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let width_changed = usize::from(size.cols) != screen.term().columns();
        screen.resize(TermSize::new(size.cols.into(), size.rows.into()));
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .resized(screen.term(), width_changed);
        let (cell_width, cell_height) = size.cell_pixels();
        screen.set_cell_size(cell_width, cell_height);
        drop(screen);
        if !self.dirty.swap(true, Ordering::AcqRel) {
            events::send(AppEvent::Dirty(self.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use perilune_config::Theme;
    use perilune_proto::ClientMessage;
    use perilune_term::alacritty_terminal::term::Config as TermConfig;

    use super::*;
    use crate::colors::RenderPalette;
    use crate::pane::{Origin, StartOptions};

    #[test]
    fn a_viewer_pane_keeps_its_keys_and_size_until_given_control() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.path().into())).unwrap();
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let options = StartOptions {
            paths: &paths,
            size: WinSize::cells(80, 24),
            term_config: TermConfig::default(),
            palette: Arc::new(RwLock::new(RenderPalette::from_theme(&theme))),
            replay_scrollback: false,
            triggers: crate::triggers::SharedRules::new(&[]),
            login_path: crate::login_path::LoginPath::inherited(),
        };
        let id: SessionId = "abcdefgh".parse().unwrap();
        let mut pane = Pane::start(1, Origin::Watch(id), options);
        assert_eq!(pane.watched_session(), Some(id));
        assert_eq!(pane.session_id(), None, "it owns nothing");
        assert!(!pane.shows(None, id));
        assert!(!pane.may_type());
        pane.resize(WinSize::cells(40, 10));
        assert_eq!((pane.size.cols, pane.size.rows), (80, 24));
        if let Some(watching) = pane.watching.as_mut() {
            watching.control = true;
        }
        assert!(pane.may_type());
    }

    /// A reader for a pane whose triggers notify and mark on "ALERT".
    fn reader(viewer: bool) -> Reader {
        let triggers =
            crate::triggers::SharedRules::new(&[crate::triggers::tests::reporting("ALERT")]);
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let listener = crate::pane::PaneListener::default();
        let screen = perilune_term::Screen::new(
            TermSize::new(40, 5),
            TermConfig::default(),
            listener.clone(),
        );
        Reader {
            id: 1,
            screen: Arc::new(std::sync::Mutex::new(screen)),
            marks: Arc::default(),
            listener,
            dirty: Arc::default(),
            palette: Arc::new(RwLock::new(RenderPalette::from_theme(&theme))),
            size: Arc::new(std::sync::Mutex::new(WinSize::cells(40, 5))),
            released: Arc::default(),
            sync_timer: Arc::default(),
            running: Arc::default(),
            tui: Arc::default(),
            triggers,
            source: Cell::default(),
            hits: Arc::default(),
            nudge: Arc::default(),
            login_path: crate::login_path::LoginPath::inherited(),
            remote: false,
            viewer,
            replies: Arc::default(),
            token: 7,
            local_names: std::cell::RefCell::default(),
        }
    }

    #[test]
    fn a_shell_going_by_its_machine_s_old_name_is_here() {
        let reader = reader(false);
        let elsewhere = |host: &str| reader.reported_elsewhere(host.to_owned());
        assert_eq!(
            elsewhere("cafe-12.example.net").as_deref(),
            Some("cafe-12.example.net")
        );
        reader.local_names.replace(vec![
            "cafe-12.example.net".into(),
            "library-7.example.org".into(),
        ]);
        for here in [
            "cafe-12.example.net",
            "cafe-12",
            "library-7",
            "",
            "localhost",
        ] {
            assert_eq!(elsewhere(here), None, "{here}");
        }
        assert_eq!(elsewhere(&perilune_pty::nodename()), None);
        assert_eq!(elsewhere("devbox").as_deref(), Some("devbox"));
    }

    #[test]
    fn the_name_this_machine_has_now_is_kept_for_shells_started_under_it() {
        let reader = reader(false);
        reader
            .local_names
            .replace(vec!["cafe-12.example.net".into()]);
        assert!(reader.reported_elsewhere("devbox".into()).is_some());
        assert_eq!(
            *reader.local_names.borrow(),
            ["cafe-12.example.net".to_owned(), perilune_pty::nodename()]
        );
    }

    #[test]
    fn a_remote_pane_s_shell_is_always_elsewhere() {
        let mut reader = reader(false);
        reader.remote = true;
        reader.local_names.replace(vec!["devbox".into()]);
        assert_eq!(
            reader.reported_elsewhere("devbox".into()).as_deref(),
            Some("devbox")
        );
        assert_eq!(
            reader.reported_elsewhere(String::new()).as_deref(),
            Some("")
        );
    }

    #[test]
    fn only_the_owners_pane_reports_trigger_hits() {
        for (viewer, reported) in [(false, true), (true, false)] {
            let reader = reader(viewer);
            let mut watched = crate::triggers::watch::WatchState::default();
            reader.feed(b"ALERT: disk full\r\nnext\r\n", Some(&mut watched));
            let hits = reader.hits.lock().unwrap().len();
            assert_eq!(hits > 0, reported, "viewer: {viewer}");
        }
    }

    #[test]
    fn an_owner_answers_queries_as_replies_once_the_host_takes_them() {
        let reader = reader(false);
        let answer = || reader.answer("\x1b[?1;2c".to_owned());
        assert_eq!(answer(), ClientMessage::Input(b"\x1b[?1;2c".to_vec()));
        reader.replies.store(true, Ordering::Relaxed);
        assert_eq!(answer(), ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    }

    #[test]
    fn light_or_dark_is_answered_as_keys_even_to_a_host_that_takes_replies() {
        let reader = reader(false);
        reader.replies.store(true, Ordering::Relaxed);
        *reader.palette.write().unwrap() = RenderPalette::from_theme(&Theme::default_dark());
        reader.feed(b"\x1b[?996n\x1b[c", None);
        assert_eq!(
            reader.answers(),
            [
                ClientMessage::Input(b"\x1b[?997;1n".to_vec()),
                ClientMessage::Reply(b"\x1b[?62;4;22;52c".to_vec()),
            ]
        );
        *reader.palette.write().unwrap() = RenderPalette::from_theme(&Theme::default_light());
        reader.feed(b"\x1b[?996n", None);
        assert_eq!(
            reader.answers(),
            [ClientMessage::Input(b"\x1b[?997;2n".to_vec())]
        );
        let viewer = self::reader(true);
        viewer.feed(b"\x1b[?996n", None);
        assert!(viewer.answers().is_empty(), "the owner's pane answers");
    }

    #[test]
    fn modes_the_host_must_know_are_answered_as_unknown_for_the_host_to_confirm() {
        let reader = reader(false);
        reader.replies.store(true, Ordering::Relaxed);
        reader.feed(
            b"\x1b[?2048$p\x1b[?2048h\x1b[?2048$p\x1b[?2027$p\x1b[?2031$p",
            None,
        );
        assert_eq!(
            reader.answers(),
            [
                ClientMessage::Reply(b"\x1b[?2048;0$y".to_vec()),
                ClientMessage::Reply(b"\x1b[?2048;0$y".to_vec()),
                ClientMessage::Reply(b"\x1b[?2027;2$y".to_vec()),
                ClientMessage::Reply(b"\x1b[?2031;2$y".to_vec()),
            ],
            "setting 2048 asks the window for nothing, and 2027 is the window's own"
        );
    }

    #[test]
    fn only_a_viewer_not_yet_let_in_is_refused_by_an_error() {
        assert!(reader(true).refused(false));
        assert!(!reader(true).refused(true), "a refused Run Again, say");
        assert!(!reader(false).refused(false));
    }

    #[test]
    fn a_viewer_takes_the_owners_size_from_the_host() {
        let reader = reader(true);
        reader.take_size(WinSize::cells(120, 30));
        let screen = reader.screen.lock().unwrap();
        assert_eq!(
            (screen.term().columns(), screen.term().screen_lines()),
            (120, 30)
        );
    }

    #[test]
    fn a_fit_is_measured_again_only_when_its_inputs_change() {
        let watching = Watching::new("abcdefgh".parse().unwrap());
        let measured = Cell::new(0);
        let measure = |zoom: f32| {
            measured.set(measured.get() + 1);
            Size::new(10.0 * zoom, 20.0 * zoom)
        };
        let key = FitKey {
            available: Size::new(900.0, 600.0),
            grid: (80, 24),
            font_size: 14.0,
            scale: 2.0,
            padding: 4.0,
        };
        let first = watching.fit(key, measure);
        let count = measured.get();
        assert_eq!(watching.fit(key, measure), first);
        assert_eq!(measured.get(), count);
        let smaller = FitKey {
            available: Size::new(300.0, 200.0),
            ..key
        };
        assert!(watching.fit(smaller, measure).zoom < first.zoom);
    }
}
