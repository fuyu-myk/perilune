//! Box drawing and block elements drawn to fill the cell exactly, so neighbours join
//! across columns and rows whatever the font and line height; the black circle, drawn
//! on the middle of those lines, since graphs set it between them; and the edges of
//! prompt blocks.

mod blocks;
mod edges;
mod lines;
mod shapes;
#[cfg(test)]
mod tests;

use crate::font::{CellMetrics, GlyphImage, MAX_GLYPH_EXTENT};

/// Whether `ch` is drawn here rather than taken from a font.
pub(crate) fn covers(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259f}' | shapes::DOT) || edges::covers(ch)
}

/// Draws `ch` across `columns` cells. The pipeline places the image at the cell's
/// top-left: `left` is zero and `top` is the baseline.
pub(crate) fn glyph(ch: char, metrics: CellMetrics, columns: u32) -> Option<GlyphImage> {
    if !covers(ch) {
        return None;
    }
    let cell_width = whole(metrics.width);
    let width = cell_width.checked_mul(i32::try_from(columns).ok()?)?;
    let height = whole(metrics.height);
    if width > MAX_GLYPH_EXTENT as i32 || height > MAX_GLYPH_EXTENT as i32 {
        return None;
    }
    let mut canvas = Canvas::new(width, height);
    match ch {
        '\u{2500}'..='\u{257f}' => lines::draw(&mut canvas, ch, whole(metrics.stroke)),
        shapes::DOT => shapes::dot(&mut canvas, whole(metrics.stroke)),
        _ if edges::covers(ch) => edges::draw(&mut canvas, ch),
        _ => blocks::draw(&mut canvas, ch),
    }
    Some(canvas.into_glyph(metrics.baseline.round() as i32))
}

fn whole(value: f32) -> i32 {
    (value.round() as i32).max(1)
}

/// A coverage mask, one byte per pixel.
pub(super) struct Canvas {
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Self {
        let len = usize::try_from(width * height).unwrap_or(0);
        Self {
            width,
            height,
            alpha: vec![0; len],
        }
    }

    pub(super) fn width(&self) -> i32 {
        self.width
    }

    pub(super) fn height(&self) -> i32 {
        self.height
    }

    /// Covers `[x0, x1) x [y0, y1)`, clipped to the canvas.
    pub(super) fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.shade(x0, y0, x1, y1, u8::MAX);
    }

    /// Covers `[x0, x1) x [y0, y1)` at `alpha`, keeping any stronger coverage.
    pub(super) fn shade(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, alpha: u8) {
        let (x0, x1) = (x0.clamp(0, self.width), x1.clamp(0, self.width));
        let (y0, y1) = (y0.clamp(0, self.height), y1.clamp(0, self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                let pixel = &mut self.alpha[(y * self.width + x) as usize];
                *pixel = (*pixel).max(alpha);
            }
        }
    }

    /// Covers every pixel by `coverage` (0 to 1) sampled at its centre.
    pub(super) fn paint(&mut self, coverage: impl Fn(f32, f32) -> f32) {
        for y in 0..self.height {
            for x in 0..self.width {
                let value = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
                let pixel = &mut self.alpha[(y * self.width + x) as usize];
                *pixel = (*pixel).max((value * 255.0).round() as u8);
            }
        }
    }

    fn into_glyph(self, top: i32) -> GlyphImage {
        GlyphImage {
            width: self.width as u32,
            height: self.height as u32,
            left: 0,
            top,
            color: false,
            rgba: self
                .alpha
                .iter()
                .flat_map(|&alpha| [u8::MAX, u8::MAX, u8::MAX, alpha])
                .collect(),
        }
    }
}
