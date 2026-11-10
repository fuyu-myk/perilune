//! Images from the Kitty graphics protocol, iTerm2's inline images and Sixel. Every
//! placed image becomes placeholder cells in the grid; the pixels live here.

mod decode;
mod diacritics;
mod extract;
mod iterm;
mod kitty;
pub mod placeholder;
mod sixel;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Cell;

pub use extract::{Extractor, Piece};
pub use sixel::DEVICE_ATTRIBUTES;

/// Pixel memory a screen keeps for images before dropping the oldest.
const MAX_STORED_BYTES: usize = 192 * 1024 * 1024;
const MAX_IMAGES: usize = 4096;
/// What even a one-pixel image counts against the memory limit.
const MIN_CHARGE: usize = 4096;
/// Recent images are kept even when no cell shows them yet, since a program may send
/// an image before the placeholders that show it.
const KEEP_RECENT: usize = 32;
/// Images waiting to be unpacked are tracked weakly, and only the latest this many, so
/// a screen nobody draws holds on to nothing.
const MAX_UNPACK_QUEUE: usize = 256;
/// Placeholder rows and columns are numbered with this many combining marks.
const MAX_CELLS: u32 = 297;
/// Ids Perilune hands out itself, clear of the small ids programs pick.
const FIRST_OWN_ID: u32 = 0x00f0_0000;
const LAST_OWN_ID: u32 = 0x00ff_ffff;
const FALLBACK_CELL: (u32, u32) = (10, 20);

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// An image as it was sent, and its RGBA pixels once something has unpacked them.
/// `key` is unique for the life of the process, so renderers can cache textures by it.
pub struct ImageData {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    received: decode::Received,
    pixels: OnceLock<Option<Arc<[u8]>>>,
}

impl ImageData {
    fn new(received: decode::Received) -> Self {
        let pixels = match &received.encoded {
            decode::Encoded::Rgba(sent) => OnceLock::from(Some(Arc::clone(sent))),
            _ => OnceLock::new(),
        };
        Self {
            key: NEXT_KEY.fetch_add(1, Ordering::Relaxed),
            width: received.width,
            height: received.height,
            received,
            pixels,
        }
    }

    /// The pixels, once unpacked; `None` before then or when the data is corrupt.
    pub fn pixels(&self) -> Option<&Arc<[u8]>> {
        self.pixels.get().and_then(Option::as_ref)
    }

    pub fn is_unpacked(&self) -> bool {
        self.pixels.get().is_some()
    }

    /// Unpacks the pixels. A large PNG takes a while, so this belongs off any path that
    /// draws or reads program output.
    pub fn unpack(&self) {
        self.pixels
            .get_or_init(|| decode::pixels(&self.received).ok());
    }

    fn pixel_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// The memory the image may hold: its pixels, and the bytes as sent beside them.
    fn stored_bytes(&self) -> usize {
        self.pixel_bytes() + self.received.encoded.kept_bytes()
    }
}

impl fmt::Debug for ImageData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("key", &self.key)
            .field("size", &(self.width, self.height))
            .field("unpacked", &self.is_unpacked())
            .finish()
    }
}

/// An image and the box of cells its placeholders cover.
#[derive(Debug, Clone)]
pub struct StoredImage {
    pub data: Arc<ImageData>,
    pub columns: u16,
    pub rows: u16,
    /// Fill the box instead of fitting inside it with the image's own proportions.
    pub stretch: bool,
    /// The id the program knows the image by; placements get ids of their own.
    pub source: u32,
}

impl StoredImage {
    fn charge(&self) -> usize {
        self.data.stored_bytes().max(MIN_CHARGE)
    }
}

#[derive(Debug)]
struct Entry {
    image: StoredImage,
    age: u64,
}

/// Images by id, dropping the least recently stored when over the memory or count limit.
#[derive(Debug, Default)]
pub struct ImageStore {
    images: HashMap<u32, Entry>,
    by_age: BTreeMap<u64, u32>,
    next_age: u64,
    bytes: usize,
}

impl ImageStore {
    pub fn get(&self, id: u32) -> Option<&StoredImage> {
        self.images.get(&id).map(|entry| &entry.image)
    }

    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Oldest first.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &StoredImage)> {
        self.by_age
            .values()
            .filter_map(|id| self.images.get(id).map(|entry| (*id, &entry.image)))
    }

    fn contains(&self, id: u32) -> bool {
        self.images.contains_key(&id)
    }

    fn insert(&mut self, id: u32, image: StoredImage) {
        self.remove(id);
        self.bytes += image.charge();
        let age = self.next_age;
        self.next_age += 1;
        self.images.insert(id, Entry { image, age });
        self.by_age.insert(age, id);
        while (self.bytes > MAX_STORED_BYTES || self.images.len() > MAX_IMAGES)
            && self.images.len() > 1
        {
            let Some((_, oldest)) = self.by_age.pop_first() else {
                break;
            };
            self.remove(oldest);
        }
    }

    fn remove(&mut self, id: u32) {
        if let Some(entry) = self.images.remove(&id) {
            self.bytes -= entry.image.charge();
            self.by_age.remove(&entry.age);
        }
    }

    /// Removes an image the program named, with every placement made from it.
    fn remove_source(&mut self, source: u32) {
        let made_from: Vec<u32> = self
            .images
            .iter()
            .filter(|(_, entry)| entry.image.source == source)
            .map(|(id, _)| *id)
            .collect();
        for id in made_from {
            self.remove(id);
        }
    }

    /// Keeps what the screen shows and the most recent images, dropping the rest.
    fn retain_shown(&mut self, shown: &HashSet<u32>) {
        let unshown: Vec<u32> = self
            .by_age
            .values()
            .rev()
            .skip(KEEP_RECENT)
            .filter(|id| !shown.contains(id))
            .copied()
            .collect();
        for id in unshown {
            self.remove(id);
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
    pub cursor: After,
}

/// Where the cursor goes once an image is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Just past the image's last cell, as text would leave it.
    Image,
    /// On the image's last row, in the column it starts in, as Sixel leaves it.
    LastRow,
    /// Where it was before.
    Stay,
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
    collect_at: usize,
    unpack_queue: Vec<Weak<ImageData>>,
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

    /// An unused id from Perilune's own range. The store never holds more images than
    /// the range has ids, so a free one is always found.
    fn own_id(&mut self) -> u32 {
        loop {
            if !(FIRST_OWN_ID..=LAST_OWN_ID).contains(&self.next_id) {
                self.next_id = FIRST_OWN_ID;
            }
            let id = self.next_id;
            self.next_id += 1;
            if !self.store.contains(id) {
                return id;
            }
        }
    }

    fn store(
        &mut self,
        id: u32,
        received: decode::Received,
        columns: u16,
        rows: u16,
        stretch: bool,
    ) {
        let data = Arc::new(ImageData::new(received));
        if !data.is_unpacked() {
            if self.unpack_queue.len() >= MAX_UNPACK_QUEUE {
                self.unpack_queue.remove(0);
            }
            self.unpack_queue.push(Arc::downgrade(&data));
        }
        let image = StoredImage {
            data,
            columns,
            rows,
            stretch,
            source: id,
        };
        self.keep(id, image);
    }

    /// Stores an image under `id`. An id from Perilune's own range, as a reattached
    /// snapshot carries, moves the allocator past it so new images never reuse it.
    fn keep(&mut self, id: u32, image: StoredImage) {
        if (FIRST_OWN_ID..LAST_OWN_ID).contains(&id) && id >= self.next_id {
            self.next_id = id + 1;
        }
        self.store.insert(id, image);
        if self.numbers.len() > self.store.len() {
            let store = &self.store;
            self.numbers.retain(|_, id| store.contains(*id));
        }
    }

    /// Images stored since the last call whose pixels still need unpacking.
    pub fn take_unpack_queue(&mut self) -> Vec<Arc<ImageData>> {
        self.unpack_queue
            .drain(..)
            .filter_map(|image| image.upgrade())
            .collect()
    }

    pub fn forget_transfer(&mut self) {
        self.transfer = None;
    }

    /// Whether enough images have accumulated to look for ones no cell shows.
    pub fn wants_collection(&self) -> bool {
        self.store.len() > self.collect_at.max(KEEP_RECENT * 4)
    }

    pub fn collect(&mut self, shown: &HashSet<u32>) {
        self.store.retain_shown(shown);
        self.collect_at = self.store.len() * 2;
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
pub fn transmissions<L: EventListener>(store: &ImageStore, term: &mut Term<L>) -> Vec<u8> {
    use base64::Engine as _;
    let shown = shown_images(term);
    let mut out = Vec::new();
    for (id, image) in store.iter().filter(|(id, _)| shown.contains(id)) {
        let unpacked;
        let (format, bytes): (u32, &[u8]) = match &image.data.received.encoded {
            decode::Encoded::Png(bytes) => (100, bytes),
            decode::Encoded::Rgb(bytes) => (24, bytes),
            decode::Encoded::Rgba(bytes) => (32, bytes),
            // Kitty has no Sixel, so its pixels go as RGBA, unpacked now if nothing has yet
            // and not kept. One that cannot be unpacked would show nothing, so it is left out.
            decode::Encoded::Sixel(_) => {
                let pixels = match image.data.pixels() {
                    Some(pixels) => Some(Arc::clone(pixels)),
                    None => decode::pixels(&image.data.received).ok(),
                };
                let Some(pixels) = pixels else {
                    continue;
                };
                unpacked = pixels;
                (32, &unpacked)
            }
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = u8::from(index + 1 < chunks.len());
            let keys = if index == 0 {
                format!(
                    "a=t,q=2,f={format},i={id},s={},v={},m={more}",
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

/// Images placeholders show on either screen. The primary screen is read by briefly
/// swapping, and the alternate grid is then put back exactly as it was.
pub fn shown_images<L: EventListener>(term: &mut Term<L>) -> HashSet<u32> {
    let mut shown = shown_in(term.grid());
    if term.mode().contains(TermMode::ALT_SCREEN) {
        let alt_grid = term.grid().clone();
        term.swap_alt();
        shown.extend(shown_in(term.grid()));
        term.swap_alt();
        *term.grid_mut() = alt_grid;
    }
    shown
}

fn shown_in(grid: &Grid<Cell>) -> HashSet<u32> {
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
        let half_the_limit = decode::Received {
            width: 8192,
            height: (MAX_STORED_BYTES / 2 / 4 / 8192 + 1) as u32,
            encoded: decode::Encoded::Png(Vec::new().into()),
        };
        for id in [1, 2] {
            store.insert(
                id,
                StoredImage {
                    data: Arc::new(ImageData::new(half_the_limit.clone())),
                    columns: 1,
                    rows: 1,
                    stretch: false,
                    source: id,
                },
            );
        }
        assert!(store.get(1).is_none());
        assert!(store.get(2).is_some());
    }

    #[test]
    fn images_are_charged_for_the_bytes_kept_beside_their_pixels() {
        let tiny_but_long = decode::Received {
            width: 1,
            height: 1,
            encoded: decode::Encoded::Sixel(vec![b'?'; 1 << 20].into()),
        };
        let image = StoredImage {
            data: Arc::new(ImageData::new(tiny_but_long)),
            columns: 1,
            rows: 1,
            stretch: false,
            source: 1,
        };
        assert_eq!(image.charge(), (1 << 20) + 4);
    }
}
