//! A screen reader selecting text in a terminal: the selection is set on the pane's
//! screen as a mouse drag sets it, from where the selection starts to where it ends.

use iced::{Task, window};
use perilune_a11y::accesskit::{TextPosition, TextSelection};
use perilune_a11y::ids;
use perilune_a11y::text::{Grid, Runs};
use perilune_term::alacritty_terminal::index::Side;
use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};

use crate::app::{App, Message};
use crate::blocks::Shown;
use crate::pane::PaneId;

/// The drawn row and grid column a text position stands for: before its character, or
/// past the last one at the end of a run.
pub fn place(runs: &Runs, grid: Grid, at: TextPosition) -> Option<(usize, usize)> {
    let (_, row, _) = ids::run_place(at.node)?;
    let (_, node) = runs.nodes.iter().find(|(id, _)| *id == at.node)?;
    let bounds = node.bounds()?;
    let positions = node.character_positions()?;
    let x = match positions.get(at.character_index) {
        Some(offset) => bounds.x0 + f64::from(*offset),
        None if at.character_index == positions.len() => bounds.x1,
        None => return None,
    };
    let column = ((x - grid.x) / grid.cell_width).round().max(0.0) as usize;
    Some((usize::from(row), column))
}

/// Selects the text a screen reader asked for in `pane`, unless the program there takes
/// the mouse itself, or the selection is only a caret, which selects nothing.
pub fn select(
    app: &mut App,
    window: window::Id,
    pane: PaneId,
    selection: TextSelection,
) -> Option<Task<Message>> {
    if selection.anchor == selection.focus {
        return Some(Task::none());
    }
    let reading = app.a11y.reading.get(&window)?;
    let runs = &reading.texts.get(&pane)?.runs;
    let grid = reading
        .scene
        .as_ref()?
        .panes()
        .find(|placed| placed.pane == pane)?
        .grid;
    let start = place(runs, grid, selection.anchor)?;
    let end = place(runs, grid, selection.focus)?;
    let shown = app.panes.get_mut(&pane)?;
    {
        let mut screen = shown.screen();
        if crate::mouse::wants_reports(*screen.term().mode()) {
            return Some(Task::none());
        }
        let drawn = Shown::of(screen.term(), &shown.marks());
        let (start, end) = (
            drawn.point_at(start.0, start.1),
            drawn.point_at(end.0, end.1),
        );
        let mut dragged = Selection::new(SelectionType::Simple, start, Side::Left);
        dragged.update(end, Side::Left);
        screen.term_mut().selection = Some(dragged);
    }
    shown.selection_anchor = None;
    Some(Task::none())
}
