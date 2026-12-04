//! What one terminal pane looks like for a single frame, independent of the terminal core.

use std::fmt;
use std::sync::Arc;

pub type Srgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellStyle {
    pub fg: Srgb,
    pub bg: Option<Srgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub underline_color: Option<Srgb>,
    pub strikethrough: bool,
    pub overline: bool,
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameCell {
    pub row: u16,
    pub column: u16,
    pub ch: char,
    /// Combining characters drawn on top of `ch`.
    pub combining: Option<Box<str>>,
    pub style: CellStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    HollowBlock,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorFrame {
    pub row: u16,
    pub column: u16,
    pub shape: CursorShape,
    pub color: Srgb,
    pub text_color: Srgb,
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridFrame {
    pub columns: u16,
    pub rows: u16,
    pub background: Srgb,
    pub opacity: f32,
    /// Logical points between the pane edge and the grid.
    pub padding: f32,
    pub cells: Vec<FrameCell>,
    pub cursor: Option<CursorFrame>,
    /// The cursor's cell while the program shows it, even as a blink hides it. Ligatures
    /// split there, and where `cursor` is drawn.
    pub cursor_cell: Option<(u16, u16)>,
    pub images: Vec<FrameImage>,
}

/// An image and the parts of it this frame's placeholder cells show. The image fits
/// inside a box of `columns` by `rows` cells, centred, unless it stretches to fill it.
#[derive(Clone)]
pub struct FrameImage {
    /// Unique per image for the life of the process, for caching its texture.
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
    pub columns: u16,
    pub rows: u16,
    pub stretch: bool,
    pub spans: Vec<ImageSpan>,
}

/// A run of cells on one screen row showing consecutive columns of one image row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSpan {
    pub row: u16,
    pub column: u16,
    pub length: u16,
    pub image_row: u16,
    pub image_column: u16,
}

impl fmt::Debug for FrameImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameImage")
            .field("key", &self.key)
            .field("size", &(self.width, self.height))
            .field("cells", &(self.columns, self.rows))
            .field("spans", &self.spans)
            .finish()
    }
}

impl PartialEq for FrameImage {
    fn eq(&self, other: &Self) -> bool {
        (self.key, self.columns, self.rows, self.stretch, &self.spans)
            == (
                other.key,
                other.columns,
                other.rows,
                other.stretch,
                &other.spans,
            )
    }
}
