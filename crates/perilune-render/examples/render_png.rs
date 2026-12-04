//! Renders a sample grid offscreen and writes it to a PNG, for checking the renderer by eye.
//!
//! cargo run -p perilune-render --example render_png -- out.png [family]
//!
//! Without a family it uses the first installed font with ligatures, and Menlo otherwise.

use std::sync::Arc;

use iced::widget::shader::{Pipeline, Primitive, Viewport};
use iced::{Font, Point, Rectangle, Size, wgpu};
use perilune_render::{
    CellStyle, CursorFrame, CursorShape, FontSpec, FrameCell, FrameImage, GridFrame, GridPipeline,
    ImageSpan, TerminalPrimitive, Underline, widget_font,
};

const SCALE: f32 = 2.0;
const WIDTH: u32 = 1200;
const HEIGHT: u32 = 420;
const LIGATURE_FONTS: [&str; 5] = [
    "Fira Code",
    "JetBrains Mono",
    "JetBrainsMono Nerd Font",
    "Cascadia Code",
    "CaskaydiaCove Nerd Font Mono",
];

fn style(fg: [u8; 3]) -> CellStyle {
    CellStyle {
        fg,
        bg: None,
        bold: false,
        italic: false,
        underline: Underline::None,
        underline_color: None,
        strikethrough: false,
        overline: false,
        wide: false,
    }
}

fn line(row: u16, text: &str, base: CellStyle, cells: &mut Vec<FrameCell>) {
    line_from(row, 0, text, base, cells);
}

fn line_from(row: u16, start: u16, text: &str, base: CellStyle, cells: &mut Vec<FrameCell>) {
    let mut column = start;
    for ch in text.chars() {
        let wide = unicode_wide(ch);
        cells.push(FrameCell {
            row,
            column,
            ch,
            combining: None,
            style: CellStyle { wide, ..base },
        });
        column += if wide { 2 } else { 1 };
    }
}

fn unicode_wide(ch: char) -> bool {
    matches!(ch as u32, 0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xff60 | 0x1f300..=0x1faff)
}

fn sample() -> GridFrame {
    let mut cells = Vec::new();
    line(
        0,
        "~/Coding/perilune  main +2 !1",
        style([0x74, 0xc7, 0xd8]),
        &mut cells,
    );
    line(
        1,
        "❯ cargo build --release",
        style([0xa3, 0xd3, 0x8c]),
        &mut cells,
    );
    line(
        2,
        "   Compiling perilune v0.1.0",
        CellStyle {
            bold: true,
            ..style([0xa3, 0xd3, 0x8c])
        },
        &mut cells,
    );
    line(
        3,
        "warning: unused variable",
        CellStyle {
            underline: Underline::Single,
            ..style([0xe9, 0xc4, 0x6a])
        },
        &mut cells,
    );
    line(
        4,
        "italic text, 中文字符, emoji 🚀✨",
        CellStyle {
            italic: true,
            ..style([0xd6, 0xd9, 0xe8])
        },
        &mut cells,
    );
    line(
        7,
        "upright 中文字符 한국어 日本語",
        style([0xd6, 0xd9, 0xe8]),
        &mut cells,
    );
    line(
        5,
        " selected ",
        CellStyle {
            bg: Some([0x2e, 0x33, 0x50]),
            ..style([0xd6, 0xd9, 0xe8])
        },
        &mut cells,
    );
    cells.push(FrameCell {
        row: 6,
        column: 0,
        ch: 'e',
        combining: Some("\u{301}".into()),
        style: style([0xd6, 0xd9, 0xe8]),
    });
    let code = style([0xa9, 0xb1, 0xd6]);
    line(
        8,
        "x -> y => z != w <= v >= u == t === s |> r :: q",
        code,
        &mut cells,
    );
    // The cursor splits the arrow it sits in, and colours that differ do not join.
    line(9, "cursor -> split", code, &mut cells);
    line_from(9, 17, "!", style([0xf7, 0x76, 0x8e]), &mut cells);
    line_from(9, 18, "= mixed", code, &mut cells);
    GridFrame {
        columns: 60,
        rows: 10,
        background: [0x14, 0x15, 0x1f],
        opacity: 1.0,
        padding: 8.0,
        cells,
        cursor: Some(CursorFrame {
            row: 9,
            column: 8,
            shape: CursorShape::Block,
            color: [0xf2, 0xd4, 0x8f],
            text_color: [0x14, 0x15, 0x1f],
            wide: false,
        }),
        cursor_cell: None,
        images: vec![gradient_image()],
    }
}

/// A gradient in a box of cells, as an image placed by a program would appear.
fn gradient_image() -> FrameImage {
    let (width, height) = (160u32, 90u32);
    let rgba: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| [(x * 255 / width) as u8, (y * 255 / height) as u8, 200, 255])
        .collect();
    FrameImage {
        key: 1,
        width,
        height,
        rgba: rgba.into(),
        columns: 12,
        rows: 4,
        stretch: false,
        spans: (0..4)
            .map(|row| ImageSpan {
                row: 3 + row,
                column: 44,
                length: 12,
                image_row: row,
                image_column: 0,
            })
            .collect(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = std::env::args().nth(1).unwrap_or_else(|| "grid.png".into());
    let family = std::env::args()
        .nth(2)
        .or_else(|| {
            LIGATURE_FONTS
                .into_iter()
                .find(|family| widget_font(family) != Font::MONOSPACE)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Menlo".into());
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut pipeline = GridPipeline::new(&device, &queue, format);

    let font = FontSpec {
        family: family.clone(),
        size: 14.0,
        line_height: 1.25,
        ligatures: true,
    };
    let primitive = TerminalPrimitive {
        id: 1,
        frame: Arc::new(sample()),
        font,
        zoom: 1.0,
    };
    let viewport = Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), SCALE);
    let bounds = Rectangle::new(
        Point::ORIGIN,
        Size::new(WIDTH as f32 / SCALE, HEIGHT as f32 / SCALE),
    );
    primitive.prepare(&mut pipeline, &device, &queue, &bounds, &viewport);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let row_bytes = (WIDTH * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row_bytes * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
        primitive.draw(&pipeline, &mut pass);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: Some(HEIGHT),
            },
        },
        wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |result| {
        if let Err(err) = result {
            eprintln!("mapping failed: {err}");
        }
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let data = readback.slice(..).get_mapped_range();
    let pixels: Vec<u8> = data
        .chunks(row_bytes as usize)
        .flat_map(|row| row[..(WIDTH * 4) as usize].to_vec())
        .collect();
    let file = std::fs::File::create(&output)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    println!("wrote {output} in {family}");
    Ok(())
}
