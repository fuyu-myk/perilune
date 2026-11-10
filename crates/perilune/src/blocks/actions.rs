//! The block actions: select the block before or after, fold one, or unfold them all.

use iced::{Task, window};
use perilune_config::AppAction;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;

use super::{Shown, scroll_to, terminal_bottom, text};
use crate::app::{App, Message};
use crate::marks::{Block, PromptMarks};
use crate::workspace::WindowState;

/// The block Cmd-Shift-Up (or Down) selects among blocks where a command ran: the one
/// before (or after) the selected block, or with none selected, the last one starting
/// at or above the view's bottom (or the first at or below its top).
pub fn neighbour<'a>(
    blocks: &[&'a Block],
    selected: Option<u64>,
    view: (i64, i64),
    earlier: bool,
) -> Option<&'a Block> {
    let (top, bottom) = view;
    match selected.and_then(|id| blocks.iter().position(|block| block.id == id)) {
        Some(index) if earlier => index.checked_sub(1).map(|index| blocks[index]),
        Some(index) => blocks.get(index + 1).copied(),
        None if earlier => blocks
            .iter()
            .rev()
            .find(|block| block.prompt <= bottom)
            .copied(),
        None => blocks.iter().find(|block| block.prompt >= top).copied(),
    }
}

impl App {
    /// Selects the block before or after, folds or unfolds one, or unfolds them all, in
    /// the focused pane.
    pub fn block_action(&mut self, window: window::Id, action: AppAction) -> Task<Message> {
        let Some(pane) = self
            .windows
            .get(&window)
            .and_then(WindowState::focused_pane)
            .and_then(|pane| self.panes.get_mut(&pane))
        else {
            return Task::none();
        };
        let mut screen = pane.screen();
        let mut marks = pane.marks();
        let term = screen.term_mut();
        if !Shown::of(term, &marks).active {
            return Task::none();
        }
        let selected = match action {
            AppAction::SelectPreviousBlock | AppAction::SelectNextBlock => {
                select(term, &mut marks, action == AppAction::SelectPreviousBlock)
            }
            AppAction::FoldBlock => {
                toggle_fold(term, &mut marks);
                false
            }
            _ => {
                marks.unfold_all();
                false
            }
        };
        drop(marks);
        drop(screen);
        if selected {
            pane.selection_anchor = None;
        }
        Task::none()
    }
}

/// Selects the next block up or down, opening its fold and scrolling it into view.
pub(super) fn select<T: EventListener>(
    term: &mut Term<T>,
    marks: &mut PromptMarks,
    earlier: bool,
) -> bool {
    let shown = Shown::of(term, marks);
    let ran: Vec<&Block> = shown.blocks.iter().filter(|block| block.ran()).collect();
    let selected = text::selected(term, &shown.blocks).map(|block| block.id);
    let view = (
        shown.view.first_line().unwrap_or(0),
        shown.view.last_line().unwrap_or(0),
    );
    let Some(id) = neighbour(&ran, selected, view, earlier).map(|block| block.id) else {
        return false;
    };
    marks.set_folded(id, false);
    let shown = Shown::of(term, marks);
    let Some(block) = shown.block(id) else {
        return false;
    };
    term.selection = Some(text::selection(term, block));
    let bottom = shown
        .space
        .showing(terminal_bottom(term), block.prompt, block.end);
    scroll_to(term, bottom);
    true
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
