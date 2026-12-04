//! Turns the visible part of a terminal into a renderer frame.

use std::collections::BTreeMap;

use perilune_render::{
    CellStyle, CursorFrame, CursorShape, FrameCell, FrameImage, GridFrame, ImageSpan, Srgb,
    Underline,
};
use perilune_term::ImageStore;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::{Column, Line, Point};
use perilune_term::alacritty_terminal::term::TermMode;
use perilune_term::alacritty_terminal::term::cell::{Cell, Flags};
use perilune_term::alacritty_terminal::vte::ansi::{
    Color, CursorShape as TermCursorShape, NamedColor,
};
use perilune_term::placeholder::{self, Slot};

use crate::blocks::Shown;
use crate::colors::{RenderPalette, dim};
use crate::copy_mode;
use crate::folds::{Fold, Row};

pub struct FrameOptions<'a> {
    pub palette: &'a RenderPalette,
    pub focused: bool,
    pub cursor_visible: bool,
    pub padding: f32,
    pub opacity: f32,
    pub search_matches: &'a [(Point, Point)],
    /// Labels drawn over the cells they start on, for hints.
    pub hint_labels: &'a [(Point, String)],
    /// The rows to draw, with folds; every line in the terminal's viewport when absent.
    pub shown: Option<&'a Shown>,
}

pub fn build_frame<L: EventListener>(
    term: &Term<L>,
    images: &ImageStore,
    options: &FrameOptions<'_>,
) -> GridFrame {
    let content = term.renderable_content();
    let palette = options.palette;
    let plain;
    let shown = match options.shown {
        Some(shown) => shown,
        None => {
            plain = Shown::plain(term);
            &plain
        }
    };
    let mut cells = Vec::with_capacity(term.columns() * term.screen_lines() / 2);
    let mut spans = ImageSpans::default();
    let drawing = Drawing {
        options,
        selection: content.selection,
        colors: content.colors,
    };

    for (row, drawn) in shown.view.rows().iter().enumerate() {
        match drawn {
            Row::Line(_) => {
                let line = shown.line_at(row);
                if let Ok(row) = u16::try_from(row) {
                    drawing.line(term, line, row, &mut cells, &mut spans);
                }
            }
            Row::Fold(fold) => summary(&mut cells, row, *fold, palette, term.columns()),
            Row::Blank => {}
        }
    }

    label(&mut cells, options, shown, term.columns());
    GridFrame {
        columns: term.columns() as u16,
        rows: term.screen_lines() as u16,
        background: surface(term, palette, content.colors),
        opacity: options.opacity,
        padding: options.padding,
        cursor: cursor_frame(term, &content.cursor, shown, options, content.colors),
        cursor_cell: cursor_cell(term, &content.cursor, shown),
        cells,
        images: spans.into_images(images),
    }
}

/// What every cell drawn in one frame shares.
struct Drawing<'a> {
    options: &'a FrameOptions<'a>,
    selection: Option<perilune_term::alacritty_terminal::selection::SelectionRange>,
    colors: &'a perilune_term::alacritty_terminal::term::color::Colors,
}

impl Drawing<'_> {
    /// The cells of terminal line `line`, drawn on `row`.
    fn line<L>(
        &self,
        term: &Term<L>,
        line: Line,
        row: u16,
        cells: &mut Vec<FrameCell>,
        spans: &mut ImageSpans,
    ) {
        let grid_row = &term.grid()[line];
        let reverse = term.mode().contains(TermMode::REVERSE_VIDEO);
        let surface = surface(term, self.options.palette, self.colors);
        for column in 0..term.columns() {
            let point = Point::new(line, Column(column));
            let cell = &grid_row[Column(column)];
            if spans.add(i32::from(row), column, cell) {
                continue;
            }
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let selected = self.selection.is_some_and(|range| range.contains(point));
            let matched = self
                .options
                .search_matches
                .iter()
                .any(|(start, end)| *start <= point && point <= *end);
            let palette = self.options.palette;
            let shade = Shade { reverse, surface };
            let style = style_of(cell, palette, self.colors, selected, matched, shade);
            let blank = cell.c == ' ' || cell.c == '\0';
            let decorated =
                style.underline != Underline::None || style.strikethrough || style.overline;
            if blank && style.bg.is_none() && !decorated && cell.zerowidth().is_none() {
                continue;
            }
            cells.push(FrameCell {
                row,
                column: column as u16,
                ch: if blank || cell.flags.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                },
                combining: cell
                    .zerowidth()
                    .map(|chars| chars.iter().collect::<String>().into_boxed_str()),
                style,
            });
        }
    }
}

/// A fold's one row: how many lines it hides, dimmed.
fn summary(
    cells: &mut Vec<FrameCell>,
    row: usize,
    fold: Fold,
    palette: &RenderPalette,
    columns: usize,
) {
    let Ok(row) = u16::try_from(row) else {
        return;
    };
    let lines = fold.lines();
    let text = format!("… {lines} {}", if lines == 1 { "line" } else { "lines" });
    let style = CellStyle {
        fg: dim(palette.foreground),
        bg: None,
        bold: false,
        italic: false,
        underline: Underline::None,
        underline_color: None,
        strikethrough: false,
        overline: false,
        wide: false,
    };
    cells.extend(
        text.chars()
            .take(columns)
            .enumerate()
            .filter(|(_, ch)| *ch != ' ')
            .filter_map(|(column, ch)| {
                Some(FrameCell {
                    row,
                    column: u16::try_from(column).ok()?,
                    ch,
                    combining: None,
                    style,
                })
            }),
    );
}

/// Hint labels over the cells they start on, in colours that stand out from any text.
pub(crate) fn label(
    cells: &mut Vec<FrameCell>,
    options: &FrameOptions<'_>,
    shown: &Shown,
    columns: usize,
) {
    let palette = options.palette;
    let style = CellStyle {
        fg: palette.background,
        bg: Some(palette.indexed[1]),
        bold: true,
        italic: false,
        underline: Underline::None,
        underline_color: None,
        strikethrough: false,
        overline: false,
        wide: false,
    };
    for (start, text) in options.hint_labels {
        let Some(Ok(row)) = shown.row_of(start.line).map(u16::try_from) else {
            continue;
        };
        for (index, ch) in text.chars().enumerate() {
            let column = start.column.0 + index;
            let Ok(column) = u16::try_from(column) else {
                continue;
            };
            if usize::from(column) >= columns {
                break;
            }
            cells.retain(|cell| !(cell.row == row && cell.column == column));
            cells.push(FrameCell {
                row,
                column,
                ch,
                combining: None,
                style,
            });
        }
    }
}

/// Runs of placeholder cells, grouped by the image they show.
#[derive(Default)]
struct ImageSpans {
    previous: Option<(i32, usize, Slot)>,
    by_image: BTreeMap<u32, Vec<ImageSpan>>,
}

impl ImageSpans {
    /// Records the cell when it is a placeholder; such cells draw no text.
    fn add(&mut self, row: i32, column: usize, cell: &Cell) -> bool {
        let follows = self
            .previous
            .filter(|(line, last, _)| *line == row && last + 1 == column)
            .map(|(_, _, slot)| slot);
        let Some(slot) = placeholder::read(cell, follows) else {
            self.previous = None;
            return false;
        };
        self.previous = Some((row, column, slot));
        let (Ok(row), Ok(column)) = (u16::try_from(row), u16::try_from(column)) else {
            return true;
        };
        let runs = self.by_image.entry(slot.image).or_default();
        match runs.last_mut() {
            Some(run)
                if run.row == row
                    && run.column + run.length == column
                    && run.image_row == slot.row
                    && run.image_column + run.length == slot.column =>
            {
                run.length += 1;
            }
            _ => runs.push(ImageSpan {
                row,
                column,
                length: 1,
                image_row: slot.row,
                image_column: slot.column,
            }),
        }
        true
    }

    fn into_images(self, store: &ImageStore) -> Vec<FrameImage> {
        self.by_image
            .into_iter()
            .filter_map(|(id, spans)| {
                let stored = store.get(id)?;
                let rgba = stored.data.pixels()?.clone();
                Some(FrameImage {
                    key: stored.data.key,
                    width: stored.data.width,
                    height: stored.data.height,
                    rgba,
                    columns: stored.columns,
                    rows: stored.rows,
                    stretch: stored.stretch,
                    spans,
                })
            })
            .collect()
    }
}

/// The colour a pane is drawn on: its background, or in reverse video, which turns the
/// whole pane over with the padding around the grid, its foreground.
fn surface<L>(
    term: &Term<L>,
    palette: &RenderPalette,
    overrides: &perilune_term::alacritty_terminal::term::color::Colors,
) -> Srgb {
    let named = if term.mode().contains(TermMode::REVERSE_VIDEO) {
        NamedColor::Foreground
    } else {
        NamedColor::Background
    };
    palette.resolve(Color::Named(named), overrides)
}

/// How a line's cells are turned: over, in reverse video, and on what pane colour.
#[derive(Clone, Copy)]
struct Shade {
    reverse: bool,
    surface: Srgb,
}

fn style_of(
    cell: &Cell,
    palette: &RenderPalette,
    overrides: &perilune_term::alacritty_terminal::term::color::Colors,
    selected: bool,
    matched: bool,
    shade: Shade,
) -> CellStyle {
    let flags = cell.flags;
    let Shade { reverse, surface } = shade;
    let mut fg = palette.resolve(cell.fg, overrides);
    let mut bg = palette.resolve(cell.bg, overrides);
    if flags.contains(Flags::DIM) {
        fg = dim(fg);
    }
    // A screen in reverse video turns every cell over, so inverse ones come out plain.
    if flags.contains(Flags::INVERSE) != reverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    if matched {
        bg = palette.indexed[3];
        fg = palette.background;
    }
    if selected {
        bg = palette.selection_background;
        fg = palette.selection_foreground.unwrap_or(fg);
    }
    let underline = if flags.contains(Flags::DOUBLE_UNDERLINE) {
        Underline::Double
    } else if flags.contains(Flags::UNDERCURL) {
        Underline::Curly
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        Underline::Dotted
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        Underline::Dashed
    } else if flags.contains(Flags::UNDERLINE) {
        Underline::Single
    } else {
        Underline::None
    };
    CellStyle {
        fg,
        // What matches the pane's own colour is left to it; everything else is painted.
        bg: (bg != surface || selected || matched).then_some(bg),
        bold: flags.contains(Flags::BOLD),
        italic: flags.contains(Flags::ITALIC),
        underline,
        underline_color: cell
            .underline_color()
            .map(|color| palette.resolve(color, overrides)),
        strikethrough: flags.contains(Flags::STRIKEOUT),
        overline: flags.contains(Flags::OVERLINE),
        wide: flags.contains(Flags::WIDE_CHAR),
    }
}

/// The cursor's cell on screen while the program shows it, blinking or not. In copy
/// mode alacritty reports copy mode's own cursor, which always shows while on screen.
fn cursor_cell<L>(
    term: &Term<L>,
    cursor: &perilune_term::alacritty_terminal::term::RenderableCursor,
    shown: &Shown,
) -> Option<(u16, u16)> {
    let hidden = cursor.shape == TermCursorShape::Hidden && !copy_mode::is_on(term);
    let row = shown.row_of(cursor.point.line).filter(|_| !hidden)?;
    Some((u16::try_from(row).ok()?, cursor.point.column.0 as u16))
}

fn cursor_frame<L>(
    term: &Term<L>,
    cursor: &perilune_term::alacritty_terminal::term::RenderableCursor,
    shown: &Shown,
    options: &FrameOptions<'_>,
    overrides: &perilune_term::alacritty_terminal::term::color::Colors,
) -> Option<CursorFrame> {
    let (row, column) = cursor_cell(term, cursor, shown)?;
    let copying = copy_mode::is_on(term);
    if options.focused && !options.cursor_visible && !copying {
        return None;
    }
    let shape = if !options.focused {
        CursorShape::HollowBlock
    } else if copying {
        CursorShape::Block
    } else {
        match cursor.shape {
            TermCursorShape::Beam => CursorShape::Beam,
            TermCursorShape::Underline => CursorShape::Underline,
            TermCursorShape::HollowBlock => CursorShape::HollowBlock,
            TermCursorShape::Block | TermCursorShape::Hidden => CursorShape::Block,
        }
    };
    let cell = &term.grid()[cursor.point];
    let color: Srgb = overrides[NamedColor::Cursor]
        .map(|rgb| [rgb.r, rgb.g, rgb.b])
        .unwrap_or(options.palette.cursor);
    Some(CursorFrame {
        row,
        column,
        shape,
        color,
        text_color: options.palette.cursor_text,
        wide: cell.flags.contains(Flags::WIDE_CHAR),
    })
}

#[cfg(test)]
mod tests {
    use crate::pane::PaneListener;
    use perilune_config::Theme;
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;

    fn frame_for(bytes: &[u8]) -> GridFrame {
        frame_blinking(bytes, true)
    }

    fn frame_blinking(bytes: &[u8], cursor_visible: bool) -> GridFrame {
        let mut screen = Screen::new(
            TermSize::new(10, 3),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(bytes, |_, _, _| {});
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let options = FrameOptions {
            palette: &palette,
            focused: true,
            cursor_visible,
            padding: 0.0,
            opacity: 1.0,
            search_matches: &[],
            hint_labels: &[],
            shown: None,
        };
        build_frame(screen.term(), screen.images(), &options)
    }

    #[test]
    fn blank_cells_are_skipped_and_text_is_kept() {
        let frame = frame_for(b"hi");
        let text: String = frame.cells.iter().map(|cell| cell.ch).collect();
        assert_eq!(text, "hi");
        assert_eq!(frame.cursor.unwrap().column, 2);
    }

    #[test]
    fn overlined_cells_are_drawn_with_their_line_even_when_blank() {
        let frame = frame_for(b"a\x1b[53mb \x1b[55mc");
        let overlined: Vec<(char, bool)> = frame
            .cells
            .iter()
            .map(|cell| (cell.ch, cell.style.overline))
            .collect();
        assert_eq!(
            overlined,
            [('a', false), ('b', true), (' ', true), ('c', false)]
        );
    }

    #[test]
    fn inverse_swaps_colors_and_wide_chars_take_one_cell() {
        let frame = frame_for("\x1b[7mx\x1b[0m中".as_bytes());
        assert!(frame.cells[0].style.bg.is_some());
        assert!(frame.cells[1].style.wide);
        assert_eq!(frame.cells.len(), 2);
    }

    #[test]
    fn reverse_video_draws_every_cell_inverted_and_inverse_ones_plain() {
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let frame = frame_for(b"\x1b[?5ha\x1b[7mb\x1b[0m\x1b[30;42mc");
        assert_eq!(
            frame.background, palette.foreground,
            "the pane is turned over"
        );
        let [a, b, c] = [&frame.cells[0], &frame.cells[1], &frame.cells[2]];
        assert_eq!(a.style.fg, palette.background);
        assert_eq!(
            (b.style.fg, b.style.bg),
            (palette.foreground, Some(palette.background)),
            "an inverse cell comes out plain, on its own background"
        );
        assert!(c.style.bg.is_some(), "a coloured cell keeps a colour");
    }

    #[test]
    fn reverse_video_turns_the_padding_over_too() {
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        assert_eq!(frame_for(b"x").background, palette.background);
        assert_eq!(frame_for(b"\x1b[?5hx").background, palette.foreground);
    }

    #[test]
    fn hidden_cursor_is_not_drawn() {
        assert!(frame_for(b"\x1b[?25l").cursor.is_none());
        assert_eq!(frame_for(b"\x1b[?25l").cursor_cell, None);
    }

    #[test]
    fn the_cursor_cell_outlasts_a_blink() {
        let off = frame_blinking(b"a->", false);
        assert!(off.cursor.is_none());
        assert_eq!(off.cursor_cell, Some((0, 3)), "ligatures stay split");
    }

    fn copy_frame(screen: &Screen<PaneListener>, focused: bool) -> GridFrame {
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let options = FrameOptions {
            palette: &palette,
            focused,
            cursor_visible: false,
            padding: 0.0,
            opacity: 1.0,
            search_matches: &[],
            hint_labels: &[],
            shown: None,
        };
        build_frame(screen.term(), screen.images(), &options)
    }

    #[test]
    fn copy_mode_draws_a_steady_block_at_its_own_cursor() {
        use perilune_term::alacritty_terminal::vi_mode::ViMotion;
        let mut screen = Screen::new(
            TermSize::new(10, 3),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(b"\x1b[6 qhi", |_, _, _| {});
        crate::copy_mode::apply::enter(screen.term_mut());
        screen.term_mut().vi_motion(ViMotion::Left);
        let frame = copy_frame(&screen, true);
        let cursor = frame.cursor.expect("drawn through a blink");
        assert_eq!((cursor.row, cursor.column), (0, 1));
        assert_eq!(cursor.shape, CursorShape::Block, "not the shell's beam");
        assert_eq!(frame.cursor_cell, Some((0, 1)));
        let unfocused = copy_frame(&screen, false).cursor.unwrap();
        assert_eq!(unfocused.shape, CursorShape::HollowBlock);
    }

    #[test]
    fn the_copy_cursor_moves_through_history_and_hides_off_screen() {
        use perilune_term::alacritty_terminal::grid::Scroll;
        use perilune_term::alacritty_terminal::index::{Column, Line};
        let mut screen = Screen::new(
            TermSize::new(10, 3),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7", |_, _, _| {});
        crate::copy_mode::apply::enter(screen.term_mut());
        let term = screen.term_mut();
        term.vi_goto_point(Point::new(Line(-3), Column(0)));
        assert_eq!(term.grid().display_offset(), 3);
        let cursor = copy_frame(&screen, true).cursor.unwrap();
        assert_eq!(
            (cursor.row, cursor.column),
            (0, 0),
            "line -3 is the top row"
        );
        let term = screen.term_mut();
        term.scroll_display(Scroll::Bottom);
        term.vi_mode_cursor.point = Point::new(Line(-2), Column(0));
        let frame = copy_frame(&screen, true);
        assert!(frame.cursor.is_none());
        assert_eq!(frame.cursor_cell, None);
    }

    #[test]
    fn a_fold_draws_as_one_dim_row_saying_how_many_lines_it_hides() {
        let mut screen = Screen::new(
            TermSize::new(20, 4),
            Config::default(),
            PaneListener::default(),
        );
        let mut marks = crate::marks::PromptMarks::default();
        let session = "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C;cmdline_url=ls\x07a\r\nb\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07";
        screen.feed(session.as_bytes(), |term, segment, marker| {
            marks.observe(term, segment.len(), marker)
        });
        let id = crate::blocks::Shown::of(screen.term(), &marks).blocks[0].id;
        marks.set_folded(id, true);
        let shown = crate::blocks::Shown::of(screen.term(), &marks);
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let options = FrameOptions {
            palette: &palette,
            focused: true,
            cursor_visible: true,
            padding: 0.0,
            opacity: 1.0,
            search_matches: &[],
            hint_labels: &[],
            shown: Some(&shown),
        };
        let frame = build_frame(screen.term(), screen.images(), &options);
        let row = |row: u16| -> String {
            frame
                .cells
                .iter()
                .filter(|cell| cell.row == row)
                .map(|cell| cell.ch)
                .collect()
        };
        assert_eq!(row(0), "$ls");
        assert_eq!(row(1), "…2lines");
        assert_eq!(row(2), "$");
        let summary = frame.cells.iter().find(|cell| cell.row == 1).unwrap();
        assert_eq!(summary.style.fg, dim(palette.foreground));
        assert_eq!(
            frame.cursor_cell,
            Some((2, 2)),
            "the cursor moves up with the fold"
        );
    }

    #[test]
    fn hint_labels_cover_the_text_they_start_on() {
        let mut screen = Screen::new(
            TermSize::new(10, 3),
            Config::default(),
            PaneListener::default(),
        );
        screen.feed(b"see a/b", |_, _, _| {});
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        use perilune_term::alacritty_terminal::index::{Column, Line};
        let labels = [(Point::new(Line(0), Column(4)), "as".to_owned())];
        let options = FrameOptions {
            palette: &palette,
            focused: true,
            cursor_visible: true,
            padding: 0.0,
            opacity: 1.0,
            search_matches: &[],
            hint_labels: &labels,
            shown: None,
        };
        let frame = build_frame(screen.term(), screen.images(), &options);
        let at = |column: u16| {
            frame
                .cells
                .iter()
                .filter(|cell| cell.row == 0 && cell.column == column)
                .collect::<Vec<_>>()
        };
        assert_eq!(at(4).len(), 1, "one cell per place");
        assert_eq!(at(4)[0].ch, 'a');
        assert_eq!(at(5)[0].ch, 's');
        assert_eq!(at(4)[0].style.bg, Some(palette.indexed[1]));
        assert_eq!(at(6)[0].ch, 'b', "the rest of the text stays");
    }
}
