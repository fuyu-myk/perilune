//! What the sidebar does with paths: changes the shell's directory, types paths at the
//! prompt, copies, opens and reveals them, moves them to the trash, and its context menu.

use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::{Point, Task, window};
use perilune_safety::text::reveal_line;

use super::guard::{self, TrashCheck};
use super::tree::Kind;
use super::{FilesMessage, FilesPanel, off_thread};
use crate::app::{App, Message};
use crate::drawn_menu::{DrawnMenu, Line};
use crate::overlay::Overlay;
use crate::pane::PaneId;
use crate::workspace::WindowState;

/// Ctrl-Alt-Shift-F12, which no keyboard sends by accident; Perilune's shell plugins bind
/// it to change into the folder the app asked for, leaving the typed line alone.
const CD_KEY: &[u8] = b"\x1b[24;8~";
/// Shells whose Perilune plugin binds `CD_KEY`.
const PLUGIN_SHELLS: &[&str] = &["fish", "zsh", "bash"];
/// How long the shell has to take a cd request before it is withdrawn.
const CD_PATIENCE: Duration = Duration::from_secs(2);

/// The selection a context menu was opened for, which its choice acts on.
pub struct MenuFor {
    window: window::Id,
    paths: Vec<(PathBuf, Kind)>,
}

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

    fn label(self, count: usize) -> String {
        let plural = |one: &str, many: &str| if count > 1 { many } else { one }.to_owned();
        match self {
            MenuOp::Open => "Open".into(),
            MenuOp::Reveal if cfg!(target_os = "macos") => "Reveal in Finder".into(),
            MenuOp::Reveal => "Show in Folder".into(),
            MenuOp::CopyPath => plural("Copy Path", "Copy Paths"),
            MenuOp::CopyRelative => plural("Copy Relative Path", "Copy Relative Paths"),
            MenuOp::Insert => plural("Insert Path at Prompt", "Insert Paths at Prompt"),
            MenuOp::ChangeDirectory => "cd Here".into(),
            MenuOp::NewTab => "New Tab Here".into(),
            MenuOp::Trash => "Move to Trash".into(),
        }
    }

    /// Whether it applies to these rows: folder-only actions need exactly one folder.
    fn applies(self, paths: &[(PathBuf, Kind)]) -> bool {
        let one_folder = matches!(paths, [(_, Kind::Dir)]);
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

/// Runs `/usr/bin/open`, reaping it once it exits.
#[cfg(target_os = "macos")]
fn open(path: &Path, reveal: bool) -> Result<(), String> {
    let mut command = std::process::Command::new("/usr/bin/open");
    if reveal {
        command.arg("-R");
    }
    let mut child = command.arg(path).spawn().map_err(|err| err.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens `path` with the desktop's handler for it, or, to reveal it, the folder it is in.
#[cfg(not(target_os = "macos"))]
fn open(path: &Path, reveal: bool) -> Result<(), String> {
    let target = if reveal {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let mut child = std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map_err(|err| format!("xdg-open: {err}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// What the menu offers for `paths`, in order.
fn ops_for(paths: &[(PathBuf, Kind)]) -> Vec<MenuOp> {
    MenuOp::ALL
        .into_iter()
        .filter(|op| op.applies(paths))
        .collect()
}

/// Whether a separator goes before `op`, the `at`th the menu offers.
fn separated(at: usize, op: MenuOp) -> bool {
    at > 0 && matches!(op, MenuOp::Open | MenuOp::Insert | MenuOp::Trash)
}

/// The menu for `paths` as a drawn menu shows it.
fn lines(paths: &[(PathBuf, Kind)]) -> Vec<Line> {
    let mut lines = Vec::new();
    for (at, op) in ops_for(paths).into_iter().enumerate() {
        if separated(at, op) {
            lines.push(Line::Separator);
        }
        lines.push(Line::choice(op.id(), op.label(paths.len())));
    }
    lines
}

impl App {
    fn following(&self, window: window::Id) -> Option<PaneId> {
        self.windows
            .get(&window)
            .and_then(WindowState::focused_pane)
    }

    fn selected_paths(&self, window: window::Id) -> Vec<(PathBuf, Kind)> {
        self.files_panel(window)
            .map(FilesPanel::chosen)
            .unwrap_or_default()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into().into());
    }

    /// Asks the shell of the pane the sidebar follows to change into `dir`. It goes
    /// through a request file and a key the shell plugin binds, so whatever is typed at
    /// the prompt stays, and the host types the key only while the shell holds the
    /// terminal.
    pub fn change_directory(&mut self, window: window::Id, dir: &Path) -> Task<Message> {
        let (request, asked) = match self.request_cd(window, dir) {
            Ok(sent) => sent,
            Err(reason) => {
                self.say(reason);
                return Task::none();
            }
        };
        // A shell started before its plugin could cd ignores the key, so a request still
        // waiting later was not taken.
        let check = off_thread(move || {
            std::thread::sleep(CD_PATIENCE);
            withdraw_untaken(&request, &asked)
        });
        Task::perform(check, move |untaken| {
            Message::Files(window, FilesMessage::CdUntaken(untaken.unwrap_or(false)))
        })
    }

    /// Writes the request and types the key; the request's path and the folder it asks for.
    fn request_cd(&self, window: window::Id, dir: &Path) -> Result<(PathBuf, String), String> {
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
        let group =
            i32::try_from(shell_pid).map_err(|_| "The shell's process id is out of range.")?;
        let shell = perilune_pty::process_name(group).unwrap_or_default();
        if !PLUGIN_SHELLS.contains(&shell.trim_start_matches('-')) {
            return Err(
                "cd from the sidebar needs fish, zsh or bash with Perilune's plugin.".into(),
            );
        }
        let asked = dir
            .to_str()
            .ok_or("The folder's name is not UTF-8, so the shell cannot be asked.")?;
        let request = write_request(&self.paths, shell_pid, asked)?;
        pane.type_while_holding(group, CD_KEY);
        Ok((request, asked.to_owned()))
    }

    /// Types `paths` at the prompt of the pane under `cursor`; dropped anywhere else,
    /// nothing is typed.
    pub fn drop_paths(
        &mut self,
        window: window::Id,
        cursor: Point,
        paths: &[PathBuf],
    ) -> Task<Message> {
        match self.pane_at(window, cursor) {
            Some(pane) => self.insert_paths(pane, paths),
            None => Task::none(),
        }
    }

    /// Types quoted paths at a pane's prompt as a paste, so line editors and full-screen
    /// programs take them as text rather than keys.
    pub fn insert_paths(&mut self, pane: PaneId, paths: &[PathBuf]) -> Task<Message> {
        if self.reaches_remote(pane) {
            self.say("Paths on this machine mean nothing on another, so none were typed.");
            return Task::none();
        }
        let Some(words) = paths
            .iter()
            .map(|path| quoted(path))
            .collect::<Option<Vec<_>>>()
        else {
            self.say("A name has control characters, so it was not typed.");
            return Task::none();
        };
        if !words.is_empty() {
            self.send_paste(pane, &format!("{} ", words.join(" ")));
        }
        Task::none()
    }

    /// Pops up the context menu for the selection.
    pub fn files_menu(&mut self, window: window::Id) -> Task<Message> {
        let paths = self.selected_paths(window);
        if paths.is_empty() {
            return Task::none();
        }
        let shown = show_menu(window, &paths);
        let task = match shown {
            Some(shown) => shown,
            None => self.open_drawn_menu(window, DrawnMenu::new(lines(&paths))),
        };
        self.files_menu_for = Some(MenuFor { window, paths });
        task
    }

    pub fn on_files_menu(&mut self, op: MenuOp) -> Task<Message> {
        let Some(MenuFor { window, paths }) = self.files_menu_for.take() else {
            return Task::none();
        };
        let Some((first, _)) = paths.first().cloned() else {
            return Task::none();
        };
        let plain: Vec<PathBuf> = paths.into_iter().map(|(path, _)| path).collect();
        match op {
            MenuOp::ChangeDirectory => return self.change_directory(window, &first),
            MenuOp::NewTab => {
                let pane = self.new_session_pane(window, first.to_str().map(str::to_owned));
                if let Some(state) = self.windows.get_mut(&window) {
                    state.add_tab(pane);
                }
                self.save_layout();
            }
            MenuOp::Open => {
                let check = off_thread(move || {
                    let programs = guard::programs(&plain);
                    (plain, programs)
                });
                return Task::perform(check, move |checked| {
                    Message::Files(window, FilesMessage::OpenChecked(checked))
                });
            }
            MenuOp::Reveal => self.open_paths(&plain, true),
            MenuOp::CopyPath | MenuOp::CopyRelative => {
                let root = self
                    .files_panel(window)
                    .map(|panel| panel.tree.root.clone())
                    .unwrap_or_default();
                let lines: Vec<String> = plain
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
                    return self.insert_paths(pane, &plain);
                }
            }
            MenuOp::Trash => {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                let check = off_thread(move || {
                    let verdict = guard::check_trash(&plain, home.as_deref());
                    (plain, verdict)
                });
                return Task::perform(check, move |checked| {
                    Message::Files(window, FilesMessage::TrashChecked(checked))
                });
            }
        }
        Task::none()
    }

    /// Asks before trashing what the checks allow, or says why not.
    pub fn ask_to_trash(
        &mut self,
        window: window::Id,
        checked: Option<(Vec<PathBuf>, TrashCheck)>,
    ) {
        match checked {
            Some((paths, TrashCheck::Ask { outside_home })) => {
                self.overlays.insert(
                    window,
                    Overlay::Trash {
                        paths,
                        outside_home,
                    },
                );
            }
            Some((_, TrashCheck::Refused(path))) => self.say(format!(
                "Not moving {} to the trash: the sidebar leaves system folders and home \
                 folders alone.",
                reveal_line(&path.display().to_string())
            )),
            None => self.say("Could not check what would go to the trash."),
        }
    }

    /// Opens the paths, asking first when some of them run as programs.
    pub fn ask_to_open(
        &mut self,
        window: window::Id,
        checked: Option<(Vec<PathBuf>, Vec<PathBuf>)>,
    ) {
        match checked {
            Some((paths, programs)) if programs.is_empty() => self.open_paths(&paths, false),
            Some((paths, programs)) => {
                self.overlays
                    .insert(window, Overlay::Open { paths, programs });
            }
            None => self.say("Could not check what opening would run."),
        }
    }

    /// Opens each path with its app, or shows it in Finder.
    pub fn open_paths(&mut self, paths: &[PathBuf], reveal: bool) {
        for path in paths {
            if let Err(err) = open(path, reveal) {
                let shown = reveal_line(&path.display().to_string());
                self.say(format!("Could not open {shown}: {err}"));
            }
        }
    }

    /// Copies the selected rows' paths, one per line; `None` when none is selected.
    pub fn copy_file_paths(&self, window: window::Id) -> Option<Task<Message>> {
        let paths = self.selected_paths(window);
        if paths.is_empty() {
            return None;
        }
        let lines: Vec<String> = paths
            .iter()
            .map(|(path, _)| path.display().to_string())
            .collect();
        Some(iced::clipboard::write(lines.join("\n")))
    }

    /// Moves confirmed paths to the trash off the main thread; Finder may first ask
    /// whether Perilune can control it.
    pub fn trash_paths(&mut self, window: window::Id, paths: Vec<PathBuf>) -> Task<Message> {
        let parents: Vec<PathBuf> = paths
            .iter()
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect();
        let count = paths.len();
        let work = move || {
            trash::delete_all(&paths)
                .map(|()| count)
                .map_err(|err| err.to_string())
        };
        Task::perform(off_thread(work), move |result| {
            let result = result.unwrap_or_else(|| Err("the trash did not answer".into()));
            Message::Files(window, FilesMessage::Trashed(result, parents))
        })
    }
}

/// Leaves the path for the shell to collect: `<run>/cd/<shell pid>`, written whole.
fn write_request(
    paths: &perilune_config::Paths,
    shell_pid: u32,
    dir: &str,
) -> Result<PathBuf, String> {
    let fail = |err: &dyn std::fmt::Display| format!("Could not ask the shell to cd: {err}");
    paths.private_run_dir().map_err(|err| fail(&err))?;
    let requests = paths.cd_requests_dir();
    perilune_config::ensure_private_dir(&requests).map_err(|err| fail(&err))?;
    let target = requests.join(shell_pid.to_string());
    let partial = requests.join(format!("{shell_pid}.partial"));
    std::fs::write(&partial, dir).map_err(|err| fail(&err))?;
    std::fs::rename(&partial, &target).map_err(|err| fail(&err))?;
    Ok(target)
}

/// Removes the request at `request` if it still asks for `dir`, so a shell that never
/// took it cannot cd long after; true when it was still waiting.
fn withdraw_untaken(request: &Path, dir: &str) -> bool {
    if !std::fs::read_to_string(request).is_ok_and(|asked| asked == dir) {
        return false;
    }
    match std::fs::remove_file(request) {
        // The shell took it just now.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        _ => true,
    }
}

/// Shows the menu for `paths` as the platform's own, where there is one.
#[cfg(target_os = "macos")]
fn show_menu(window: window::Id, paths: &[(PathBuf, Kind)]) -> Option<Task<Message>> {
    if crate::drawn_menu::forced() {
        return None;
    }
    let count = paths.len();
    let ops = ops_for(paths);
    // AppKit menus live on the main thread, so the menu is built where it shows.
    let shown = window::run(window, move |handle| {
        use muda::{Menu, MenuItem, PredefinedMenuItem};
        let menu = Menu::new();
        let mut appended = Ok(());
        for (at, op) in ops.iter().enumerate() {
            if separated(at, *op) {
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
    });
    Some(shown.discard())
}

#[cfg(not(target_os = "macos"))]
fn show_menu(_window: window::Id, _paths: &[(PathBuf, Kind)]) -> Option<Task<Message>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawn_files_menu_offers_what_the_native_one_does() {
        let folder = [(PathBuf::from("/tmp/src"), Kind::Dir)];
        let menu = lines(&folder);
        let ids: Vec<Option<&str>> = menu
            .iter()
            .map(|line| match line {
                Line::Choice { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            [
                Some("files:cd"),
                Some("files:new-tab"),
                None,
                Some("files:open"),
                Some("files:reveal"),
                None,
                Some("files:insert"),
                Some("files:copy-path"),
                Some("files:copy-relative"),
                None,
                Some("files:trash"),
            ]
        );
        for id in ids.into_iter().flatten() {
            assert!(MenuOp::from_id(id).is_some(), "{id} goes nowhere");
        }
        let two_files = [
            (PathBuf::from("/tmp/a"), Kind::File),
            (PathBuf::from("/tmp/b"), Kind::File),
        ];
        let menu = lines(&two_files);
        assert_eq!(
            menu[0],
            Line::choice("files:open", "Open"),
            "no separator first"
        );
        assert!(menu.contains(&Line::choice("files:copy-path", "Copy Paths")));
        assert!(!menu.contains(&Line::choice("files:cd", "cd Here")));
    }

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
        let dir = (PathBuf::from("/a"), Kind::Dir);
        let file = (PathBuf::from("/a/b"), Kind::File);
        assert!(MenuOp::ChangeDirectory.applies(std::slice::from_ref(&dir)));
        assert!(!MenuOp::ChangeDirectory.applies(&[dir.clone(), dir.clone()]));
        assert!(!MenuOp::NewTab.applies(std::slice::from_ref(&file)));
        assert!(MenuOp::CopyPath.applies(&[dir, file]));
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
        let request = write_request(&paths, 4242, "/tmp/some place").expect("written");
        let requests = paths.cd_requests_dir();
        assert_eq!(request, requests.join("4242"));
        let written = std::fs::read_to_string(&request).expect("request");
        assert_eq!(written, "/tmp/some place");
        assert!(!requests.join("4242.partial").exists());
    }

    #[test]
    fn a_request_the_shell_never_took_is_withdrawn_once() {
        let root = tempfile::tempdir().expect("temp dir");
        let request = root.path().join("4242");
        std::fs::write(&request, "/tmp/a").expect("request");
        assert!(
            !withdraw_untaken(&request, "/tmp/b"),
            "a newer request is left alone"
        );
        assert!(request.exists());
        assert!(withdraw_untaken(&request, "/tmp/a"));
        assert!(!request.exists());
        assert!(
            !withdraw_untaken(&request, "/tmp/a"),
            "a request that is gone was taken"
        );
    }
}
