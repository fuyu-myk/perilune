//! The terminal core shared by the Perilune app and session host, so a
//! reattached screen matches exactly what the host recorded.

mod capture;
pub mod color_scheme;
mod filter;
mod graphics;
pub mod host_modes;
mod line_feeds;
mod markers;
mod overline;
mod snapshot;
mod status;
mod tab_tree;

use std::time::Instant;

pub use alacritty_terminal;
pub use capture::OutputCapture;
pub use filter::ClipboardReadFilter;
pub use graphics::placeholder;
pub use graphics::{ImageData, ImageStore, StoredImage};
pub use line_feeds::LineFeeds;
pub use markers::{Marker, MarkerScanner};
pub use snapshot::{ScrollRegion, SnapshotOptions, snapshot, viewport};
pub use tab_tree::{TabTree, layout_sequence};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

const MAX_TITLE_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub columns: usize,
    pub lines: usize,
}

impl TermSize {
    pub fn new(columns: usize, lines: usize) -> Self {
        Self {
            columns: columns.max(2),
            lines: lines.max(1),
        }
    }
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// The shell prompt on screen, known from its markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prompt {
    line_breaks: usize,
    drawn: bool,
}

/// A terminal grid plus the parser state needed to keep feeding it.
pub struct Screen<L: EventListener> {
    term: Term<L>,
    parser: Processor<StdSyncHandler>,
    markers: MarkerScanner,
    prompt: Option<Prompt>,
    extractor: graphics::Extractor,
    graphics: graphics::Graphics,
    listener: L,
    /// The terminal keeps its scroll region to itself, so a snapshot repeats this copy.
    scroll_region: Option<ScrollRegion>,
    generation: u64,
    /// The scroll region's rows as far as the parser has got, for watchers;
    /// `scroll_region` is ahead of it while a synchronized update is held back.
    parsed_region: (i32, i32),
    /// How far the cursor's row is written, as watchers follow it from one chunk to the
    /// next. Unknown after anything a watcher did not follow.
    extent: Option<usize>,
}

impl<L: EventListener + Clone> Screen<L> {
    pub fn new(size: TermSize, config: Config, listener: L) -> Self {
        Self {
            term: Term::new(config, &size, listener.clone()),
            parser: Processor::new(),
            markers: MarkerScanner::default(),
            prompt: None,
            extractor: graphics::Extractor::default(),
            graphics: graphics::Graphics::default(),
            listener,
            scroll_region: None,
            generation: 0,
            parsed_region: region_rows(None, size.lines),
            // A new terminal is blank.
            extent: Some(0),
        }
    }

    /// Changes whenever the terminal may have, so what is worked out from it can be kept
    /// while it stays the same.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn images(&self) -> &ImageStore {
        &self.graphics.store
    }

    /// Pixels per cell, which turn an image's size into the cells it covers.
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.graphics.set_cell_size(width, height);
    }

    /// Feeds output in segments that each end at a marker (the last segment may
    /// have none), so callers see the grid exactly as it was when the shell emitted it.
    pub fn feed(&mut self, bytes: &[u8], on_segment: impl FnMut(&Term<L>, &[u8], Option<&Marker>)) {
        self.feed_inner(bytes, on_segment, None);
    }

    /// Feeds output as [`Screen::feed`] does, telling `feeds` of each line feed as it runs.
    pub fn feed_watching(
        &mut self,
        bytes: &[u8],
        on_segment: impl FnMut(&Term<L>, &[u8], Option<&Marker>),
        feeds: &mut dyn LineFeeds<L>,
    ) {
        self.feed_inner(bytes, on_segment, Some(feeds));
    }

    fn feed_inner<'f>(
        &mut self,
        bytes: &[u8],
        mut on_segment: impl FnMut(&Term<L>, &[u8], Option<&Marker>),
        mut feeds: Option<&mut (dyn LineFeeds<L> + 'f)>,
    ) {
        self.changed();
        let (data, pieces) = self.extractor.split(bytes);
        for piece in pieces {
            match piece {
                graphics::Piece::Text(range) => {
                    self.feed_text(&data[range], &mut on_segment, feeds.as_deref_mut())
                }
                graphics::Piece::Kitty(body) => {
                    self.lifted(feeds.as_deref_mut());
                    let outcome = self.graphics.kitty(&body, self.room());
                    self.apply_watching(outcome, feeds.as_deref_mut());
                }
                graphics::Piece::Iterm(body) => {
                    self.lifted(feeds.as_deref_mut());
                    let outcome = self.graphics.iterm(&body, self.room());
                    self.apply_watching(outcome, feeds.as_deref_mut());
                }
                graphics::Piece::Sixel(body) => {
                    self.lifted(feeds.as_deref_mut());
                    let outcome = self.graphics.sixel(&body, self.room());
                    self.apply_watching(outcome, feeds.as_deref_mut());
                }
                graphics::Piece::CellSizeQuery => {
                    self.lifted(feeds.as_deref_mut());
                    if let Some((width, height)) = self.graphics.known_cell_size() {
                        let reply = format!("\x1b[6;{height};{width}t");
                        self.listener.send_event(Event::PtyWrite(reply));
                    }
                }
                graphics::Piece::DeviceAttributes => {
                    self.lifted(feeds.as_deref_mut());
                    let reply = graphics::DEVICE_ATTRIBUTES.to_owned();
                    self.listener.send_event(Event::PtyWrite(reply));
                }
                graphics::Piece::ExtendedCursorQuery => {
                    self.lifted(feeds.as_deref_mut());
                    let reply = status::extended_cursor_report(&self.term);
                    self.listener.send_event(Event::PtyWrite(reply));
                }
                graphics::Piece::ColorSchemeQuery => {
                    self.lifted(feeds.as_deref_mut());
                    self.listener.send_event(Event::ColorSchemeRequest);
                }
                graphics::Piece::StatusRequest(request) => {
                    self.lifted(feeds.as_deref_mut());
                    let reply = status::reply(&self.term, &request);
                    self.listener.send_event(Event::PtyWrite(reply));
                }
                graphics::Piece::VersionQuery => {
                    self.lifted(feeds.as_deref_mut());
                    self.listener
                        .send_event(Event::PtyWrite(VERSION_REPLY.to_owned()));
                }
                graphics::Piece::GraphicsAttributes { item, action } => {
                    self.lifted(feeds.as_deref_mut());
                    let reply = self.graphics.graphics_attributes(item, action, self.room());
                    self.listener.send_event(Event::PtyWrite(reply));
                }
                graphics::Piece::ScrollRegion { top, bottom } => {
                    self.track_scroll_region(top, bottom);
                }
                graphics::Piece::Reset => self.scroll_region = None,
                graphics::Piece::Rewritten(bytes) => {
                    self.advance_watching(&bytes, feeds.as_deref_mut())
                }
            }
        }
    }

    /// Brings the parser to where a sequence was taken out of the text. Any synchronized
    /// update is applied, so replies to the queries it holds go first. Then the parser sees
    /// `ESC \`, which ends a string or sequence it is partway through, as the taken `ESC`
    /// would have, and otherwise does nothing.
    fn lifted(&mut self, feeds: Option<&mut (dyn LineFeeds<L> + '_)>) {
        self.stop_sync(feeds);
        self.advance(b"\x1b\\");
    }

    /// Follows the region the parser just set, ignoring one it would ignore too.
    fn track_scroll_region(&mut self, top: u16, bottom: Option<u16>) {
        let lines = self.term.screen_lines();
        let top = usize::from(top);
        // The bottom goes no further than the last line, and a region starting below it
        // is ignored, as the parser and xterm ignore it.
        let bottom = bottom.map_or(lines, usize::from).min(lines);
        if top >= bottom {
            return;
        }
        self.scroll_region = (top > 1 || bottom < lines).then_some(ScrollRegion { top, bottom });
    }

    /// Where an image would start: a line that is full waits to wrap, so its image goes
    /// at the start of the next one.
    fn room(&self) -> graphics::Room {
        let cursor = &self.term.grid().cursor;
        graphics::Room {
            column: if cursor.input_needs_wrap {
                0
            } else {
                cursor.point.column.0
            },
            columns: self.term.columns(),
            lines: self.term.screen_lines(),
        }
    }

    /// Images stored since the last call whose pixels still need unpacking, which
    /// whoever draws the screen does away from the drawing path.
    pub fn take_unpack_queue(&mut self) -> Vec<std::sync::Arc<ImageData>> {
        self.graphics.take_unpack_queue()
    }

    /// Clears the parser's partial state, for a client that starts from a snapshot.
    pub fn reset_input(&mut self) {
        self.extractor = graphics::Extractor::default();
        self.graphics.forget_transfer();
    }

    /// Applies as [`Screen::apply`] does. Placing an image writes rows unwatched, which may
    /// scroll the screen, so `feeds` hear the rows were rearranged.
    fn apply_watching(
        &mut self,
        outcome: graphics::Outcome,
        feeds: Option<&mut (dyn LineFeeds<L> + '_)>,
    ) {
        let placed = outcome.place.is_some();
        self.apply(outcome);
        if let Some(feeds) = feeds.filter(|_| placed) {
            feeds.rearranged(&self.term);
        }
    }

    /// Answers the program and writes the placeholders that show a placed image.
    fn apply(&mut self, outcome: graphics::Outcome) {
        if let Some(reply) = outcome.reply {
            self.listener.send_event(Event::PtyWrite(reply));
        }
        if let Some(place) = outcome.place {
            self.place(place);
        }
        if self.graphics.wants_collection() {
            let shown = graphics::shown_images(&self.term);
            self.graphics.collect(&shown);
        }
    }

    fn place(&mut self, place: graphics::Placement) {
        if self.term.grid().cursor.input_needs_wrap {
            self.advance(b"\r\n");
        }
        let saved =
            (place.cursor == graphics::After::Stay).then(|| self.term.grid().cursor.clone());
        let foreground = sgr_foreground(self.term.grid().cursor.template.fg);
        // Rows after the first go back to its column, which origin mode counts from the left
        // margin.
        let left = match self.term.margins() {
            Some(margins) if self.term.mode().contains(TermMode::ORIGIN) => margins.left.0,
            _ => 0,
        };
        let start = self.term.grid().cursor.point.column.0.saturating_sub(left);
        let cells =
            graphics::placeholder::draw(place.image, place.columns, place.rows, start, &foreground);
        self.advance(cells.as_bytes());
        if let Some(cursor) = saved {
            self.term.grid_mut().cursor = cursor;
        }
        if place.cursor == graphics::After::LastRow {
            self.advance(format!("\x1b[{}G", start + 1).as_bytes());
        }
    }

    fn feed_text<'f>(
        &mut self,
        bytes: &[u8],
        on_segment: &mut impl FnMut(&Term<L>, &[u8], Option<&Marker>),
        mut feeds: Option<&mut (dyn LineFeeds<L> + 'f)>,
    ) {
        let mut start = 0;
        for (end, marker) in self.markers.scan(bytes) {
            self.advance_watching(&bytes[start..end], feeds.as_deref_mut());
            self.track_prompt(&bytes[start..end], Some(&marker));
            on_segment(&self.term, &bytes[start..end], Some(&marker));
            start = end;
        }
        if start < bytes.len() {
            self.advance_watching(&bytes[start..], feeds);
            self.track_prompt(&bytes[start..], None);
            on_segment(&self.term, &bytes[start..], None);
        }
    }

    fn track_prompt(&mut self, segment: &[u8], marker: Option<&Marker>) {
        if let Some(prompt) = self.prompt.as_mut().filter(|prompt| !prompt.drawn) {
            prompt.line_breaks += segment.iter().filter(|byte| **byte == b'\n').count();
        }
        match marker {
            Some(Marker::PromptStart) => {
                self.prompt = Some(Prompt {
                    line_breaks: 0,
                    drawn: false,
                })
            }
            Some(Marker::InputStart) => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.drawn = true;
                }
            }
            Some(Marker::CommandStart { .. } | Marker::CommandEnd { .. }) => self.prompt = None,
            _ => {}
        }
    }

    /// Program output must never take the session down, so a panic inside the terminal
    /// core resets this screen instead of unwinding into the caller.
    fn advance(&mut self, bytes: &[u8]) {
        self.advance_watching(bytes, None);
    }

    fn advance_watching(&mut self, bytes: &[u8], feeds: Option<&mut (dyn LineFeeds<L> + '_)>) {
        let mut followed = None;
        let mut extent = None;
        let fed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match feeds {
            Some(feeds) => {
                let mut watched = line_feeds::Watched {
                    term: &mut self.term,
                    feeds,
                    region: self.parsed_region,
                    extent: self.extent.take(),
                };
                self.parser.advance(&mut watched, bytes);
                followed = Some(watched.region);
                extent = watched.extent;
            }
            None => self.parser.advance(&mut self.term, bytes),
        }));
        self.settle_region(followed);
        self.extent = extent;
        if fed.is_err() {
            self.parsed_region = region_rows(None, self.term.screen_lines());
            self.parser = Processor::new();
            let reset = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.parser.advance(&mut self.term, b"\x1bc");
            }));
            if reset.is_err() {
                eprintln!("perilune: the terminal could not be reset after an error");
            }
        }
    }

    /// Applies any buffered synchronized update now, for example before a snapshot.
    pub fn flush_sync(&mut self) {
        self.stop_sync(None);
    }

    /// Applies any buffered synchronized update, telling `feeds` of its line feeds.
    fn stop_sync(&mut self, feeds: Option<&mut (dyn LineFeeds<L> + '_)>) {
        if self.sync_deadline().is_none() {
            return;
        }
        self.changed();
        let (followed, extent) = match feeds {
            Some(feeds) => {
                let mut watched = line_feeds::Watched {
                    term: &mut self.term,
                    feeds,
                    region: self.parsed_region,
                    extent: self.extent.take(),
                };
                self.parser.stop_sync(&mut watched);
                (Some(watched.region), watched.extent)
            }
            None => {
                self.parser.stop_sync(&mut self.term);
                (None, None)
            }
        };
        self.settle_region(followed);
        self.extent = extent;
    }

    /// Keeps the region a watcher followed, or after output no watcher saw, takes the one
    /// tracked from the bytes, once no synchronized update holds any back.
    fn settle_region(&mut self, followed: Option<(i32, i32)>) {
        match followed {
            Some(region) => self.parsed_region = region,
            None if self.sync_deadline().is_none() => {
                self.parsed_region = region_rows(self.scroll_region, self.term.screen_lines());
            }
            None => {}
        }
    }

    /// Flushes a synchronized update whose deadline has passed.
    pub fn flush_expired_sync(&mut self) -> bool {
        self.flush_expired_sync_inner(None)
    }

    /// Flushes as [`Screen::flush_expired_sync`] does, telling `feeds` of its line feeds.
    pub fn flush_expired_sync_watching(&mut self, feeds: &mut dyn LineFeeds<L>) -> bool {
        self.flush_expired_sync_inner(Some(feeds))
    }

    fn flush_expired_sync_inner(&mut self, feeds: Option<&mut (dyn LineFeeds<L> + '_)>) -> bool {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= Instant::now());
        if expired {
            self.stop_sync(feeds);
        }
        expired
    }

    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// A prompt on screen is blanked before the grid rewraps, as the shell redraws it at
    /// the new width and would otherwise leave the rewrapped copy behind.
    pub fn resize(&mut self, size: TermSize) {
        self.changed();
        self.extent = None;
        if size.columns != self.term.columns()
            && let Some(top) = self.prompt_top()
        {
            let grid = self.term.grid_mut();
            for line in top.0..grid.screen_lines() as i32 {
                grid[Line(line)].reset(&Cell::default());
            }
        }
        if size.columns != self.term.columns() || size.lines != self.term.screen_lines() {
            self.scroll_region = None;
            self.parsed_region = region_rows(None, size.lines);
        }
        self.term.resize(size);
    }

    /// First row of the prompt: the cursor's line, then one line up per line break the
    /// shell printed in its prompt, where each line may have wrapped across rows.
    fn prompt_top(&self) -> Option<Line> {
        let prompt = self.prompt.filter(|prompt| prompt.drawn)?;
        let grid = self.term.grid();
        let topmost = grid.topmost_line();
        let last_column = Column(grid.columns() - 1);
        let wrapped = |line: Line| grid[line][last_column].flags.contains(Flags::WRAPLINE);
        let line_start = |mut line: Line| {
            while line > topmost && wrapped(line - 1) {
                line -= 1;
            }
            line
        };
        let mut top = line_start(grid.cursor.point.line);
        for _ in 0..prompt.line_breaks {
            if top <= topmost {
                break;
            }
            top = line_start(top - 1);
        }
        Some(top)
    }

    pub fn term(&self) -> &Term<L> {
        &self.term
    }

    /// The text of each row on screen, without trailing spaces.
    pub fn visible_lines(&self) -> Vec<String> {
        let grid = self.term.grid();
        (0..grid.screen_lines() as i32)
            .map(|line| {
                let row = &grid[Line(line)];
                (0..grid.columns())
                    .map(|column| &row[Column(column)])
                    .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                    .map(|cell| cell.c)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    pub fn term_mut(&mut self) -> &mut Term<L> {
        self.changed();
        self.extent = None;
        &mut self.term
    }

    /// The grid alone, without images or scrollback, as a preview needs.
    pub fn grid_snapshot(&mut self) -> Vec<u8> {
        snapshot(&self.term, SnapshotOptions::default(), self.scroll_region)
    }

    /// Images still on screen are sent ahead of the grid, so their placeholders draw.
    pub fn snapshot(&mut self, options: SnapshotOptions) -> Vec<u8> {
        let mut out = graphics::transmissions(&self.graphics.store, &mut self.term);
        out.extend(snapshot(&self.term, options, self.scroll_region));
        out.extend(self.extractor.pending());
        out
    }
}

/// The rows `region` spans, the end excluded; the whole screen when there is none.
fn region_rows(region: Option<ScrollRegion>, lines: usize) -> (i32, i32) {
    let row = |at: usize| i32::try_from(at.min(lines)).unwrap_or(i32::MAX);
    region.map_or((0, row(lines)), |region| {
        (row(region.top.saturating_sub(1)), row(region.bottom))
    })
}

/// The SGR parameters that restore a foreground colour.
fn sgr_foreground(color: alacritty_terminal::vte::ansi::Color) -> String {
    use alacritty_terminal::vte::ansi::{Color, NamedColor};
    match color {
        Color::Spec(rgb) => format!("38;2;{};{};{}", rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => format!("38;5;{index}"),
        Color::Named(named) if (named as usize) < 8 => format!("{}", 30 + named as usize),
        Color::Named(named) if (named as usize) < 16 => format!("{}", 82 + named as usize),
        Color::Named(NamedColor::Foreground) | Color::Named(_) => "39".to_owned(),
    }
}

/// Window and tab titles without control characters, bounded in length.
/// The reply to XTVERSION, worded as xterm's: `DCS > | name version ST`.
const VERSION_REPLY: &str = concat!("\x1bP>|Perilune ", env!("CARGO_PKG_VERSION"), "\x1b\\");

pub fn sanitize_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .take(MAX_TITLE_CHARS)
        .collect()
}

pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

#[cfg(test)]
mod tests;
