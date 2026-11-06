//! What one terminal pane looks like for a single frame, independent of the terminal core.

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
}
