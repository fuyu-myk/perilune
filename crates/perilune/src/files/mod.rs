//! The files sidebar: the focused pane's folder as a tree down the left of a window, with
//! a fuzzy search over it. It drives the shell rather than editing files: double-clicking
//! a folder changes the shell's directory, and paths go to the prompt or the clipboard.

pub mod actions;
pub mod git;
pub mod icons;
pub mod search;
pub mod select;
pub mod tree;
pub mod view;
pub mod watch;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::{Point, Task, window};

use crate::app::{App, Message};
use crate::workspace::WindowState;
use select::{Click, Selection};
use tree::{Entry, Listing, Row, Tree};

pub const WIDTH: f32 = 260.0;
pub const SEARCH_ID: &str = "perilune-files-search";

/// What the sidebar is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Folder(PathBuf),
    /// The pane's shell is on another machine.
    Elsewhere(String),
    /// The pane has not said where it is yet.
    Unknown,
}

/// A press on a row, until the button comes up.
#[derive(Debug, Clone)]
struct Press {
    path: PathBuf,
    click: Click,
    /// The pointer went over other rows, so this is a drag, not a click.
    moved: bool,
    /// The pointer, once it has moved, in window coordinates.
    cursor: Option<Point>,
}

pub struct FilesPanel {
    pub place: Place,
    pub tree: Tree,
    pub selection: Selection,
    /// The keyboard goes to the sidebar rather than the terminal.
    pub focused: bool,
    pub query: String,
    /// The row under the pointer.
    pub hovered: Option<PathBuf>,
    press: Option<Press>,
    /// Badges for the repository around the root, when it is one you trust.
    pub git: Option<git::GitView>,
    git_busy: bool,
    git_again: bool,
    /// Everything under the root, read for the search, and the matches for the query.
    index: Option<(PathBuf, Arc<Vec<search::Candidate>>)>,
    indexing: bool,
    hits: Vec<usize>,
    /// Open folders of each root shown before, restored on coming back to it.
    remembered: HashMap<PathBuf, HashSet<PathBuf>>,
}

#[derive(Debug, Clone)]
pub enum FilesMessage {
    Listed(PathBuf, Result<Listing, String>),
    Git(PathBuf, Option<git::GitView>),
    Indexed(PathBuf, Vec<search::Candidate>),
    Submit,
    Press(PathBuf),
    Enter(PathBuf),
    Exit(PathBuf),
    DoubleClick(PathBuf),
    Context(PathBuf),
    Moved(Point),
    Released,
    Query(String),
    Focus,
    CollapseAll,
    Refresh,
}

impl FilesPanel {
    pub fn new(focused: bool) -> Self {
        Self {
            place: Place::Unknown,
            tree: Tree::default(),
            selection: Selection::default(),
            focused,
            query: String::new(),
            hovered: None,
            press: None,
            git: None,
            git_busy: false,
            git_again: false,
            index: None,
            indexing: false,
            hits: Vec::new(),
            remembered: HashMap::new(),
        }
    }

    /// The paths of the rows on screen, in order.
    pub fn order(&self) -> Vec<PathBuf> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Entry { entry, .. } | Row::Hit { entry, .. } => Some(entry.path),
                Row::Note { .. } => None,
            })
            .collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        match &self.place {
            Place::Folder(root) if self.searching() => self.search_rows(root),
            Place::Folder(_) => self.tree.rows(),
            _ => Vec::new(),
        }
    }

    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn search_rows(&self, root: &Path) -> Vec<Row> {
        let note = |text: &str| {
            vec![Row::Note {
                depth: 0,
                text: text.to_owned(),
            }]
        };
        let Some((_, candidates)) = self.index.as_ref().filter(|(at, _)| at == root) else {
            return note("Searching…");
        };
        if self.hits.is_empty() {
            return note("No matches.");
        }
        self.hits
            .iter()
            .filter_map(|at| candidates.get(*at))
            .map(|candidate| {
                let relative = Path::new(&candidate.relative);
                let name = relative
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                Row::Hit {
                    entry: Entry {
                        name,
                        path: root.join(relative),
                        kind: candidate.kind,
                        link: false,
                        ignored: false,
                    },
                    place: relative
                        .parent()
                        .map_or_else(String::new, |parent| parent.display().to_string()),
                }
            })
            .collect()
    }

    /// Matches the query against the index, when it is of the root shown.
    fn rematch(&mut self) {
        self.hits = match (&self.index, self.root()) {
            (Some((at, candidates)), Some(root)) if at == root && self.searching() => {
                search::hits(candidates, self.query.trim())
            }
            _ => Vec::new(),
        };
        let order = self.order();
        self.selection.retain(&order);
    }

    pub fn is_dragging(&self) -> bool {
        self.press.is_some()
    }

    /// Shows `place`, keeping the open folders of the root it leaves for later; true
    /// when the place changed.
    fn show(&mut self, place: Place) -> bool {
        if place == self.place {
            return false;
        }
        if let Place::Folder(old) = &self.place {
            self.remembered
                .insert(old.clone(), std::mem::take(&mut self.tree.expanded));
        }
        self.tree = match &place {
            Place::Folder(root) => Tree::new(
                root.clone(),
                self.remembered.remove(root).unwrap_or_default(),
            ),
            _ => Tree::default(),
        };
        self.selection.clear();
        self.press = None;
        self.git = None;
        self.git_again = false;
        self.index = None;
        self.hits.clear();
        self.query.clear();
        self.place = place;
        true
    }

    fn root(&self) -> Option<&Path> {
        match &self.place {
            Place::Folder(root) => Some(root),
            _ => None,
        }
    }

    /// Whether a change at `path` could alter what the sidebar shows or its badges.
    fn concerns(&self, path: &Path) -> bool {
        self.root().is_some_and(|root| path.starts_with(root))
            || self
                .git
                .as_ref()
                .is_some_and(|git| path.starts_with(&git.top))
    }
}

/// Runs blocking work on a thread of its own and hands back its result.
fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl std::future::Future<Output = Option<T>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        // The receiver is gone only if the app stopped waiting, which needs no answer.
        sender.send(work()).unwrap_or_default();
    });
    async move { receiver.await.ok() }
}

fn read(window: window::Id, dirs: Vec<PathBuf>) -> Task<Message> {
    Task::batch(dirs.into_iter().map(|dir| {
        let at = dir.clone();
        Task::perform(off_thread(move || tree::list(&at)), move |listing| {
            let listing = listing.unwrap_or_else(|| Err("reading stopped".into()));
            Message::Files(window, FilesMessage::Listed(dir.clone(), listing))
        })
    }))
}

impl App {
    pub fn toggle_files(&mut self, window: window::Id) -> Task<Message> {
        let Some(state) = self.windows.get_mut(&window) else {
            return Task::none();
        };
        let opened = state.files.take().is_none();
        if opened {
            state.files = Some(FilesPanel::new(true));
        }
        self.save_layout();
        if opened {
            return Task::batch([self.follow_files(), crate::files::view::focus_search()]);
        }
        Task::none()
    }

    pub fn files_panel(&self, window: window::Id) -> Option<&FilesPanel> {
        self.windows.get(&window)?.files.as_ref()
    }

    fn files_panel_mut(&mut self, window: window::Id) -> Option<&mut FilesPanel> {
        self.windows.get_mut(&window)?.files.as_mut()
    }

    /// Where the focused pane of `window` is, as the sidebar shows it.
    fn focused_place(&self, state: &WindowState) -> Place {
        let Some(pane) = state.focused_pane().and_then(|pane| self.panes.get(&pane)) else {
            return Place::Unknown;
        };
        if let Some(host) = &pane.remote {
            return Place::Elsewhere(host.clone());
        }
        let reported = pane.cwd.clone().map(PathBuf::from);
        let from_session = || {
            pane.info
                .as_ref()
                .and_then(|info| info.cwd.clone())
                .map(PathBuf::from)
        };
        match reported.or_else(from_session) {
            Some(path) if path.is_absolute() => Place::Folder(path),
            _ => Place::Unknown,
        }
    }

    /// Points each open sidebar at its window's focused pane, reading what it now needs.
    pub fn follow_files(&mut self) -> Task<Message> {
        let windows: Vec<(window::Id, Place)> = self
            .windows
            .iter()
            .filter(|(_, state)| state.files.is_some())
            .map(|(id, state)| (*id, self.focused_place(state)))
            .collect();
        let mut tasks = Vec::new();
        for (window, place) in windows {
            if let Some(panel) = self.files_panel_mut(window) {
                let moved = panel.show(place);
                let wanted = panel.tree.take_wanted();
                if !wanted.is_empty() {
                    tasks.push(read(window, wanted));
                }
                if moved {
                    tasks.push(self.request_git(window));
                }
            }
        }
        Task::batch(tasks)
    }

    pub fn on_files(&mut self, window: window::Id, message: FilesMessage) -> Task<Message> {
        let modifiers = self.modifiers;
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        match message {
            FilesMessage::Listed(dir, listing) => {
                if dir.starts_with(&panel.tree.root) {
                    panel.tree.listed(dir, listing);
                    let order = panel.order();
                    panel.selection.retain(&order);
                }
            }
            FilesMessage::Git(root, view) => {
                if panel.root() == Some(root.as_path()) {
                    panel.git = view;
                    panel.git_busy = false;
                    if std::mem::take(&mut panel.git_again) {
                        return self.request_git(window);
                    }
                }
            }
            FilesMessage::Press(path) => {
                panel.focused = true;
                let click = if modifiers.shift() {
                    Click::Range
                } else if modifiers.command() {
                    Click::Toggle
                } else {
                    Click::Only
                };
                let order = panel.order();
                panel.selection.click(&path, click, &order);
                panel.press = Some(Press {
                    path,
                    click,
                    moved: false,
                    cursor: None,
                });
            }
            FilesMessage::Exit(path) => {
                if panel.hovered.as_ref() == Some(&path) {
                    panel.hovered = None;
                }
            }
            FilesMessage::Enter(path) => {
                panel.hovered = Some(path.clone());
                if let Some(press) = panel.press.as_mut()
                    && press.path != path
                {
                    press.moved = true;
                    let order = panel.order();
                    panel.selection.drag_to(&path, &order);
                }
            }
            FilesMessage::Moved(cursor) => {
                if let Some(press) = panel.press.as_mut() {
                    press.cursor = Some(cursor);
                }
            }
            FilesMessage::Released => return self.files_released(window),
            FilesMessage::DoubleClick(path) => {
                panel.press = None;
                if path.is_dir() {
                    return self.change_directory(window, &path);
                }
            }
            FilesMessage::Context(path) => {
                panel.press = None;
                if !panel.selection.contains(&path) {
                    let order = panel.order();
                    panel.selection.click(&path, Click::Only, &order);
                }
                return self.files_menu(window);
            }
            FilesMessage::Query(query) => {
                panel.focused = true;
                panel.query = query;
                if !panel.searching() {
                    // A new search reads the tree afresh.
                    panel.index = None;
                }
                panel.rematch();
                return self.request_index(window);
            }
            FilesMessage::Indexed(root, candidates) => {
                panel.indexing = false;
                if panel.root() == Some(root.as_path()) {
                    panel.index = Some((root, Arc::new(candidates)));
                    panel.rematch();
                }
            }
            FilesMessage::Submit => {
                let order = panel.order();
                let Some(first) = panel
                    .selection
                    .cursor
                    .clone()
                    .or_else(|| order.first().cloned())
                else {
                    return Task::none();
                };
                panel.selection.click(&first, Click::Only, &order);
                if first.is_dir() {
                    return self.change_directory(window, &first);
                }
            }
            FilesMessage::Focus => panel.focused = true,
            FilesMessage::CollapseAll => {
                panel.tree.collapse_all();
                let order = panel.order();
                panel.selection.retain(&order);
            }
            FilesMessage::Refresh => {
                let dirs = panel.tree.read_dirs();
                let stale = panel.tree.stale(&dirs);
                return read(window, stale);
            }
        }
        Task::none()
    }

    /// The button came up: a click that stayed on its row opens or closes a folder, and
    /// rows dragged out over a pane are typed there as paths.
    fn files_released(&mut self, window: window::Id) -> Task<Message> {
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let Some(press) = panel.press.take() else {
            return Task::none();
        };
        let outside = press.cursor.is_some_and(|cursor| cursor.x > WIDTH);
        if outside {
            let order = panel.order();
            let paths = panel.selection.in_order(&order);
            return self.drop_paths(window, press.cursor, &paths);
        }
        if !press.moved && press.click == Click::Only && !panel.searching() && press.path.is_dir() {
            let wanted = panel.tree.toggle(&press.path);
            let order = panel.order();
            panel.selection.retain(&order);
            return read(window, wanted);
        }
        Task::none()
    }

    /// Keys while the sidebar has the keyboard and its search field does not.
    pub fn files_key(
        &mut self,
        window: window::Id,
        key: &iced::keyboard::Key,
        text: Option<&str>,
    ) -> Task<Message> {
        use iced::keyboard::{Key, key::Named};
        let shift = self.modifiers.shift();
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let order = panel.order();
        match key {
            Key::Named(Named::ArrowDown) => panel.selection.step(1, shift, &order),
            Key::Named(Named::ArrowUp) => panel.selection.step(-1, shift, &order),
            Key::Named(Named::ArrowRight | Named::ArrowLeft) => {
                let open = matches!(key, Key::Named(Named::ArrowRight));
                let Some(cursor) = panel.selection.cursor.clone() else {
                    return Task::none();
                };
                if cursor.is_dir() && panel.tree.expanded.contains(&cursor) != open {
                    let wanted = panel.tree.toggle(&cursor);
                    return read(window, wanted);
                }
                if !open
                    && let Some(parent) = cursor
                        .parent()
                        .filter(|parent| order.iter().any(|path| path == parent))
                {
                    let parent = parent.to_path_buf();
                    panel.selection.click(&parent, Click::Only, &order);
                }
            }
            Key::Named(Named::Enter) => {
                if let Some(cursor) = panel.selection.cursor.clone()
                    && cursor.is_dir()
                {
                    return self.change_directory(window, &cursor);
                }
            }
            Key::Named(Named::Escape) => panel.focused = false,
            // Typing starts a search, as in VS Code's explorer.
            _ => {
                if let Some(typed) =
                    text.filter(|typed| typed.chars().all(|c| !c.is_control()) && !typed.is_empty())
                {
                    panel.query.push_str(typed);
                    return crate::files::view::focus_search();
                }
            }
        }
        Task::none()
    }

    /// Whether `window`'s sidebar has the keyboard.
    pub fn files_focused(&self, window: window::Id) -> bool {
        self.files_panel(window).is_some_and(|panel| panel.focused)
    }

    /// The terminal was clicked, so the keyboard goes back to it.
    pub fn unfocus_files(&mut self, window: window::Id) {
        if let Some(panel) = self.files_panel_mut(window) {
            panel.focused = false;
        }
    }

    /// Watches the folders every sidebar shows, and nothing once none is open.
    pub fn watch_files(&mut self) {
        let dirs: HashSet<PathBuf> = self
            .windows
            .values()
            .filter_map(|state| state.files.as_ref())
            .filter(|panel| matches!(panel.place, Place::Folder(_)))
            .flat_map(|panel| {
                let git = panel.git.as_ref().map(|git| git.top.join(".git"));
                panel.tree.shown_dirs().into_iter().chain(git)
            })
            .collect();
        if dirs.is_empty() {
            self.files_watcher = None;
            return;
        }
        if self.files_watcher.is_none() {
            match watch::Watcher::spawn() {
                Ok(watcher) => self.files_watcher = Some(watcher),
                Err(err) => {
                    eprintln!("perilune: the files sidebar will not see changes: {err}");
                    return;
                }
            }
        }
        if let Some(watcher) = self.files_watcher.as_mut() {
            watcher.watch_only(dirs);
        }
    }

    /// Reads the tree for the search when one is under way and nothing has been read.
    fn request_index(&mut self, window: window::Id) -> Task<Message> {
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let Some(root) = panel.root().map(Path::to_path_buf) else {
            return Task::none();
        };
        if !panel.searching()
            || panel.indexing
            || panel.index.as_ref().is_some_and(|(at, _)| *at == root)
        {
            return Task::none();
        }
        panel.indexing = true;
        let walked = root.clone();
        Task::perform(
            off_thread(move || search::index(&walked)),
            move |candidates| {
                Message::Files(
                    window,
                    FilesMessage::Indexed(root.clone(), candidates.unwrap_or_default()),
                )
            },
        )
    }

    /// Asks git for the badges of `window`'s sidebar, once at a time; a request while
    /// one runs is answered by running again after it.
    fn request_git(&mut self, window: window::Id) -> Task<Message> {
        let (paths, trust) = (self.paths.clone(), self.config.trust.clone());
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let Some(root) = panel.root().map(Path::to_path_buf) else {
            return Task::none();
        };
        if panel.git_busy {
            panel.git_again = true;
            return Task::none();
        }
        panel.git_busy = true;
        let asked = root.clone();
        Task::perform(
            off_thread(move || git::status(&paths, &trust, &asked)),
            move |view| Message::Files(window, FilesMessage::Git(root.clone(), view.flatten())),
        )
    }

    /// Reads again the folders under `dirs` that a sidebar shows, and its badges.
    pub fn files_changed(&mut self, dirs: &[PathBuf]) -> Task<Message> {
        let windows: Vec<window::Id> = self.windows.keys().copied().collect();
        let mut tasks = Vec::new();
        for window in windows {
            let Some(panel) = self.files_panel_mut(window) else {
                continue;
            };
            let stale = panel.tree.stale(dirs);
            if !stale.is_empty() {
                tasks.push(read(window, stale));
            }
            if dirs.iter().any(|dir| panel.concerns(dir)) {
                if panel.searching() {
                    panel.index = None;
                    tasks.push(self.request_index(window));
                }
                tasks.push(self.request_git(window));
            }
        }
        Task::batch(tasks)
    }
}

/// `path` relative to the sidebar's root, or whole when it is outside it.
pub fn relative_to<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}
