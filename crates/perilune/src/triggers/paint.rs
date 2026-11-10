//! Laying what triggers colour on a frame `build_frame` drew, under search hits, the
//! selection and hint labels. It is done apart from drawing the frame: anything more in
//! that loop, even a call to here never taken, slowed every frame by several percent.

use perilune_render::{CellStyle, FrameCell, GridFrame, Underline};
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Point};
use perilune_term::alacritty_terminal::selection::SelectionRange;
use perilune_term::alacritty_terminal::term::cell::Flags;

use super::Paint;
use super::highlight::Highlights;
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
    let labelled = labelled_cells(options, shown, term.columns());
    frame
        .cells
        .retain(|cell| !labelled.contains(&(cell.row, cell.column)));
    painter.paint(term, shown, highlights, &mut frame.cells);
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

struct Painter<'a> {
    options: &'a FrameOptions<'a>,
    selection: Option<SelectionRange>,
}

impl Painter<'_> {
    /// Colours drawn cells and adds the blank cells a trigger gives a background.
    /// `cells` must be in order, without labels.
    fn paint<L>(
        &self,
        term: &Term<L>,
        shown: &Shown,
        highlights: &Highlights,
        cells: &mut Vec<FrameCell>,
    ) {
        let last = term.columns().saturating_sub(1);
        for (line, painted) in highlights.lines() {
            let Some(Ok(row)) = shown.row_of(line).map(u16::try_from) else {
                continue;
            };
            for (index, span) in painted.iter().enumerate() {
                for column in span.start..=span.end.min(last) {
                    // The first trigger listed colours a cell two of them matched.
                    if Highlights::paint_at(&painted[..index], column).is_none() {
                        let point = Point::new(line, Column(column));
                        self.paint_cell(term, point, row, span.paint, cells);
                    }
                }
            }
        }
    }

    fn paint_cell<L>(
        &self,
        term: &Term<L>,
        point: Point,
        row: u16,
        paint: Paint,
        cells: &mut Vec<FrameCell>,
    ) {
        let matched = self
            .options
            .search_matches
            .iter()
            .any(|(start, end)| *start <= point && point <= *end);
        let Ok(column) = u16::try_from(point.column.0) else {
            return;
        };
        if matched {
            return;
        }
        let palette = self.options.palette;
        let selected = self.selection.is_some_and(|range| range.contains(point));
        // The rows are drawn in order, and each row's cells left to right.
        match cells.binary_search_by_key(&(row, column), |cell| (cell.row, cell.column)) {
            Ok(at) => paint_under_selection(&mut cells[at].style, paint, palette, selected),
            Err(at) => {
                let cell = &term.grid()[point];
                let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
                // The cells left out are spacers, image placeholders and plain blanks: no
                // background, decoration or selection, so a blank's style is the plainest.
                let blank = (cell.c == ' ' || cell.c == '\0') && !cell.flags.intersects(spacer);
                if !blank || paint.background.is_none() {
                    return;
                }
                let mut style = CellStyle {
                    fg: palette.foreground,
                    bg: None,
                    bold: false,
                    italic: false,
                    underline: Underline::None,
                    underline_color: None,
                    strikethrough: false,
                    wide: false,
                };
                paint_under_selection(&mut style, paint, palette, selected);
                let cell = FrameCell {
                    row,
                    column,
                    ch: ' ',
                    combining: None,
                    style,
                };
                cells.insert(at, cell);
            }
        }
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
    use perilune_term::alacritty_terminal::index::{Line, Side};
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
    fn hint_labels_stay_over_trigger_colours() {
        let screen = crate::triggers::line::tests::screen(20, 2, b"see a/b error");
        let labels = [(at(4), "as".to_owned())];
        let trigger = painted(TriggerConfig::new("a/b error"));
        let (frame, palette) = frame(&screen, trigger, &[], &labels);
        assert_eq!(style(&frame, 4).bg, Some(palette.indexed[1]), "the label");
        assert_eq!(style(&frame, 7).bg, Some([0x10, 0x20, 0x30]));
    }
}
