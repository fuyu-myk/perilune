//! Turns transmitted image data into RGBA pixels, within fixed size limits.

use std::io::Cursor;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Wider or taller images exceed what a GPU texture holds.
pub const MAX_SIDE: u32 = 8192;
/// Pixel memory one image may take.
pub const MAX_PIXEL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn base64(text: &[u8]) -> Result<Vec<u8>, String> {
    let trimmed: Vec<u8> = text
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    STANDARD
        .decode(trimmed)
        .map_err(|err| format!("the image data is not base64: {err}"))
}

fn check_size(width: u32, height: u32) -> Result<usize, String> {
    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    match bytes {
        _ if width == 0 || height == 0 => Err("the image has no pixels".into()),
        Some(bytes) if width <= MAX_SIDE && height <= MAX_SIDE && bytes <= MAX_PIXEL_BYTES => {
            Ok(bytes)
        }
        _ => Err(format!("a {width}x{height} image is too large")),
    }
}

/// Raw 8-bit RGB or RGBA rows, as Kitty's formats 24 and 32 send them.
pub fn raw(data: &[u8], channels: usize, width: u32, height: u32) -> Result<Pixels, String> {
    let bytes = check_size(width, height)?;
    if data.len() != bytes / 4 * channels {
        return Err(format!(
            "expected {} bytes for a {width}x{height} image, got {}",
            bytes / 4 * channels,
            data.len()
        ));
    }
    let rgba = match channels {
        4 => data.to_vec(),
        _ => data
            .chunks_exact(3)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
    };
    Ok(Pixels {
        width,
        height,
        rgba,
    })
}

pub fn png(data: &[u8]) -> Result<Pixels, String> {
    let limits = png::Limits {
        bytes: MAX_PIXEL_BYTES,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("the PNG could not be read: {err}"))?;
    let (width, height) = reader.info().size();
    check_size(width, height)?;
    let size = reader
        .output_buffer_size()
        .ok_or("the PNG is too large to decode")?;
    let mut buffer = vec![0; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|err| format!("the PNG could not be decoded: {err}"))?;
    buffer.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::Rgb => buffer
            .chunks_exact(3)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buffer
            .chunks_exact(2)
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect(),
        png::ColorType::Grayscale => buffer
            .iter()
            .flat_map(|gray| [*gray, *gray, *gray, 255])
            .collect(),
        png::ColorType::Indexed => return Err("the PNG palette could not be expanded".into()),
    };
    Ok(Pixels {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
    writer.finish().unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_round_trips_to_rgba() {
        let pixels = [255, 0, 0, 255, 0, 255, 0, 128];
        let decoded = png(&encode_png(2, 1, &pixels)).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.rgba, pixels);
    }

    #[test]
    fn raw_rgb_gains_an_opaque_alpha() {
        let decoded = raw(&[1, 2, 3, 4, 5, 6], 3, 2, 1).unwrap();
        assert_eq!(decoded.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(raw(&[1, 2, 3], 3, 2, 1).is_err());
    }

    #[test]
    fn oversized_and_empty_images_are_refused() {
        assert!(raw(&[], 4, 0, 0).is_err());
        assert!(check_size(MAX_SIDE + 1, 1).is_err());
        assert!(check_size(8192, 8192).is_err());
    }
}
