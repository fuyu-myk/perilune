//! The block actions: fold a block, or unfold them all.

use iced::{Task, window};
use perilune_config::AppAction;
use perilune_term::alacritty_terminal::Term;

use super::{Shown, text};
use crate::app::{App, Message};
use crate::marks::PromptMarks;
use crate::workspace::WindowState;

impl App {
    /// Folds or unfolds a block, or unfolds them all, in the focused pane.
    pub fn block_action(&mut self, window: window::Id, action: AppAction) -> Task<Message> {
        let Some(pane) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get(&pane))
        else {
            return Task::none();
        };
        let screen = pane.screen();
        let mut marks = pane.marks();
        let term = screen.term();
        if !Shown::of(term, &marks).active {
            return Task::none();
        }
        if action == AppAction::FoldBlock {
            toggle_fold(term, &mut marks);
        } else {
            marks.unfold_all();
        }
        Task::none()
    }
}

/// Folds or unfolds the selected block, or else the newest one that can fold.
pub(super) fn toggle_fold<T>(term: &Term<T>, marks: &mut PromptMarks) {
    let shown = Shown::of(term, marks);
    let target = text::selected(term, &shown.blocks)
        .filter(|block| block.foldable())
        .or_else(|| shown.blocks.iter().rev().find(|block| block.foldable()));
    if let Some(block) = target {
        marks.set_folded(block.id, !block.folded);
    }
}
