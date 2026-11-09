//! The solid triangles and half circles prompts draw where one colored block meets the
//! next, U+E0B0 to U+E0BE from the Powerline symbols. Drawn to the cell's full height,
//! they meet the blocks on either side without a seam.

use super::Canvas;

/// The solid shapes; the thin outlines between them are left to fonts.
pub(super) fn covers(ch: char) -> bool {
    matches!(
        ch,
        '\u{e0b0}'
            | '\u{e0b2}'
            | '\u{e0b4}'
            | '\u{e0b6}'
            | '\u{e0b8}'
            | '\u{e0ba}'
            | '\u{e0bc}'
            | '\u{e0be}'
    )
}

pub(super) fn draw(canvas: &mut Canvas, ch: char) {
    let width = canvas.width() as f32;
    let height = canvas.height() as f32;
    let middle = height / 2.0;
    let diagonal = width.hypot(height);
    let slope = width.hypot(middle);
    // Each coverage is the distance in pixels inside the edge, plus half a pixel, so
    // the edge is smoothed over one pixel.
    match ch {
        '\u{e0b0}' => canvas.paint(|x, y| arrow(x, y, width, middle, slope)),
        '\u{e0b2}' => canvas.paint(|x, y| arrow(width - x, y, width, middle, slope)),
        '\u{e0b4}' => canvas.paint(|x, y| half_circle(x, y, width, middle)),
        '\u{e0b6}' => canvas.paint(|x, y| half_circle(width - x, y, width, middle)),
        '\u{e0b8}' => canvas.paint(|x, y| (y * width - x * height) / diagonal + 0.5),
        '\u{e0ba}' => {
            canvas.paint(|x, y| (x * height + y * width - width * height) / diagonal + 0.5);
        }
        '\u{e0bc}' => {
            canvas.paint(|x, y| (width * height - x * height - y * width) / diagonal + 0.5);
        }
        _ => canvas.paint(|x, y| (x * height - y * width) / diagonal + 0.5),
    }
}

/// Pointing right from the whole left edge to the middle of the right one.
fn arrow(x: f32, y: f32, width: f32, middle: f32, slope: f32) -> f32 {
    let from_edge = y.min(2.0 * middle - y);
    (from_edge * width - x * middle) / slope + 0.5
}

/// Bulging right from the whole left edge to touch the right one.
fn half_circle(x: f32, y: f32, width: f32, middle: f32) -> f32 {
    let reach = (x / width).hypot((y - middle) / middle);
    (1.0 - reach) * width.min(middle) + 0.5
}

#[cfg(test)]
mod tests {
    use super::super::glyph;
    use crate::font::CellMetrics;

    const CELLS: [CellMetrics; 2] = [
        CellMetrics {
            width: 16.0,
            height: 31.0,
            baseline: 24.0,
            stroke: 2.0,
        },
        CellMetrics {
            width: 9.0,
            height: 39.0,
            baseline: 28.0,
            stroke: 1.0,
        },
    ];

    /// Coverage by row, then column.
    fn mask(ch: char, metrics: CellMetrics) -> Vec<Vec<u8>> {
        let image = glyph(ch, metrics, 1).expect("drawn here");
        assert_eq!(
            (image.width, image.height),
            (metrics.width as u32, metrics.height as u32)
        );
        image
            .rgba
            .chunks(4)
            .map(|pixel| pixel[3])
            .collect::<Vec<_>>()
            .chunks(image.width as usize)
            .map(<[u8]>::to_vec)
            .collect()
    }

    fn full(alpha: u8) -> bool {
        alpha == u8::MAX
    }

    fn empty(alpha: u8) -> bool {
        alpha == 0
    }

    #[test]
    fn arrows_span_the_whole_height_and_point_at_the_middle() {
        for metrics in CELLS {
            for (ch, flat) in [('\u{e0b0}', 0), ('\u{e0b2}', metrics.width as usize - 1)] {
                let rows = mask(ch, metrics);
                let tip = rows[0].len() - 1 - flat;
                let middle = rows.len() / 2;
                assert!(
                    rows[2..rows.len() - 2].iter().all(|row| full(row[flat])),
                    "{ch}"
                );
                assert!(rows[middle][tip] > 0, "{ch} reaches the far side");
                assert!(
                    empty(rows[0][tip]) && empty(rows[rows.len() - 1][tip]),
                    "{ch}"
                );
                assert_eq!(rows[2], rows[rows.len() - 3], "{ch} is symmetric");
            }
        }
    }

    #[test]
    fn half_circles_bulge_from_a_flat_side() {
        for metrics in CELLS {
            for (ch, flat) in [('\u{e0b4}', 0), ('\u{e0b6}', metrics.width as usize - 1)] {
                let rows = mask(ch, metrics);
                let far = rows[0].len() - 1 - flat;
                let middle = rows.len() / 2;
                assert!(
                    rows[2..rows.len() - 2].iter().all(|row| row[flat] > 0),
                    "{ch}"
                );
                assert!(rows[middle][far] > 0, "{ch} touches the far side");
                assert!(empty(rows[0][far]), "{ch} is rounded");
            }
        }
    }

    #[test]
    fn slants_fill_the_corner_they_are_named_for() {
        for metrics in CELLS {
            for (ch, top_left, top_right, bottom_left, bottom_right) in [
                ('\u{e0b8}', false, false, true, false),
                ('\u{e0ba}', false, false, false, true),
                ('\u{e0bc}', true, false, false, false),
                ('\u{e0be}', false, true, false, false),
            ] {
                let rows = mask(ch, metrics);
                let (last_row, last_column) = (rows.len() - 1, rows[0].len() - 1);
                let corners = [
                    (rows[0][0], top_left),
                    (rows[0][last_column], top_right),
                    (rows[last_row][0], bottom_left),
                    (rows[last_row][last_column], bottom_right),
                ];
                for (alpha, filled) in corners {
                    assert_eq!(full(alpha), filled, "{ch}");
                }
            }
        }
    }
}
