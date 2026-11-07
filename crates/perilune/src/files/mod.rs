//! The files sidebar: the focused pane's folder as a tree down the left of a window, with
//! a fuzzy search over it. It drives the shell rather than editing files: double-clicking
//! a folder changes the shell's directory, and paths go to the prompt or the clipboard.

pub mod actions;
pub mod icons;
pub mod select;
pub mod tree;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use iced::{Point, Task, window};

use crate::app::{App, Message};
use crate::workspace::WindowState;
use select::{Click, Selection};
use tree::{Listing, Row, Tree};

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
    /// Open folders of each root shown before, restored on coming back to it.
    remembered: HashMap<PathBuf, HashSet<PathBuf>>,
}

#[derive(Debug, Clone)]
pub enum FilesMessage {
    Listed(PathBuf, Result<Listing, String>),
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
            remembered: HashMap::new(),
        }
    }

    /// The paths of the rows on screen, in order.
    pub fn order(&self) -> Vec<PathBuf> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Entry { entry, .. } => Some(entry.path),
                Row::Note { .. } => None,
            })
            .collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        match self.place {
            Place::Folder(_) => self.tree.rows(),
            _ => Vec::new(),
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.press.is_some()
    }

    /// Shows `place`, keeping the open folders of the root it leaves for later.
    fn show(&mut self, place: Place) {
        if place == self.place {
            return;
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
        self.place = place;
    }
}

/// Runs blocking work on a thread of its own and hands back its result.
fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl std::future::Future<Output = Option<T>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        // The receiver is gone only if the app stopped waiting, which needs no answer.
        if sender.send(work()).is_err() {}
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
                panel.show(place);
                let wanted = panel.tree.take_wanted();
                if !wanted.is_empty() {
                    tasks.push(read(window, wanted));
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
        if !press.moved && press.click == Click::Only && press.path.is_dir() {
            panel.tree.toggle(&press.path);
            let order = panel.order();
            panel.selection.retain(&order);
            let wanted = panel.tree.take_wanted();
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
                    panel.tree.toggle(&cursor);
                    let wanted = panel.tree.take_wanted();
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

    /// Reads again the folders under `dirs` that a sidebar shows.
    pub fn files_changed(&mut self, dirs: &[PathBuf]) -> Task<Message> {
        let windows: Vec<window::Id> = self.windows.keys().copied().collect();
        let mut tasks = Vec::new();
        for window in windows {
            if let Some(panel) = self.files_panel_mut(window) {
                let stale = panel.tree.stale(dirs);
                if !stale.is_empty() {
                    tasks.push(read(window, stale));
                }
            }
        }
        Task::batch(tasks)
    }
}

/// `path` relative to the sidebar's root, or whole when it is outside it.
pub fn relative_to<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}
