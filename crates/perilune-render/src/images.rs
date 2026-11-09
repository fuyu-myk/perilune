//! Textures for images shown in terminal cells, cached by image key, and the quads that
//! draw the parts of an image a frame's placeholder cells show.

use std::collections::HashMap;

use iced::wgpu;

use crate::frame::FrameImage;

/// Frames an image may go unseen before its texture is dropped.
const UNUSED_FRAMES_BEFORE_DROP: u64 = 120;
/// GPU memory image textures may hold; past it the least recently shown go first.
const TEXTURE_BUDGET: usize = 256 * 1024 * 1024;

struct Cached {
    view: wgpu::TextureView,
    bytes: usize,
    shown_in: u64,
}

pub(crate) struct ImageCache {
    textures: HashMap<u64, Cached>,
    bytes: usize,
    frame: u64,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
}

impl ImageCache {
    pub(crate) fn new(device: &wgpu::Device, srgb: bool) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perilune images"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            textures: HashMap::new(),
            bytes: 0,
            frame: 0,
            sampler,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
        }
    }

    pub(crate) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    pub(crate) fn view(&self, key: u64) -> Option<&wgpu::TextureView> {
        self.textures.get(&key).map(|cached| &cached.view)
    }

    /// Uploads the image the first time a frame shows it.
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &FrameImage,
    ) {
        if let Some(cached) = self.textures.get_mut(&image.key) {
            cached.shown_in = self.frame;
            return;
        }
        let largest = device.limits().max_texture_dimension_2d;
        if image.width > largest || image.height > largest {
            return;
        }
        let size = wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("perilune image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &premultiplied(&image.rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.textures.insert(
            image.key,
            Cached {
                view,
                bytes: image.rgba.len(),
                shown_in: self.frame,
            },
        );
        self.bytes += image.rgba.len();
    }

    /// Runs after each frame: drops textures no frame has shown for a while, then the
    /// least recently shown ones beyond the budget, and returns their keys.
    pub(crate) fn trim(&mut self) -> Vec<u64> {
        let frame = self.frame;
        let mut dropped: Vec<u64> = self
            .textures
            .iter()
            .filter(|(_, cached)| frame - cached.shown_in >= UNUSED_FRAMES_BEFORE_DROP)
            .map(|(key, _)| *key)
            .collect();
        let mut by_age: Vec<(u64, u64)> = self
            .textures
            .iter()
            .filter(|(key, cached)| cached.shown_in < frame && !dropped.contains(key))
            .map(|(key, cached)| (cached.shown_in, *key))
            .collect();
        by_age.sort_unstable();
        let mut held = self.bytes
            - dropped
                .iter()
                .filter_map(|key| self.textures.get(key))
                .map(|cached| cached.bytes)
                .sum::<usize>();
        for (_, key) in by_age {
            if held <= TEXTURE_BUDGET {
                break;
            }
            held -= self.textures.get(&key).map_or(0, |cached| cached.bytes);
            dropped.push(key);
        }
        for key in &dropped {
            if let Some(cached) = self.textures.remove(key) {
                self.bytes -= cached.bytes;
            }
        }
        self.frame += 1;
        dropped
    }
}

fn premultiplied(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let alpha = u16::from(a);
            let scale = |channel: u8| ((u16::from(channel) * alpha + 127) / 255) as u8;
            [scale(r), scale(g), scale(b), a]
        })
        .collect()
}

/// Screen rectangle and texture coordinates for each visible part of `image`, in the
/// pane's physical pixels.
pub(crate) fn quads(
    image: &FrameImage,
    cell: (f32, f32),
    pad: f32,
) -> impl Iterator<Item = ([f32; 4], [f32; 4])> + '_ {
    let (cell_width, cell_height) = cell;
    let box_width = f32::from(image.columns) * cell_width;
    let box_height = f32::from(image.rows) * cell_height;
    let (drawn_width, drawn_height) = if image.stretch {
        (box_width, box_height)
    } else {
        let scale = (box_width / image.width as f32).min(box_height / image.height as f32);
        (image.width as f32 * scale, image.height as f32 * scale)
    };
    let left = (box_width - drawn_width) / 2.0;
    let top = (box_height - drawn_height) / 2.0;
    image.spans.iter().filter_map(move |span| {
        let x0 = f32::from(span.image_column) * cell_width;
        let x1 = x0 + f32::from(span.length) * cell_width;
        let y0 = f32::from(span.image_row) * cell_height;
        let y1 = y0 + cell_height;
        let (from_x, to_x) = (x0.max(left), x1.min(left + drawn_width));
        let (from_y, to_y) = (y0.max(top), y1.min(top + drawn_height));
        if from_x >= to_x || from_y >= to_y {
            return None;
        }
        let screen_x = pad + f32::from(span.column) * cell_width + (from_x - x0);
        let screen_y = pad + f32::from(span.row) * cell_height + (from_y - y0);
        let rect = [screen_x, screen_y, to_x - from_x, to_y - from_y];
        let uv = [
            (from_x - left) / drawn_width,
            (from_y - top) / drawn_height,
            (to_x - left) / drawn_width,
            (to_y - top) / drawn_height,
        ];
        Some((rect, uv))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::ImageSpan;

    fn image(columns: u16, rows: u16, spans: Vec<ImageSpan>) -> FrameImage {
        FrameImage {
            key: 1,
            width: 20,
            height: 20,
            rgba: vec![0; 20 * 20 * 4].into(),
            columns,
            rows,
            stretch: false,
            spans,
        }
    }

    fn span(row: u16, column: u16, length: u16, image_row: u16, image_column: u16) -> ImageSpan {
        ImageSpan {
            row,
            column,
            length,
            image_row,
            image_column,
        }
    }

    #[test]
    fn rows_of_cells_show_matching_bands_of_the_image() {
        let image = image(2, 2, vec![span(3, 4, 2, 0, 0), span(4, 4, 2, 1, 0)]);
        let quads: Vec<_> = quads(&image, (10.0, 10.0), 5.0).collect();
        assert_eq!(quads[0], ([45.0, 35.0, 20.0, 10.0], [0.0, 0.0, 1.0, 0.5]));
        assert_eq!(quads[1].1, [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn a_wide_box_centres_the_image_and_skips_empty_cells() {
        let image = image(4, 2, vec![span(0, 0, 1, 0, 0), span(0, 1, 2, 0, 1)]);
        let quads: Vec<_> = quads(&image, (10.0, 10.0), 0.0).collect();
        assert_eq!(
            quads.len(),
            1,
            "the first cell is left of the centred image"
        );
        assert_eq!(quads[0].0, [10.0, 0.0, 20.0, 10.0]);
    }

    #[test]
    fn premultiplying_scales_colour_by_alpha() {
        assert_eq!(premultiplied(&[200, 100, 50, 128]), [100, 50, 25, 128]);
    }
}
