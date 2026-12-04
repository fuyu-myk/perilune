//! What each app action does, whether it came from a shortcut or the palette.

use iced::widget::pane_grid::Direction;
use iced::{Task, window};
use perilune_client::Connection;
use perilune_config::{AppAction, Config, StartIn};
use perilune_term::alacritty_terminal::grid::Scroll;

use crate::app::{App, Message};
use crate::overlay::Overlay;
use crate::palette::{PaletteMode, PaletteState};
use crate::workspace::{WindowState, axis_for_split_down, axis_for_split_right};

/// What an action does to the floating agents pane, which sits outside the layout.
#[derive(Debug, PartialEq, Eq)]
enum Floating {
    /// The action works on the floating pane itself, or on the app as a whole.
    Keep,
    /// The action would work on a pane behind it, so it only puts the floating pane away.
    Close,
    /// The floating pane goes, then the action goes ahead.
    CloseAndGo,
}

fn floating_rule(action: AppAction) -> Floating {
    use AppAction::*;
    match action {
        Agents | AgentsSidebar | History | Hints | Copy | Paste | ClearScrollback | FontBigger
        | FontSmaller | FontReset | Settings | ReloadConfig | Quit | BroadcastInput | CopyMode
        | CheckForUpdates | ViewRelease | Unbound => Floating::Keep,
        ClosePane | CloseTab | EndSession | MovePaneToTab | MovePaneToWindow | ZoomPane
        | FocusLeft | FocusRight | FocusUp | FocusDown | ResizeLeft | ResizeRight | ResizeUp
        | ResizeDown | PreviousPrompt | NextPrompt | CopyLastOutput | SelectPreviousBlock
        | SelectNextBlock | FoldBlock | UnfoldAllBlocks => Floating::Close,
        RenameTab | AddTabToNewGroup | RemoveTabFromGroup => Floating::CloseAndGo,
        _ => Floating::CloseAndGo,
    }
}

impl App {
    pub fn perform(&mut self, window: window::Id, action: AppAction) -> Task<Message> {
        use AppAction::*;
        if self
            .windows
            .get(&window)
            .is_some_and(|state| state.floating.is_some())
        {
            match floating_rule(action) {
                Floating::Keep => {}
                Floating::Close => {
                    self.close_floating(window);
                    return Task::none();
                }
                Floating::CloseAndGo => self.close_floating(window),
            }
        }
        match action {
            NewTab => {
                let cwd = start_dir(self.config.session.start_in, || self.focused_cwd(window));
                let pane = self.new_session_pane(window, cwd);
                if let Some(state) = self.windows.get_mut(&window) {
                    state.add_tab(pane);
                }
                self.save_layout();
            }
            NewWindow => return self.open_window(),
            SplitRight | SplitDown => {
                let axis = if action == SplitRight {
                    axis_for_split_right()
                } else {
                    axis_for_split_down()
                };
                // A split from a remote pane opens on its host, in its folder.
                let pane = match self.focused_remote(window) {
                    Some((host, cwd)) => {
                        let seed = crate::layout::PaneSeed {
                            cwd,
                            ..Default::default()
                        };
                        self.remote_pane(window, host, seed)
                    }
                    None => {
                        let start_in = self.config.session.start_in;
                        let cwd = start_dir(start_in, || self.focused_cwd(window));
                        self.new_session_pane(window, cwd)
                    }
                };
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.split(axis, pane);
                }
                self.save_layout();
            }
            ClosePane => return self.close_focused(window),
            CloseTab => {
                let active = self.windows.get(&window).map(|state| state.active);
                return active.map_or_else(Task::none, |index| self.close_tab(window, index));
            }
            EndSession => {
                let pane = self
                    .windows
                    .get(&window)
                    .and_then(WindowState::focused_pane);
                return pane.map_or_else(Task::none, |pane| self.confirm_end(window, pane));
            }
            FocusLeft | FocusRight | FocusUp | FocusDown => {
                let direction = match action {
                    FocusLeft => Direction::Left,
                    FocusRight => Direction::Right,
                    FocusUp => Direction::Up,
                    _ => Direction::Down,
                };
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.focus_towards(direction);
                }
            }
            NextTab | PreviousTab => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.cycle(action == NextTab);
                }
            }
            Tab1 | Tab2 | Tab3 | Tab4 | Tab5 | Tab6 | Tab7 | Tab8 | Tab9 => {
                let index = AppAction::ALL
                    .iter()
                    .position(|candidate| *candidate == action)
                    .unwrap_or(0)
                    - AppAction::ALL
                        .iter()
                        .position(|candidate| *candidate == Tab1)
                        .unwrap_or(0);
                if let Some(state) = self.windows.get_mut(&window) {
                    let last = state.tabs.len().saturating_sub(1);
                    state.select(if action == Tab9 { last } else { index });
                }
            }
            ResizeLeft | ResizeRight | ResizeUp | ResizeDown => {
                let direction = match action {
                    ResizeLeft => Direction::Left,
                    ResizeRight => Direction::Right,
                    ResizeUp => Direction::Up,
                    _ => Direction::Down,
                };
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.nudge_divider(direction);
                }
                self.save_layout();
            }
            RenameTab | AddTabToNewGroup | RemoveTabFromGroup => {
                return self.tab_action(window, action);
            }
            MovePaneToTab | MovePaneToWindow => {
                return self.move_focused_pane(window, action == MovePaneToWindow);
            }
            ZoomPane => {
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.toggle_zoom();
                }
            }
            BroadcastInput => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.toggle_broadcast();
                }
            }
            CopyMode => self.toggle_copy_mode(window),
            Agents => return self.toggle_floating(window, "agents"),
            History => return self.toggle_floating(window, "log"),
            Hints => return self.open_hints(window),
            AgentsSidebar => return self.toggle_agents_sidebar(window),
            FilesSidebar => return self.toggle_files(window),
            Palette | Sessions | NewRemoteTab | WatchSession => {
                let mode = match action {
                    Palette => PaletteMode::Commands,
                    Sessions => PaletteMode::Sessions,
                    WatchSession => PaletteMode::Watch,
                    _ => PaletteMode::Hosts,
                };
                let state = PaletteState::open(self, window, mode);
                self.overlays.insert(window, Overlay::Palette(state));
                if mode == PaletteMode::Hosts {
                    let hosts = self.load_hosts(window);
                    return Task::batch([crate::palette::focus_input(), hosts]);
                }
                return crate::palette::focus_input();
            }
            Settings => return self.open_settings(),
            Copy => {
                if self.files_focused(window)
                    && let Some(task) = self.copy_file_paths(window)
                {
                    return task;
                }
                return self.copy_selection(window);
            }
            Paste => {
                let Some(pane) = self
                    .windows
                    .get(&window)
                    .and_then(WindowState::focused_pane)
                else {
                    return Task::none();
                };
                return iced::clipboard::read().map(move |text| Message::Paste(pane, text));
            }
            CopyLastOutput => return self.copy_last_output(window),
            Find => {
                let pane = self
                    .windows
                    .get(&window)
                    .and_then(WindowState::focused_pane);
                return pane.map_or_else(Task::none, |pane| self.open_search(window, pane));
            }
            ClearScrollback => {
                if let Some(pane) = self
                    .windows
                    .get(&window)
                    .and_then(WindowState::focused_pane)
                    .and_then(|pane| self.panes.get(&pane))
                {
                    let mut screen = pane.screen();
                    let term = screen.term_mut();
                    term.scroll_display(Scroll::Bottom);
                    term.grid_mut().clear_history();
                    pane.marks().clear();
                    drop(screen);
                    pane.send(b"\x0c");
                }
            }
            PreviousPrompt | NextPrompt => {
                let pane = self
                    .windows
                    .get(&window)
                    .and_then(WindowState::focused_pane);
                if let Some(pane) = pane.and_then(|pane| self.panes.get(&pane)) {
                    pane.jump_to_prompt(action == PreviousPrompt);
                }
            }
            SelectPreviousBlock | SelectNextBlock | FoldBlock | UnfoldAllBlocks => {
                return self.block_action(window, action);
            }
            FontBigger => self.adjust_font(1.0),
            FontSmaller => self.adjust_font(-1.0),
            FontReset => {
                self.font_delta = 0.0;
                self.adjust_font(0.0);
            }
            ReloadConfig => match Config::load_reporting(&self.paths) {
                Ok(loaded) => {
                    let notice = loaded.notice();
                    self.notice = Some(notice.as_deref().unwrap_or("Settings reloaded.").into());
                    return self.apply_config(loaded.config);
                }
                Err(err) => self.notice = Some(format!("Kept the previous settings: {err}").into()),
            },
            Quit => return self.quit(),
            CheckForUpdates => return self.check_for_updates(true),
            ViewRelease => self.view_release(),
            InstallUpdate => return self.install_update(Some(window)),
            Unbound => {}
        }
        Task::none()
    }

    /// The focused pane's folder on this machine; a remote pane's is on its host.
    pub fn focused_cwd(&self, window: window::Id) -> Option<String> {
        self.windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))
            .filter(|pane| !pane.is_remote())
            .and_then(|pane| pane.cwd.clone())
    }

    fn adjust_font(&mut self, step: f32) {
        self.font_delta = (self.font_delta + step).clamp(-8.0, 40.0);
        self.font.size = (self.config.app.font_size + self.font_delta).clamp(6.0, 72.0);
        self.refresh_cells();
    }

    fn copy_last_output(&mut self, window: window::Id) -> Task<Message> {
        if let Some(task) = self.ask_remote_last_output(window) {
            return task;
        }
        let Some(id) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))
            .and_then(|pane| pane.session_id())
        else {
            return Task::none();
        };
        let paths = self.paths.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    Connection::open(&paths, id)
                        .and_then(|mut connection| connection.last_output())
                        .map_err(|err| err.to_string())
                })
                .await
                .unwrap_or_else(|err| Err(err.to_string()))
            },
            move |result| Message::LastOutput(window, result),
        )
    }

    /// Moves the focused pane, still attached, into a tab or window of its own.
    fn move_focused_pane(&mut self, window: window::Id, to_window: bool) -> Task<Message> {
        let Some(state) = self.windows.get_mut(&window) else {
            return Task::none();
        };
        let Some(pane) = state.focused_pane() else {
            return Task::none();
        };
        let Some(tab) = state.active_tab_mut() else {
            return Task::none();
        };
        if !tab.detach_pane(pane) {
            return Task::none();
        }
        if to_window {
            self.pending_adopt
                .push_back(crate::lifecycle::Adopted::Pane(pane));
            return self.open_window();
        }
        state.add_tab(pane);
        self.save_layout();
        Task::none()
    }
}

/// The folder a new tab or split starts in: none, which means home, unless the settings
/// say to follow the focused pane.
pub(crate) fn start_dir(
    start_in: StartIn,
    focused: impl FnOnce() -> Option<String>,
) -> Option<String> {
    match start_in {
        StartIn::Home => None,
        StartIn::Current => focused(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_tabs_start_at_home_unless_set_to_follow_the_pane() {
        let focused = || Some("/work/perilune".to_owned());
        assert_eq!(
            start_dir(StartIn::Home, focused),
            None,
            "home is the fallback"
        );
        assert_eq!(
            start_dir(StartIn::Current, focused).as_deref(),
            Some("/work/perilune")
        );
        assert_eq!(start_dir(StartIn::Current, || None), None);
    }

    #[test]
    fn actions_on_a_pane_behind_the_floating_list_only_close_it() {
        assert_eq!(floating_rule(AppAction::Paste), Floating::Keep);
        assert_eq!(floating_rule(AppAction::Agents), Floating::Keep);
        assert_eq!(floating_rule(AppAction::History), Floating::Keep);
        assert_eq!(
            floating_rule(AppAction::BroadcastInput),
            Floating::Keep,
            "it leaves the floating pane open and does nothing"
        );
        assert_eq!(
            floating_rule(AppAction::CopyMode),
            Floating::Keep,
            "it leaves the floating pane open and does nothing"
        );
        assert_eq!(floating_rule(AppAction::ClosePane), Floating::Close);
        assert_eq!(floating_rule(AppAction::ZoomPane), Floating::Close);
        assert_eq!(floating_rule(AppAction::NewTab), Floating::CloseAndGo);
        for tabs in [
            AppAction::RenameTab,
            AppAction::AddTabToNewGroup,
            AppAction::RemoveTabFromGroup,
        ] {
            assert_eq!(floating_rule(tabs), Floating::CloseAndGo, "{tabs:?}");
        }
        assert_eq!(floating_rule(AppAction::Find), Floating::CloseAndGo);
    }

    #[test]
    fn block_actions_behind_the_floating_list_only_close_it() {
        for blocks in [
            AppAction::SelectPreviousBlock,
            AppAction::SelectNextBlock,
            AppAction::FoldBlock,
            AppAction::UnfoldAllBlocks,
        ] {
            assert_eq!(floating_rule(blocks), Floating::Close, "{blocks:?}");
        }
    }
}
