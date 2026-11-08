//! Full-screen programs and AI agents get the whole window: the sidebars step aside when
//! one comes up in the active tab and return when it quits. A sidebar opened while one
//! runs stays.

use iced::Task;

use crate::app::{App, Message};
use crate::files::FilesPanel;
use crate::pane::Pane;
use crate::workspace::WindowState;

/// Whether a full-screen program shows in a window, and the sidebars it put away.
#[derive(Default)]
pub struct Tui {
    showing: bool,
    files: Option<FilesPanel>,
    agents: bool,
}

impl Tui {
    /// Whether the files sidebar waits to come back, so the saved layout keeps it.
    pub fn holds_files(&self) -> bool {
        self.files.is_some()
    }
}

impl WindowState {
    /// Notes whether a full-screen program shows in the active tab. When that changes,
    /// the open sidebars are put away, or those put away come back. Returns whether the
    /// agents sidebar came back, as its list then needs loading.
    pub fn tui_shown(&mut self, showing: bool) -> bool {
        if showing == self.tui.showing {
            return false;
        }
        self.tui.showing = showing;
        if showing {
            self.tui.files = self.files.take();
            self.tui.agents = std::mem::take(&mut self.agents_sidebar);
            return false;
        }
        let files = self.tui.files.take();
        if self.files.is_none() {
            self.files = files;
        }
        let agents = std::mem::take(&mut self.tui.agents) && !self.agents_sidebar;
        self.agents_sidebar |= agents;
        agents
    }
}

impl App {
    /// Puts the sidebars away in each window whose active tab just brought up a
    /// full-screen program or an agent, and back in each where one just quit.
    pub fn follow_tuis(&mut self) -> Task<Message> {
        let (panes, agents) = (&self.panes, &self.agents);
        // Agents such as Claude Code draw on the main screen, so they are told apart by
        // the agent the session last saw in its foreground.
        let full_screen = |pane: &Pane| {
            pane.in_tui() || pane.session_id().is_some_and(|id| agents.runs_agent(id))
        };
        let mut agents_back = false;
        for state in self.windows.values_mut() {
            let showing = state.active_tab().is_some_and(|tab| {
                tab.panes()
                    .any(|pane| panes.get(&pane).is_some_and(full_screen))
            });
            agents_back |= state.tui_shown(showing);
        }
        if agents_back {
            self.load_agents()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_sidebars() -> WindowState {
        let mut state = WindowState::new();
        state.files = Some(FilesPanel::new(false));
        state.agents_sidebar = true;
        state
    }

    #[test]
    fn sidebars_step_aside_for_a_full_screen_program_and_come_back() {
        let mut state = with_sidebars();
        assert!(!state.tui_shown(true));
        assert!(state.files.is_none() && !state.agents_sidebar);
        assert!(state.tui.holds_files(), "the layout still saves it open");
        assert!(state.tui_shown(false), "the agents list loads again");
        assert!(state.files.is_some() && state.agents_sidebar);
        assert!(!state.tui.holds_files());
    }

    #[test]
    fn a_sidebar_opened_meanwhile_stays_and_is_not_doubled() {
        let mut state = with_sidebars();
        state.tui_shown(true);
        state.files = Some(FilesPanel::new(false));
        state.agents_sidebar = true;
        assert!(!state.tui_shown(true), "no change, so nothing moves");
        assert!(state.files.is_some() && state.agents_sidebar);
        assert!(
            !state.tui_shown(false),
            "the agents sidebar is already open"
        );
        assert!(state.files.is_some() && state.agents_sidebar);
        assert!(!state.tui.holds_files());
    }

    #[test]
    fn nothing_moves_without_a_full_screen_program() {
        let mut state = with_sidebars();
        assert!(!state.tui_shown(false));
        assert!(state.files.is_some() && state.agents_sidebar);
        let mut bare = WindowState::new();
        bare.tui_shown(true);
        assert!(!bare.tui_shown(false));
        assert!(bare.files.is_none() && !bare.agents_sidebar);
    }
}
