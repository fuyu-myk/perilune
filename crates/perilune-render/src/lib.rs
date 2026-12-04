//! GPU renderer for terminal grids: a glyph atlas and one instanced draw per pane.

mod atlas;
mod builtin;
mod emoji_font;
mod font;
mod frame;
mod icon_font;
mod images;
mod ligatures;
mod pipeline;
mod primitive;

pub use font::{CellMetrics, FontSpec, cell_metrics, icon_widget_font, widget_font};
pub use frame::{
    CellStyle, CursorFrame, CursorShape, FrameCell, FrameImage, GridFrame, ImageSpan, Srgb,
    Underline,
};
pub use icon_font::private_use;
pub use pipeline::GridPipeline;
pub use primitive::TerminalPrimitive;
