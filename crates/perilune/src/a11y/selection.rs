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

/// The drawn row, grid column and side of the cell a text position stands for: the
/// left of its character, or the right of the last cell at the end of a run, so a
/// selection to the end of a full row keeps its last cell.
pub fn place(runs: &Runs, grid: Grid, at: TextPosition) -> Option<(usize, usize, Side)> {
    let (_, row, _) = ids::run_place(at.node)?;
    let (_, node) = runs.nodes.iter().find(|(id, _)| *id == at.node)?;
    let bounds = node.bounds()?;
    let positions = node.character_positions()?;
    let column = |x: f64| ((x - grid.x) / grid.cell_width).round().max(0.0) as usize;
    let (cell, side) = match positions.get(at.character_index) {
        Some(offset) => (column(bounds.x0 + f64::from(*offset)), Side::Left),
        None if at.character_index == positions.len() => {
            (column(bounds.x1).saturating_sub(1), Side::Right)
        }
        None => return None,
    };
    Some((usize::from(row), cell, side))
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
        let first = drawn.point_at(start.0, start.1);
        let mut dragged = Selection::new(SelectionType::Simple, first, start.2);
        dragged.update(drawn.point_at(end.0, end.1), end.2);
        screen.term_mut().selection = Some(dragged);
    }
    shown.selection_anchor = None;
    app.a11y.dirty = true;
    Some(Task::none())
}
