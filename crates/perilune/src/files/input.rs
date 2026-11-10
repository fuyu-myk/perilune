//! What clicks, drags, keys and finished background work do to a files sidebar.

use std::sync::Arc;

use iced::widget::scrollable::AbsoluteOffset;
use iced::{Task, window};

use super::select::Click;
use super::tree::Kind;
use super::{FilesMessage, LIST_ID, Press, WIDTH, read, view};
use crate::app::{App, Message};

impl App {
    pub fn on_files(&mut self, window: window::Id, message: FilesMessage) -> Task<Message> {
        let modifiers = self.modifiers;
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        match message {
            FilesMessage::Listed(listings) => {
                for (dir, listing) in listings {
                    if dir.starts_with(&panel.tree.root) {
                        panel.tree.listed(dir, listing);
                    }
                }
                panel.changed();
                panel.tidy_selection();
                let wanted = panel.tree.take_wanted();
                return read(window, wanted);
            }
            FilesMessage::Git(root, view) => {
                if panel.git_busy.as_ref() == Some(&root) {
                    panel.git_busy = None;
                }
                let current = panel.root() == Some(root.as_path());
                if current {
                    panel.git = view;
                    panel.changed();
                }
                if std::mem::take(&mut panel.git_again) || !current {
                    return self.request_git(window);
                }
            }
            FilesMessage::Indexed(root, candidates) => {
                if panel.indexing.as_ref() == Some(&root) {
                    panel.indexing = None;
                }
                if panel.root() == Some(root.as_path()) {
                    panel.index = Some((root, Arc::new(candidates)));
                    return self.request_hits(window);
                }
                return self.request_index(window);
            }
            FilesMessage::Hits(generation, hits) => {
                if generation == panel.search_generation {
                    panel.hits = hits;
                    panel.changed();
                    panel.tidy_selection();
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
                let shown = panel.shown();
                panel.selection.click(&path, click, &shown.order);
                panel.press = Some(Press {
                    path,
                    click,
                    moved: false,
                    cursor: None,
                });
            }
            FilesMessage::Enter(path) => {
                panel.hovered = Some(path.clone());
                if let Some(press) = panel.press.as_mut()
                    && press.path != path
                {
                    press.moved = true;
                    let shown = panel.shown();
                    panel.selection.drag_to(&path, &shown.order);
                }
            }
            FilesMessage::Exit(path) => {
                if panel.hovered.as_ref() == Some(&path) {
                    panel.hovered = None;
                }
            }
            FilesMessage::Moved(cursor) => {
                if let Some(press) = panel.press.as_mut() {
                    press.cursor = Some(cursor);
                }
            }
            FilesMessage::Released => return self.files_released(window),
            FilesMessage::PressedElsewhere => {
                // A press left over from a release never heard: the pointer is already
                // outside the sidebar, so this click is not the one that began it.
                if panel
                    .press
                    .as_ref()
                    .is_some_and(|press| press.cursor.is_some_and(|cursor| cursor.x > WIDTH))
                {
                    panel.press = None;
                }
            }
            FilesMessage::CancelPress => panel.press = None,
            FilesMessage::DoubleClick(path) => {
                panel.press = None;
                if panel.kind_of(&path) == Some(Kind::Dir) {
                    return self.change_directory(window, &path);
                }
            }
            FilesMessage::Context(path) => {
                panel.press = None;
                if !panel.selection.contains(&path) {
                    let shown = panel.shown();
                    panel.selection.click(&path, Click::Only, &shown.order);
                }
                return self.files_menu(window);
            }
            FilesMessage::Scrolled(offset, height) => panel.scroll = (offset, height),
            FilesMessage::Query(query) => {
                panel.focused = true;
                panel.query = query;
                // A new query starts with nothing chosen, so Enter picks a match first.
                panel.selection.clear();
                if !panel.searching() {
                    panel.index = None;
                }
                panel.scroll.0 = 0.0;
                panel.changed();
                let hits = self.request_hits(window);
                return Task::batch([hits, self.request_index(window)]);
            }
            FilesMessage::Submit => {
                let shown = panel.shown();
                let chosen = panel
                    .selection
                    .cursor
                    .clone()
                    .filter(|cursor| shown.order.contains(cursor));
                let Some(chosen) = chosen else {
                    if let Some(first) = shown.order.first() {
                        panel.selection.click(first, Click::Only, &shown.order);
                    }
                    return Task::none();
                };
                if panel.kind_of(&chosen) == Some(Kind::Dir) {
                    return self.change_directory(window, &chosen);
                }
            }
            FilesMessage::CollapseAll => {
                panel.tree.collapse_all();
                panel.changed();
                panel.tidy_selection();
            }
            FilesMessage::Refresh => {
                let shown = panel.tree.shown_dirs();
                let stale = panel.tree.stale(&shown);
                let reads = read(window, stale);
                return Task::batch([reads, self.request_git(window)]);
            }
            FilesMessage::Trashed(result, parents) => {
                self.notice = Some(
                    match result {
                        Ok(1) => "Moved 1 item to the trash.".to_owned(),
                        Ok(count) => format!("Moved {count} items to the trash."),
                        Err(err) => format!(
                            "Could not move to the trash: {}",
                            perilune_safety::text::reveal_line(&err)
                        ),
                    }
                    .into(),
                );
                return self.files_changed(&parents);
            }
            FilesMessage::CdUntaken(true) => {
                self.notice = Some(
                    "The shell did not take the cd. Shells started before Perilune was \
                     updated cannot, but a new tab can; bash older than 4.4 never can."
                        .into(),
                );
            }
            FilesMessage::CdUntaken(false) => {}
            FilesMessage::TrashChecked(checked) => self.ask_to_trash(window, checked),
            FilesMessage::OpenChecked(checked) => self.ask_to_open(window, checked),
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
        if let Some(cursor) = press.cursor.filter(|cursor| cursor.x > WIDTH) {
            let paths: Vec<_> = panel.chosen().into_iter().map(|(path, _)| path).collect();
            return self.drop_paths(window, cursor, &paths);
        }
        let folder = panel.kind_of(&press.path) == Some(Kind::Dir);
        if !press.moved && press.click == Click::Only && !panel.searching() && folder {
            let wanted = panel.tree.toggle(&press.path);
            panel.changed();
            panel.tidy_selection();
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
        let shown = panel.shown();
        match key {
            Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                let by = if matches!(key, Key::Named(Named::ArrowDown)) {
                    1
                } else {
                    -1
                };
                panel.selection.step(by, shift, &shown.order);
                return self.reveal_cursor(window);
            }
            Key::Named(Named::ArrowRight | Named::ArrowLeft) => {
                let open = matches!(key, Key::Named(Named::ArrowRight));
                let Some(cursor) = panel.selection.cursor.clone() else {
                    return Task::none();
                };
                let folder = panel.kind_of(&cursor) == Some(Kind::Dir);
                if folder && !panel.searching() && panel.tree.expanded.contains(&cursor) != open {
                    let wanted = panel.tree.toggle(&cursor);
                    panel.changed();
                    panel.tidy_selection();
                    return read(window, wanted);
                }
                if !open
                    && let Some(parent) = cursor
                        .parent()
                        .filter(|parent| shown.order.iter().any(|path| path.as_path() == *parent))
                {
                    panel.selection.click(parent, Click::Only, &shown.order);
                    return self.reveal_cursor(window);
                }
            }
            Key::Named(Named::Enter) => {
                if let Some(cursor) = panel.selection.cursor.clone()
                    && panel.kind_of(&cursor) == Some(Kind::Dir)
                {
                    return self.change_directory(window, &cursor);
                }
            }
            Key::Named(Named::Escape) => panel.focused = false,
            // Typing starts a search, as in VS Code's explorer.
            _ => {
                if let Some(typed) =
                    text.filter(|typed| !typed.is_empty() && !typed.chars().any(char::is_control))
                {
                    let query = format!("{}{typed}", panel.query);
                    let searched = self.on_files(window, FilesMessage::Query(query));
                    return Task::batch([searched, view::focus_search()]);
                }
            }
        }
        Task::none()
    }

    /// Scrolls the list so the keyboard's row shows.
    fn reveal_cursor(&mut self, window: window::Id) -> Task<Message> {
        let Some(panel) = self.files_panel_mut(window) else {
            return Task::none();
        };
        let shown = panel.shown();
        let Some(at) = panel.selection.cursor.as_deref().and_then(|cursor| {
            shown
                .rows
                .iter()
                .position(|row| view::row_path(row) == Some(cursor))
        }) else {
            return Task::none();
        };
        let (offset, height) = panel.scroll;
        let top = at as f32 * view::ROW_HEIGHT;
        let bottom = top + view::ROW_HEIGHT;
        let target = if top < offset {
            top
        } else if height > 0.0 && bottom > offset + height {
            bottom - height
        } else {
            return Task::none();
        };
        panel.scroll.0 = target;
        iced::widget::operation::scroll_to(LIST_ID, AbsoluteOffset { x: 0.0, y: target })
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
}
