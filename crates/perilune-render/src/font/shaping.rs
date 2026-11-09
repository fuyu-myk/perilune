//! Words of like cells shaped together, so a font's ligatures can join them.

use std::collections::HashMap;
use std::sync::Arc;

use iced::advanced::graphics::text::cosmic_text::{
    AttrsList, CacheKey, FontSystem, ShapeGlyph, ShapeWord, Shaping, fontdb,
};
use iced::advanced::graphics::text::font_system;

use super::{GlyphImage, MAX_GLYPH_EXTENT, Rasterizer, attrs, composite, pixel_size};

/// Words kept per scale and style before the oldest are dropped all at once.
const MAX_WORDS: usize = 16_384;

/// A glyph from shaping a word, placed relative to the cell its cluster starts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShapedKey {
    key: CacheKey,
    x: i32,
    y: i32,
}

/// How part of a word is drawn, by the cell's position in the word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shaped {
    /// The cell is drawn on its own, as it would be without ligatures.
    Alone(usize),
    /// A glyph of the grid's font drawn from the cell; a ligature's ink may cross into
    /// the cells beside it.
    Glyph { cell: usize, key: ShapedKey },
}

/// Shaped words of one scale and style. `None` marks a word that joined nothing.
type ByText = HashMap<Box<str>, Option<Arc<[Shaped]>>>;

/// What shaping has learnt since the font last changed.
#[derive(Default)]
pub(super) struct Words {
    /// By scale bits, bold and italic.
    shaped: HashMap<(u32, bool, bool), ByText>,
    /// The glyph each character draws on its own, by face.
    nominal: HashMap<(fontdb::ID, char), u16>,
}

impl Words {
    pub(super) fn clear(&mut self) {
        self.shaped.clear();
        self.nominal.clear();
    }
}

impl Rasterizer {
    /// How a word of like cells, one character each, is drawn with ligatures; `None`
    /// when every cell is drawn on its own anyway. Words come back frame after frame, so
    /// each is shaped once.
    pub fn shape_word(&mut self, text: &str, bold: bool, italic: bool) -> Option<Arc<[Shaped]>> {
        let (_, scale) = self.spec.as_ref()?;
        let style = (scale.to_bits(), bold, italic);
        if let Some(found) = self
            .words
            .shaped
            .get(&style)
            .and_then(|words| words.get(text))
        {
            return found.clone();
        }
        let shaped = self.shape_uncached(text, bold, italic);
        let words = self.words.shaped.entry(style).or_default();
        if words.len() >= MAX_WORDS {
            words.clear();
        }
        words.insert(text.into(), shaped.clone());
        shaped
    }

    /// Rasterizes a glyph from [`Rasterizer::shape_word`].
    pub fn rasterize_shaped(&mut self, key: ShapedKey) -> Option<GlyphImage> {
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let image = self.swash.get_image_uncached(system.raw(), key.key)?;
        (image.placement.width > 0 && image.placement.height > 0)
            .then(|| composite(&[(key.x, key.y, image)], MAX_GLYPH_EXTENT))
            .flatten()
    }

    fn shape_uncached(&mut self, text: &str, bold: bool, italic: bool) -> Option<Arc<[Shaped]>> {
        let (spec, scale) = self.spec.clone()?;
        let (font_px, _) = pixel_size(&spec, scale);
        let mut system = font_system()
            .write()
            .expect("the font system lock is never poisoned");
        let system = system.raw();
        let attrs = AttrsList::new(&attrs(self.family.as_deref(), bold, italic));
        // One word, so line breaks such as the one after `-` cannot split a ligature.
        let left_to_right = 0u8.into();
        let word = ShapeWord::new(
            system,
            text,
            &attrs,
            0..text.len(),
            left_to_right,
            false,
            Shaping::Advanced,
        );
        let starts: Vec<usize> = text.char_indices().map(|(start, _)| start).collect();
        let cell_of = |byte: usize| starts.partition_point(|start| *start < byte);
        let mut shaped = Vec::with_capacity(word.glyphs.len());
        let mut joined = false;
        for cluster in word.glyphs.chunk_by(|a, b| a.start == b.start) {
            let first = &cluster[0];
            let cells = cell_of(first.start)..cell_of(first.end);
            if cluster
                .iter()
                .any(|glyph| glyph.glyph_id == 0 || !self.primary.contains(&glyph.font_id))
            {
                shaped.extend(cells.map(Shaped::Alone));
            } else if let [glyph] = cluster
                && cells.len() == 1
                && nominal(
                    system,
                    &mut self.words.nominal,
                    glyph,
                    &text[glyph.start..glyph.end],
                )
            {
                shaped.push(Shaped::Alone(cells.start));
            } else {
                joined = true;
                let mut pen = 0.0;
                for glyph in cluster {
                    shaped.push(Shaped::Glyph {
                        cell: cells.start,
                        key: placed(glyph, font_px, pen),
                    });
                    pen += glyph.width(font_px);
                }
            }
        }
        joined.then(|| shaped.into())
    }
}

/// Whether shaping left the glyph as its character alone draws it.
fn nominal(
    system: &mut FontSystem,
    known: &mut HashMap<(fontdb::ID, char), u16>,
    glyph: &ShapeGlyph,
    text: &str,
) -> bool {
    let mut chars = text.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return false;
    };
    if glyph.x_offset != 0.0 || glyph.y_offset != 0.0 {
        return false;
    }
    let own = match known.get(&(glyph.font_id, ch)) {
        Some(own) => *own,
        None => {
            let Some(font) = system.get_font(glyph.font_id, glyph.font_weight) else {
                return false;
            };
            let own = font.as_swash().charmap().map(ch);
            known.insert((glyph.font_id, ch), own);
            own
        }
    };
    own == glyph.glyph_id
}

/// The glyph placed `pen` pixels into its cluster, which starts at its cell's origin.
fn placed(glyph: &ShapeGlyph, font_px: f32, pen: f32) -> ShapedKey {
    let (key, x, y) = CacheKey::new(
        glyph.font_id,
        glyph.glyph_id,
        font_px,
        (
            pen + glyph.x_offset * font_px,
            (-glyph.y_offset * font_px).trunc(),
        ),
        glyph.font_weight,
        glyph.cache_key_flags,
    );
    ShapedKey { key, x, y }
}
