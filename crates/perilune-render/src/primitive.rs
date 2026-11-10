use std::sync::Arc;

use iced::Rectangle;
use iced::wgpu;
use iced::widget::shader::{self, Viewport};

use crate::font::FontSpec;
use crate::frame::GridFrame;
use crate::pipeline::GridPipeline;

/// One pane's grid for one frame. `id` keeps each pane's GPU buffers apart.
#[derive(Debug)]
pub struct TerminalPrimitive {
    pub id: u64,
    pub frame: Arc<GridFrame>,
    pub font: FontSpec,
    /// How much smaller than `font` the grid is drawn, as when a pane fits a larger
    /// screen; 1 for its own size. Glyphs are rasterized at that size, so stay crisp.
    pub zoom: f32,
}

impl shader::Primitive for TerminalPrimitive {
    type Pipeline = GridPipeline;

    fn prepare(
        &self,
        pipeline: &mut GridPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        pipeline.prepare(self, device, queue, bounds, viewport);
    }

    fn draw(&self, pipeline: &GridPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        pipeline.draw(self.id, pass);
        true
    }
}
