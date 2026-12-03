//! The wave of a curly underline, as the rectangles the grid pipeline draws.

use std::f32::consts::TAU;

/// One wave per cell, level at both ends so neighbouring cells' waves join. Its crests
/// are at `underline_y`, where a straight underline goes, unless that would take its
/// troughs below `bottom`, the cell's foot.
pub(super) fn undercurl(
    x: f32,
    width: f32,
    underline_y: f32,
    bottom: f32,
    stroke: f32,
) -> impl Iterator<Item = [f32; 4]> {
    let amplitude = stroke;
    let centre = (underline_y + amplitude).min(bottom - stroke - amplitude);
    let steps = (width / stroke).ceil().max(1.0) as usize;
    let step = width / steps as f32;
    let y_at = move |offset: f32| centre - amplitude * (TAU * offset / width).sin();
    (0..steps).map(move |index| {
        let left = index as f32 * step;
        let (from, to) = (y_at(left), y_at(left + step));
        // Tall enough to reach the next step, so steep stretches show no gaps.
        [x + left, from.min(to), step, (from - to).abs() + stroke]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPSILON: f32 = 1e-3;

    #[test]
    fn the_wave_spans_the_cell_without_gaps() {
        let rects: Vec<_> = undercurl(100.0, 18.0, 30.0, 40.0, 2.0).collect();
        assert!((rects[0][0] - 100.0).abs() < EPSILON);
        let last = rects.last().unwrap();
        assert!((last[0] + last[2] - 118.0).abs() < EPSILON);
        for pair in rects.windows(2) {
            let ([x, top, w, h], [next_x, next_top, _, next_h]) = (pair[0], pair[1]);
            assert!((x + w - next_x).abs() < EPSILON, "a gap across");
            assert!(
                top <= next_top + next_h && next_top <= top + h,
                "a gap up or down"
            );
        }
    }

    #[test]
    fn it_rises_and_falls_inside_the_cell_and_ends_level() {
        let (underline_y, bottom, stroke) = (30.0, 40.0, 2.0);
        let rects: Vec<_> = undercurl(0.0, 18.0, underline_y, bottom, stroke).collect();
        let highest = rects.iter().map(|r| r[1]).fold(f32::MAX, f32::min);
        let lowest = rects.iter().map(|r| r[1] + r[3]).fold(f32::MIN, f32::max);
        assert!(highest >= underline_y - EPSILON && highest < underline_y + stroke);
        assert!(lowest <= bottom + EPSILON && lowest > underline_y + stroke * 2.0);
        let (first, last) = (rects[0], *rects.last().unwrap());
        let centre = underline_y + stroke;
        assert!(first[1] <= centre && centre <= first[1] + first[3]);
        assert!(last[1] <= centre && centre <= last[1] + last[3]);
    }

    #[test]
    fn a_short_cell_keeps_the_wave_above_its_foot() {
        let rects: Vec<_> = undercurl(0.0, 8.0, 15.0, 17.0, 1.0).collect();
        let lowest = rects.iter().map(|r| r[1] + r[3]).fold(f32::MIN, f32::max);
        assert!(lowest <= 17.0 + EPSILON);
    }
}
