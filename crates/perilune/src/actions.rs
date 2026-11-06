//! What each app action does, whether it came from a shortcut or the palette.

use iced::widget::pane_grid::Direction;
use iced::{Task, window};
use perilune_client::Connection;
use perilune_config::{AppAction, Config};
use perilune_term::alacritty_terminal::grid::Scroll;

use crate::app::{App, Message};
use crate::overlay::Overlay;
use crate::palette::{PaletteMode, PaletteState};
use crate::settings::SettingsState;
use crate::workspace::{WindowState, axis_for_split_down, axis_for_split_right};

impl App {
    pub fn perform(&mut self, window: window::Id, action: AppAction) -> Task<Message> {
        use AppAction::*;
        match action {
            NewTab => {
                let cwd = self.focused_cwd(window);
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
                let cwd = self.focused_cwd(window);
                let pane = self.new_session_pane(window, cwd);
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
            ZoomPane => {
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.toggle_zoom();
                }
            }
            Palette | Sessions => {
                let mode = if action == Palette {
                    PaletteMode::Commands
                } else {
                    PaletteMode::Sessions
                };
                let state = PaletteState::open(self, window, mode);
                self.overlays.insert(window, Overlay::Palette(state));
                return crate::palette::focus_input();
            }
            Settings => {
                self.overlays.insert(
                    window,
                    Overlay::Settings(Box::new(SettingsState::from_config(&self.config))),
                );
            }
            Copy => return self.copy_selection(window),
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
                self.notice = Some(
                    "Search the scrollback with the palette: Cmd-Shift-P, then type a word.".into(),
                )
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
                    drop(screen);
                    pane.send(b"\x0c");
                }
            }
            PreviousPrompt | NextPrompt => {
                let lines = if action == PreviousPrompt { 1 } else { -1 };
                self.jump_prompt(window, lines);
            }
            FontBigger => self.adjust_font(1.0),
            FontSmaller => self.adjust_font(-1.0),
            FontReset => {
                self.font_delta = 0.0;
                self.adjust_font(0.0);
            }
            ReloadConfig => match Config::load(&self.paths) {
                Ok(config) => {
                    self.apply_config(config);
                    self.notice = Some("Settings reloaded.".into());
                }
                Err(err) => self.notice = Some(format!("Kept the previous settings: {err}")),
            },
            Quit => return self.quit(),
            Unbound => {}
        }
        Task::none()
    }

    pub fn focused_cwd(&self, window: window::Id) -> Option<String> {
        self.windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))
            .and_then(|pane| pane.cwd.clone())
    }

    fn adjust_font(&mut self, step: f32) {
        self.font_delta = (self.font_delta + step).clamp(-8.0, 40.0);
        self.font.size = (self.config.app.font_size + self.font_delta).clamp(6.0, 72.0);
        self.refresh_cells();
    }

    fn copy_last_output(&self, window: window::Id) -> Task<Message> {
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

    /// Scrolls the viewport by whole screens towards earlier or later prompts.
    fn jump_prompt(&mut self, window: window::Id, direction: i32) {
        let Some(pane) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))
        else {
            return;
        };
        let mut screen = pane.screen();
        let term = screen.term_mut();
        let page = (perilune_term::alacritty_terminal::grid::Dimensions::screen_lines(term) as i32
            / 2)
        .max(1);
        term.scroll_display(Scroll::Delta(direction * page));
    }
}
