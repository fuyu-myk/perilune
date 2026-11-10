//! Image data as programs send it. Receiving an image only checks its size; unpacking
//! the pixels is a separate, slower step for whoever draws it.

use std::io::Cursor;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Wider or taller images exceed what a GPU texture holds.
pub const MAX_SIDE: u32 = 8192;
/// Pixel memory one image may take.
pub const MAX_PIXEL_BYTES: usize = 64 * 1024 * 1024;

/// The bytes of an image in the form they were sent.
#[derive(Clone)]
pub enum Encoded {
    Png(Arc<[u8]>),
    Rgb(Arc<[u8]>),
    Rgba(Arc<[u8]>),
    /// Everything after `ESC P`.
    Sixel(Arc<[u8]>),
}

impl Encoded {
    /// The sent bytes kept beside the pixels; raw RGBA is the pixels themselves.
    pub fn kept_bytes(&self) -> usize {
        match self {
            Encoded::Rgba(_) => 0,
            Encoded::Png(bytes) | Encoded::Rgb(bytes) | Encoded::Sixel(bytes) => bytes.len(),
        }
    }
}

/// An image whose size is known and whose bytes are kept as sent.
#[derive(Clone)]
pub struct Received {
    pub width: u32,
    pub height: u32,
    pub encoded: Encoded,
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

pub fn pixel_bytes(width: u32, height: u32) -> Result<usize, String> {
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
pub fn raw(data: Vec<u8>, channels: usize, width: u32, height: u32) -> Result<Received, String> {
    let expected = pixel_bytes(width, height)? / 4 * channels;
    if data.len() != expected {
        return Err(format!(
            "expected {expected} bytes for a {width}x{height} image, got {}",
            data.len()
        ));
    }
    let encoded = match channels {
        4 => Encoded::Rgba(data.into()),
        _ => Encoded::Rgb(data.into()),
    };
    Ok(Received {
        width,
        height,
        encoded,
    })
}

/// Reads only the PNG header, which is enough to place the image.
pub fn png(data: Vec<u8>) -> Result<Received, String> {
    let decoder = png::Decoder::new(Cursor::new(&data[..]));
    let reader = decoder
        .read_info()
        .map_err(|err| format!("the PNG could not be read: {err}"))?;
    let (width, height) = reader.info().size();
    pixel_bytes(width, height)?;
    Ok(Received {
        width,
        height,
        encoded: Encoded::Png(data.into()),
    })
}

/// Unpacks RGBA pixels. Raw RGBA needs no work; a large PNG or Sixel image can take a
/// while.
pub fn pixels(received: &Received) -> Result<Arc<[u8]>, String> {
    match &received.encoded {
        Encoded::Rgba(data) => Ok(Arc::clone(data)),
        Encoded::Rgb(data) => Ok(expand_rgb(data).into()),
        Encoded::Sixel(data) => match super::sixel::decode(data) {
            Some(image) if (image.width, image.height) == (received.width, received.height) => {
                Ok(image.rgba)
            }
            Some(_) => Err("the Sixel image does not match its size".into()),
            None => Err("the Sixel image has no pixels".into()),
        },
        Encoded::Png(data) => {
            let rgba = unpack_png(data)?;
            let expected = pixel_bytes(received.width, received.height)?;
            if rgba.len() == expected {
                Ok(rgba.into())
            } else {
                Err("the PNG frame does not match its header".into())
            }
        }
    }
}

fn expand_rgb(data: &[u8]) -> Vec<u8> {
    data.as_chunks::<3>()
        .0
        .iter()
        .flat_map(|&[r, g, b]| [r, g, b, 255])
        .collect()
}

fn unpack_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let limits = png::Limits {
        bytes: MAX_PIXEL_BYTES,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("the PNG could not be read: {err}"))?;
    let size = reader
        .output_buffer_size()
        .ok_or("the PNG is too large to decode")?;
    let mut buffer = vec![0; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|err| format!("the PNG could not be decoded: {err}"))?;
    buffer.truncate(info.buffer_size());
    Ok(match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::Rgb => expand_rgb(&buffer),
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
            .collect(),
        png::ColorType::Grayscale => buffer
            .iter()
            .flat_map(|gray| [*gray, *gray, *gray, 255])
            .collect(),
        png::ColorType::Indexed => return Err("the PNG palette could not be expanded".into()),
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
    fn png_headers_give_the_size_and_unpacking_gives_rgba() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 128];
        let received = png(encode_png(2, 1, &rgba)).unwrap();
        assert_eq!((received.width, received.height), (2, 1));
        assert_eq!(&pixels(&received).unwrap()[..], rgba);
    }

    #[test]
    fn raw_rgb_gains_an_opaque_alpha_and_rgba_is_shared() {
        let rgb = raw(vec![1, 2, 3, 4, 5, 6], 3, 2, 1).unwrap();
        assert_eq!(&pixels(&rgb).unwrap()[..], [1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(raw(vec![1, 2, 3], 3, 2, 1).is_err());
        let rgba = raw(vec![9; 4], 4, 1, 1).unwrap();
        let Encoded::Rgba(sent) = &rgba.encoded else {
            panic!("raw RGBA stays RGBA");
        };
        assert!(Arc::ptr_eq(sent, &pixels(&rgba).unwrap()));
    }

    #[test]
    fn oversized_and_empty_images_are_refused() {
        assert!(raw(Vec::new(), 4, 0, 0).is_err());
        assert!(pixel_bytes(MAX_SIDE + 1, 1).is_err());
        assert!(pixel_bytes(8192, 8192).is_err());
    }

    #[test]
    fn a_corrupt_png_body_fails_when_unpacked_not_when_received() {
        let mut data = encode_png(4, 4, &[7; 64]);
        let body = data.len() - 20;
        data[body] ^= 0xff;
        let received = png(data).unwrap();
        assert!(pixels(&received).is_err());
    }
}
