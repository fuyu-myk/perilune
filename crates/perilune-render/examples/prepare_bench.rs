//! How long the renderer takes to prepare a pane's frame while output streams past.
//!
//! cargo run --release -p perilune-render --example prepare_bench -- [family]

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::widget::shader::{Pipeline, Primitive, Viewport};
use iced::{Point, Rectangle, Size, wgpu};
use perilune_render::{
    CellStyle, FontSpec, FrameCell, GridFrame, GridPipeline, TerminalPrimitive, Underline,
};

const SCALE: f32 = 2.0;
const COLUMNS: u16 = 200;
const ROWS: u16 = 60;
const FRAMES: usize = 600;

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

/// A line of code-like output; every line differs, as numbers and hashes do.
fn source_line(index: usize) -> Vec<(String, [u8; 3])> {
    let hash = index.wrapping_mul(2_654_435_761) & 0xffff_ffff;
    vec![
        (format!("{index:>6} "), [0x56, 0x5f, 0x89]),
        ("let ".into(), [0xbb, 0x9a, 0xf7]),
        (format!("value_{index} "), [0xc0, 0xca, 0xf5]),
        (
            format!("= items.iter().map(|x| x * {index}).filter(|y| y != 0 && y >= 2) "),
            [0xc0, 0xca, 0xf5],
        ),
        ("=> ".into(), [0x89, 0xdd, 0xff]),
        (
            format!("{{ a -> b }} // {hash:08x} <= ok"),
            [0x56, 0x5f, 0x89],
        ),
    ]
}

fn frame(first_line: usize) -> GridFrame {
    let mut cells = Vec::new();
    for row in 0..ROWS {
        let mut column = 0u16;
        for (text, fg) in source_line(first_line + usize::from(row)) {
            for ch in text.chars() {
                if column >= COLUMNS {
                    break;
                }
                if ch != ' ' {
                    cells.push(FrameCell {
                        row,
                        column,
                        ch,
                        combining: None,
                        style: style(fg),
                    });
                }
                column += 1;
            }
        }
    }
    GridFrame {
        columns: COLUMNS,
        rows: ROWS,
        background: [0x1a, 0x1b, 0x26],
        opacity: 1.0,
        padding: 8.0,
        cells,
        cursor: None,
        cursor_cell: None,
        images: Vec::new(),
    }
}

struct Bench {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: GridPipeline,
}

impl Bench {
    fn time(&mut self, font: &FontSpec, lines_per_frame: usize) -> Duration {
        let frames: Vec<_> = (0..FRAMES)
            .map(|index| Arc::new(frame(index * lines_per_frame)))
            .collect();
        let width = f32::from(COLUMNS) * 10.0;
        let height = f32::from(ROWS) * 20.0;
        let viewport = Viewport::with_physical_size(
            Size::new((width * SCALE) as u32, (height * SCALE) as u32),
            SCALE,
        );
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(width, height));
        let start = Instant::now();
        for frame in frames {
            let primitive = TerminalPrimitive {
                id: 1,
                frame,
                font: font.clone(),
                zoom: 1.0,
            };
            primitive.prepare(
                &mut self.pipeline,
                &self.device,
                &self.queue,
                &bounds,
                &viewport,
            );
            self.queue.submit([]);
        }
        start.elapsed() / FRAMES as u32
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let family = std::env::args().nth(1).unwrap_or_else(|| "Menlo".into());
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let pipeline = GridPipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut bench = Bench {
        device,
        queue,
        pipeline,
    };
    println!("{family}, {COLUMNS}x{ROWS} cells, mean per frame:");
    for ligatures in [false, true] {
        let font = FontSpec {
            family: family.clone(),
            size: 13.0,
            line_height: 1.2,
            ligatures,
        };
        // Warm the glyph atlas so the runs below measure steady state.
        bench.time(&font, 1);
        println!("  ligatures {}", if ligatures { "on" } else { "off" });
        for (label, lines) in [("still", 0), ("3 new lines", 3), ("all new", 60)] {
            println!("    {label:<12} {:>8.1?}", bench.time(&font, lines));
        }
    }
    Ok(())
}
