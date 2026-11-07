//! What the sidebar does with paths: changes the shell's directory, types paths at the
//! prompt, copies, opens and reveals them, moves them to the trash, and its context menu.

use std::path::{Path, PathBuf};

use iced::{Point, Task, window};

use crate::app::{App, Message};
use crate::overlay::Overlay;
use crate::pane::PaneId;
use crate::workspace::WindowState;

/// Ctrl-Alt-Shift-F12, which no keyboard sends by accident; Perilune's shell plugins bind
/// it to change into the folder the app asked for, leaving the typed line alone.
const CD_KEY: &[u8] = b"\x1b[24;8~";
/// Shells whose Perilune plugin binds `CD_KEY`.
const PLUGIN_SHELLS: &[&str] = &["fish", "zsh"];

/// Something chosen from the sidebar's context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuOp {
    Open,
    Reveal,
    CopyPath,
    CopyRelative,
    Insert,
    ChangeDirectory,
    NewTab,
    Trash,
}

impl MenuOp {
    const ALL: [MenuOp; 8] = [
        MenuOp::ChangeDirectory,
        MenuOp::NewTab,
        MenuOp::Open,
        MenuOp::Reveal,
        MenuOp::Insert,
        MenuOp::CopyPath,
        MenuOp::CopyRelative,
        MenuOp::Trash,
    ];

    pub fn id(self) -> &'static str {
        match self {
            MenuOp::Open => "files:open",
            MenuOp::Reveal => "files:reveal",
            MenuOp::CopyPath => "files:copy-path",
            MenuOp::CopyRelative => "files:copy-relative",
            MenuOp::Insert => "files:insert",
            MenuOp::ChangeDirectory => "files:cd",
            MenuOp::NewTab => "files:new-tab",
            MenuOp::Trash => "files:trash",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.id() == id)
    }

    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "the menu shows on macOS only")
    )]
    fn label(self, count: usize) -> String {
        let plural = |one: &str, many: &str| if count > 1 { many } else { one }.to_owned();
        match self {
            MenuOp::Open => "Open".into(),
            MenuOp::Reveal => "Reveal in Finder".into(),
            MenuOp::CopyPath => plural("Copy Path", "Copy Paths"),
            MenuOp::CopyRelative => plural("Copy Relative Path", "Copy Relative Paths"),
            MenuOp::Insert => plural("Insert Path at Prompt", "Insert Paths at Prompt"),
            MenuOp::ChangeDirectory => "cd Here".into(),
            MenuOp::NewTab => "New Tab Here".into(),
            MenuOp::Trash => "Move to Trash".into(),
        }
    }

    /// Whether it applies to these paths: folder-only actions need exactly one folder.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "the menu shows on macOS only")
    )]
    fn applies(self, paths: &[PathBuf]) -> bool {
        let one_folder = paths.len() == 1 && paths[0].is_dir();
        match self {
            MenuOp::ChangeDirectory | MenuOp::NewTab => one_folder,
            _ => !paths.is_empty(),
        }
    }
}

/// A path as typed at a shell prompt: bare when only safe characters, else single-quoted.
/// Names with control characters are refused, since typing one could run the line.
pub fn quoted(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./~+-:@%,=".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return Some(text.to_owned());
    }
    Some(format!("'{}'", text.replace('\'', r"'\''")))
}

impl App {
    fn following(&self, window: window::Id) -> Option<PaneId> {
        self.windows
            .get(&window)
            .and_then(WindowState::focused_pane)
    }

    fn selected_paths(&self, window: window::Id) -> Vec<PathBuf> {
        self.files_panel(window)
            .map(|panel| panel.selection.in_order(&panel.order()))
            .unwrap_or_default()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into().into());
    }

    /// Asks the shell of the pane the sidebar follows to change into `dir`. It goes
    /// through a request file and a key the shell plugin binds, so whatever is typed at
    /// the prompt stays, and nothing happens while a command runs.
    pub fn change_directory(&mut self, window: window::Id, dir: &Path) -> Task<Message> {
        if let Err(reason) = self.request_cd(window, dir) {
            self.say(reason);
        }
        Task::none()
    }

    fn request_cd(&self, window: window::Id, dir: &Path) -> Result<(), String> {
        let pane = self
            .following(window)
            .and_then(|pane| self.panes.get(&pane))
            .ok_or("No pane to change the directory of.")?;
        if pane.remote.is_some() {
            return Err("That pane's shell is on another machine.".into());
        }
        if pane.is_running() {
            return Err("A command is running; cd once the prompt is back.".into());
        }
        let shell_pid = pane
            .info
            .as_ref()
            .map(|info| info.shell_pid)
            .ok_or("The pane's session has not started yet.")?;
        let shell = i32::try_from(shell_pid)
            .ok()
            .and_then(perilune_pty::process_name)
            .unwrap_or_default();
        if !PLUGIN_SHELLS.contains(&shell.trim_start_matches('-')) {
            return Err("cd from the sidebar needs fish or zsh with Perilune's plugin.".into());
        }
        write_request(&self.paths, shell_pid, dir)?;
        pane.send(CD_KEY);
        Ok(())
    }

    /// Types `paths` at the prompt of the pane under `cursor`, or the focused pane.
    pub fn drop_paths(
        &mut self,
        window: window::Id,
        cursor: Option<Point>,
        paths: &[PathBuf],
    ) -> Task<Message> {
        let pane = cursor
            .and_then(|cursor| self.pane_at(window, cursor))
            .or_else(|| self.following(window));
        match pane {
            Some(pane) => self.insert_paths(pane, paths),
            None => Task::none(),
        }
    }

    pub fn insert_paths(&mut self, pane: PaneId, paths: &[PathBuf]) -> Task<Message> {
        let Some(words) = paths
            .iter()
            .map(|path| quoted(path))
            .collect::<Option<Vec<_>>>()
        else {
            self.say("A name has control characters, so it was not typed.");
            return Task::none();
        };
        if let Some(pane) = self.panes.get(&pane)
            && !words.is_empty()
        {
            pane.send(format!("{} ", words.join(" ")).as_bytes());
        }
        Task::none()
    }

    /// Pops up the context menu for the selection.
    pub fn files_menu(&mut self, window: window::Id) -> Task<Message> {
        let paths = self.selected_paths(window);
        if paths.is_empty() {
            return Task::none();
        }
        self.files_menu_window = Some(window);
        show_menu(window, &paths)
    }

    pub fn on_files_menu(&mut self, op: MenuOp) -> Task<Message> {
        let Some(window) = self.files_menu_window.take() else {
            return Task::none();
        };
        let paths = self.selected_paths(window);
        let Some(first) = paths.first().cloned() else {
            return Task::none();
        };
        match op {
            MenuOp::ChangeDirectory => return self.change_directory(window, &first),
            MenuOp::NewTab => {
                let pane = self.new_session_pane(window, first.to_str().map(str::to_owned));
                if let Some(state) = self.windows.get_mut(&window) {
                    state.add_tab(pane);
                }
                self.save_layout();
            }
            MenuOp::Open | MenuOp::Reveal => {
                for path in &paths {
                    let mut command = std::process::Command::new("/usr/bin/open");
                    if op == MenuOp::Reveal {
                        command.arg("-R");
                    }
                    if let Err(err) = command.arg(path).spawn() {
                        self.say(format!("Could not open {}: {err}", path.display()));
                    }
                }
            }
            MenuOp::CopyPath | MenuOp::CopyRelative => {
                let root = self
                    .files_panel(window)
                    .map(|panel| panel.tree.root.clone())
                    .unwrap_or_default();
                let lines: Vec<String> = paths
                    .iter()
                    .map(|path| {
                        let shown = if op == MenuOp::CopyRelative {
                            super::relative_to(path, &root)
                        } else {
                            path
                        };
                        shown.display().to_string()
                    })
                    .collect();
                return iced::clipboard::write(lines.join("\n"));
            }
            MenuOp::Insert => {
                if let Some(pane) = self.following(window) {
                    return self.insert_paths(pane, &paths);
                }
            }
            MenuOp::Trash => {
                self.overlays.insert(window, Overlay::Trash { paths });
            }
        }
        Task::none()
    }

    /// Moves confirmed paths to the trash, then reads their folders again.
    pub fn trash_paths(&mut self, paths: &[PathBuf]) -> Task<Message> {
        match trash::delete_all(paths) {
            Ok(()) => {
                let noun = if paths.len() == 1 { "item" } else { "items" };
                self.say(format!("Moved {} {noun} to the trash.", paths.len()));
            }
            Err(err) => self.say(format!("Could not move to the trash: {err}")),
        }
        let parents: Vec<PathBuf> = paths
            .iter()
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect();
        self.files_changed(&parents)
    }
}

/// Leaves the path for the shell to collect: `<run>/cd/<shell pid>`, written whole.
fn write_request(paths: &perilune_config::Paths, shell_pid: u32, dir: &Path) -> Result<(), String> {
    let fail = |err: &dyn std::fmt::Display| format!("Could not ask the shell to cd: {err}");
    paths.private_run_dir().map_err(|err| fail(&err))?;
    let requests = paths.cd_requests_dir();
    perilune_config::ensure_private_dir(&requests).map_err(|err| fail(&err))?;
    let target = requests.join(shell_pid.to_string());
    let partial = requests.join(format!("{shell_pid}.partial"));
    let text = dir
        .to_str()
        .ok_or_else(|| fail(&"the folder's name is not UTF-8"))?;
    std::fs::write(&partial, text).map_err(|err| fail(&err))?;
    std::fs::rename(&partial, &target).map_err(|err| fail(&err))
}

#[cfg(target_os = "macos")]
fn show_menu(window: window::Id, paths: &[PathBuf]) -> Task<Message> {
    let count = paths.len();
    let ops: Vec<MenuOp> = MenuOp::ALL
        .into_iter()
        .filter(|op| op.applies(paths))
        .collect();
    // AppKit menus live on the main thread, so the menu is built where it shows.
    window::run(window, move |handle| {
        use muda::{Menu, MenuItem, PredefinedMenuItem};
        let menu = Menu::new();
        let mut appended = Ok(());
        for (at, op) in ops.iter().enumerate() {
            if at > 0 && matches!(op, MenuOp::Open | MenuOp::Insert | MenuOp::Trash) {
                appended = appended.and_then(|()| menu.append(&PredefinedMenuItem::separator()));
            }
            let item = MenuItem::with_id(op.id(), op.label(count), true, None);
            appended = appended.and_then(|()| menu.append(&item));
        }
        let shown = appended.map_err(|err| err.to_string()).and_then(|()| {
            perilune_macos::show_context_menu(&handle, &menu).map_err(|err| err.to_string())
        });
        if let Err(err) = shown {
            eprintln!("perilune: could not show the files menu: {err}");
        }
    })
    .discard()
}

#[cfg(not(target_os = "macos"))]
fn show_menu(_window: window::Id, _paths: &[PathBuf]) -> Task<Message> {
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted_only_when_they_need_it() {
        assert_eq!(
            quoted(Path::new("/tmp/plain-name.rs")).as_deref(),
            Some("/tmp/plain-name.rs")
        );
        assert_eq!(
            quoted(Path::new("/tmp/two words")).as_deref(),
            Some("'/tmp/two words'")
        );
        assert_eq!(
            quoted(Path::new("/tmp/it's")).as_deref(),
            Some(r"'/tmp/it'\''s'")
        );
        assert_eq!(
            quoted(Path::new("/tmp/$(rm)")).as_deref(),
            Some("'/tmp/$(rm)'")
        );
        assert_eq!(quoted(Path::new("/tmp/line\nbreak")), None);
    }

    #[test]
    fn menu_ids_round_trip_and_folder_actions_need_one_folder() {
        for op in MenuOp::ALL {
            assert_eq!(MenuOp::from_id(op.id()), Some(op));
        }
        let dir = std::env::temp_dir();
        assert!(MenuOp::ChangeDirectory.applies(std::slice::from_ref(&dir)));
        assert!(!MenuOp::ChangeDirectory.applies(&[dir.clone(), dir.clone()]));
        assert!(MenuOp::CopyPath.applies(&[dir.clone(), dir]));
    }

    #[test]
    fn a_cd_request_lands_whole_where_the_shell_looks() {
        let root = tempfile::tempdir().expect("temp dir");
        let base = root.path().to_path_buf();
        let paths = perilune_config::Paths::from_lookup(|key| match key {
            "HOME" => Some(base.clone()),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .expect("paths");
        write_request(&paths, 4242, Path::new("/tmp/some place")).expect("written");
        let requests = paths.cd_requests_dir();
        let written = std::fs::read_to_string(requests.join("4242")).expect("request");
        assert_eq!(written, "/tmp/some place");
        assert!(!requests.join("4242.partial").exists());
    }
}
