use super::lines::{Arm, arms};
use super::{covers, glyph};
use crate::font::CellMetrics;

/// Menlo 13pt on a Retina display at line height 1.2.
const RETINA: CellMetrics = CellMetrics {
    width: 16.0,
    height: 31.0,
    baseline: 24.0,
    stroke: 2.0,
};
/// The same at line height 1.5.
const TALL: CellMetrics = CellMetrics {
    width: 16.0,
    height: 39.0,
    baseline: 28.0,
    stroke: 2.0,
};
/// An odd width at one pixel per point.
const PLAIN: CellMetrics = CellMetrics {
    width: 9.0,
    height: 17.0,
    baseline: 13.0,
    stroke: 1.0,
};
const ALL: [CellMetrics; 3] = [RETINA, TALL, PLAIN];

struct Mask {
    width: usize,
    height: usize,
    alpha: Vec<u8>,
}

impl Mask {
    fn at(&self, x: usize, y: usize) -> u8 {
        self.alpha[y * self.width + x]
    }

    fn row(&self, y: usize) -> Vec<u8> {
        (0..self.width).map(|x| self.at(x, y)).collect()
    }

    fn column(&self, x: usize) -> Vec<u8> {
        (0..self.height).map(|y| self.at(x, y)).collect()
    }

    fn covered(&self) -> usize {
        self.alpha.iter().filter(|&&alpha| alpha > 0).count()
    }
}

fn draw(ch: char, metrics: CellMetrics) -> Mask {
    let image = glyph(ch, metrics, 1).expect("box drawing is built in");
    Mask {
        width: image.width as usize,
        height: image.height as usize,
        alpha: image.rgba.chunks(4).map(|pixel| pixel[3]).collect(),
    }
}

/// Separate stretches of ink along a line of pixels.
fn runs(line: &[u8]) -> usize {
    line.iter()
        .zip(std::iter::once(&0).chain(line))
        .filter(|(alpha, before)| **alpha > 0 && **before == 0)
        .count()
}

fn chars(range: std::ops::RangeInclusive<u32>) -> impl Iterator<Item = char> {
    range.filter_map(char::from_u32)
}

#[test]
fn covers_box_drawing_and_block_elements_only() {
    assert!(covers('─') && covers('╳') && covers('▀') && covers('▟'));
    assert!(covers('●'), "the black circle, for graphs");
    assert!(!covers('a') && !covers('\u{24ff}') && !covers('\u{25a0}') && !covers('○'));
    assert!(glyph('a', RETINA, 1).is_none());
}

#[test]
fn every_character_fills_its_cells_from_the_top_left() {
    for metrics in ALL {
        for ch in chars(0x2500..=0x259f) {
            for columns in [1, 2] {
                let image = glyph(ch, metrics, columns).expect("built in");
                assert_eq!(image.width, metrics.width as u32 * columns, "{ch}");
                assert_eq!(image.height, metrics.height as u32, "{ch}");
                assert_eq!((image.left, image.top), (0, metrics.baseline as i32));
                assert!(!image.color);
                assert!(
                    image.rgba.chunks(4).any(|pixel| pixel[3] > 0),
                    "{ch} is blank"
                );
            }
        }
    }
}

#[test]
fn light_horizontal_runs_edge_to_edge_at_the_centre() {
    for metrics in ALL {
        let mask = draw('─', metrics);
        assert!(mask.row(mask.height / 2).iter().all(|&alpha| alpha == 255));
        assert_eq!(mask.row(0), vec![0; mask.width]);
        assert_eq!(mask.row(mask.height - 1), vec![0; mask.width]);
    }
}

#[test]
fn light_vertical_runs_edge_to_edge_at_the_centre() {
    for metrics in ALL {
        let mask = draw('│', metrics);
        assert!(
            mask.column(mask.width / 2)
                .iter()
                .all(|&alpha| alpha == 255)
        );
        assert_eq!(mask.column(0), vec![0; mask.height]);
        assert_eq!(mask.column(mask.width - 1), vec![0; mask.height]);
    }
}

fn reference(arm: Arm, vertical: bool, metrics: CellMetrics) -> Mask {
    let ch = match (arm, vertical) {
        (Arm::Heavy, false) => '━',
        (Arm::Heavy, true) => '┃',
        (Arm::Double, false) => '═',
        (Arm::Double, true) => '║',
        (_, false) => '─',
        (_, true) => '│',
    };
    draw(ch, metrics)
}

#[test]
fn arms_meet_each_edge_exactly_where_straight_lines_do() {
    let special = |ch: char| matches!(ch, '┄'..='┋' | '╌'..='╏' | '╱'..='╳');
    for metrics in ALL {
        for ch in chars(0x2500..=0x257f).filter(|&ch| !special(ch)) {
            let [up, right, down, left] = arms(ch).expect("box drawing");
            let mask = draw(ch, metrics);
            let (bottom, last) = (mask.height - 1, mask.width - 1);
            let edges = [
                (up, true, Mask::row as fn(&Mask, usize) -> Vec<u8>, 0),
                (down, true, Mask::row, bottom),
                (left, false, Mask::column, 0),
                (right, false, Mask::column, last),
            ];
            for (arm, vertical, edge, at) in edges {
                let expected = match arm {
                    Arm::Empty => vec![0; edge(&mask, at).len()],
                    _ => edge(&reference(arm, vertical, metrics), at),
                };
                assert_eq!(edge(&mask, at), expected, "{ch} at {metrics:?}");
            }
        }
    }
}

#[test]
fn rounded_corners_meet_the_edge_midpoints() {
    for metrics in ALL {
        let corner = draw('╭', metrics);
        let (w, h) = (corner.width, corner.height);
        assert_eq!(corner.at(w - 1, h / 2), 255);
        assert_eq!(corner.at(w / 2, h - 1), 255);
        assert_eq!(corner.at(0, 0), 0);
        assert_eq!(corner.at(w - 1, h - 1), 0);
        let corner = draw('╯', metrics);
        assert_eq!(corner.at(0, h / 2), 255);
        assert_eq!(corner.at(w / 2, 0), 255);
        assert_eq!(corner.at(w - 1, h - 1), 0);
    }
}

#[test]
fn double_lines_are_two_separate_strokes() {
    for metrics in ALL {
        let horizontal = draw('═', metrics);
        assert_eq!(runs(&horizontal.column(horizontal.width / 2)), 2);
        let vertical = draw('║', metrics);
        assert_eq!(runs(&vertical.row(vertical.height / 2)), 2);
    }
}

/// First and last covered index along a line.
fn span(line: &[u8]) -> (usize, usize) {
    let first = line.iter().position(|&alpha| alpha > 0).expect("ink");
    let last = line.iter().rposition(|&alpha| alpha > 0).expect("ink");
    (first, last)
}

#[test]
fn double_junctions_join_rail_to_rail() {
    for metrics in ALL {
        let (top, bottom) = span(&draw('═', metrics).column(0));
        let (left, right) = span(&draw('║', metrics).row(0));

        let corner = draw('╔', metrics);
        assert_eq!(corner.at(left, top), 255, "outer corner closed");
        assert_eq!(corner.at(right, bottom), 255, "inner corner closed");
        assert_eq!(corner.at(left - 1, top), 0);
        let gap = (left + right) / 2;
        assert_eq!(corner.at(gap, bottom), 0, "inner rails stop at each other");

        let cross = draw('╬', metrics);
        assert_eq!(cross.at(cross.width / 2, cross.height / 2), 0);
        assert_eq!(runs(&cross.row(top)), 2);

        let tee = draw('╦', metrics);
        assert!(tee.row(top).iter().all(|&alpha| alpha == 255));
        assert_eq!(runs(&tee.row(bottom)), 2);

        let mixed = draw('╞', metrics);
        assert!(
            mixed
                .column(mixed.width / 2)
                .iter()
                .all(|&alpha| alpha == 255)
        );
        assert_eq!(runs(&mixed.column(mixed.width - 1)), 2);
    }
}

#[test]
fn heavy_lines_are_twice_as_thick() {
    for metrics in ALL {
        let light = draw('─', metrics).column(0);
        let heavy = draw('━', metrics).column(0);
        let thickness = |line: &[u8]| line.iter().filter(|&&alpha| alpha > 0).count();
        assert_eq!(thickness(&heavy), 2 * thickness(&light));
    }
}

#[test]
fn dashed_lines_leave_gaps() {
    for metrics in ALL {
        for (ch, dashes) in [('┄', 3), ('┅', 3), ('┈', 4), ('╌', 2), ('╍', 2)] {
            let mask = draw(ch, metrics);
            assert_eq!(runs(&mask.row(mask.height / 2)), dashes, "{ch}");
        }
        for (ch, dashes) in [('┆', 3), ('┊', 4), ('┋', 4), ('╎', 2)] {
            let mask = draw(ch, metrics);
            assert_eq!(runs(&mask.column(mask.width / 2)), dashes, "{ch}");
        }
    }
}

#[test]
fn dashes_stay_apart_in_small_cells() {
    for width in [5.0, 6.0, 7.0] {
        let metrics = CellMetrics {
            width,
            height: 14.0,
            baseline: 11.0,
            stroke: 1.0,
        };
        for (ch, dashes) in [('┄', 3), ('┈', 4), ('┊', 4)] {
            let mask = draw(ch, metrics);
            let inked = |line: &Vec<u8>| line.iter().map(|alpha| u32::from(*alpha)).sum::<u32>();
            let lines: Vec<Vec<u8>> = if ch == '┊' {
                (0..mask.width).map(|x| mask.column(x)).collect()
            } else {
                (0..mask.height).map(|y| mask.row(y)).collect()
            };
            let line = lines.into_iter().max_by_key(inked).expect("a line");
            let fit = if ch == '┊' {
                14 / 2
            } else {
                width as usize / 2
            };
            assert_eq!(runs(&line), dashes.min(fit), "{ch} at width {width}");
        }
    }
}

#[test]
fn diagonals_join_opposite_corners() {
    for metrics in ALL {
        let rising = draw('╱', metrics);
        let (last, bottom) = (rising.width - 1, rising.height - 1);
        assert!(rising.at(last, 0) > 0 && rising.at(0, bottom) > 0);
        assert!(rising.at(0, 0) == 0 && rising.at(last, bottom) == 0);
        let falling = draw('╲', metrics);
        assert!(falling.at(0, 0) > 0 && falling.at(last, bottom) > 0);
        assert!(falling.at(last, 0) == 0 && falling.at(0, bottom) == 0);
        let cross = draw('╳', metrics);
        assert!(
            [(0, 0), (last, 0), (0, bottom), (last, bottom)]
                .iter()
                .all(|&(x, y)| cross.at(x, y) > 0)
        );
    }
}

#[test]
fn upper_half_block_fills_the_top_half() {
    for metrics in ALL {
        let upper = draw('▀', metrics);
        let lower = draw('▄', metrics);
        assert!(upper.row(0).iter().all(|&alpha| alpha == 255));
        assert_eq!(upper.row(upper.height - 1), vec![0; upper.width]);
        let (_, last) = span(&upper.column(0));
        assert_eq!(last, upper.height.div_ceil(2) - 1);
        assert!(
            upper
                .alpha
                .iter()
                .zip(&lower.alpha)
                .all(|(a, b)| a.max(b) == &255 && a.min(b) == &0),
            "the halves tile the cell"
        );
    }
}

#[test]
fn halves_and_quadrants_tile_the_cell() {
    for metrics in ALL {
        let tile = |parts: &[char]| {
            let masks: Vec<Mask> = parts.iter().map(|&ch| draw(ch, metrics)).collect();
            (0..masks[0].alpha.len()).all(|index| {
                masks.iter().filter(|mask| mask.alpha[index] == 255).count() == 1
                    && masks
                        .iter()
                        .all(|mask| matches!(mask.alpha[index], 0 | 255))
            })
        };
        assert!(tile(&['▌', '▐']));
        assert!(tile(&['▘', '▝', '▖', '▗']));
        assert!(tile(&['▚', '▞']));
        assert!(tile(&['▙', '▝']));
        assert!(tile(&['▛', '▗']));
        assert!(tile(&['▜', '▖']));
        assert!(tile(&['▟', '▘']));
        assert!(tile(&['█']));
    }
}

#[test]
fn eighths_grow_one_step_at_a_time() {
    for metrics in ALL {
        let lower: Vec<usize> = chars(0x2581..=0x2588)
            .map(|ch| draw(ch, metrics).covered())
            .collect();
        assert!(lower.windows(2).all(|pair| pair[0] < pair[1]), "{lower:?}");
        let left: Vec<usize> = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█']
            .iter()
            .map(|&ch| draw(ch, metrics).covered())
            .collect();
        assert!(left.windows(2).all(|pair| pair[0] < pair[1]), "{left:?}");
        let top = draw('▔', metrics);
        assert!(top.row(0).iter().all(|&alpha| alpha == 255));
        assert_eq!(top.row(top.height / 2), vec![0; top.width]);
        let right = draw('▕', metrics);
        assert!(
            right
                .column(right.width - 1)
                .iter()
                .all(|&alpha| alpha == 255)
        );
        assert_eq!(right.column(0), vec![0; right.height]);
    }
}

#[test]
fn shades_cover_the_cell_evenly() {
    let levels: Vec<u8> = ['░', '▒', '▓']
        .iter()
        .map(|&ch| {
            let mask = draw(ch, RETINA);
            assert!(mask.alpha.iter().all(|&alpha| alpha == mask.alpha[0]));
            mask.alpha[0]
        })
        .collect();
    assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(levels[0] > 0 && levels[2] < 255);
}

#[test]
fn wide_cells_stretch_lines_across_both_columns() {
    let image = glyph('─', RETINA, 2).expect("built in");
    let mask = Mask {
        width: image.width as usize,
        height: image.height as usize,
        alpha: image.rgba.chunks(4).map(|pixel| pixel[3]).collect(),
    };
    assert_eq!(mask.width, 32);
    assert!(mask.row(mask.height / 2).iter().all(|&alpha| alpha == 255));
}

/// The coverage-weighted middle of a mask's rows and columns.
fn middle(mask: &Mask) -> (f32, f32) {
    let (mut total, mut x_sum, mut y_sum) = (0.0, 0.0, 0.0);
    for y in 0..mask.height {
        for x in 0..mask.width {
            let alpha = f32::from(mask.at(x, y));
            total += alpha;
            x_sum += alpha * (x as f32 + 0.5);
            y_sum += alpha * (y as f32 + 0.5);
        }
    }
    (x_sum / total, y_sum / total)
}

#[test]
fn dots_sit_on_the_middle_of_heavy_lines() {
    for metrics in ALL {
        let dot = draw('●', metrics);
        let line = draw('━', metrics);
        let (dot_x, dot_y) = middle(&dot);
        let (_, line_y) = middle(&line);
        assert!(
            (dot_y - line_y).abs() < 0.01,
            "{dot_y} against {line_y} at {metrics:?}"
        );
        assert!(
            (dot_x - metrics.width / 2.0).abs() < 0.01,
            "{dot_x} at {metrics:?}"
        );
        let rows = (0..dot.height)
            .filter(|y| dot.row(*y).iter().any(|a| *a > 0))
            .count();
        assert!(
            rows as f32 <= metrics.width * 0.8 + 2.0,
            "about a font's dot: {rows} rows"
        );
        assert_eq!(dot.at(0, 0), 0, "the corners stay clear");
    }
}
