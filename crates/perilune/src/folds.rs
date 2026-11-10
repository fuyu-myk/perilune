//! Folded blocks draw their output as one summary row, so the rows drawn stop matching
//! the terminal's lines one to one. This is the one place that maps between the two.
//! Lines are counted from the top of scrollback; the terminal's own viewport is given by
//! the last line it would show, which scrolling here turns back into a display offset.

/// Lines `start..=end`, drawn as one summary row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    pub start: i64,
    pub end: i64,
}

impl Fold {
    pub fn lines(self) -> i64 {
        self.end - self.start + 1
    }

    pub fn contains(self, line: i64) -> bool {
        (self.start..=self.end).contains(&line)
    }
}

/// What one drawn row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Line(i64),
    Fold(Fold),
    /// Below the end of the content, when folds leave fewer rows than the pane has.
    Blank,
}

impl Row {
    /// The line a pointer on this row points at: a fold's first line.
    pub fn line(self) -> Option<i64> {
        match self {
            Row::Line(line) => Some(line),
            Row::Fold(fold) => Some(fold.start),
            Row::Blank => None,
        }
    }
}

/// Where a line lands among the drawn rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Row(usize),
    /// Hidden inside the fold drawn on this row.
    Folded(usize),
    Off,
}

/// The rows a pane draws, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    rows: Vec<Row>,
}

impl View {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn row(&self, index: usize) -> Row {
        self.rows.get(index).copied().unwrap_or(Row::Blank)
    }

    pub fn place(&self, line: i64) -> Placement {
        for (index, row) in self.rows.iter().enumerate() {
            match row {
                Row::Line(shown) if *shown == line => return Placement::Row(index),
                Row::Fold(fold) if fold.contains(line) => return Placement::Folded(index),
                _ => {}
            }
        }
        Placement::Off
    }

    /// The first line of the top row.
    pub fn first_line(&self) -> Option<i64> {
        self.rows.first().and_then(|row| row.line())
    }

    /// The last line of the bottom row that shows anything.
    pub fn last_line(&self) -> Option<i64> {
        self.rows.iter().rev().find_map(|row| match row {
            Row::Line(line) => Some(*line),
            Row::Fold(fold) => Some(fold.end),
            Row::Blank => None,
        })
    }
}

/// The scrollback as drawn units, each a line of its own or a whole fold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Space {
    folds: Vec<Fold>,
    total: i64,
    rows: i64,
}

impl Space {
    /// Folds outside the scrollback are cut to it, and one overlapping an earlier fold is
    /// dropped.
    pub fn new(folds: impl IntoIterator<Item = Fold>, total: usize, rows: usize) -> Self {
        let total = i64::try_from(total).unwrap_or(i64::MAX).max(1);
        let rows = i64::try_from(rows).unwrap_or(i64::MAX).max(1);
        let mut clipped: Vec<Fold> = folds
            .into_iter()
            .map(|fold| Fold {
                start: fold.start.max(0),
                end: fold.end.min(total - 1),
            })
            .filter(|fold| fold.start <= fold.end)
            .collect();
        clipped.sort_by_key(|fold| fold.start);
        let mut kept: Vec<Fold> = Vec::with_capacity(clipped.len());
        for fold in clipped {
            if kept.last().is_none_or(|last| last.end < fold.start) {
                kept.push(fold);
            }
        }
        Self {
            folds: kept,
            total,
            rows,
        }
    }

    #[cfg(test)]
    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    fn units(&self) -> i64 {
        self.total
            - self
                .folds
                .iter()
                .map(|fold| fold.end - fold.start)
                .sum::<i64>()
    }

    fn unit_of(&self, line: i64) -> i64 {
        let line = line.clamp(0, self.total - 1);
        let mut hidden = 0;
        for fold in &self.folds {
            if fold.start > line {
                break;
            }
            if fold.contains(line) {
                return fold.start - hidden;
            }
            hidden += fold.end - fold.start;
        }
        line - hidden
    }

    fn row_at(&self, unit: i64) -> Row {
        let mut hidden = 0;
        for fold in &self.folds {
            let at = fold.start - hidden;
            if unit < at {
                break;
            }
            if unit == at {
                return Row::Fold(*fold);
            }
            hidden += fold.end - fold.start;
        }
        Row::Line(unit + hidden)
    }

    fn last_line_of(&self, unit: i64) -> i64 {
        match self.row_at(unit) {
            Row::Line(line) => line,
            Row::Fold(fold) => fold.end,
            Row::Blank => self.total - 1,
        }
    }

    /// The units on screen while the terminal's own viewport ends at `bottom`: as many
    /// as fit, ending with the unit holding `bottom`, but never starting above the top.
    fn window(&self, bottom: i64) -> (i64, i64) {
        let count = self.units();
        let shown = self.rows.min(count);
        let last = self.unit_of(bottom).max(shown - 1).min(count - 1);
        (last - shown + 1, last)
    }

    pub fn view(&self, bottom: i64) -> View {
        let (first, last) = self.window(bottom);
        let mut rows: Vec<Row> = (first..=last).map(|unit| self.row_at(unit)).collect();
        rows.resize(usize::try_from(self.rows).unwrap_or(0), Row::Blank);
        View { rows }
    }

    /// The bottom line after scrolling `delta` drawn rows, back into history when
    /// positive, so a fold scrolls past as one row.
    pub fn scrolled(&self, bottom: i64, delta: i64) -> i64 {
        let count = self.units();
        if count <= self.rows {
            return self.total - 1;
        }
        let (_, last) = self.window(bottom);
        let target = last.saturating_sub(delta).clamp(self.rows - 1, count - 1);
        self.last_line_of(target)
    }

    /// The bottom line that puts `line` on the top row, as far as the content allows.
    pub fn with_top(&self, line: i64) -> i64 {
        let count = self.units();
        if count <= self.rows {
            return self.total - 1;
        }
        let target = (self.unit_of(line) + self.rows - 1).min(count - 1);
        self.last_line_of(target)
    }

    /// The bottom line that brings lines `first..=last` into view with the least
    /// movement; a range taller than the pane shows its start.
    pub fn showing(&self, bottom: i64, first: i64, last: i64) -> i64 {
        let (top, end) = self.window(bottom);
        let (from, to) = (self.unit_of(first), self.unit_of(last));
        if from >= top && to <= end {
            return bottom;
        }
        if from < top || to - from + 1 > self.rows {
            return self.with_top(first);
        }
        self.last_line_of(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fold(start: i64, end: i64) -> Fold {
        Fold { start, end }
    }

    fn lines(view: &View) -> Vec<String> {
        view.rows()
            .iter()
            .map(|row| match row {
                Row::Line(line) => line.to_string(),
                Row::Fold(fold) => format!("{}-{}", fold.start, fold.end),
                Row::Blank => "_".to_owned(),
            })
            .collect()
    }

    #[test]
    fn without_folds_the_rows_are_the_terminals_own_lines() {
        let space = Space::new([], 100, 4);
        let view = space.view(99);
        assert_eq!(lines(&view), ["96", "97", "98", "99"]);
        assert_eq!(view.place(97), Placement::Row(1));
        assert_eq!(view.place(95), Placement::Off);
        assert_eq!(lines(&space.view(10)), ["7", "8", "9", "10"]);
    }

    #[test]
    fn several_folds_each_take_one_row_and_map_back() {
        let space = Space::new([fold(2, 5), fold(8, 9)], 12, 6);
        let view = space.view(10);
        assert_eq!(lines(&view), ["1", "2-5", "6", "7", "8-9", "10"]);
        assert_eq!(view.row(1), Row::Fold(fold(2, 5)));
        assert_eq!(view.place(4), Placement::Folded(1));
        assert_eq!(view.place(6), Placement::Row(2));
        assert_eq!(view.place(9), Placement::Folded(4));
        assert_eq!(view.place(11), Placement::Off, "below the viewport");
        assert_eq!(
            view.row(4).line(),
            Some(8),
            "a fold points at its first line"
        );
    }

    #[test]
    fn the_terminal_bottom_inside_a_fold_ends_the_view_on_that_fold() {
        let space = Space::new([fold(5, 9)], 20, 3);
        assert_eq!(lines(&space.view(7)), ["3", "4", "5-9"]);
        assert_eq!(space.view(7).last_line(), Some(9));
    }

    #[test]
    fn a_fold_can_be_the_top_row() {
        let space = Space::new([fold(5, 9)], 20, 3);
        let view = space.view(11);
        assert_eq!(lines(&view), ["5-9", "10", "11"]);
        assert_eq!(view.first_line(), Some(5));
    }

    #[test]
    fn a_fold_taller_than_the_screen_is_still_one_row() {
        let space = Space::new([fold(2, 50)], 60, 4);
        assert_eq!(lines(&space.view(59)), ["56", "57", "58", "59"]);
        assert_eq!(lines(&space.view(53)), ["2-50", "51", "52", "53"]);
        assert_eq!(space.view(53).place(30), Placement::Folded(0));
    }

    #[test]
    fn the_view_never_starts_above_the_top_and_pads_when_short() {
        let space = Space::new([fold(1, 4)], 10, 4);
        assert_eq!(lines(&space.view(3)), ["0", "1-4", "5", "6"]);
        let short = Space::new([fold(1, 4)], 6, 4);
        assert_eq!(lines(&short.view(5)), ["0", "1-4", "5", "_"]);
        assert_eq!(short.view(5).last_line(), Some(5));
    }

    #[test]
    fn scrolling_moves_by_drawn_rows_and_passes_a_fold_as_one() {
        let space = Space::new([fold(10, 29)], 40, 3);
        // Rows 37 38 39; up 3 shows 34 35 36.
        assert_eq!(space.scrolled(39, 3), 36);
        // From 30 31 32, one row up brings the fold in, one more the line above it.
        assert_eq!(
            lines(&space.view(space.scrolled(32, 1))),
            ["10-29", "30", "31"]
        );
        assert_eq!(space.scrolled(31, 1), 30);
        assert_eq!(lines(&space.view(30)), ["9", "10-29", "30"]);
        assert_eq!(space.scrolled(39, -5), 39, "never past the end");
        assert_eq!(space.scrolled(30, 100), 2, "never past the top");
        assert_eq!(lines(&space.view(2)), ["0", "1", "2"]);
    }

    #[test]
    fn scrolling_a_view_that_fits_keeps_it_at_the_bottom() {
        let space = Space::new([fold(1, 8)], 10, 4);
        assert_eq!(space.scrolled(9, 2), 9);
        assert_eq!(space.with_top(0), 9);
    }

    #[test]
    fn a_line_can_be_brought_to_the_top_row() {
        let space = Space::new([fold(3, 7)], 30, 4);
        let bottom = space.with_top(2);
        assert_eq!(lines(&space.view(bottom)), ["2", "3-7", "8", "9"]);
        assert_eq!(
            lines(&space.view(space.with_top(28))),
            ["26", "27", "28", "29"]
        );
    }

    #[test]
    fn showing_a_range_moves_as_little_as_it_can() {
        let space = Space::new([], 50, 5);
        assert_eq!(space.showing(49, 46, 48), 49, "already in view");
        assert_eq!(
            space.showing(49, 30, 32),
            34,
            "above: its start goes to the top"
        );
        assert_eq!(
            space.showing(20, 22, 24),
            24,
            "below: its end goes to the bottom"
        );
        assert_eq!(space.showing(49, 10, 30), 14, "too tall: its start shows");
    }

    #[test]
    fn folds_are_sorted_cut_to_the_scrollback_and_kept_apart() {
        let space = Space::new([fold(8, 12), fold(-3, 1), fold(3, 5), fold(4, 6)], 10, 3);
        assert_eq!(space.folds(), [fold(0, 1), fold(3, 5), fold(8, 9)]);
        assert_eq!(fold(3, 5).lines(), 3);
    }
}
