// Changed for Perilune; see VENDORED.md.

//! Mode 69, DECLRMM: left and right margins, set by DECSLRM while the mode is on. From
//! between them, writing wraps, the cursor stops and scrolling moves only the columns
//! between them.

use std::ops::Range;
use std::{cmp, mem};

use log::debug;

use crate::event::EventListener;
use crate::grid::Dimensions;
use crate::index::{Column, Line};
use crate::term::cell::{Cell, Flags};
use crate::term::{Term, TermMode};
use crate::vte::ansi::Handler;

/// Perilune's own mode. The parser drops DECSLRM's values, so Perilune's screen feeds
/// `CSI left ; right s` as this mode set, then `CSI left ; right r`, which is read as
/// DECSLRM while mode 69 is on and as saving the cursor while it is off.
pub const MARGINS_FOLLOW: u16 = 53069;

/// The columns of the left and right margins, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Margins {
    pub left: Column,
    pub right: Column,
}

impl<T> Term<T> {
    /// The left and right margins, or `None` while they span the line.
    pub fn margins(&self) -> Option<Margins> {
        self.margins
    }

    /// Whether the next scroll region the parser sets holds DECSLRM's values instead.
    pub fn region_sets_margins(&self) -> bool {
        self.margins_follow
    }

    pub(super) fn left_margin(&self) -> Column {
        self.margins.map_or(Column(0), |margins| margins.left)
    }

    pub(super) fn right_margin(&self) -> Column {
        self.margins.map_or(self.last_column(), |margins| margins.right)
    }

    pub(super) fn within_margins(&self) -> bool {
        let column = self.grid.cursor.point.column;
        self.margins.is_none_or(|margins| (margins.left..=margins.right).contains(&column))
    }

    /// How far left the cursor may go: the left margin from it or right of it, else the
    /// edge.
    pub(super) fn left_limit(&self) -> Column {
        match self.margins {
            Some(margins) if self.grid.cursor.point.column >= margins.left => margins.left,
            _ => Column(0),
        }
    }

    /// How far right the cursor may go, and text before it wraps: the right margin from it
    /// or left of it, else the edge.
    pub(super) fn right_limit(&self) -> Column {
        match self.margins {
            Some(margins) if self.grid.cursor.point.column <= margins.right => margins.right,
            _ => self.last_column(),
        }
    }

    /// Where a carriage return goes: the left margin from it or right of it, or always in
    /// origin mode, else the edge.
    pub(super) fn line_start(&self) -> Column {
        if self.mode.contains(TermMode::ORIGIN) { self.left_margin() } else { self.left_limit() }
    }

    /// The cursor's column as origin mode counts it, from the left margin.
    pub(super) fn addressed_column(&self) -> usize {
        let column = self.grid.cursor.point.column.0;
        if self.mode.contains(TermMode::ORIGIN) {
            column.saturating_sub(self.left_margin().0)
        } else {
            column
        }
    }

    /// Moves the cells between the margins in `region` up `lines`, blanking those that come
    /// in at the bottom. Nothing goes to the scrollback.
    pub(super) fn scroll_columns_up(
        &mut self,
        margins: Margins,
        region: Range<Line>,
        lines: usize,
    ) {
        self.split_wide_at_margins(margins, &region);
        for line in region.start.0..region.end.0 {
            self.move_columns(margins, Line(line) + lines, Line(line), &region);
        }
        self.scrolled_columns(&region);
    }

    /// Moves the cells between the margins in `region` down `lines`, blanking those that
    /// come in at the top.
    pub(super) fn scroll_columns_down(
        &mut self,
        margins: Margins,
        region: Range<Line>,
        lines: usize,
    ) {
        self.split_wide_at_margins(margins, &region);
        for line in (region.start.0..region.end.0).rev() {
            self.move_columns(margins, Line(line) - lines, Line(line), &region);
        }
        self.scrolled_columns(&region);
    }

    /// Moves the cells between the margins from `from` to `to`, or blanks them in `to` where
    /// `from` lies outside `region`.
    fn move_columns(&mut self, margins: Margins, from: Line, to: Line, region: &Range<Line>) {
        let bg = self.grid.cursor.template.bg;
        for column in margins.left.0..=margins.right.0 {
            let column = Column(column);
            let cell = if region.contains(&from) {
                mem::take(&mut self.grid[from][column])
            } else {
                bg.into()
            };
            self.grid[to][column] = cell;
        }
    }

    /// Whether text wrapping from the cursor goes on from the next row's first column, so
    /// the row is marked as going on.
    pub(super) fn wraps_on(&self) -> bool {
        self.grid.cursor.point.column == self.last_column() && self.left_margin() == Column(0)
    }

    /// Blanks a wide character with one half each side of `column`'s left edge, so neither
    /// half moves alone.
    pub(super) fn split_wide_before(&mut self, line: Line, column: usize) {
        if column == 0 || column >= self.columns() {
            return;
        }
        let row = &mut self.grid[line];
        if row[Column(column)].flags.contains(Flags::WIDE_CHAR_SPACER) {
            blank(&mut row[Column(column - 1)]);
            blank(&mut row[Column(column)]);
        }
    }

    /// Blanks each wide character a margin cuts in two.
    fn split_wide_at_margins(&mut self, margins: Margins, region: &Range<Line>) {
        for line in region.start.0..region.end.0 {
            self.split_wide_before(Line(line), margins.left.0);
            self.split_wide_before(Line(line), margins.right.0 + 1);
        }
    }

    fn scrolled_columns(&mut self, region: &Range<Line>) {
        self.selection = self
            .selection
            .take()
            .filter(|selection| !selection.intersects_range(region.start..region.end));
        self.mark_fully_damaged();
    }
}

impl<T: EventListener> Term<T> {
    /// DECSLRM with the values the parser read as a scroll region's: `left` from 1 and
    /// `right` to the edge when missing. Sets the margins while mode 69 is on and sends the
    /// cursor home; saves the cursor while it is off.
    pub(super) fn set_margins_or_save_cursor(&mut self, left: usize, right: Option<usize>) {
        if !self.mode.contains(TermMode::LEFT_RIGHT_MARGINS) {
            self.save_cursor_position();
            return;
        }
        let columns = self.columns();
        let left = cmp::max(left, 1);
        let right = cmp::min(right.unwrap_or(columns), columns);
        // Margins that do not span two columns are ignored, as xterm ignores them.
        if left >= right {
            debug!("Invalid left and right margins: ({left};{right})");
            return;
        }
        self.margins = (left > 1 || right < columns)
            .then_some(Margins { left: Column(left - 1), right: Column(right - 1) });
        self.goto(0, 0);
    }
}

fn blank(cell: &mut Cell) {
    *cell = cell.bg.into();
}
