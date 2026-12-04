//! Laying what triggers colour on a frame `build_frame` drew, under search hits, the
//! selection and hint labels. It is done apart from drawing the frame: anything more in
//! that loop, even a call to here never taken, slowed every frame by several percent.

use perilune_render::{CellStyle, FrameCell, GridFrame, Underline};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line, Point};
use perilune_term::alacritty_terminal::selection::SelectionRange;
use perilune_term::alacritty_terminal::term::cell::Flags;

use super::Paint;
use super::highlight::{Highlights, Span};
use crate::blocks::Shown;
use crate::colors::RenderPalette;
use crate::grid::{FrameOptions, label};

/// Colours `frame`, drawn from `options`, where `highlights` say.
pub fn paint_frame<L: EventListener>(
    frame: &mut GridFrame,
    term: &Term<L>,
    options: &FrameOptions<'_>,
    highlights: &Highlights,
) {
    if highlights.is_empty() {
        return;
    }
    let plain;
    let shown = match options.shown {
        Some(shown) => shown,
        None => {
            plain = Shown::plain(term);
            &plain
        }
    };
    let painter = Painter {
        options,
        selection: term.renderable_content().selection,
    };
    // Labels go last and out of order; they come off while painting and go back on top.
    let mut labelled = labelled_cells(options, shown, term.columns());
    if !labelled.is_empty() {
        labelled.sort_unstable();
        frame
            .cells
            .retain(|cell| labelled.binary_search(&(cell.row, cell.column)).is_err());
    }
    let cells = std::mem::take(&mut frame.cells);
    frame.cells = painter.paint(term, shown, highlights, cells);
    label(&mut frame.cells, options, shown, term.columns());
}

/// The cells hint labels cover.
fn labelled_cells(options: &FrameOptions<'_>, shown: &Shown, columns: usize) -> Vec<(u16, u16)> {
    options
        .hint_labels
        .iter()
        .filter_map(|(start, text)| {
            let row = u16::try_from(shown.row_of(start.line)?).ok()?;
            Some((row, start.column.0, text.chars().count()))
        })
        .flat_map(|(row, start, length)| {
            (start..(start + length).min(columns))
                .filter_map(move |column| Some((row, u16::try_from(column).ok()?)))
        })
        .collect()
}

/// What colours each of a row's `columns`: the first trigger listed that matched it.
fn paints(spans: &[Span], columns: usize) -> Vec<Option<Paint>> {
    let mut paints = vec![None; columns];
    for span in spans.iter().rev() {
        let end = span.end.min(columns.saturating_sub(1));
        if let Some(cells) = paints.get_mut(span.start..=end) {
            cells.fill(Some(span.paint));
        }
    }
    paints
}

struct Painter<'a> {
    options: &'a FrameOptions<'a>,
    selection: Option<SelectionRange>,
}

impl Painter<'_> {
    /// Colours drawn cells, in place, and adds the blank cells a trigger gives a
    /// background. `cells` are in order and without labels.
    fn paint<L>(
        &self,
        term: &Term<L>,
        shown: &Shown,
        highlights: &Highlights,
        mut cells: Vec<FrameCell>,
    ) -> Vec<FrameCell> {
        let columns = term.columns();
        let mut rows: Vec<(u16, Line, Vec<Option<Paint>>)> = highlights
            .lines()
            .filter_map(|(line, spans)| {
                let row = u16::try_from(shown.row_of(line)?).ok()?;
                Some((row, line, paints(spans, columns)))
            })
            .collect();
        rows.sort_unstable_by_key(|(row, ..)| *row);
        let mut blanks = false;
        for (row, line, paints) in &rows {
            let start = cells.partition_point(|cell| cell.row < *row);
            let count = cells[start..].partition_point(|cell| cell.row == *row);
            let has_background =
                |paint: &Option<Paint>| paint.is_some_and(|paint| paint.background.is_some());
            let mut covered = 0;
            for cell in &mut cells[start..start + count] {
                let column = usize::from(cell.column);
                let Some(Some(paint)) = paints.get(column) else {
                    continue;
                };
                covered += usize::from(paint.background.is_some());
                self.paint_cell(&mut cell.style, Point::new(*line, Column(column)), *paint);
            }
            // A background over a column no cell was drawn in needs a blank there.
            blanks |= paints.iter().filter(|paint| has_background(paint)).count() > covered;
        }
        if blanks {
            cells = self.add_blanks(term, &rows, cells);
        }
        cells
    }

    /// Adds a cell wherever a trigger's background falls on a blank left undrawn, in one
    /// pass rather than an insert per cell.
    fn add_blanks<L>(
        &self,
        term: &Term<L>,
        rows: &[(u16, Line, Vec<Option<Paint>>)],
        cells: Vec<FrameCell>,
    ) -> Vec<FrameCell> {
        let mut filled = Vec::with_capacity(cells.len() + term.columns());
        let mut cells = cells.into_iter().peekable();
        for (row, line, paints) in rows {
            let row = *row;
            filled.extend(std::iter::from_fn(|| cells.next_if(|cell| cell.row < row)));
            for (column, paint) in paints.iter().enumerate() {
                let Ok(drawn) = u16::try_from(column) else {
                    break;
                };
                match cells.next_if(|cell| cell.row == row && cell.column == drawn) {
                    Some(cell) => filled.push(cell),
                    None => filled.extend(paint.and_then(|paint| {
                        self.blank(term, Point::new(*line, Column(column)), row, paint)
                    })),
                }
            }
            filled.extend(std::iter::from_fn(|| cells.next_if(|cell| cell.row == row)));
        }
        filled.extend(cells);
        filled
    }

    /// Gives a drawn cell a trigger's colours, unless a search hit keeps its own.
    fn paint_cell(&self, style: &mut CellStyle, point: Point, paint: Paint) {
        let matched = self
            .options
            .search_matches
            .iter()
            .any(|(start, end)| *start <= point && point <= *end);
        if !matched {
            let selected = self.selection.is_some_and(|range| range.contains(point));
            paint_under_selection(style, paint, self.options.palette, selected);
        }
    }

    /// The cell a trigger's background fills where none was drawn. Cells left undrawn
    /// are spacers, image placeholders and plain blanks: no background, decoration,
    /// selection or search hit, so a blank's style is the plainest.
    fn blank<L>(&self, term: &Term<L>, point: Point, row: u16, paint: Paint) -> Option<FrameCell> {
        let cell = &term.grid()[point];
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        let blank = (cell.c == ' ' || cell.c == '\0') && !cell.flags.intersects(spacer);
        let background = paint.background.filter(|_| blank)?;
        Some(FrameCell {
            row,
            column: u16::try_from(point.column.0).ok()?,
            ch: ' ',
            combining: None,
            style: CellStyle {
                fg: self.options.palette.foreground,
                bg: Some(self.options.palette.color(background)),
                bold: false,
                italic: false,
                underline: Underline::None,
                underline_color: None,
                strikethrough: false,
                overline: false,
                wide: false,
            },
        })
    }
}

/// Gives a cell a trigger's colours, keeping the selection's over them.
fn paint_under_selection(
    style: &mut CellStyle,
    paint: Paint,
    palette: &RenderPalette,
    selected: bool,
) {
    let selection_colours_text = selected && palette.selection_foreground.is_some();
    if let Some(color) = paint.foreground.filter(|_| !selection_colours_text) {
        style.fg = palette.color(color);
    }
    if let Some(color) = paint.background.filter(|_| !selected) {
        style.bg = Some(palette.color(color));
    }
}

#[cfg(test)]
mod tests {
    use perilune_config::{Theme, TriggerConfig};
    use perilune_term::Screen;
    use perilune_term::alacritty_terminal::index::Side;
    use perilune_term::alacritty_terminal::selection::{Selection, SelectionType};

    use super::*;
    use crate::grid::build_frame;
    use crate::pane::PaneListener;
    use crate::triggers::Rules;
    use crate::triggers::highlight::find;

    fn at(column: usize) -> Point {
        Point::new(Line(0), Column(column))
    }

    fn painted(trigger: TriggerConfig) -> TriggerConfig {
        TriggerConfig {
            foreground: Some("red".parse().unwrap()),
            background: Some("#102030".parse().unwrap()),
            ..trigger
        }
    }

    /// The frame for `screen`, with search hits and hint labels, coloured by `trigger`.
    fn frame(
        screen: &Screen<PaneListener>,
        trigger: TriggerConfig,
        search: &[(Point, Point)],
        labels: &[(Point, String)],
    ) -> (GridFrame, RenderPalette) {
        let shown = Shown::plain(screen.term());
        let highlights = find(screen.term(), &shown, &Rules::compile(&[trigger]));
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let options = FrameOptions {
            palette: &palette,
            focused: true,
            cursor_visible: true,
            padding: 0.0,
            opacity: 1.0,
            search_matches: search,
            hint_labels: labels,
            shown: None,
        };
        let mut frame = build_frame(screen.term(), screen.images(), &options);
        paint_frame(&mut frame, screen.term(), &options, &highlights);
        (frame, palette)
    }

    fn style(frame: &GridFrame, column: u16) -> CellStyle {
        let cells = frame.cells.iter().filter(|cell| cell.row == 0);
        let mut found = cells.filter(|cell| cell.column == column);
        let cell = found.next().expect("a cell");
        assert!(found.next().is_none(), "one cell per place");
        cell.style
    }

    #[test]
    fn trigger_colours_lie_under_search_hits_and_the_selection() {
        let mut screen = crate::triggers::line::tests::screen(12, 2, b"an error");
        let mut selection = Selection::new(SelectionType::Simple, at(7), Side::Left);
        selection.update(at(7), Side::Right);
        screen.term_mut().selection = Some(selection);
        let trigger = painted(TriggerConfig::new("error"));
        let (frame, palette) = frame(&screen, trigger, &[(at(3), at(4))], &[]);
        assert_eq!(style(&frame, 5).fg, palette.indexed[1]);
        assert_eq!(style(&frame, 5).bg, Some([0x10, 0x20, 0x30]));
        assert_eq!(
            style(&frame, 3).bg,
            Some(palette.indexed[3]),
            "a search hit"
        );
        assert_eq!(style(&frame, 7).bg, Some(palette.selection_background));
        assert_eq!(style(&frame, 0).bg, None, "outside the match");
    }

    #[test]
    fn a_trigger_background_fills_the_spaces_in_what_it_matched() {
        let screen = crate::triggers::line::tests::screen(20, 2, b"build  failed");
        let (frame, _) = frame(
            &screen,
            painted(TriggerConfig::new("build +failed")),
            &[],
            &[],
        );
        assert_eq!(style(&frame, 6).bg, Some([0x10, 0x20, 0x30]));
        let columns: Vec<u16> = frame.cells.iter().map(|cell| cell.column).collect();
        assert!(columns.is_sorted(), "{columns:?}");
    }

    #[test]
    fn painted_rows_keep_every_cell_in_order() {
        let screen = crate::triggers::line::tests::screen(10, 4, b"a b\r\nplain\r\nc d");
        let (frame, _) = frame(
            &screen,
            painted(TriggerConfig::new("^[a-d] [a-d]$")),
            &[],
            &[],
        );
        let places: Vec<(u16, u16)> = frame
            .cells
            .iter()
            .map(|cell| (cell.row, cell.column))
            .collect();
        assert_eq!(
            places,
            [
                (0, 0),
                (0, 1),
                (0, 2),
                (1, 0),
                (1, 1),
                (1, 2),
                (1, 3),
                (1, 4),
                (2, 0),
                (2, 1),
                (2, 2)
            ]
        );
        let row = |row: u16| frame.cells.iter().filter(move |cell| cell.row == row);
        assert!(row(1).all(|cell| cell.style.bg.is_none()), "the plain row");
        assert!(row(2).all(|cell| cell.style.bg == Some([0x10, 0x20, 0x30])));
    }

    #[test]
    fn hint_labels_stay_over_trigger_colours() {
        let screen = crate::triggers::line::tests::screen(20, 2, b"see a/b error");
        let labels = [(at(4), "as".to_owned())];
        let trigger = painted(TriggerConfig::new("a/b error"));
        let (frame, palette) = frame(&screen, trigger, &[], &labels);
        assert_eq!(style(&frame, 4).bg, Some(palette.indexed[1]), "the label");
        assert_eq!(style(&frame, 7).bg, Some([0x10, 0x20, 0x30]));
    }
}
