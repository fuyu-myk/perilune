//! Images from the Kitty graphics protocol and iTerm2's inline images. Every placed
//! image becomes placeholder cells in the grid; the pixels live here.

mod decode;
mod diacritics;
mod extract;
mod iterm;
mod kitty;
pub mod placeholder;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};

pub use extract::{Extractor, Piece};

/// Pixel memory a screen keeps for images before dropping the oldest.
const MAX_STORED_BYTES: usize = 192 * 1024 * 1024;
/// Placeholder rows and columns are numbered with this many combining marks.
const MAX_CELLS: u32 = 297;
/// Ids Perilune hands out itself, clear of the small ids programs pick.
const FIRST_OWN_ID: u32 = 0x00f0_0000;
const LAST_OWN_ID: u32 = 0x00ff_ffff;
const FALLBACK_CELL: (u32, u32) = (10, 20);

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// Decoded pixels. `key` is unique for the life of the process, so renderers can cache
/// textures by it.
#[derive(Debug)]
pub struct ImageData {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

/// An image and the box of cells its placeholders cover.
#[derive(Debug, Clone)]
pub struct StoredImage {
    pub data: Arc<ImageData>,
    pub columns: u16,
    pub rows: u16,
    /// Fill the box instead of fitting inside it with the image's own proportions.
    pub stretch: bool,
}

#[derive(Debug, Default)]
pub struct ImageStore {
    images: HashMap<u32, StoredImage>,
    order: VecDeque<u32>,
    bytes: usize,
}

impl ImageStore {
    pub fn get(&self, id: u32) -> Option<&StoredImage> {
        self.images.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &StoredImage)> {
        self.order
            .iter()
            .filter_map(|id| self.images.get(id).map(|image| (*id, image)))
    }

    fn insert(&mut self, id: u32, image: StoredImage) {
        self.remove(id);
        self.bytes += image.data.rgba.len();
        self.images.insert(id, image);
        self.order.push_back(id);
        while self.bytes > MAX_STORED_BYTES && self.order.len() > 1 {
            let Some(oldest) = self.order.front().copied() else {
                break;
            };
            self.remove(oldest);
        }
    }

    fn remove(&mut self, id: u32) {
        if let Some(image) = self.images.remove(&id) {
            self.bytes -= image.data.rgba.len();
            self.order.retain(|stored| *stored != id);
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Where an image may go: the cursor's column and the width of the screen.
#[derive(Debug, Clone, Copy)]
pub struct Room {
    pub column: usize,
    pub columns: usize,
    pub lines: usize,
}

/// What the screen should do after an image command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub reply: Option<String>,
    pub place: Option<Placement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub image: u32,
    pub columns: u16,
    pub rows: u16,
    pub keep_cursor: bool,
}

/// Requested box size, in cells or pixels, before it is fitted to the screen.
#[derive(Debug, Clone, Copy, Default)]
struct Size {
    columns: Option<u32>,
    rows: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Graphics {
    pub store: ImageStore,
    transfer: Option<kitty::Transfer>,
    numbers: HashMap<u32, u32>,
    next_id: u32,
    cell: (u32, u32),
}

impl Graphics {
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.cell = (width, height);
    }

    /// The cell size the app reported, if it has.
    pub fn known_cell_size(&self) -> Option<(u32, u32)> {
        (self.cell.0 > 0 && self.cell.1 > 0).then_some(self.cell)
    }

    fn cell(&self) -> (u32, u32) {
        match self.cell {
            (0, _) | (_, 0) => FALLBACK_CELL,
            cell => cell,
        }
    }

    fn own_id(&mut self) -> u32 {
        if !(FIRST_OWN_ID..=LAST_OWN_ID).contains(&self.next_id) {
            self.next_id = FIRST_OWN_ID;
        }
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn store(&mut self, id: u32, pixels: decode::Pixels, columns: u16, rows: u16, stretch: bool) {
        let data = ImageData {
            key: NEXT_KEY.fetch_add(1, Ordering::Relaxed),
            width: pixels.width,
            height: pixels.height,
            rgba: pixels.rgba.into(),
        };
        self.store.insert(
            id,
            StoredImage {
                data: Arc::new(data),
                columns,
                rows,
                stretch,
            },
        );
    }

    /// The box an image covers: the requested size where given, the rest from its
    /// pixels, kept within the screen width and the placeholder numbering.
    fn fit(&self, width: u32, height: u32, size: Size, room: Option<Room>) -> (u16, u16) {
        let (cell_width, cell_height) = self.cell();
        let (width, height) = (f64::from(width), f64::from(height));
        let (cw, ch) = (f64::from(cell_width), f64::from(cell_height));
        let (mut columns, mut rows) = match (size.columns, size.rows) {
            (Some(columns), Some(rows)) => (f64::from(columns), f64::from(rows)),
            (Some(columns), None) => {
                let columns = f64::from(columns);
                (columns, height * (columns * cw / width) / ch)
            }
            (None, Some(rows)) => {
                let rows = f64::from(rows);
                (width * (rows * ch / height) / cw, rows)
            }
            (None, None) => (width / cw, height / ch),
        };
        let widest = room
            .map(|room| room.columns.saturating_sub(room.column).max(1) as f64)
            .unwrap_or(f64::from(MAX_CELLS))
            .min(f64::from(MAX_CELLS));
        if columns > widest {
            rows *= widest / columns;
            columns = widest;
        }
        if rows > f64::from(MAX_CELLS) {
            columns *= f64::from(MAX_CELLS) / rows;
            rows = f64::from(MAX_CELLS);
        }
        let cells = |value: f64| value.ceil().clamp(1.0, f64::from(MAX_CELLS)) as u16;
        (cells(columns), cells(rows))
    }
}

#[cfg(test)]
pub(crate) fn encode_test_png(width: u32, height: u32) -> Vec<u8> {
    decode::encode_png(width, height, &vec![128; (width * height * 4) as usize])
}

/// Kitty escapes that recreate the images the placeholders on `term` show, for a
/// client attaching to a screen it has not seen.
pub fn transmissions<L: EventListener>(store: &ImageStore, term: &Term<L>) -> Vec<u8> {
    use base64::Engine as _;
    let shown = shown_images(term);
    let mut out = Vec::new();
    for (id, image) in store.iter().filter(|(id, _)| shown.contains(id)) {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&image.data.rgba[..]);
        let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = u8::from(index + 1 < chunks.len());
            let keys = if index == 0 {
                format!(
                    "a=t,q=2,f=32,i={id},s={},v={},m={more}",
                    image.data.width, image.data.height
                )
            } else {
                format!("q=2,m={more}")
            };
            out.extend_from_slice(format!("\x1b_G{keys};").as_bytes());
            out.extend_from_slice(chunk);
            out.extend_from_slice(b"\x1b\\");
        }
        let place = format!(
            "\x1b_Ga=p,U=1,q=2,i={id},c={},r={}\x1b\\",
            image.columns, image.rows
        );
        out.extend_from_slice(place.as_bytes());
    }
    out
}

fn shown_images<L: EventListener>(term: &Term<L>) -> HashSet<u32> {
    let grid = term.grid();
    let mut shown = HashSet::new();
    for line in grid.topmost_line().0..=grid.bottommost_line().0 {
        let row = &grid[Line(line)];
        let mut previous = None;
        for column in 0..grid.columns() {
            previous = placeholder::read(&row[Column(column)], previous);
            if let Some(slot) = previous {
                shown.insert(slot.image);
            }
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_follow_the_image_and_stay_on_screen() {
        let mut graphics = Graphics::default();
        graphics.set_cell_size(10, 20);
        let room = Room {
            column: 0,
            columns: 80,
            lines: 24,
        };
        assert_eq!(graphics.fit(100, 40, Size::default(), Some(room)), (10, 2));
        let wide = graphics.fit(2000, 200, Size::default(), Some(room));
        assert_eq!(wide, (80, 4));
        let given = Size {
            columns: Some(20),
            rows: None,
        };
        assert_eq!(graphics.fit(100, 40, given, Some(room)), (20, 4));
    }

    #[test]
    fn the_store_drops_the_oldest_images_when_full() {
        let mut store = ImageStore::default();
        let big = MAX_STORED_BYTES / 2 + 1;
        for id in [1, 2] {
            store.insert(
                id,
                StoredImage {
                    data: Arc::new(ImageData {
                        key: u64::from(id),
                        width: 1,
                        height: 1,
                        rgba: vec![0; big].into(),
                    }),
                    columns: 1,
                    rows: 1,
                    stretch: false,
                },
            );
        }
        assert!(store.get(1).is_none());
        assert!(store.get(2).is_some());
    }
}
