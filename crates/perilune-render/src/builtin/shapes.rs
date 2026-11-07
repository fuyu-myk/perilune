//! The black circle, centred where box lines run through a cell, so a graph's lines meet
//! its dots in the middle instead of wherever the font set the glyph.

use super::Canvas;
use super::lines::heavy_middle;

pub(super) const DOT: char = '\u{25cf}';
/// The circle against the cell, about as large as fonts draw it.
const WIDTH_SHARE: f32 = 0.8;
const HEIGHT_SHARE: f32 = 0.6;

/// A filled circle on the middle of the cell's lines, its edge smoothed over a pixel.
pub(super) fn dot(canvas: &mut Canvas, stroke: i32) {
    let width = canvas.width() as f32;
    let height = canvas.height() as f32;
    let radius = (width * WIDTH_SHARE).min(height * HEIGHT_SHARE) / 2.0;
    let centre_x = width / 2.0;
    let centre_y = heavy_middle(canvas.height(), stroke);
    canvas.paint(|x, y| radius - (x - centre_x).hypot(y - centre_y) + 0.5);
}
