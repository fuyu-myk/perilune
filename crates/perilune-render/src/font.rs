//! Font metrics and glyph rasterization on iced's shared font system.

use iced::advanced::graphics::text::cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent,
    SwashImage, Weight,
};
use iced::advanced::graphics::text::font_system;

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub family: String,
    /// Size in logical points.
    pub size: f32,
    pub line_height: f32,
}

/// Cell geometry in physical pixels, rounded so the grid lands on whole pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
    pub stroke: f32,
}

impl CellMetrics {
    pub fn logical(self, scale: f32) -> (f32, f32) {
        (self.width / scale, self.height / scale)
    }
}

pub fn cell_metrics(spec: &FontSpec, scale: f32) -> CellMetrics {
    let mut system = font_system()
        .write()
        .expect("the font system lock is never poisoned");
    measure(system.raw(), spec, scale)
}

fn pixel_size(spec: &FontSpec, scale: f32) -> (f32, f32) {
    let font_px = (spec.size * scale).max(1.0);
    (font_px, (font_px * spec.line_height).round().max(1.0))
}

fn has_family(system: &FontSystem, family: &str) -> bool {
    system.db().faces().any(|face| {
        face.families
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(family))
    })
}

fn attrs<'a>(family: Option<&'a str>, bold: bool, italic: bool) -> Attrs<'a> {
    Attrs::new()
        .family(family.map_or(Family::Monospace, Family::Name))
        .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
        .style(if italic { Style::Italic } else { Style::Normal })
}

fn shape(
    system: &mut FontSystem,
    spec: &FontSpec,
    scale: f32,
    text: &str,
    attrs: &Attrs,
) -> Buffer {
    let (font_px, line_px) = pixel_size(spec, scale);
    let mut buffer = Buffer::new(system, Metrics::new(font_px, line_px));
    buffer.set_size(system, None, None);
    buffer.set_text(system, text, attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(system, false);
    buffer
}

fn measure(system: &mut FontSystem, spec: &FontSpec, scale: f32) -> CellMetrics {
    let family = has_family(system, &spec.family).then_some(spec.family.as_str());
    let (font_px, line_px) = pixel_size(spec, scale);
    let buffer = shape(system, spec, scale, "M", &attrs(family, false, false));
    let (advance, baseline) = buffer
        .layout_runs()
        .next()
        .and_then(|run| {
            run.glyphs
                .first()
                .map(|glyph| (glyph.w, run.line_y - run.line_top))
        })
        .unwrap_or((font_px * 0.6, font_px * 0.8));
    CellMetrics {
        width: advance.round().max(1.0),
        height: line_px,
        baseline: baseline.round(),
        stroke: (font_px / 14.0).round().max(1.0),
    }
}

/// A glyph image ready for the atlas: premultiplied RGBA, white for coverage masks.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphImage {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub color: bool,
    pub rgba: Vec<u8>,
}

pub struct Rasterizer {
    swash: SwashCache,
    spec: Option<(FontSpec, f32)>,
    family_found: bool,
    metrics: Option<CellMetrics>,
}

impl Default for Rasterizer {
    fn default() -> Self {
        Self {
            swash: SwashCache::new(),
            spec: None,
            family_found: false,
            metrics: None,
        }
    }
}

impl Rasterizer {
    /// Switches font or scale; returns true when the font itself changed.
    pub fn configure(&mut self, spec: &FontSpec, scale: f32) -> bool {
        let font_changed = self
            .spec
            .as_ref()
            .is_none_or(|(current, _)| current != spec);
        if !font_changed
            && self
                .spec
                .as_ref()
                .is_some_and(|(_, current)| *current == scale)
        {
            return false;
        }
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        self.family_found = has_family(system, &spec.family);
        self.metrics = Some(measure(system, spec, scale));
        self.spec = Some((spec.clone(), scale));
        font_changed
    }

    pub fn metrics(&self) -> Option<CellMetrics> {
        self.metrics
    }

    /// Rasterizes one cell. Fallback fonts for scripts such as CJK rarely have italic
    /// or bold faces, so a missing glyph is retried with plainer attributes.
    pub fn rasterize(&mut self, text: &str, bold: bool, italic: bool) -> Option<GlyphImage> {
        let (spec, scale) = self.spec.clone()?;
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        let family = self.family_found.then_some(spec.family.as_str());
        let attempts = [(bold, italic), (bold, false), (false, false)];
        let buffer = attempts
            .iter()
            .map(|(bold, italic)| shape(system, &spec, scale, text, &attrs(family, *bold, *italic)))
            .find(|buffer| !has_missing_glyph(buffer))
            .unwrap_or_else(|| shape(system, &spec, scale, text, &attrs(family, bold, italic)));
        let run = buffer.layout_runs().next()?;
        let pieces: Vec<_> = run
            .glyphs
            .iter()
            .filter_map(|glyph| {
                let physical = glyph.physical((0.0, 0.0), 1.0);
                let image = self.swash.get_image_uncached(system, physical.cache_key)?;
                (image.placement.width > 0 && image.placement.height > 0)
                    .then_some((physical.x, physical.y, image))
            })
            .collect();
        composite(&pieces)
    }
}

fn has_missing_glyph(buffer: &Buffer) -> bool {
    buffer
        .layout_runs()
        .any(|run| run.glyphs.iter().any(|glyph| glyph.glyph_id == 0))
}

type Piece = (i32, i32, SwashImage);

/// Larger cells, such as a pile of combining marks, are not drawn.
const MAX_GLYPH_EXTENT: u32 = 512;

/// Merges the glyphs of one cell (a base character plus combining marks) into one image.
/// `left` and `top` place the image relative to the cell's pen position on the baseline.
fn composite(pieces: &[Piece]) -> Option<GlyphImage> {
    let extents = pieces.iter().map(|(x, y, image)| {
        let left = x + image.placement.left;
        let top = image.placement.top - y;
        (
            left,
            top,
            left + image.placement.width as i32,
            top - image.placement.height as i32,
        )
    });
    let (left, top, right, bottom) = extents
        .reduce(|(al, at, ar, ab), (l, t, r, b)| (al.min(l), at.max(t), ar.max(r), ab.min(b)))?;
    let width = u32::try_from(right - left).ok()?;
    let height = u32::try_from(top - bottom).ok()?;
    if width > MAX_GLYPH_EXTENT || height > MAX_GLYPH_EXTENT {
        return None;
    }
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    let color = pieces
        .iter()
        .any(|(_, _, image)| matches!(image.content, SwashContent::Color));
    for (x, y, image) in pieces {
        let origin_x = (x + image.placement.left - left) as u32;
        let origin_y = (top - (image.placement.top - y)) as u32;
        blit(&mut rgba, width, image, origin_x, origin_y);
    }
    Some(GlyphImage {
        width,
        height,
        left,
        top,
        color,
        rgba,
    })
}

fn blit(target: &mut [u8], target_width: u32, image: &SwashImage, x: u32, y: u32) {
    let (w, h) = (image.placement.width, image.placement.height);
    for row in 0..h {
        for column in 0..w {
            let source = (row * w + column) as usize;
            let pixel = match image.content {
                SwashContent::Mask => [255, 255, 255, image.data[source]],
                SwashContent::SubpixelMask => {
                    let p = &image.data[source * 4..source * 4 + 4];
                    [255, 255, 255, p[0].max(p[1]).max(p[2])]
                }
                SwashContent::Color => {
                    let p = &image.data[source * 4..source * 4 + 4];
                    let alpha = u16::from(p[3]);
                    let premultiply = |c: u8| ((u16::from(c) * alpha + 127) / 255) as u8;
                    [
                        premultiply(p[0]),
                        premultiply(p[1]),
                        premultiply(p[2]),
                        p[3],
                    ]
                }
            };
            let dest = (((y + row) * target_width + x + column) * 4) as usize;
            let existing = &mut target[dest..dest + 4];
            let coverage = u16::from(pixel[3]);
            for (channel, value) in existing.iter_mut().zip(pixel) {
                let under = u16::from(*channel) * (255 - coverage) / 255;
                *channel = (u16::from(value) + under).min(255) as u8;
            }
        }
    }
}
