//! GPU renderer for terminal grids: a glyph atlas and one instanced draw per pane.

mod atlas;
mod font;
mod frame;
mod pipeline;
mod primitive;

pub use font::{CellMetrics, FontSpec, cell_metrics};
pub use frame::{CellStyle, CursorFrame, CursorShape, FrameCell, GridFrame, Srgb, Underline};
pub use pipeline::GridPipeline;
pub use primitive::TerminalPrimitive;
