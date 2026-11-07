//! GPU renderer for terminal grids: a glyph atlas and one instanced draw per pane.

mod atlas;
mod builtin;
mod font;
mod frame;
mod images;
mod pipeline;
mod primitive;

pub use font::{CellMetrics, FontSpec, cell_metrics, widget_font};
pub use frame::{
    CellStyle, CursorFrame, CursorShape, FrameCell, FrameImage, GridFrame, ImageSpan, Srgb,
    Underline,
};
pub use pipeline::GridPipeline;
pub use primitive::TerminalPrimitive;
