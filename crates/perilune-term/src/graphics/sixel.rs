//! Sixel images: bands six pixels high, painted from colour registers. Measuring takes
//! time linear in the data; painting adds work in proportion to the image, into one
//! buffer of its final size. The image never grows past the limits in `decode.rs`
//! whatever the data declares.
//!
//! As in xterm, pixels are square whatever the aspect ratio in the parameters or the
//! raster attributes. As in foot and WezTerm, a register redefined partway through an
//! image paints only what follows.

use std::sync::Arc;

use super::extract::MAX_SEQUENCE;
use super::{After, Graphics, Outcome, Placement, Room, Size, decode};

/// The reply to primary device attributes: a VT220-class terminal with Sixel (4), ANSI
/// colour (22) and the clipboard by OSC 52 (52), which Neovim looks for over ssh.
pub const DEVICE_ATTRIBUTES: &str = "\x1b[?62;4;22;52c";

/// Colour registers an image has, as many as xterm's maximum.
const REGISTERS: usize = 1024;
const MAX_SIDE: usize = decode::MAX_SIDE as usize;
const MAX_PIXELS: usize = decode::MAX_PIXEL_BYTES / 4;
/// Pixels painted, counting each time one is painted over, may reach this many times the
/// area painted so far, or the floor below, before painting stops. An image paints each
/// pixel about once, so this only cuts short data that keeps going back over the same
/// pixels, and keeps the work in proportion to the image.
const OVERPAINT: usize = 4;
const BUDGET_FLOOR: usize = 256 * 256;
/// xterm draws in register 3 until the data picks one.
const FIRST_REGISTER: usize = 3;

type Rgba = [u8; 4];

/// Painted pixels are always opaque, so a clear one has not been painted.
const UNSET: Rgba = [0; 4];

/// The VT340's registers at power-up, in percent, as xterm sets them.
const VT340: [[usize; 3]; 16] = [
    [0, 0, 0],
    [20, 20, 80],
    [80, 13, 13],
    [20, 80, 20],
    [80, 20, 80],
    [20, 80, 80],
    [80, 80, 20],
    [53, 53, 53],
    [26, 26, 26],
    [33, 33, 60],
    [60, 26, 26],
    [33, 60, 33],
    [60, 33, 60],
    [33, 60, 60],
    [60, 60, 33],
    [80, 80, 80],
];

/// Checks Sixel data, everything after `ESC P`, as it arrives: no longer than the
/// extractor lets a sequence be, and with pixels. Only its size is worked out here.
pub(super) fn received(body: &[u8]) -> Result<decode::Received, String> {
    if body.len() > MAX_SEQUENCE {
        return Err("the Sixel data is too long".into());
    }
    let (width, height) = measure(body).ok_or("the Sixel image has no pixels")?;
    Ok(decode::Received {
        width,
        height,
        encoded: decode::Encoded::Sixel(body.into()),
    })
}

/// The size an image will decode to, from everything after `ESC P`: the parameters,
/// `q`, then the data. This paints nothing, so it costs little whatever the size; `None`
/// when there are no pixels.
fn measure(body: &[u8]) -> Option<(u32, u32)> {
    let (_, data) = split(body)?;
    let (width, height) = measure_data(data, BUDGET_FLOOR)?;
    Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
}

fn measure_data(data: &[u8], floor: usize) -> Option<(usize, usize)> {
    let mut canvas = Canvas::new(floor, None);
    canvas.draw(data);
    canvas.size()
}

/// Paints the RGBA rows of an image `received` took, at the size it measured.
pub(super) fn decode(body: &[u8], width: u32, height: u32) -> Option<Arc<[u8]>> {
    let size = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    paint(body, size, BUDGET_FLOOR)
}

/// Paints into one buffer of the measured size, running the same steps as measuring so
/// both keep and drop the same pixels; `None` when the data makes some other size.
fn paint(body: &[u8], (width, height): (usize, usize), floor: usize) -> Option<Arc<[u8]>> {
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return None;
    }
    let (transparent, data) = split(body)?;
    let mut rgba: Arc<[u8]> = std::iter::repeat_n(0, width * height * 4).collect();
    let pixels = Arc::get_mut(&mut rgba)?;
    let mut canvas = Canvas::new(floor, Some(Paint::new(pixels, width)));
    canvas.draw(data);
    if canvas.size() != Some((width, height)) {
        return None;
    }
    if let Some(paint) = canvas.paint.filter(|_| !transparent) {
        paint.fill_background();
    }
    Some(rgba)
}

/// Whether unset pixels are transparent, and the data after `q`.
fn split(body: &[u8]) -> Option<(bool, &[u8])> {
    let start = body.iter().position(|byte| *byte == b'q')?;
    let (parameters, _) = read_numbers::<3>(body, 0);
    let transparent = parameters.count > 1 && parameters.values[1] == 1;
    Some((transparent, &body[start + 1..]))
}

/// Up to `N` numbers separated by `;`, with how many were given.
#[derive(Debug, Clone, Copy)]
struct Numbers<const N: usize> {
    values: [usize; N],
    count: usize,
}

/// Reads numbers from `at` up to the first byte that is neither a digit nor `;`, and
/// returns where that byte is. Numbers past the `N`th are read but dropped.
fn read_numbers<const N: usize>(data: &[u8], mut at: usize) -> (Numbers<N>, usize) {
    let mut numbers = Numbers {
        values: [0; N],
        count: 0,
    };
    let mut value = 0usize;
    let mut started = false;
    while let Some(&byte) = data.get(at) {
        match byte {
            b'0'..=b'9' => {
                value = value
                    .saturating_mul(10)
                    .saturating_add(usize::from(byte - b'0'));
            }
            b';' => {
                numbers.push(value);
                value = 0;
            }
            _ => break,
        }
        started = true;
        at += 1;
    }
    if started {
        numbers.push(value);
    }
    (numbers, at)
}

impl<const N: usize> Numbers<N> {
    fn push(&mut self, value: usize) {
        if let Some(slot) = self.values.get_mut(self.count) {
            *slot = value;
        }
        self.count = self.count.saturating_add(1);
    }
}

/// The image as it is painted, or only its size as it would be.
struct Canvas<'a> {
    paint: Option<Paint<'a>>,
    band: usize,
    column: usize,
    width: usize,
    height: usize,
    declared: Option<(usize, usize)>,
    painted: usize,
    floor: usize,
    /// Whether any sixel came, painted or not; raster attributes alone draw nothing.
    drawn: bool,
}

/// The colours, and the pixels of the image at the size `measure` found.
struct Paint<'a> {
    palette: Vec<Rgba>,
    register: usize,
    pixels: &'a mut [u8],
    width: usize,
}

impl<'a> Paint<'a> {
    fn new(pixels: &'a mut [u8], width: usize) -> Self {
        let mut palette = vec![[0, 0, 0, 255]; REGISTERS];
        for (register, [r, g, b]) in palette.iter_mut().zip(VT340) {
            *register = [percent(r), percent(g), percent(b), 255];
        }
        Self {
            palette,
            register: FIRST_REGISTER,
            pixels,
            width,
        }
    }

    /// Paints the rows `bits` sets, from `top`, across columns `start..end`.
    fn fill(&mut self, top: usize, bits: u8, start: usize, end: usize) {
        let colour = self.palette[self.register];
        for row in (0..6).filter(|row| bits & (1 << row) != 0) {
            let at = ((top + row) * self.width + start) * 4;
            // A size that matches the data has room for every pixel it paints; one that does
            // not is caught once painting ends.
            if let Some(run) = self.pixels.get_mut(at..at + (end - start) * 4) {
                run.as_chunks_mut::<4>().0.fill(colour);
            }
        }
    }

    /// As in xterm and foot, the background is register 0.
    fn fill_background(self) {
        let background = self.palette[0];
        for pixel in self.pixels.as_chunks_mut::<4>().0 {
            if *pixel == UNSET {
                *pixel = background;
            }
        }
    }
}

impl<'a> Canvas<'a> {
    fn new(floor: usize, paint: Option<Paint<'a>>) -> Self {
        Self {
            paint,
            band: 0,
            column: 0,
            width: 0,
            height: 0,
            declared: None,
            painted: 0,
            floor,
            drawn: false,
        }
    }

    fn draw(&mut self, data: &[u8]) {
        let mut at = 0;
        while let Some(&byte) = data.get(at) {
            at += 1;
            match byte {
                b'?'..=b'~' => self.sixel(byte - b'?', 1),
                b'!' => {
                    let (count, next) = read_numbers::<1>(data, at);
                    at = next;
                    if let Some(&byte @ b'?'..=b'~') = data.get(at) {
                        at += 1;
                        // A run wider than the widest image paints no more of it.
                        self.sixel(byte - b'?', count.values[0].clamp(1, MAX_SIDE));
                    }
                }
                b'#' => {
                    let (numbers, next) = read_numbers::<5>(data, at);
                    at = next;
                    self.colour(numbers);
                }
                b'"' => {
                    let (numbers, next) = read_numbers::<4>(data, at);
                    at = next;
                    self.raster(numbers);
                }
                b'$' => self.column = 0,
                b'-' => {
                    self.column = 0;
                    self.band = self.band.saturating_add(1);
                }
                _ => {}
            }
        }
    }

    /// `#Pc` picks a register; `#Pc;Pu;Px;Py;Pz` also sets it, in HLS (1) or RGB (2).
    fn colour(&mut self, numbers: Numbers<5>) {
        let Some(paint) = self.paint.as_mut().filter(|_| numbers.count > 0) else {
            return;
        };
        let [register, space, x, y, z] = numbers.values;
        // DEC's terminals wrap register numbers.
        paint.register = register % REGISTERS;
        if numbers.count < 5 {
            return;
        }
        let [r, g, b] = match space {
            1 => hls(x, y, z),
            2 => [percent(x), percent(y), percent(z)],
            _ => return,
        };
        paint.palette[paint.register] = [r, g, b, 255];
    }

    /// `"Pan;Pad;Ph;Pv` gives the width and height; the aspect ratio is ignored.
    fn raster(&mut self, numbers: Numbers<4>) {
        let [_, _, width, height] = numbers.values;
        if numbers.count >= 4 && width > 0 && height > 0 {
            self.declared = Some((width, height));
        }
    }

    /// Paints `bits`, a column of six pixels, `count` times from the current column.
    /// Pixels past the limits are dropped.
    fn sixel(&mut self, bits: u8, count: usize) {
        self.drawn = true;
        let start = self.column;
        self.column = start.saturating_add(count);
        let top = self.band.saturating_mul(6);
        let rows = MAX_SIDE.saturating_sub(top).min(6);
        let bits = bits & ((1u8 << rows) - 1);
        if bits == 0 {
            return;
        }
        let height = self.height.max(top + 8 - bits.leading_zeros() as usize);
        let widest = (MAX_PIXELS / height).min(MAX_SIDE);
        let end = self.column.min(widest);
        if self.width > widest || end <= start {
            return;
        }
        let width = self.width.max(end);
        // Painting costs one pixel per set bit per column, which is the work it does.
        let cost = (end - start) * bits.count_ones() as usize;
        let budget = OVERPAINT * (width * height).max(self.floor);
        if cost > budget.saturating_sub(self.painted) {
            return;
        }
        self.painted += cost;
        self.width = width;
        self.height = height;
        if let Some(paint) = self.paint.as_mut() {
            paint.fill(top, bits, start, end);
        }
    }

    /// The declared size where it holds what was painted and fits the limits, otherwise
    /// what was painted; `None` when nothing was drawn.
    fn size(&self) -> Option<(usize, usize)> {
        let painted = (self.width, self.height);
        let size = match self.declared {
            Some((width, height)) => {
                let (width, height) = (width.max(self.width), height.max(self.height));
                if width <= MAX_SIDE && height <= MAX_SIDE && width * height <= MAX_PIXELS {
                    (width, height)
                } else {
                    painted
                }
            }
            None => painted,
        };
        (self.drawn && size.0 > 0 && size.1 > 0).then_some(size)
    }
}

/// A percentage of full intensity, rounded.
fn percent(value: usize) -> u8 {
    // At most 255, so it fits.
    ((value.min(100) * 255 + 50) / 100) as u8
}

/// HLS as DEC terminals read it, where blue is at 0 degrees, red at 120 and green at 240.
fn hls(hue: usize, lightness: usize, saturation: usize) -> [u8; 3] {
    let hue = (hue.min(360) + 240) % 360;
    let lightness = lightness.min(100) as f32 / 100.0;
    let saturation = saturation.min(100) as f32 / 100.0;
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue as f32 / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match hue / 60 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let base = lightness - chroma / 2.0;
    let channel = |value: f32| ((value + base) * 255.0).round().clamp(0.0, 255.0) as u8;
    [channel(r), channel(g), channel(b)]
}

impl Graphics {
    /// Places a Sixel image at the cursor, at its size in pixels. An image with no
    /// pixels places nothing.
    /// Only the size is worked out here; the pixels are unpacked later, like a PNG's.
    pub fn sixel(&mut self, body: &[u8], room: Room) -> Outcome {
        let Ok(received) = received(body) else {
            return Outcome::default();
        };
        let (columns, rows) =
            self.fit(received.width, received.height, Size::default(), Some(room));
        let id = self.own_id();
        self.store(id, received, columns, rows, false);
        Outcome {
            reply: None,
            place: Some(Placement {
                image: id,
                columns,
                rows,
                cursor: After::LastRow,
            }),
        }
    }

    /// The reply to XTSMGRAPHICS (`CSI ? item ; action ; value S`), as xterm gives it:
    /// the number of colour registers, or the largest image in pixels. Neither can be
    /// changed.
    pub fn graphics_attributes(&self, item: u16, action: u16, room: Room) -> String {
        let side = decode::MAX_SIDE;
        let screen = self.known_cell_size().map(|(width, height)| {
            let pixels = |cells: usize, cell: u32| {
                u32::try_from(cells).map_or(side, |cells| cells.saturating_mul(cell).min(side))
            };
            (pixels(room.columns, width), pixels(room.lines, height))
        });
        let result = match (item, action) {
            (1, 1 | 2 | 4) => Ok(format!("{REGISTERS}")),
            (1, 3) => Err(3),
            (1, _) => Err(2),
            (2, 1) => screen
                .map(|(width, height)| format!("{width};{height}"))
                .ok_or(3),
            (2, 4) => Ok(format!("{side};{side}")),
            (2, 2 | 3) => Err(3),
            (2, _) => Err(2),
            _ => Err(1),
        };
        match result {
            Ok(value) => format!("\x1b[?{item};0;{value}S"),
            Err(status) => format!("\x1b[?{item};{status}S"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::decode::{MAX_PIXEL_BYTES, MAX_SIDE};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0; 4];

    #[derive(Debug)]
    struct Image {
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
    }

    /// Measures, then paints, as receiving and unpacking do.
    fn decode_within(body: &[u8], floor: usize) -> Option<Image> {
        let (_, data) = split(body)?;
        let (width, height) = measure_data(data, floor)?;
        Some(Image {
            width: u32::try_from(width).ok()?,
            height: u32::try_from(height).ok()?,
            rgba: paint(body, (width, height), floor)?,
        })
    }

    fn decode(body: &[u8]) -> Option<Image> {
        decode_within(body, BUDGET_FLOOR)
    }

    fn image(body: &str) -> Image {
        decode(body.as_bytes()).expect("an image")
    }

    fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.rgba[at..at + 4].try_into().unwrap()
    }

    fn column(image: &Image, x: u32) -> Vec<[u8; 4]> {
        (0..image.height).map(|y| pixel(image, x, y)).collect()
    }

    #[test]
    fn rgb_colours_are_given_in_percent() {
        let image = image("q#1;2;100;0;0#2;2;0;50;100#1~#2~");
        assert_eq!((image.width, image.height), (2, 6));
        assert_eq!(column(&image, 0), [RED; 6]);
        assert_eq!(pixel(&image, 1, 0), [0, 128, 255, 255]);
    }

    #[test]
    fn hls_hues_start_from_blue_as_on_dec_terminals() {
        let image = image("q#1;1;0;50;100#2;1;120;50;100#3;1;240;50;100#4;1;0;50;0#1~#2~#3~#4~");
        let tops: Vec<_> = (0..4).map(|x| pixel(&image, x, 0)).collect();
        assert_eq!(tops, [BLUE, RED, GREEN, [128, 128, 128, 255]]);
    }

    #[test]
    fn out_of_range_colours_are_clamped() {
        let image = image("q#1;2;900;0;0#2;1;9999;100;100#1~#2~");
        assert_eq!(pixel(&image, 0, 0), RED);
        assert_eq!(pixel(&image, 1, 0), [255, 255, 255, 255]);
    }

    #[test]
    fn registers_start_from_the_vt340_palette() {
        let image = image("q#1~#2~#15~");
        let tops: Vec<_> = (0..3).map(|x| pixel(&image, x, 0)).collect();
        assert_eq!(
            tops,
            [[51, 51, 204, 255], [204, 33, 33, 255], [204, 204, 204, 255]]
        );
    }

    #[test]
    fn register_numbers_wrap_and_a_definition_selects_its_register() {
        let image = image("q#1025;2;100;0;0~#1~");
        assert_eq!(pixel(&image, 0, 0), RED);
        assert_eq!(pixel(&image, 1, 0), RED, "register 1025 is register 1");
    }

    #[test]
    fn a_register_redefined_later_paints_only_what_follows() {
        let image = image("q#1;2;100;0;0~#1;2;0;0;100~");
        assert_eq!(pixel(&image, 0, 0), RED);
        assert_eq!(pixel(&image, 1, 0), BLUE);
    }

    #[test]
    fn repeats_paint_a_run_and_a_zero_count_paints_one() {
        let image = image("q#1;2;100;0;0!5~!0~");
        assert_eq!((image.width, image.height), (6, 6));
        assert!((0..6).all(|x| pixel(&image, x, 5) == RED));
    }

    #[test]
    fn each_band_is_six_rows_below_the_last() {
        let image = image("0;1q#1;2;100;0;0@-#2;2;0;0;100_");
        assert_eq!((image.width, image.height), (1, 12));
        assert_eq!(pixel(&image, 0, 0), RED);
        assert_eq!(pixel(&image, 0, 11), BLUE);
        assert_eq!(pixel(&image, 0, 6), CLEAR);
    }

    #[test]
    fn a_carriage_return_paints_over_the_same_band() {
        let image = image("0;1q#1;2;100;0;0~~$#2;2;0;0;100?A");
        assert_eq!(column(&image, 0), [RED; 6]);
        let second = column(&image, 1);
        assert_eq!(second[1], BLUE);
        assert_eq!(second[0], RED);
    }

    #[test]
    fn unset_pixels_are_transparent_only_when_asked() {
        let clear = image("0;1;0q#1;2;100;0;0A");
        assert_eq!(column(&clear, 0), [CLEAR, RED]);
        let filled = image("0;0;0q#0;2;0;100;0#1;2;100;0;0A");
        assert_eq!(column(&filled, 0), [GREEN, RED]);
        let default = image("q#1;2;100;0;0A");
        assert_eq!(pixel(&default, 0, 0), [0, 0, 0, 255], "register 0 is black");
    }

    #[test]
    fn raster_attributes_give_the_size_and_ignore_the_aspect_ratio() {
        let image = image("0;1q\"2;1;4;3#1;2;100;0;0@");
        assert_eq!((image.width, image.height), (4, 3));
        assert_eq!(pixel(&image, 0, 0), RED);
        assert_eq!(pixel(&image, 3, 2), CLEAR);
        let painted_past = decode(b"q\"1;1;1;1~~").unwrap();
        assert_eq!((painted_past.width, painted_past.height), (2, 6));
    }

    #[test]
    fn declared_sizes_past_the_limits_are_ignored() {
        let huge = image("q\"1;1;99999999999999999999;99999999999999999999#1@");
        assert_eq!((huge.width, huge.height), (1, 1));
        let side = MAX_SIDE as usize;
        let too_many = format!("q\"1;1;{side};{side}#1@");
        assert_eq!(image(&too_many).height, 1);
    }

    #[test]
    fn images_stop_growing_at_the_limits() {
        let wide = image("q#1!99999999999999999999~~");
        assert_eq!(wide.width, MAX_SIDE);
        let pixels = MAX_PIXEL_BYTES / 4;
        let tallest = pixels / MAX_SIDE as usize;
        let bands = "-".repeat(tallest / 6 + 1);
        let tall = image(&format!("q#1!{MAX_SIDE}~{bands}~"));
        assert_eq!((tall.width, tall.height), (MAX_SIDE, 6));
        let deep = image(&format!("q#1@{}~", "-".repeat(4000)));
        assert_eq!(deep.height, 1);
    }

    #[test]
    fn painting_over_and_over_stops_once_the_budget_is_spent() {
        let red = "q#1;2;100;0;0!10~$!10~$!10~$!10~$#2;2;0;0;100~";
        assert_eq!(pixel(&decode_within(red.as_bytes(), 0).unwrap(), 0, 0), RED);
        let fewer = red.replacen("!10~$", "", 1);
        assert_eq!(
            pixel(&decode_within(fewer.as_bytes(), 0).unwrap(), 0, 0),
            BLUE
        );
    }

    #[test]
    fn painting_over_is_held_to_a_few_times_the_image_area() {
        let data = format!("#1{}", format!("!{MAX_SIDE}@$").repeat(1000));
        let mut canvas = Canvas::new(BUDGET_FLOOR, None);
        canvas.draw(data.as_bytes());
        assert_eq!((canvas.width, canvas.height), (MAX_SIDE as usize, 1));
        let area = (MAX_SIDE as usize).max(BUDGET_FLOOR);
        assert!(canvas.painted <= OVERPAINT * area, "{}", canvas.painted);
    }

    #[test]
    fn sixel_data_past_the_longest_sequence_is_refused() {
        assert!(received(&vec![b'q'; MAX_SEQUENCE + 1]).is_err());
        assert!(received(b"q#1~").is_ok());
    }

    #[test]
    fn nothing_drawn_is_no_image() {
        for body in [
            "",
            "0;1;0",
            "q",
            "q\"1;1;10;10",
            "q#1;2;100;0;0-$-",
            "q!",
            "q#",
        ] {
            assert!(decode(body.as_bytes()).is_none(), "{body:?}");
        }
    }

    const ROOM: Room = Room {
        column: 0,
        columns: 80,
        lines: 24,
    };

    #[test]
    fn images_are_placed_at_their_pixel_size_leaving_the_cursor_on_the_last_row() {
        let mut graphics = Graphics::default();
        graphics.set_cell_size(10, 20);
        let place = graphics.sixel(b"0;1;0q\"1;1;30;40#1~", ROOM).place.unwrap();
        assert_eq!((place.columns, place.rows), (3, 2));
        assert_eq!(place.cursor, After::LastRow);
        let stored = graphics.store.get(place.image).unwrap();
        assert_eq!((stored.data.width, stored.data.height), (30, 40));
        assert!(!stored.data.is_unpacked(), "reading output only measures");
        let queued = graphics.take_unpack_queue();
        assert_eq!(queued.len(), 1);
        queued[0].unpack();
        assert_eq!(
            queued[0].pixels().map(|pixels| pixels.len()),
            Some(30 * 40 * 4)
        );
    }

    #[test]
    fn a_large_declared_size_is_measured_without_painting_it() {
        let mut graphics = Graphics::default();
        let side = MAX_SIDE;
        let tallest = MAX_PIXEL_BYTES / 4 / side as usize;
        let body = format!("q\"1;1;{side};{tallest}?");
        let place = graphics.sixel(body.as_bytes(), ROOM).place.unwrap();
        let stored = graphics.store.get(place.image).unwrap();
        assert_eq!(
            (stored.data.width, stored.data.height),
            (side, tallest as u32)
        );
        assert!(!stored.data.is_unpacked());
    }

    #[test]
    fn painting_needs_the_size_measuring_gives() {
        let side = MAX_SIDE;
        let bodies = [
            "q#1;2;100;0;0!5~-@".to_owned(),
            "0;1q\"2;1;4;3#1@".to_owned(),
            "q\"1;1;1;1~~".to_owned(),
            format!("q#1!{side}~{}~", "-".repeat(400)),
            format!("q#1@{}~", "-".repeat(4000)),
            "q#;;;~\x00 \r\n#1;2;100\"x!x~#9;7;1;2;3~".to_owned(),
        ];
        for body in bodies {
            let (width, height) = measure(body.as_bytes()).unwrap();
            let rgba = super::decode(body.as_bytes(), width, height).expect(&body);
            assert_eq!(rgba.len(), (width * height * 4) as usize);
            for (wrong_width, wrong_height) in [(width + 1, height), (width, height + 1)] {
                let wrong = super::decode(body.as_bytes(), wrong_width, wrong_height);
                assert!(wrong.is_none(), "{body:?}");
            }
        }
        assert_eq!(measure(b"q\"1;1;10;10"), None);
        assert!(
            super::decode(b"q#1~", MAX_SIDE, MAX_SIDE).is_none(),
            "past the limits"
        );
    }

    #[test]
    fn an_image_with_no_pixels_places_nothing() {
        let mut graphics = Graphics::default();
        assert_eq!(graphics.sixel(b"q\"1;1;30;40", ROOM), Outcome::default());
        assert!(graphics.store.is_empty());
    }

    #[test]
    fn graphics_attributes_are_reported_as_xterm_does() {
        let mut graphics = Graphics::default();
        let reply =
            |graphics: &Graphics, item, action| graphics.graphics_attributes(item, action, ROOM);
        assert_eq!(reply(&graphics, 1, 1), "\x1b[?1;0;1024S");
        assert_eq!(reply(&graphics, 1, 4), "\x1b[?1;0;1024S");
        assert_eq!(reply(&graphics, 1, 3), "\x1b[?1;3S");
        assert_eq!(
            reply(&graphics, 2, 1),
            "\x1b[?2;3S",
            "the cell size is not known yet"
        );
        graphics.set_cell_size(10, 20);
        assert_eq!(reply(&graphics, 2, 1), "\x1b[?2;0;800;480S");
        assert_eq!(reply(&graphics, 2, 4), "\x1b[?2;0;8192;8192S");
        assert_eq!(reply(&graphics, 2, 3), "\x1b[?2;3S");
        assert_eq!(reply(&graphics, 2, 9), "\x1b[?2;2S");
        assert_eq!(reply(&graphics, 3, 1), "\x1b[?3;1S");
    }

    #[test]
    fn malformed_data_is_skipped() {
        let image = image("q#;;;~\x00 \r\n#1;2;100\"x!x~#9;7;1;2;3~");
        assert_eq!((image.width, image.height), (5, 6));
    }
}
