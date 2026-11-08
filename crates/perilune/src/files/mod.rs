//! The files sidebar: the focused pane's folder as a tree down the left of a window, with
//! a fuzzy search over it. It drives the shell rather than editing files: double-clicking
//! a folder changes the shell's directory, and paths go to the prompt or the clipboard.

pub mod actions;
pub mod git;
pub mod guard;
pub mod icons;
mod input;
pub mod search;
pub mod select;
pub mod tree;
pub mod view;
pub mod watch;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use iced::{Point, Task, window};

use crate::app::{App, Message};
use crate::pane::Pane;
use select::{Click, Selection};
use tree::{Entry, Kind, Listing, Row, Tree};

pub const WIDTH: f32 = 260.0;
pub const SEARCH_ID: &str = "perilune-files-search";
pub const LIST_ID: &str = "perilune-files-list";
/// Roots whose open folders are remembered for coming back to.
const REMEMBERED_ROOTS: usize = 32;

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

/// The rows on screen, built once per change rather than once per frame.
#[derive(Debug, Default)]
pub struct Shown {
    pub rows: Vec<Row>,
    /// The paths of the rows, in order, for selecting.
    pub order: Vec<PathBuf>,
    kinds: HashMap<PathBuf, Kind>,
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
    /// The root git is being asked about, and whether to ask again after.
    git_busy: Option<PathBuf>,
    git_again: bool,
    /// Everything under the root, read for the search, and the matches for the query.
    index: Option<(PathBuf, Arc<Vec<search::Candidate>>)>,
    indexing: Option<PathBuf>,
    hits: Vec<usize>,
    /// Bumped by each search, so matches for an older query are dropped.
    search_generation: u64,
    /// The list's scroll offset and height, for drawing only the rows that show.
    pub scroll: (f32, f32),
    /// Open folders of roots shown before, most recent first.
    remembered: VecDeque<(PathBuf, HashSet<PathBuf>)>,
    /// Bumped by every change to the rows.
    pub revision: u64,
    shown: RefCell<Option<(u64, Rc<Shown>)>>,
}

#[derive(Debug, Clone)]
pub enum FilesMessage {
    Listed(Vec<(PathBuf, Result<Listing, String>)>),
    Git(PathBuf, Option<git::GitView>),
    Indexed(PathBuf, Vec<search::Candidate>),
    Hits(u64, Vec<usize>),
    Press(PathBuf),
    Released,
    Enter(PathBuf),
    Exit(PathBuf),
    DoubleClick(PathBuf),
    Context(PathBuf),
    Moved(Point),
    /// The button went down somewhere a row press does not explain.
    PressedElsewhere,
    CancelPress,
    Scrolled(f32, f32),
    Query(String),
    Submit,
    CollapseAll,
    Refresh,
    Trashed(Result<usize, String>, Vec<PathBuf>),
    /// Whether a cd request was still waiting when the shell had had time to take it.
    CdUntaken(bool),
    /// The paths chosen to trash, and what trashing them needs first.
    TrashChecked(Option<(Vec<PathBuf>, guard::TrashCheck)>),
    /// The paths chosen to open, and those of them that run as programs.
    OpenChecked(Option<(Vec<PathBuf>, Vec<PathBuf>)>),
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
            git_busy: None,
            git_again: false,
            index: None,
            indexing: None,
            hits: Vec::new(),
            search_generation: 0,
            scroll: (0.0, 0.0),
            remembered: VecDeque::new(),
            revision: 0,
            shown: RefCell::new(None),
        }
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    /// The rows as they stand, rebuilt only after a change.
    pub fn shown(&self) -> Rc<Shown> {
        if let Some((revision, shown)) = self.shown.borrow().as_ref()
            && *revision == self.revision
        {
            return Rc::clone(shown);
        }
        let rows = match &self.place {
            Place::Folder(root) if self.searching() => self.search_rows(root),
            Place::Folder(root) => root
                .parent()
                .map(|parent| Row::Up {
                    entry: Entry {
                        name: "..".into(),
                        path: parent.to_path_buf(),
                        kind: Kind::Dir,
                        link: false,
                        ignored: false,
                    },
                })
                .into_iter()
                .chain(self.tree.rows())
                .collect(),
            _ => Vec::new(),
        };
        let mut order = Vec::with_capacity(rows.len());
        let mut kinds = HashMap::with_capacity(rows.len());
        for row in &rows {
            if let Row::Entry { entry, .. } | Row::Hit { entry, .. } | Row::Up { entry } = row {
                order.push(entry.path.clone());
                kinds.insert(entry.path.clone(), entry.kind);
            }
        }
        let shown = Rc::new(Shown { rows, order, kinds });
        *self.shown.borrow_mut() = Some((self.revision, Rc::clone(&shown)));
        shown
    }

    /// Whether a row on screen is a folder or a file, known without asking the disk.
    pub fn kind_of(&self, path: &Path) -> Option<Kind> {
        self.shown().kinds.get(path).copied()
    }

    /// The selected rows an action takes, in order: those inside the root, so never `..`.
    pub fn chosen(&self) -> Vec<(PathBuf, Kind)> {
        let Some(root) = self.root() else {
            return Vec::new();
        };
        let shown = self.shown();
        self.selection
            .in_order(&shown.order)
            .into_iter()
            .filter(|path| path.starts_with(root))
            .filter_map(|path| {
                let kind = shown.kinds.get(&path).copied()?;
                Some((path, kind))
            })
            .collect()
    }

    pub fn is_dragging(&self) -> bool {
        self.press.is_some()
    }

    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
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
                Row::Hit {
                    entry: Entry {
                        name: relative
                            .file_name()
                            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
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

    /// Shows `place`, keeping the open folders of the root it leaves for later; true
    /// when the place changed.
    fn show(&mut self, place: Place) -> bool {
        if place == self.place {
            return false;
        }
        if let Place::Folder(old) = &self.place {
            let expanded = std::mem::take(&mut self.tree.expanded);
            self.remembered.push_front((old.clone(), expanded));
            self.remembered.truncate(REMEMBERED_ROOTS);
        }
        self.tree = match &place {
            Place::Folder(root) => {
                let at = self.remembered.iter().position(|(seen, _)| seen == root);
                let expanded = at
                    .and_then(|at| self.remembered.remove(at))
                    .map(|(_, expanded)| expanded)
                    .unwrap_or_default();
                Tree::new(root.clone(), expanded)
            }
            _ => Tree::default(),
        };
        self.selection.clear();
        self.press = None;
        self.git = None;
        self.index = None;
        self.hits.clear();
        self.query.clear();
        self.scroll.0 = 0.0;
        self.place = place;
        self.changed();
        true
    }

    /// Keeps the selection to rows still on screen.
    fn tidy_selection(&mut self) {
        let shown = self.shown();
        self.selection.retain(&shown.order);
    }
}

/// Where `pane` is, as the sidebar shows it.
fn place_of(pane: Option<&Pane>) -> Place {
    let Some(pane) = pane else {
        return Place::Unknown;
    };
    if let Some(host) = &pane.remote {
        return Place::Elsewhere(host.clone());
    }
    match cwd_of(pane) {
        Some(cwd) if Path::new(cwd).is_absolute() => Place::Folder(PathBuf::from(cwd)),
        _ => Place::Unknown,
    }
}

fn cwd_of(pane: &Pane) -> Option<&str> {
    pane.cwd
        .as_deref()
        .or_else(|| pane.info.as_ref().and_then(|info| info.cwd.as_deref()))
}

/// Whether `panel` already shows where `pane` is, checked without allocating.
fn shows(panel: &FilesPanel, pane: Option<&Pane>) -> bool {
    match (&panel.place, pane) {
        (Place::Elsewhere(host), Some(pane)) => pane.remote.as_ref() == Some(host),
        (Place::Folder(root), Some(pane)) => {
            pane.remote.is_none() && cwd_of(pane).is_some_and(|cwd| Path::new(cwd) == root)
        }
        (Place::Unknown, pane) => place_of(pane) == Place::Unknown,
        _ => false,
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

/// Reads folders, one after another on a single thread.
fn read(window: window::Id, dirs: Vec<PathBuf>) -> Task<Message> {
    if dirs.is_empty() {
        return Task::none();
    }
    let asked = dirs.clone();
    let work = move || {
        dirs.into_iter()
            .map(|dir| {
                let listing = tree::list(&dir);
                (dir, listing)
            })
            .collect::<Vec<_>>()
    };
    Task::perform(off_thread(work), move |listings| {
        let listings = listings.unwrap_or_else(|| {
            asked
                .into_iter()
                .map(|dir| (dir, Err("reading stopped".to_owned())))
                .collect()
        });
        Message::Files(window, FilesMessage::Listed(listings))
    })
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
            return Task::batch([self.follow_files(), view::focus_search()]);
        }
        Task::none()
    }

    pub fn files_panel(&self, window: window::Id) -> Option<&FilesPanel> {
        self.windows.get(&window)?.files.as_ref()
    }

    fn files_panel_mut(&mut self, window: window::Id) -> Option<&mut FilesPanel> {
        self.windows.get_mut(&window)?.files.as_mut()
    }

    /// Points each open sidebar at its window's focused pane when that moved.
    pub fn follow_files(&mut self) -> Task<Message> {
        let moved: Vec<(window::Id, Place)> = self
            .windows
            .iter()
            .filter_map(|(id, state)| {
                let panel = state.files.as_ref()?;
                let pane = state.focused_pane().and_then(|pane| self.panes.get(&pane));
                (!shows(panel, pane)).then(|| (*id, place_of(pane)))
            })
            .collect();
        let mut tasks = Vec::new();
        for (window, place) in moved {
            let Some(panel) = self.files_panel_mut(window) else {
                continue;
            };
            if panel.show(place) {
                let wanted = panel.tree.take_wanted();
                tasks.push(read(window, wanted));
                tasks.push(self.request_git(window));
            }
        }
        Task::batch(tasks)
    }

    /// Watches the folders every sidebar shows, and nothing once none is open; only
    /// worked out again after a sidebar changed.
    pub fn watch_files(&mut self) {
        let key: Vec<(window::Id, u64)> = self
            .windows
            .iter()
            .filter_map(|(id, state)| Some((*id, state.files.as_ref()?.revision)))
            .collect();
        if key == self.files_watch_key && self.files_watcher.is_some() != key.is_empty() {
            return;
        }
        self.files_watch_key = key;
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

    /// Asks git for the badges of `window`'s sidebar, once at a time; a request while
    /// one runs is answered by asking again after it.
    fn request_git(&mut self, window: window::Id) -> Task<Message> {
        let (paths, trust) = (self.paths.clone(), self.config.trust.clone());
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let Some(root) = panel.root().map(Path::to_path_buf) else {
            return Task::none();
        };
        if panel.git_busy.is_some() {
            panel.git_again = true;
            return Task::none();
        }
        panel.git_busy = Some(root.clone());
        let asked = root.clone();
        Task::perform(
            off_thread(move || git::status(&paths, &trust, &asked)),
            move |view| Message::Files(window, FilesMessage::Git(root, view.flatten())),
        )
    }

    /// Reads the tree for the search when one is under way and none is read or reading.
    fn request_index(&mut self, window: window::Id) -> Task<Message> {
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let Some(root) = panel.root().map(Path::to_path_buf) else {
            return Task::none();
        };
        let read = panel.index.as_ref().is_some_and(|(at, _)| *at == root);
        if !panel.searching() || read || panel.indexing.is_some() {
            return Task::none();
        }
        panel.indexing = Some(root.clone());
        let walked = root.clone();
        Task::perform(off_thread(move || search::index(&walked)), move |found| {
            Message::Files(
                window,
                FilesMessage::Indexed(root, found.unwrap_or_default()),
            )
        })
    }

    /// Matches the query against the index on a thread of its own.
    fn request_hits(&mut self, window: window::Id) -> Task<Message> {
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        panel.search_generation += 1;
        let generation = panel.search_generation;
        let ready = match (&panel.index, panel.root()) {
            (Some((at, candidates)), Some(root)) if at == root && panel.searching() => {
                Some(Arc::clone(candidates))
            }
            _ => None,
        };
        let Some(candidates) = ready else {
            panel.hits.clear();
            panel.changed();
            return Task::none();
        };
        let query = panel.query.trim().to_owned();
        Task::perform(
            off_thread(move || search::hits(&candidates, &query)),
            move |hits| {
                Message::Files(
                    window,
                    FilesMessage::Hits(generation, hits.unwrap_or_default()),
                )
            },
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
            tasks.push(read(window, stale));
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
