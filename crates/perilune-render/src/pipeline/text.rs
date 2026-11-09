//! The text of a frame's cells, drawn from the glyph atlas.

use super::{AtlasGlyph, Geometry, GlyphKey, GridPipeline, Instance, KIND_COLOR, KIND_MASK};
use crate::atlas::ATLAS_SIZE;
use crate::builtin;
use crate::font::{GlyphImage, ShapedKey};
use crate::frame::{CursorFrame, FrameCell, GridFrame, Srgb};
use crate::ligatures::{self, Draw};

impl GridPipeline {
    /// Each cell's glyph and decorations. With ligatures on, words of like cells are
    /// shaped together and a ligature is drawn across its cells.
    pub(super) fn push_text(
        &mut self,
        out: &mut Vec<Instance>,
        frame: &GridFrame,
        block_cursor: Option<CursorFrame>,
        geometry: &Geometry,
    ) {
        let fg = |cell: &FrameCell| match block_cursor {
            Some(cursor) if cursor.row == cell.row && cursor.column == cell.column => {
                cursor.text_color
            }
            _ => cell.style.fg,
        };
        if !self.rasterizer.ligatures() {
            for cell in &frame.cells {
                self.push_glyph(out, cell, fg(cell), geometry);
                self.push_decorations(out, cell, fg(cell), geometry);
            }
            return;
        }
        let mut draws = std::mem::take(&mut self.draws);
        let cursor = frame
            .cursor_cell
            .or(frame.cursor.map(|cursor| (cursor.row, cursor.column)));
        ligatures::plan(&frame.cells, cursor, &mut self.rasterizer, &mut draws);
        for draw in &draws {
            match *draw {
                Draw::Cell(index) => {
                    let cell = &frame.cells[index];
                    self.push_glyph(out, cell, fg(cell), geometry);
                }
                Draw::Glyph { cell, key } => {
                    let cell = &frame.cells[cell];
                    if let Some(glyph) = self.shaped_glyph(key) {
                        out.push(self.glyph_instance(glyph, cell, fg(cell), geometry));
                    }
                }
            }
        }
        self.draws = draws;
        for cell in &frame.cells {
            self.push_decorations(out, cell, fg(cell), geometry);
        }
    }

    pub(super) fn clear_glyphs(&mut self) {
        self.atlas.clear();
        self.glyphs.clear();
        self.shaped.clear();
    }

    fn push_glyph(
        &mut self,
        out: &mut Vec<Instance>,
        cell: &FrameCell,
        fg: Srgb,
        geometry: &Geometry,
    ) {
        if cell.ch == ' ' && cell.combining.is_none() {
            return;
        }
        let Some(glyph) = self.glyph(cell) else {
            return;
        };
        out.push(self.glyph_instance(glyph, cell, fg, geometry));
    }

    /// The glyph placed from the cell's origin on the baseline.
    fn glyph_instance(
        &self,
        glyph: AtlasGlyph,
        cell: &FrameCell,
        fg: Srgb,
        geometry: &Geometry,
    ) -> Instance {
        let [x, y, _, _] = geometry.cell(cell.row, cell.column, 1.0);
        let rect = [
            x + glyph.left,
            y + geometry.metrics.baseline - glyph.top,
            glyph.size[0],
            glyph.size[1],
        ];
        let (kind, color) = if glyph.color {
            (KIND_COLOR, [1.0; 4])
        } else {
            (KIND_MASK, self.color(fg, 1.0))
        };
        Instance {
            rect,
            uv: glyph.uv,
            color,
            kind,
        }
    }

    fn glyph(&mut self, cell: &FrameCell) -> Option<AtlasGlyph> {
        // Built-in glyphs look the same in every style, so they share one entry.
        let styled = cell.combining.is_some() || !builtin::covers(cell.ch);
        let key = GlyphKey {
            scale: self.scale.to_bits(),
            ch: cell.ch,
            combining: cell.combining.clone(),
            bold: cell.style.bold && styled,
            italic: cell.style.italic && styled,
            wide: cell.style.wide,
        };
        if let Some(entry) = self.glyphs.get(&key) {
            return *entry;
        }
        if self.atlas_full {
            return None;
        }
        let mut text = String::from(cell.ch);
        text.push_str(cell.combining.as_deref().unwrap_or(""));
        let Some(image) = self
            .rasterizer
            .rasterize(&text, key.bold, key.italic, key.wide)
        else {
            self.glyphs.insert(key, None);
            return None;
        };
        let placed = self.place(image)?;
        self.glyphs.insert(key, Some(placed));
        Some(placed)
    }

    fn shaped_glyph(&mut self, key: ShapedKey) -> Option<AtlasGlyph> {
        if let Some(entry) = self.shaped.get(&key) {
            return *entry;
        }
        if self.atlas_full {
            return None;
        }
        let Some(image) = self.rasterizer.rasterize_shaped(key) else {
            self.shaped.insert(key, None);
            return None;
        };
        let placed = self.place(image)?;
        self.shaped.insert(key, Some(placed));
        Some(placed)
    }

    /// Puts a glyph image in the atlas; `None` once the atlas is full.
    fn place(&mut self, image: GlyphImage) -> Option<AtlasGlyph> {
        let (width, height) = (image.width, image.height);
        let Ok(origin) = self.atlas.insert(width, height, image.rgba) else {
            self.atlas_full = true;
            return None;
        };
        let texel = 1.0 / ATLAS_SIZE as f32;
        let (u, v) = (origin.0 as f32 * texel, origin.1 as f32 * texel);
        Some(AtlasGlyph {
            uv: [u, v, u + width as f32 * texel, v + height as f32 * texel],
            size: [width as f32, height as f32],
            left: image.left as f32,
            top: image.top as f32,
            color: image.color,
        })
    }
}
