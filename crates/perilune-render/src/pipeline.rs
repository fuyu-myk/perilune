use std::collections::HashMap;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use iced::Rectangle;
use iced::wgpu;
use iced::widget::shader::{self, Viewport};

use crate::atlas::{ATLAS_SIZE, Atlas};
use crate::builtin;
use crate::font::{CellMetrics, Rasterizer};
use crate::frame::{CursorShape, FrameCell, GridFrame, Srgb, Underline};
use crate::images::{ImageCache, quads};
use crate::primitive::TerminalPrimitive;

const KIND_RECT: u32 = 0;
const KIND_MASK: u32 = 1;
const KIND_COLOR: u32 = 2;
const UNUSED_TRIMS_BEFORE_DROP: u32 = 600;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct Instance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    kind: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Globals {
    target_size: [f32; 2],
    padding: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GlyphKey {
    scale: u32,
    ch: char,
    combining: Option<Box<str>>,
    bold: bool,
    italic: bool,
    /// Built-in glyphs span the cells, and fallback glyphs shrink to fit them.
    wide: bool,
}

#[derive(Debug, Clone, Copy)]
struct AtlasGlyph {
    uv: [f32; 4],
    size: [f32; 2],
    left: f32,
    top: f32,
    color: bool,
}

struct PaneGpu {
    instances: wgpu::Buffer,
    capacity: usize,
    count: u32,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    unused_trims: u32,
    /// Instances after the grid's, drawn with each image's own texture.
    image_draws: Vec<(u64, Range<u32>)>,
    image_groups: HashMap<u64, wgpu::BindGroup>,
}

pub struct GridPipeline {
    render_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas_texture: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    atlas: Atlas,
    glyphs: HashMap<GlyphKey, Option<AtlasGlyph>>,
    atlas_full: bool,
    scale: f32,
    rasterizer: Rasterizer,
    to_linear: Option<[f32; 256]>,
    panes: HashMap<u64, PaneGpu>,
    images: ImageCache,
    scratch: Vec<Instance>,
}

impl shader::Pipeline for GridPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perilune grid"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perilune grid"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perilune grid"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perilune grid"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Uint32],
                }],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        let srgb = format.is_srgb();
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("perilune glyph atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perilune glyph atlas"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            render_pipeline,
            bind_group_layout,
            sampler,
            atlas_texture,
            atlas_view,
            atlas: Atlas::default(),
            glyphs: HashMap::new(),
            atlas_full: false,
            scale: 1.0,
            rasterizer: Rasterizer::default(),
            to_linear: srgb.then(linear_table),
            panes: HashMap::new(),
            images: ImageCache::new(device, srgb),
            scratch: Vec::new(),
        }
    }

    /// A full atlas is emptied between frames, never while glyphs placed this frame are in use.
    fn trim(&mut self) {
        if std::mem::take(&mut self.atlas_full) {
            self.atlas.clear();
            self.glyphs.clear();
        }
        let dropped = self.images.trim();
        for pane in self.panes.values_mut() {
            pane.unused_trims += 1;
            pane.image_groups.retain(|key, _| !dropped.contains(key));
        }
        self.panes
            .retain(|_, pane| pane.unused_trims < UNUSED_TRIMS_BEFORE_DROP);
    }
}

impl GridPipeline {
    pub(crate) fn prepare(
        &mut self,
        primitive: &TerminalPrimitive,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor();
        self.scale = scale;
        if self.rasterizer.configure(&primitive.font, scale) {
            self.glyphs.clear();
            self.atlas.clear();
        }
        let Some(metrics) = self.rasterizer.metrics() else {
            return;
        };
        let target = [
            (bounds.width * scale).max(1.0),
            (bounds.height * scale).max(1.0),
        ];

        let mut instances = std::mem::take(&mut self.scratch);
        instances.clear();
        self.build(&mut instances, &primitive.frame, metrics, scale, target);
        let pad = (primitive.frame.padding * scale).round();
        let mut image_draws = Vec::new();
        for image in &primitive.frame.images {
            self.images.ensure(device, queue, image);
            let start = instances.len() as u32;
            instances.extend(quads(image, (metrics.width, metrics.height), pad).map(
                |(rect, uv)| Instance {
                    rect,
                    uv,
                    color: [1.0; 4],
                    kind: KIND_COLOR,
                },
            ));
            let end = instances.len() as u32;
            if end > start {
                image_draws.push((image.key, start..end));
            }
        }
        self.upload_atlas(queue);
        self.upload_pane(device, queue, primitive.id, &instances, target);
        self.bind_images(device, primitive.id, image_draws);
        self.scratch = instances;
    }

    fn bind_images(&mut self, device: &wgpu::Device, id: u64, draws: Vec<(u64, Range<u32>)>) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        for (key, _) in &draws {
            if pane.image_groups.contains_key(key) {
                continue;
            }
            let Some(view) = self.images.view(*key) else {
                continue;
            };
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("perilune image"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: pane.globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(self.images.sampler()),
                    },
                ],
            });
            pane.image_groups.insert(*key, group);
        }
        pane.image_draws = draws;
    }

    pub(crate) fn draw(&self, id: u64, pass: &mut wgpu::RenderPass<'_>) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.count == 0 {
            return;
        }
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &pane.bind_group, &[]);
        pass.set_vertex_buffer(0, pane.instances.slice(..));
        let grid_end = pane
            .image_draws
            .first()
            .map_or(pane.count, |(_, range)| range.start);
        pass.draw(0..4, 0..grid_end);
        for (key, range) in &pane.image_draws {
            if let Some(group) = pane.image_groups.get(key) {
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..4, range.clone());
            }
        }
    }

    fn color(&self, rgb: Srgb, alpha: f32) -> [f32; 4] {
        match &self.to_linear {
            Some(table) => [
                table[usize::from(rgb[0])],
                table[usize::from(rgb[1])],
                table[usize::from(rgb[2])],
                alpha,
            ],
            None => [
                f32::from(rgb[0]) / 255.0,
                f32::from(rgb[1]) / 255.0,
                f32::from(rgb[2]) / 255.0,
                alpha,
            ],
        }
    }

    fn rect(&self, rect: [f32; 4], rgb: Srgb, alpha: f32) -> Instance {
        Instance {
            rect,
            uv: [0.0; 4],
            color: self.color(rgb, alpha),
            kind: KIND_RECT,
        }
    }

    fn build(
        &mut self,
        out: &mut Vec<Instance>,
        frame: &GridFrame,
        metrics: CellMetrics,
        scale: f32,
        target: [f32; 2],
    ) {
        let pad = (frame.padding * scale).round();
        let geometry = Geometry { pad, metrics };
        out.push(self.rect(
            [0.0, 0.0, target[0], target[1]],
            frame.background,
            frame.opacity,
        ));
        self.push_backgrounds(out, frame, &geometry);

        let block_cursor = frame
            .cursor
            .filter(|cursor| cursor.shape == CursorShape::Block);
        if let Some(cursor) = block_cursor {
            let width = if cursor.wide { 2.0 } else { 1.0 };
            out.push(self.rect(
                geometry.cell(cursor.row, cursor.column, width),
                cursor.color,
                1.0,
            ));
        }
        for cell in &frame.cells {
            let under_cursor =
                block_cursor.is_some_and(|c| c.row == cell.row && c.column == cell.column);
            let fg = match block_cursor {
                Some(cursor) if under_cursor => cursor.text_color,
                _ => cell.style.fg,
            };
            self.push_glyph(out, cell, fg, &geometry);
            self.push_decorations(out, cell, fg, &geometry);
        }
        if let Some(cursor) = frame
            .cursor
            .filter(|cursor| cursor.shape != CursorShape::Block)
        {
            self.push_cursor(
                out,
                cursor.row,
                cursor.column,
                cursor.shape,
                cursor.color,
                cursor.wide,
                &geometry,
            );
        }
    }

    fn push_backgrounds(&self, out: &mut Vec<Instance>, frame: &GridFrame, geometry: &Geometry) {
        let mut run: Option<(u16, u16, u16, Srgb)> = None;
        let flush = |run: Option<(u16, u16, u16, Srgb)>, out: &mut Vec<Instance>| {
            if let Some((row, start, end, rgb)) = run {
                out.push(self.rect(geometry.cell(row, start, f32::from(end - start)), rgb, 1.0));
            }
        };
        for cell in &frame.cells {
            let Some(bg) = cell.style.bg else { continue };
            let span = if cell.style.wide { 2 } else { 1 };
            run = match run {
                Some((row, start, end, rgb))
                    if row == cell.row && end == cell.column && rgb == bg =>
                {
                    Some((row, start, end + span, rgb))
                }
                previous => {
                    flush(previous, out);
                    Some((cell.row, cell.column, cell.column + span, bg))
                }
            };
        }
        flush(run, out);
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
        out.push(Instance {
            rect,
            uv: glyph.uv,
            color,
            kind,
        });
    }

    fn push_decorations(
        &self,
        out: &mut Vec<Instance>,
        cell: &FrameCell,
        fg: Srgb,
        geometry: &Geometry,
    ) {
        let width = if cell.style.wide { 2.0 } else { 1.0 };
        let [x, y, w, _] = geometry.cell(cell.row, cell.column, width);
        let metrics = geometry.metrics;
        let stroke = metrics.stroke;
        let line_color = cell.style.underline_color.unwrap_or(fg);
        let underline_y = (y + metrics.baseline + stroke).min(y + metrics.height - stroke);
        match cell.style.underline {
            Underline::None => {}
            Underline::Double => {
                out.push(self.rect([x, underline_y - stroke, w, stroke], line_color, 1.0));
                out.push(self.rect([x, underline_y + stroke, w, stroke], line_color, 1.0));
            }
            Underline::Dotted | Underline::Dashed => {
                let dash = if cell.style.underline == Underline::Dotted {
                    stroke * 2.0
                } else {
                    stroke * 4.0
                };
                let mut offset = 0.0;
                while offset < w {
                    out.push(self.rect(
                        [x + offset, underline_y, dash.min(w - offset), stroke],
                        line_color,
                        1.0,
                    ));
                    offset += dash * 2.0;
                }
            }
            Underline::Single | Underline::Curly => {
                out.push(self.rect([x, underline_y, w, stroke], line_color, 1.0));
            }
        }
        if cell.style.strikethrough {
            let strike_y = (y + metrics.baseline * 0.62).round();
            out.push(self.rect([x, strike_y, w, stroke], fg, 1.0));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_cursor(
        &self,
        out: &mut Vec<Instance>,
        row: u16,
        column: u16,
        shape: CursorShape,
        rgb: Srgb,
        wide: bool,
        geometry: &Geometry,
    ) {
        let [x, y, w, h] = geometry.cell(row, column, if wide { 2.0 } else { 1.0 });
        let stroke = (geometry.metrics.stroke * 2.0).max(2.0);
        let rects: Vec<[f32; 4]> = match shape {
            CursorShape::Beam => vec![[x, y, stroke, h]],
            CursorShape::Underline => vec![[x, y + h - stroke, w, stroke]],
            CursorShape::HollowBlock => {
                let thin = geometry.metrics.stroke;
                vec![
                    [x, y, w, thin],
                    [x, y + h - thin, w, thin],
                    [x, y, thin, h],
                    [x + w - thin, y, thin, h],
                ]
            }
            CursorShape::Block => Vec::new(),
        };
        out.extend(rects.into_iter().map(|rect| self.rect(rect, rgb, 1.0)));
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
        let (width, height) = (image.width, image.height);
        let Ok(origin) = self.atlas.insert(width, height, image.rgba) else {
            self.atlas_full = true;
            return None;
        };
        let texel = 1.0 / ATLAS_SIZE as f32;
        let (u, v) = (origin.0 as f32 * texel, origin.1 as f32 * texel);
        let placed = Some(AtlasGlyph {
            uv: [u, v, u + width as f32 * texel, v + height as f32 * texel],
            size: [width as f32, height as f32],
            left: image.left as f32,
            top: image.top as f32,
            color: image.color,
        });
        self.glyphs.insert(key, placed);
        placed
    }

    fn upload_atlas(&mut self, queue: &wgpu::Queue) {
        for upload in self.atlas.take_uploads() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.x,
                        y: upload.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.width * 4),
                    rows_per_image: Some(upload.height),
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn upload_pane(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        instances: &[Instance],
        target: [f32; 2],
    ) {
        let needed = instances.len().max(1);
        let reusable = self
            .panes
            .get(&id)
            .is_some_and(|pane| pane.capacity >= needed);
        if !reusable {
            let capacity = needed.next_power_of_two().max(1024);
            let pane = self.create_pane(device, capacity);
            self.panes.insert(id, pane);
        }
        let pane = self
            .panes
            .get_mut(&id)
            .expect("pane buffers were just ensured");
        queue.write_buffer(&pane.instances, 0, bytemuck::cast_slice(instances));
        queue.write_buffer(
            &pane.globals,
            0,
            bytemuck::bytes_of(&Globals {
                target_size: target,
                padding: [0.0; 2],
            }),
        );
        pane.count = instances.len() as u32;
        pane.unused_trims = 0;
    }

    fn create_pane(&self, device: &wgpu::Device, capacity: usize) -> PaneGpu {
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perilune grid instances"),
            size: (capacity * std::mem::size_of::<Instance>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perilune grid globals"),
            size: std::mem::size_of::<Globals>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perilune grid"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        PaneGpu {
            instances,
            capacity,
            count: 0,
            globals,
            bind_group,
            unused_trims: 0,
            image_draws: Vec::new(),
            image_groups: HashMap::new(),
        }
    }
}

struct Geometry {
    pad: f32,
    metrics: CellMetrics,
}

impl Geometry {
    fn cell(&self, row: u16, column: u16, columns: f32) -> [f32; 4] {
        [
            self.pad + f32::from(column) * self.metrics.width,
            self.pad + f32::from(row) * self.metrics.height,
            columns * self.metrics.width,
            self.metrics.height,
        ]
    }
}

fn linear_table() -> [f32; 256] {
    std::array::from_fn(|value| {
        let c = value as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}
