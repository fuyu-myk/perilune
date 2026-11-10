//! The pointer over blocks: hovering one shows its toolbar, a click on its prompt selects
//! it, a click on a fold's row opens it, and a selection reaching into a fold opens it.

use iced::Task;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::selection::SelectionType;

use super::{Shown, text};
use crate::app::{App, Message};
use crate::folds::Row;
use crate::marks::PromptMarks;
use crate::marks::text::{cursor_point, history};
use crate::pane::{PaneId, SelectionAnchor};
use crate::terminal_view::{Pointer, PointerButton, PointerKind};

/// A plain click: one press of the left button with no modifier, which a program
/// tracking the mouse does not take.
fn plain_click(pointer: &Pointer, reporting: bool) -> bool {
    pointer.kind == PointerKind::Press(PointerButton::Left)
        && pointer.clicks == 1
        && !reporting
        && !(pointer.modifiers.shift() || pointer.modifiers.alt() || pointer.modifiers.logo())
}

impl App {
    /// Handles what the pointer does to blocks, and None when it is the terminal's to
    /// handle as usual.
    pub fn block_pointer(&mut self, pane_id: PaneId, pointer: &Pointer) -> Option<Task<Message>> {
        let pane = self.panes.get_mut(&pane_id)?;
        let mut screen = pane.screen();
        let mut marks = pane.marks();
        let shown = Shown::of(screen.term(), &marks);
        let reporting =
            crate::mouse::wants_reports(*screen.term().mode()) && !pointer.modifiers.shift();
        // The toolbar sits on its block's first row, so the pointer on it keeps the block.
        if pointer.kind == PointerKind::Move {
            let hovered = shown
                .block_at(pointer.row)
                .filter(|block| shown.active && block.ran() && !reporting)
                .map(|block| block.id);
            drop(marks);
            drop(screen);
            pane.hovered_block = hovered;
            return None;
        }
        if !shown.active || !plain_click(pointer, reporting) {
            return None;
        }
        if let Row::Fold(_) = shown.view.row(pointer.row) {
            let block = shown.block_at(pointer.row)?;
            marks.set_folded(block.id, false);
            return Some(Task::none());
        }
        let block = shown.block_at(pointer.row).filter(|block| block.ran())?;
        let line = shown.view.row(pointer.row).line()?;
        let (first, last) = block.head();
        if !(first..=last).contains(&line) {
            return None;
        }
        marks.set_folded(block.id, false);
        let term = screen.term_mut();
        let selection = text::selection(term, block);
        term.selection = Some(selection.clone());
        drop(marks);
        drop(screen);
        pane.selection_anchor = Some(SelectionAnchor {
            start: shown.point_at(pointer.row, pointer.column),
            kind: SelectionType::Simple,
            last: selection,
        });
        Some(Task::none())
    }

    /// The pointer left a pane: nothing there is hovered any more.
    pub fn pointer_left(&mut self, pane: PaneId) {
        if self
            .hovered_link
            .as_ref()
            .is_some_and(|(hovered, _)| *hovered == pane)
        {
            self.hovered_link = None;
        }
        if let Some(pane) = self.panes.get_mut(&pane) {
            pane.hovered_block = None;
        }
    }
}

/// Opens any fold the terminal's selection reaches into.
pub fn open_selected<T>(term: &Term<T>, marks: &mut PromptMarks) {
    if let Some(range) = term
        .selection
        .as_ref()
        .and_then(|selection| selection.to_range(term))
    {
        open_lines(term, marks, range.start.line, range.end.line);
    }
}

/// Opens any fold holding a line from `first` to `last`, as when search lands there.
pub fn open_lines<T>(term: &Term<T>, marks: &mut PromptMarks, first: Line, last: Line) {
    let history = history(term);
    marks.unfold_lines(
        history + i64::from(first.0),
        history + i64::from(last.0),
        cursor_point(term).0,
    );
}
