//! Font metrics and glyph rasterization on iced's shared font system.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock, PoisonError};

use iced::advanced::graphics::text::cosmic_text::{
    Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, Style, SwashCache,
    SwashContent, SwashImage, Weight, fontdb,
};
use iced::advanced::graphics::text::font_system;

use crate::{builtin, icon_font};

mod shaping;

pub use shaping::{Shaped, ShapedKey};

#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub family: String,
    /// Size in logical points.
    pub size: f32,
    pub line_height: f32,
    /// Words of like cells are shaped together, so the font can join `->` or `!=`.
    pub ligatures: bool,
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

/// The configured family for iced widgets drawn beside the terminal, or the default
/// monospace when it is not installed. Iced wants font names that live forever, so each
/// family ever configured is kept.
pub fn widget_font(family: &str) -> iced::Font {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let resolved = {
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        resolve_family(system.raw(), family)
    };
    let Some(resolved) = resolved else {
        return iced::Font::MONOSPACE;
    };
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let name = match names.iter().find(|name| **name == resolved) {
        Some(name) => *name,
        None => {
            let name: &'static str = Box::leak(resolved.into_boxed_str());
            names.push(name);
            name
        }
    };
    iced::Font::with_name(name)
}

/// The installed Nerd Font, for widgets that show icons; looked up once.
pub fn icon_widget_font() -> Option<iced::Font> {
    static ICONS: OnceLock<Option<iced::Font>> = OnceLock::new();
    *ICONS.get_or_init(|| {
        let family = {
            let mut system = font_system()
                .write()
                .expect("the font system lock is never poisoned");
            icon_font::family(system.raw().db())
        }?;
        Some(widget_font(&family))
    })
}

/// The family's name as the font database spells it, since lookups by name are exact.
fn resolve_family(system: &FontSystem, family: &str) -> Option<String> {
    system.db().faces().find_map(|face| {
        face.families
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(family))
            .map(|(name, _)| name.clone())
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
    let family = resolve_family(system, &spec.family);
    let (font_px, line_px) = pixel_size(spec, scale);
    let buffer = shape(
        system,
        spec,
        scale,
        "M",
        &attrs(family.as_deref(), false, false),
    );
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
    /// The configured family as the font database names it, if it is installed.
    family: Option<String>,
    metrics: Option<CellMetrics>,
    /// The metrics at each scale measured since the font last changed. Panes drawn at
    /// different zooms switch scale every frame, and measuring takes the font system.
    measured: HashMap<u32, CellMetrics>,
    /// Faces of the grid's own family. Glyphs from any other face are fallbacks.
    primary: HashSet<fontdb::ID>,
    /// The Nerd Font that private-use characters fall back to.
    icons: Option<String>,
    words: shaping::Words,
}

impl Default for Rasterizer {
    fn default() -> Self {
        Self {
            swash: SwashCache::new(),
            spec: None,
            family: None,
            metrics: None,
            measured: HashMap::new(),
            primary: HashSet::new(),
            icons: None,
            words: shaping::Words::default(),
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
        if !font_changed && let Some(metrics) = self.measured.get(&scale.to_bits()) {
            self.metrics = Some(*metrics);
            if let Some((_, current)) = self.spec.as_mut() {
                *current = scale;
            }
            return false;
        }
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        // Which faces make up the family does not depend on the scale, which flips
        // whenever windows on displays of different densities are drawn in turn.
        if font_changed {
            self.family = resolve_family(system, &spec.family);
            self.primary = primary_faces(system, spec, scale, self.family.as_deref());
            self.icons = icon_font::family(system.db());
            self.words.clear();
            self.measured.clear();
        }
        let metrics = measure(system, spec, scale);
        self.measured.insert(scale.to_bits(), metrics);
        self.metrics = Some(metrics);
        self.spec = Some((spec.clone(), scale));
        font_changed
    }

    pub fn metrics(&self) -> Option<CellMetrics> {
        self.metrics
    }

    pub fn ligatures(&self) -> bool {
        self.spec.as_ref().is_some_and(|(spec, _)| spec.ligatures)
    }

    /// Rasterizes one cell, two columns wide when `wide`. Box drawing and block elements
    /// are drawn to fill the cells, and a fallback glyph wider than its cells shrinks to
    /// fit. Fallback fonts for scripts such as CJK rarely have italic or bold faces, so a
    /// missing glyph is retried with plainer attributes.
    pub fn rasterize(
        &mut self,
        text: &str,
        bold: bool,
        italic: bool,
        wide: bool,
    ) -> Option<GlyphImage> {
        let metrics = self.metrics?;
        let columns = if wide { 2 } else { 1 };
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && let Some(glyph) = builtin::glyph(ch, metrics, columns)
        {
            return Some(glyph);
        }
        let (spec, scale) = self.spec.clone()?;
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        let buffer = self.shaped(system, &spec, scale, text, (bold, italic));
        let run = buffer.layout_runs().next()?;
        let fallback = run
            .glyphs
            .iter()
            .all(|glyph| !self.primary.contains(&glyph.font_id));
        if !fallback {
            return render(&mut self.swash, system, run.glyphs, 1.0, MAX_GLYPH_EXTENT);
        }
        // A fallback glyph may start out larger than a cell can hold, as it shrinks to fit.
        let original = render(
            &mut self.swash,
            system,
            run.glyphs,
            1.0,
            MAX_FALLBACK_EXTENT,
        )?;
        let span = metrics.width as u32 * columns;
        let shrunk = shrink_factor(&original, span, metrics.height as u32)
            .and_then(|factor| shrink(&mut self.swash, system, run.glyphs, factor, span))
            .map(|shrunk| settle(shrunk, &original, metrics));
        let image = within_span(shrunk.unwrap_or(original), span);
        (image.width <= MAX_GLYPH_EXTENT && image.height <= MAX_GLYPH_EXTENT).then_some(image)
    }
}

impl Rasterizer {
    /// `text` shaped in the grid's family, falling back as fonts allow; a missing glyph is
    /// retried plainer, and icons the family lacks come from the icon font.
    fn shaped(
        &self,
        system: &mut FontSystem,
        spec: &FontSpec,
        scale: f32,
        text: &str,
        (bold, italic): (bool, bool),
    ) -> Buffer {
        let family = self.family.as_deref();
        let attempts = [(bold, italic), (bold, false), (false, false)];
        let buffer = attempts
            .iter()
            .map(|(bold, italic)| shape(system, spec, scale, text, &attrs(family, *bold, *italic)))
            .find(|buffer| !has_missing_glyph(buffer))
            .unwrap_or_else(|| shape(system, spec, scale, text, &attrs(family, bold, italic)));
        let from_elsewhere = buffer.layout_runs().next().is_some_and(|run| {
            run.glyphs
                .iter()
                .all(|glyph| !self.primary.contains(&glyph.font_id))
        });
        match &self.icons {
            Some(icons) if from_elsewhere && text.chars().all(icon_font::private_use) => {
                let icon = shape(system, spec, scale, text, &attrs(Some(icons), bold, italic));
                let db = system.db();
                let drawn = icon.layout_runs().next().is_some_and(|run| {
                    run.glyphs.iter().all(|glyph| {
                        db.face(glyph.font_id)
                            .is_some_and(|face| face.families.iter().any(|(name, _)| name == icons))
                    })
                });
                // When the icon font lacks it too, the first fallback stands.
                if drawn { icon } else { buffer }
            }
            _ => buffer,
        }
    }
}

/// Every face of the family that draws the measuring "M": the configured family, or
/// the default monospace font when that is missing.
fn primary_faces(
    system: &mut FontSystem,
    spec: &FontSpec,
    scale: f32,
    family: Option<&str>,
) -> HashSet<fontdb::ID> {
    let buffer = shape(system, spec, scale, "M", &attrs(family, false, false));
    let Some(id) = buffer
        .layout_runs()
        .next()
        .and_then(|run| run.glyphs.first().map(|glyph| glyph.font_id))
    else {
        return HashSet::new();
    };
    let db = system.db();
    let Some(primary) = db.face(id) else {
        return HashSet::from([id]);
    };
    db.faces()
        .filter(|face| {
            face.families
                .iter()
                .any(|(name, _)| primary.families.iter().any(|(own, _)| own == name))
        })
        .map(|face| face.id)
        .collect()
}

fn render(
    swash: &mut SwashCache,
    system: &mut FontSystem,
    glyphs: &[LayoutGlyph],
    scale: f32,
    max_extent: u32,
) -> Option<GlyphImage> {
    let pieces: Vec<_> = glyphs
        .iter()
        .filter_map(|glyph| {
            let physical = glyph.physical((0.0, 0.0), scale);
            let image = swash.get_image_uncached(system, physical.cache_key)?;
            (image.placement.width > 0 && image.placement.height > 0)
                .then_some((physical.x, physical.y, image))
        })
        .collect();
    composite(&pieces, max_extent)
}

/// Extra attempts when rounding leaves a shrunk glyph wider than its cells.
const SHRINK_RETRIES: usize = 2;

/// Renders `glyphs` scaled by `factor`, shrinking a little more while rounding leaves
/// them wider than `span`.
fn shrink(
    swash: &mut SwashCache,
    system: &mut FontSystem,
    glyphs: &[LayoutGlyph],
    factor: f32,
    span: u32,
) -> Option<GlyphImage> {
    let mut factor = factor;
    let mut image = render(swash, system, glyphs, factor, MAX_GLYPH_EXTENT)?;
    for _ in 0..SHRINK_RETRIES {
        if image.width <= span {
            break;
        }
        factor *= span as f32 / image.width as f32;
        image = render(swash, system, glyphs, factor, MAX_GLYPH_EXTENT)?;
    }
    Some(image)
}

fn has_missing_glyph(buffer: &Buffer) -> bool {
    buffer
        .layout_runs()
        .any(|run| run.glyphs.iter().any(|glyph| glyph.glyph_id == 0))
}

type Piece = (i32, i32, SwashImage);

/// Larger cells, such as a pile of combining marks, are not drawn.
pub(crate) const MAX_GLYPH_EXTENT: u32 = 512;
/// How large a fallback glyph may be drawn before it is shrunk to its cells.
const MAX_FALLBACK_EXTENT: u32 = 2 * MAX_GLYPH_EXTENT;

/// Merges the glyphs of one cell (a base character plus combining marks) into one image.
/// `left` and `top` place the image relative to the cell's pen position on the baseline.
fn composite(pieces: &[Piece], max_extent: u32) -> Option<GlyphImage> {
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
    if width > max_extent || height > max_extent {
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

/// How much a glyph wider than `span` must shrink to fit it, also keeping it within
/// the cell's `height`.
fn shrink_factor(image: &GlyphImage, span: u32, height: u32) -> Option<f32> {
    (image.width > span)
        .then(|| (span as f32 / image.width as f32).min(height as f32 / image.height as f32))
}

/// Places a shrunk glyph upright in its cell. Letters stay where rendering smaller put
/// them, on the baseline beside unshrunk text; colour glyphs such as emoji keep the
/// original's vertical centre. Either way the glyph stays inside the cell.
fn settle(image: GlyphImage, original: &GlyphImage, metrics: CellMetrics) -> GlyphImage {
    let height = image.height as i32;
    let top = if image.color {
        (2 * original.top - original.height as i32 + height).div_euclid(2)
    } else {
        image.top
    };
    let ceiling = metrics.baseline as i32;
    let floor = ceiling - metrics.height as i32 + height;
    GlyphImage {
        top: top.min(ceiling).max(floor),
        ..image
    }
}

/// Keeps a fallback glyph across its cells: cropped to the span, and centred when its
/// ink would otherwise spill past either edge into a neighbour.
fn within_span(image: GlyphImage, span: u32) -> GlyphImage {
    let image = crop(image, span);
    let right = image.left + image.width as i32;
    if image.left >= 0 && right <= span as i32 {
        return image;
    }
    GlyphImage {
        left: (span - image.width) as i32 / 2,
        ..image
    }
}

/// Keeps the middle `width` columns of a wider image.
fn crop(image: GlyphImage, width: u32) -> GlyphImage {
    if image.width <= width {
        return image;
    }
    let skipped = (image.width - width) / 2;
    let skip = (skipped * 4) as usize;
    let rgba = image
        .rgba
        .chunks_exact(image.width as usize * 4)
        .flat_map(|row| &row[skip..skip + width as usize * 4])
        .copied()
        .collect();
    GlyphImage {
        width,
        left: image.left + skipped as i32,
        rgba,
        ..image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETINA: CellMetrics = CellMetrics {
        width: 16.0,
        height: 31.0,
        baseline: 24.0,
        stroke: 2.0,
    };

    fn ink(width: u32, height: u32, left: i32, top: i32) -> GlyphImage {
        GlyphImage {
            width,
            height,
            left,
            top,
            color: false,
            rgba: vec![255; (width * height * 4) as usize],
        }
    }

    fn menlo() -> FontSpec {
        FontSpec {
            family: "Menlo".into(),
            size: 13.0,
            line_height: 1.2,
            ligatures: false,
        }
    }

    fn configured() -> Rasterizer {
        let mut rasterizer = Rasterizer::default();
        rasterizer.configure(&menlo(), 2.0);
        rasterizer
    }

    #[test]
    fn switching_scales_reuses_each_scales_measurements() {
        let mut rasterizer = configured();
        let retina = rasterizer.metrics();
        assert!(!rasterizer.configure(&menlo(), 1.0));
        let plain = rasterizer.metrics();
        assert_ne!(plain, retina);
        assert_eq!(rasterizer.measured.len(), 2);
        // Measured again, these would come out the same; kept, nothing is measured.
        rasterizer.measured.insert(
            2.0f32.to_bits(),
            CellMetrics {
                width: 99.0,
                ..RETINA
            },
        );
        assert!(!rasterizer.configure(&menlo(), 2.0));
        assert_eq!(
            rasterizer.metrics().map(|metrics| metrics.width),
            Some(99.0)
        );
        let bigger = FontSpec {
            size: 20.0,
            ..menlo()
        };
        assert!(
            rasterizer.configure(&bigger, 2.0),
            "a new font measures afresh"
        );
        assert_eq!(rasterizer.measured.len(), 1);
        assert_ne!(
            rasterizer.metrics().map(|metrics| metrics.width),
            Some(99.0)
        );
    }

    #[test]
    fn glyphs_that_fit_their_cells_are_left_alone() {
        assert_eq!(shrink_factor(&ink(16, 20, 0, 20), 16, 31), None);
        assert_eq!(shrink_factor(&ink(30, 20, 0, 20), 32, 31), None);
    }

    #[test]
    fn wider_glyphs_shrink_to_the_span_and_stay_within_the_height() {
        assert_eq!(shrink_factor(&ink(20, 20, 0, 20), 16, 31), Some(0.8));
        assert_eq!(shrink_factor(&ink(40, 40, 0, 30), 32, 31), Some(0.775));
    }

    #[test]
    fn shrunk_letters_stay_on_the_baseline_and_emoji_keep_their_centre() {
        let original = ink(20, 20, -2, 20);
        let letter = settle(ink(12, 12, 1, 12), &original, RETINA);
        assert_eq!(
            letter.top, 12,
            "rendered smaller about the baseline already"
        );
        let emoji = settle(
            GlyphImage {
                color: true,
                ..ink(12, 12, 1, 12)
            },
            &original,
            RETINA,
        );
        assert_eq!(emoji.top, 16, "the original's vertical centre");
    }

    #[test]
    fn shrunk_glyphs_stay_inside_the_cell() {
        let high = settle(ink(14, 10, 0, 40), &ink(20, 10, 0, 40), RETINA);
        assert_eq!(high.top, 24, "top at the cell's top");
        let low = settle(ink(14, 10, 0, -10), &ink(20, 10, 0, -10), RETINA);
        assert_eq!(low.top, 24 - 31 + 10, "bottom at the cell's bottom");
    }

    #[test]
    fn fallback_ink_spilling_out_of_its_cells_is_brought_back() {
        assert_eq!(within_span(ink(14, 10, 1, 10), 16).left, 1, "fits as drawn");
        assert_eq!(within_span(ink(14, 10, -2, 10), 16).left, 1);
        assert_eq!(within_span(ink(14, 10, 3, 10), 16).left, 1);
        assert_eq!(within_span(ink(12, 10, 0, 10), 32).left, 0);
        let cropped = within_span(ink(18, 10, 0, 10), 16);
        assert_eq!((cropped.width, cropped.left), (16, 0));
        assert_eq!(cropped.rgba.len(), 16 * 10 * 4);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_family_named_in_another_case_still_draws_in_it() {
        let lower = FontSpec {
            family: "menlo".into(),
            ..menlo()
        };
        assert_eq!(cell_metrics(&lower, 2.0), cell_metrics(&menlo(), 2.0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn box_drawing_in_cells_too_big_to_build_comes_from_the_font() {
        let mut rasterizer = Rasterizer::default();
        let huge = FontSpec {
            size: 300.0,
            ..menlo()
        };
        rasterizer.configure(&huge, 2.0);
        assert!(rasterizer.rasterize("─", false, false, false).is_some());
    }

    #[test]
    fn box_drawing_fills_the_cell_whatever_the_style() {
        let mut rasterizer = configured();
        let metrics = rasterizer.metrics().expect("configured");
        let plain = rasterizer
            .rasterize("─", false, false, false)
            .expect("built in");
        assert_eq!(
            (plain.width, plain.height),
            (metrics.width as u32, metrics.height as u32)
        );
        assert_eq!(rasterizer.rasterize("─", true, true, false), Some(plain));
        let wide = rasterizer
            .rasterize("─", false, false, true)
            .expect("built in");
        assert_eq!(wide.width, 2 * metrics.width as u32);
    }

    #[test]
    fn icons_the_font_lacks_come_from_a_nerd_font_when_one_is_installed() {
        let rasterizer = configured();
        // CI installs one and sets this, so there the test cannot pass by skipping.
        let required = std::env::var_os("PERILUNE_REQUIRE_NERD_FONT").is_some_and(|v| v == "1");
        let Some(icons) = rasterizer.icons.clone() else {
            assert!(
                !required,
                "PERILUNE_REQUIRE_NERD_FONT is set but none is installed"
            );
            eprintln!("skipping: no Nerd Font installed");
            return;
        };
        let (spec, scale) = rasterizer.spec.clone().expect("configured");
        let mut system = font_system().write().expect("not poisoned");
        let system = system.raw();
        let buffer = rasterizer.shaped(system, &spec, scale, "\u{e0a0}", (false, false));
        let run = buffer.layout_runs().next().expect("shaped");
        let face = system.db().face(run.glyphs[0].font_id).expect("a face");
        assert!(
            face.families.iter().any(|(name, _)| *name == icons),
            "{:?}",
            face.families
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fallback_glyphs_wider_than_their_cell_shrink_to_fit() {
        let mut rasterizer = configured();
        let metrics = rasterizer.metrics().expect("configured");
        let image = rasterizer
            .rasterize("ᓚ", false, false, false)
            .expect("a fallback font draws it");
        assert!(image.left >= 0, "{image:?}");
        assert!(image.left as f32 + image.width as f32 <= metrics.width);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn emoji_in_wide_cells_still_fill_both() {
        let mut rasterizer = configured();
        let metrics = rasterizer.metrics().expect("configured");
        let image = rasterizer
            .rasterize("🚀", false, false, true)
            .expect("an emoji font draws it");
        assert!(image.color);
        assert!(image.width as f32 > metrics.width * 1.5, "{}", image.width);
        assert!(image.width as f32 <= metrics.width * 2.0, "{}", image.width);
    }

    #[test]
    fn widget_fonts_use_the_installed_spelling_or_fall_back_to_monospace() {
        assert_eq!(widget_font("No Such Family 1234"), iced::Font::MONOSPACE);
        let installed = font_system()
            .write()
            .expect("the font system lock is never poisoned")
            .raw()
            .db()
            .faces()
            .find_map(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("some font is installed");
        let font = widget_font(&installed.to_ascii_uppercase());
        assert_eq!(font, iced::Font::with_name(installed.clone().leak()));
        assert_eq!(font, widget_font(&installed));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_faces_of_the_configured_family_are_primary() {
        let spec = menlo();
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        let faces = primary_faces(system, &spec, 2.0, Some("Menlo"));
        let mut face = |text: &str| {
            let buffer = shape(system, &spec, 2.0, text, &attrs(Some("Menlo"), true, true));
            let run = buffer.layout_runs().next().expect("one line");
            run.glyphs[0].font_id
        };
        assert!(faces.contains(&face("W")), "bold italic Menlo is primary");
        assert!(!faces.contains(&face("ᓚ")));
    }
}
