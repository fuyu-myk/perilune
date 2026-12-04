//! Ligatures: words of like cells shaped together, so a font can join `->` or `!=`.

use std::ops::Range;

use crate::builtin;
use crate::font::{Rasterizer, Shaped, ShapedKey};
use crate::frame::FrameCell;

/// What draws the text of a frame's cells, by their index in the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Draw {
    /// The cell drawn on its own, as without ligatures.
    Cell(usize),
    /// A shaped glyph placed from the cell; a ligature's ink crosses into its neighbours.
    Glyph { cell: usize, key: ShapedKey },
}

/// Runs of at least two cells that may join: side by side on one row, in one style, one
/// character each and drawn from the font. The cells under and beside the cursor stay
/// apart, so a ligature splits where the cursor sits: a font picks a ligature's glyphs by
/// their neighbours, and Fira Code still changes the `-` of `->` when only `>` is left out.
pub(crate) fn words(cells: &[FrameCell], cursor: Option<(u16, u16)>) -> Vec<Range<usize>> {
    let near_cursor = |cell: &FrameCell| {
        cursor.is_some_and(|(row, column)| row == cell.row && cell.column.abs_diff(column) <= 1)
    };
    let joinable = |cell: &FrameCell| {
        !cell.style.wide
            && cell.combining.is_none()
            && cell.ch != ' '
            && !builtin::covers(cell.ch)
            && !right_to_left(cell.ch)
            && !near_cursor(cell)
    };
    let follows = |before: &FrameCell, cell: &FrameCell| {
        before.row == cell.row
            && before.column.checked_add(1) == Some(cell.column)
            && before.style == cell.style
    };
    let mut words = Vec::new();
    let mut word: Option<Range<usize>> = None;
    for (index, cell) in cells.iter().enumerate() {
        if !joinable(cell) {
            keep(&mut words, word.take());
            continue;
        }
        word = match word {
            Some(range) if follows(&cells[range.end - 1], cell) => Some(range.start..index + 1),
            previous => {
                keep(&mut words, previous);
                Some(index..index + 1)
            }
        };
    }
    keep(&mut words, word);
    words
}

/// Letters of scripts written right to left, such as Hebrew and Arabic. A run holding one
/// is shaped in that direction, which would turn `=>` into `>=`.
fn right_to_left(ch: char) -> bool {
    matches!(
        ch,
        '\u{0590}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFF}'
            | '\u{10800}'..='\u{10FFF}'
            | '\u{1E800}'..='\u{1EFFF}'
    )
}

fn keep(words: &mut Vec<Range<usize>>, word: Option<Range<usize>>) {
    words.extend(word.filter(|range| range.len() > 1));
}

/// Fills `out` with what draws each cell's text, in the frame's order.
pub(crate) fn plan(
    cells: &[FrameCell],
    cursor: Option<(u16, u16)>,
    rasterizer: &mut Rasterizer,
    out: &mut Vec<Draw>,
) {
    out.clear();
    let mut next = 0;
    let mut text = String::new();
    for word in words(cells, cursor) {
        out.extend((next..word.start).map(Draw::Cell));
        next = word.end;
        text.clear();
        text.extend(cells[word.clone()].iter().map(|cell| cell.ch));
        let style = cells[word.start].style;
        let Some(shaped) = rasterizer.shape_word(&text, style.bold, style.italic) else {
            out.extend(word.map(Draw::Cell));
            continue;
        };
        out.extend(shaped.iter().map(|part| match *part {
            Shaped::Alone(cell) => Draw::Cell(word.start + cell),
            Shaped::Glyph { cell, key } => Draw::Glyph {
                cell: word.start + cell,
                key,
            },
        }));
    }
    out.extend((next..cells.len()).map(Draw::Cell));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::FontSpec;
    use crate::frame::{CellStyle, Underline};

    const PLAIN: CellStyle = CellStyle {
        fg: [200, 200, 200],
        bg: None,
        bold: false,
        italic: false,
        underline: Underline::None,
        underline_color: None,
        strikethrough: false,
        overline: false,
        wide: false,
    };

    /// Cells for `text` on `row`, one column each.
    fn line(row: u16, text: &str, style: CellStyle) -> Vec<FrameCell> {
        text.chars()
            .zip(0..)
            .map(|(ch, column)| FrameCell {
                row,
                column,
                ch,
                combining: None,
                style,
            })
            .collect()
    }

    #[test]
    fn like_cells_side_by_side_make_one_word() {
        assert_eq!(words(&line(0, "a->b", PLAIN), None), vec![0..4]);
    }

    #[test]
    fn the_cells_at_and_beside_the_cursor_stay_apart() {
        let cells = line(0, "a->b!=", PLAIN);
        assert_eq!(words(&cells, Some((0, 2))), vec![4..6]);
        assert_eq!(words(&cells, Some((0, 5))), vec![0..4], "at the end");
        assert_eq!(words(&cells, Some((1, 2))), vec![0..6], "another row");
    }

    #[test]
    fn a_change_of_style_ends_a_word() {
        let mut cells = line(0, "->=>", PLAIN);
        for cell in &mut cells[2..] {
            cell.style.fg = [0, 0, 255];
        }
        assert_eq!(words(&cells, None), vec![0..2, 2..4]);
        cells[1].style.bold = true;
        assert_eq!(words(&cells, None), vec![2..4]);
    }

    #[test]
    fn spaces_wide_cells_marks_and_box_drawing_end_words() {
        assert_eq!(words(&line(0, "ab cd", PLAIN), None), vec![0..2, 3..5]);
        assert_eq!(words(&line(0, "ab─cd", PLAIN), None), vec![0..2, 3..5]);
        let mut cells = line(0, "ab中cd", PLAIN);
        cells[2].style.wide = true;
        assert_eq!(words(&cells, None), vec![0..2, 3..5]);
        cells[2].style.wide = false;
        cells[2].combining = Some("\u{301}".into());
        assert_eq!(words(&cells, None), vec![0..2, 3..5]);
    }

    #[test]
    fn right_to_left_letters_end_words() {
        // A run with Hebrew or Arabic in it would be shaped backwards, `=>` as `>=`.
        assert_eq!(words(&line(0, "'א'=>1", PLAIN), None), vec![2..6]);
        assert_eq!(words(&line(0, "ب->", PLAIN), None), vec![1..3]);
    }

    #[test]
    fn rows_and_gaps_end_words() {
        let mut cells = line(0, "ab", PLAIN);
        cells.extend(line(1, "cd", PLAIN));
        assert_eq!(words(&cells, None), vec![0..2, 2..4]);
        cells[3].column = 5;
        assert_eq!(words(&cells, None), vec![0..2]);
    }

    /// An installed font with programming ligatures. CI installs one and sets the
    /// variable, so there the tests cannot pass by skipping.
    fn ligature_font() -> Option<String> {
        let found = [
            "Fira Code",
            "JetBrains Mono",
            "JetBrainsMono Nerd Font",
            "Cascadia Code",
            "CaskaydiaCove Nerd Font Mono",
        ]
        .into_iter()
        .find(|family| crate::font::widget_font(family) != iced::Font::MONOSPACE);
        let required = std::env::var_os("PERILUNE_REQUIRE_LIGATURE_FONT").is_some_and(|v| v == "1");
        assert!(
            found.is_some() || !required,
            "PERILUNE_REQUIRE_LIGATURE_FONT is set but no ligature font is installed"
        );
        if found.is_none() {
            eprintln!("skipping: no ligature font installed");
        }
        found.map(str::to_owned)
    }

    fn rasterizer(family: String) -> Rasterizer {
        let mut rasterizer = Rasterizer::default();
        rasterizer.configure(
            &FontSpec {
                family,
                size: 13.0,
                line_height: 1.2,
                ligatures: true,
            },
            2.0,
        );
        rasterizer
    }

    fn planned(
        rasterizer: &mut Rasterizer,
        cells: &[FrameCell],
        cursor: Option<(u16, u16)>,
    ) -> Vec<Draw> {
        let mut out = Vec::new();
        plan(cells, cursor, rasterizer, &mut out);
        out
    }

    fn all_alone(count: usize) -> Vec<Draw> {
        (0..count).map(Draw::Cell).collect()
    }

    #[test]
    fn a_ligature_run_is_drawn_across_its_cells() {
        let Some(family) = ligature_font() else {
            return;
        };
        let mut rasterizer = rasterizer(family);
        let width = rasterizer.metrics().expect("configured").width;
        let draws = planned(&mut rasterizer, &line(0, "a->b", PLAIN), None);
        assert_eq!(draws.first(), Some(&Draw::Cell(0)), "{draws:?}");
        assert_eq!(draws.last(), Some(&Draw::Cell(3)), "{draws:?}");
        let ink = draws
            .iter()
            .filter_map(|draw| match *draw {
                Draw::Glyph { cell, key } => Some((cell, rasterizer.rasterize_shaped(key)?)),
                Draw::Cell(_) => None,
            })
            .map(|(cell, image)| {
                let left = cell as f32 * width + image.left as f32;
                (left, left + image.width as f32)
            })
            .reduce(|(l, r), (left, right)| (l.min(left), r.max(right)))
            .expect("the arrow is shaped");
        assert!(ink.0 < 2.0 * width && ink.1 > 2.0 * width, "{ink:?}");
        assert!(ink.1 - ink.0 > 1.5 * width, "spans both cells: {ink:?}");
    }

    #[test]
    fn a_ligature_splits_under_the_cursor() {
        let Some(family) = ligature_font() else {
            return;
        };
        let mut rasterizer = rasterizer(family);
        let cells = line(0, "a->b", PLAIN);
        assert_ne!(planned(&mut rasterizer, &cells, None), all_alone(4));
        assert_eq!(planned(&mut rasterizer, &cells, Some((0, 2))), all_alone(4));
        assert_eq!(planned(&mut rasterizer, &cells, Some((0, 1))), all_alone(4));
    }

    #[test]
    fn mixed_styles_do_not_join_but_a_styled_run_does() {
        let Some(family) = ligature_font() else {
            return;
        };
        let mut rasterizer = rasterizer(family);
        let mut cells = line(0, "!=", PLAIN);
        cells[1].style.fg = [255, 0, 0];
        assert_eq!(planned(&mut rasterizer, &cells, None), all_alone(2));
        for cell in &mut cells {
            cell.style = CellStyle {
                fg: [255, 0, 0],
                underline: Underline::Single,
                ..PLAIN
            };
        }
        assert_ne!(planned(&mut rasterizer, &cells, None), all_alone(2));
    }

    #[test]
    fn words_without_ligatures_draw_as_before() {
        let Some(family) = ligature_font() else {
            return;
        };
        let mut rasterizer = rasterizer(family);
        let cells = line(0, "plain words", PLAIN);
        assert_eq!(planned(&mut rasterizer, &cells, None), all_alone(11));
    }
}
