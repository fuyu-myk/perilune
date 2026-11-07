//! The terminal core shared by the Perilune app and session host, so a
//! reattached screen matches exactly what the host recorded.

mod capture;
mod filter;
mod graphics;
mod markers;
mod snapshot;

use std::time::Instant;

pub use alacritty_terminal;
pub use capture::OutputCapture;
pub use filter::ClipboardReadFilter;
pub use graphics::placeholder;
pub use graphics::{ImageData, ImageStore, StoredImage};
pub use markers::{Marker, MarkerScanner};
pub use snapshot::{ScrollRegion, SnapshotOptions, snapshot};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Config;
use alacritty_terminal::term::cell::{Cell, Flags};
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
        }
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
    pub fn feed(
        &mut self,
        bytes: &[u8],
        mut on_segment: impl FnMut(&mut Term<L>, &[u8], Option<&Marker>),
    ) {
        let (data, pieces) = self.extractor.split(bytes);
        for piece in pieces {
            match piece {
                graphics::Piece::Text(range) => self.feed_text(&data[range], &mut on_segment),
                graphics::Piece::Kitty(body) => {
                    self.flush_sync();
                    let outcome = self.graphics.kitty(&body, self.room());
                    self.apply(outcome);
                }
                graphics::Piece::Iterm(body) => {
                    self.flush_sync();
                    let outcome = self.graphics.iterm(&body, self.room());
                    self.apply(outcome);
                }
                graphics::Piece::CellSizeQuery => {
                    if let Some((width, height)) = self.graphics.known_cell_size() {
                        let reply = format!("\x1b[6;{height};{width}t");
                        self.listener.send_event(Event::PtyWrite(reply));
                    }
                }
                graphics::Piece::ScrollRegion { top, bottom } => {
                    self.track_scroll_region(top, bottom);
                }
                graphics::Piece::Reset => self.scroll_region = None,
            }
        }
    }

    /// Follows the region the parser just set, ignoring one it would ignore too.
    fn track_scroll_region(&mut self, top: u16, bottom: Option<u16>) {
        let lines = self.term.screen_lines();
        let top = usize::from(top);
        let bottom = bottom.map_or(lines, usize::from);
        if top >= bottom {
            return;
        }
        let bottom = bottom.min(lines);
        self.scroll_region = (top > 1 || bottom < lines)
            .then_some(ScrollRegion { top, bottom })
            .filter(|region| region.top < region.bottom);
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

    /// Answers the program and writes the placeholders that show a placed image.
    fn apply(&mut self, outcome: graphics::Outcome) {
        if let Some(reply) = outcome.reply {
            self.listener.send_event(Event::PtyWrite(reply));
        }
        if let Some(place) = outcome.place {
            self.place(place);
        }
        if self.graphics.wants_collection() {
            let shown = graphics::shown_images(&mut self.term);
            self.graphics.collect(&shown);
        }
    }

    fn place(&mut self, place: graphics::Placement) {
        if self.term.grid().cursor.input_needs_wrap {
            self.advance(b"\r\n");
        }
        let saved = place.keep_cursor.then(|| self.term.grid().cursor.clone());
        let foreground = sgr_foreground(self.term.grid().cursor.template.fg);
        let start = self.term.grid().cursor.point.column.0;
        let cells =
            graphics::placeholder::draw(place.image, place.columns, place.rows, start, &foreground);
        self.advance(cells.as_bytes());
        if let Some(cursor) = saved {
            self.term.grid_mut().cursor = cursor;
        }
    }

    fn feed_text(
        &mut self,
        bytes: &[u8],
        on_segment: &mut impl FnMut(&mut Term<L>, &[u8], Option<&Marker>),
    ) {
        let mut start = 0;
        for (end, marker) in self.markers.scan(bytes) {
            self.advance(&bytes[start..end]);
            self.track_prompt(&bytes[start..end], Some(&marker));
            on_segment(&mut self.term, &bytes[start..end], Some(&marker));
            start = end;
        }
        if start < bytes.len() {
            self.advance(&bytes[start..]);
            self.track_prompt(&bytes[start..], None);
            on_segment(&mut self.term, &bytes[start..], None);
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
        let fed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.parser.advance(&mut self.term, bytes);
        }));
        if fed.is_err() {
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
        if self.sync_deadline().is_some() {
            self.parser.stop_sync(&mut self.term);
        }
    }

    /// Flushes a synchronized update whose deadline has passed.
    pub fn flush_expired_sync(&mut self) -> bool {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= Instant::now());
        if expired {
            self.parser.stop_sync(&mut self.term);
        }
        expired
    }

    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// A prompt on screen is blanked before the grid rewraps, as the shell redraws it at
    /// the new width and would otherwise leave the rewrapped copy behind.
    pub fn resize(&mut self, size: TermSize) {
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
        &mut self.term
    }

    /// The grid alone, without images or scrollback, as a preview needs.
    pub fn grid_snapshot(&mut self) -> Vec<u8> {
        snapshot(
            &mut self.term,
            SnapshotOptions::default(),
            self.scroll_region,
        )
    }

    /// Images still on screen are sent ahead of the grid, so their placeholders draw.
    pub fn snapshot(&mut self, options: SnapshotOptions) -> Vec<u8> {
        let mut out = graphics::transmissions(&self.graphics.store, &mut self.term);
        out.extend(snapshot(&mut self.term, options, self.scroll_region));
        out.extend(self.extractor.pending());
        out
    }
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
mod tests {
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::TermMode;
    use alacritty_terminal::term::cell::Flags;

    use super::*;

    /// Collects what the screen would write back to the program.
    #[derive(Clone, Default)]
    struct VoidListener(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl EventListener for VoidListener {
        fn send_event(&self, event: Event) {
            if let Event::PtyWrite(text) = event {
                self.0.lock().unwrap().push(text);
            }
        }
    }

    fn screen(columns: usize, lines: usize) -> Screen<VoidListener> {
        Screen::new(
            TermSize::new(columns, lines),
            Config::default(),
            VoidListener::default(),
        )
    }

    fn text_of(screen: &Screen<VoidListener>) -> Vec<String> {
        let grid = screen.term().grid();
        (grid.topmost_line().0..=grid.bottommost_line().0)
            .map(|line| {
                let row = &grid[Line(line)];
                (0..grid.columns())
                    .map(|col| &row[Column(col)])
                    .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                    .map(|cell| cell.c)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn kitty_png(width: u32, height: u32) -> Vec<u8> {
        use base64::Engine as _;
        let png = graphics::encode_test_png(width, height);
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        format!("\x1b_Ga=T,f=100;{data}\x1b\\").into_bytes()
    }

    fn placeholder_slots(screen: &Screen<VoidListener>) -> Vec<placeholder::Slot> {
        let grid = screen.term().grid();
        let mut slots = Vec::new();
        for line in 0..grid.screen_lines() as i32 {
            let mut previous = None;
            for column in 0..grid.columns() {
                previous = placeholder::read(&grid[Line(line)][Column(column)], previous);
                slots.extend(previous);
            }
        }
        slots
    }

    #[test]
    fn placed_images_become_placeholder_cells_and_text_continues_after_them() {
        let mut screen = screen(20, 6);
        screen.set_cell_size(10, 20);
        screen.feed(b"> ", |_, _, _| {});
        screen.feed(&kitty_png(30, 40), |_, _, _| {});
        screen.feed(b"after", |_, _, _| {});
        let slots = placeholder_slots(&screen);
        assert_eq!(slots.len(), 6, "3 columns by 2 rows");
        assert_eq!((slots[5].row, slots[5].column), (1, 2));
        let text = text_of(&screen);
        assert!(text[1].ends_with("after"), "{text:?}");
        assert!(screen.images().get(slots[0].image).is_some());
    }

    /// The pattern ratatui-image uses: a virtual placement, then one marked placeholder
    /// per row followed by bare ones, with the id's high byte only on the first.
    #[test]
    fn virtual_placements_draw_where_the_program_puts_placeholders() {
        let mut screen = screen(20, 4);
        screen.set_cell_size(10, 20);
        let id: u32 = 0x3700_0009;
        let white = "/////////////////////w==";
        let transmit = format!("\x1b_Gq=2,i={id},a=T,U=1,f=32,t=d,s=2,v=2;{white}\x1b\\");
        screen.feed(transmit.as_bytes(), |_, _, _| {});
        let marks: String = [0, 0, 0x37]
            .map(|index| placeholder::diacritic(index).unwrap())
            .iter()
            .collect();
        let row = format!(
            "\x1b[38;2;0;0;9m{}{marks}{}\x1b[39m",
            placeholder::PLACEHOLDER,
            placeholder::PLACEHOLDER.to_string().repeat(3)
        );
        screen.feed(row.as_bytes(), |_, _, _| {});
        let slots = placeholder_slots(&screen);
        assert_eq!(slots.len(), 4);
        assert!(slots.iter().all(|slot| slot.image == id));
        assert_eq!(slots[3].column, 3);
        assert!(screen.images().get(id).is_some());
    }

    #[test]
    fn cell_size_queries_are_answered_once_the_size_is_known() {
        let listener = VoidListener::default();
        let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), listener.clone());
        screen.feed(b"\x1b[16t", |_, _, _| {});
        assert!(listener.0.lock().unwrap().is_empty());
        screen.set_cell_size(9, 18);
        screen.feed(b"\x1b[16t", |_, _, _| {});
        assert_eq!(*listener.0.lock().unwrap(), ["\x1b[6;18;9t"]);
    }

    fn image_ids(screen: &Screen<VoidListener>) -> Vec<u32> {
        let mut ids: Vec<u32> = placeholder_slots(screen)
            .iter()
            .map(|slot| slot.image)
            .collect();
        ids.dedup();
        ids
    }

    #[test]
    fn images_sent_after_a_reattach_never_replace_earlier_ones() {
        let mut host = screen(20, 8);
        host.set_cell_size(10, 20);
        host.feed(&kitty_png(20, 20), |_, _, _| {});
        let mut client = round_trip(&mut host, SnapshotOptions { scrollback: false });
        client.set_cell_size(10, 20);
        client.feed(b"\r\n", |_, _, _| {});
        client.feed(&kitty_png(30, 20), |_, _, _| {});
        let ids = image_ids(&client);
        assert_eq!(ids.len(), 2, "{ids:?}");
        let widths: Vec<u32> = ids
            .iter()
            .map(|id| client.images().get(*id).unwrap().data.width)
            .collect();
        assert_eq!(widths, [20, 30]);
    }

    #[test]
    fn images_inside_a_synchronized_update_use_the_cursor_it_set() {
        let mut screen = screen(30, 6);
        screen.set_cell_size(10, 20);
        let mut bytes = b"\x1b[?2026h\x1b[2;21H\x1b[31m".to_vec();
        bytes.extend(kitty_png(30, 40));
        bytes.extend(b"X\x1b[?2026l");
        screen.feed(&bytes, |_, _, _| {});
        let grid = screen.term().grid();
        let first_column = |line: i32| {
            (0..grid.columns())
                .find(|column| grid[Line(line)][Column(*column)].c == placeholder::PLACEHOLDER)
        };
        assert_eq!(first_column(1), Some(20));
        assert_eq!(first_column(2), Some(20));
        let after = &grid[Line(2)][Column(23)];
        assert_eq!(after.c, 'X');
        assert_eq!(
            after.fg,
            alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Red
            )
        );
    }

    #[test]
    fn snapshots_carry_images_from_the_screen_under_a_full_screen_program() {
        let mut original = screen(20, 6);
        original.set_cell_size(10, 20);
        original.feed(&kitty_png(20, 20), |_, _, _| {});
        original.feed(b"\x1b[?1049h", |_, _, _| {});
        let mut copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
        copy.feed(b"\x1b[?1049l", |_, _, _| {});
        let ids = image_ids(&copy);
        assert_eq!(ids.len(), 1);
        assert!(copy.images().get(ids[0]).is_some());
    }

    #[test]
    fn keeping_the_cursor_leaves_the_programs_saved_cursor_alone() {
        let mut screen = screen(20, 6);
        screen.set_cell_size(10, 20);
        screen.feed(b"\x1b[3;5H\x1b7\x1b[1;1H", |_, _, _| {});
        let png = graphics::encode_test_png(20, 20);
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        screen.feed(
            format!("\x1b_Ga=T,f=100,C=1;{data}\x1b\\").as_bytes(),
            |_, _, _| {},
        );
        assert_eq!(screen.term().grid().cursor.point.line.0, 0);
        screen.feed(b"\x1b8", |_, _, _| {});
        let point = screen.term().grid().cursor.point;
        assert_eq!((point.line.0, point.column.0), (2, 4));
    }

    #[test]
    fn attaching_mid_transfer_does_not_print_the_rest_as_text() {
        let mut host = screen(20, 4);
        host.set_cell_size(10, 20);
        let full = kitty_png(10, 10);
        let (first, rest) = full.split_at(full.len() / 2);
        host.feed(first, |_, _, _| {});
        let mut client = round_trip(&mut host, SnapshotOptions { scrollback: false });
        client.set_cell_size(10, 20);
        host.feed(rest, |_, _, _| {});
        client.feed(rest, |_, _, _| {});
        assert!(
            text_of(&client).iter().all(|line| !line.contains('=')),
            "{:?}",
            text_of(&client)
        );
        assert_eq!(image_ids(&client).len(), 1);
    }

    #[test]
    fn pngs_wait_to_be_unpacked_and_raw_rgba_is_ready_at_once() {
        let mut screen = screen(20, 6);
        screen.set_cell_size(10, 20);
        screen.feed(&kitty_png(20, 20), |_, _, _| {});
        let queued = screen.take_unpack_queue();
        assert_eq!(queued.len(), 1);
        assert!(queued[0].pixels().is_none(), "reading output never unpacks");
        queued[0].unpack();
        assert_eq!(
            queued[0].pixels().map(|pixels| pixels.len()),
            Some(20 * 20 * 4)
        );
        assert!(screen.take_unpack_queue().is_empty());

        let white = "/////////////////////w==";
        screen.feed(
            format!("\x1b_Ga=T,f=32,s=2,v=2;{white}\x1b\\").as_bytes(),
            |_, _, _| {},
        );
        assert!(
            screen.take_unpack_queue().is_empty(),
            "raw RGBA needs no unpacking"
        );
    }

    #[test]
    fn graphics_queries_are_answered_through_the_listener() {
        let listener = VoidListener::default();
        let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), listener.clone());
        screen.feed(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\", |_, _, _| {});
        assert_eq!(*listener.0.lock().unwrap(), ["\x1b_Gi=31;OK\x1b\\"]);
    }

    #[test]
    fn snapshots_carry_the_images_their_placeholders_show() {
        let mut original = screen(20, 6);
        original.set_cell_size(10, 20);
        original.feed(&kitty_png(30, 40), |_, _, _| {});
        let copy = round_trip(&mut original, SnapshotOptions { scrollback: false });
        let slots = placeholder_slots(&copy);
        assert_eq!(slots.len(), 6);
        let image = copy
            .images()
            .get(slots[0].image)
            .expect("the image came along");
        assert_eq!((image.data.width, image.columns, image.rows), (30, 3, 2));
    }

    /// Draws a two-line prompt the way fish does, with the clock padded to the right edge.
    fn draw_prompt(screen: &mut Screen<VoidListener>, columns: usize, redraw: bool) {
        let clock = "12:00";
        let info = format!("~{}{clock}", " ".repeat(columns - 1 - clock.len()));
        let lead = if redraw { "\r\r\x1b[A\x1b[K" } else { "" };
        let bytes =
            format!("{lead}\x1b]133;A\x1b\\{info}\r\n\u{276f} \x1b]133;B\x1b\\\x1b[J\r\x1b[2C");
        screen.feed(bytes.as_bytes(), |_, _, _| {});
    }

    #[test]
    fn resizing_at_a_prompt_lets_the_shell_redraw_it_cleanly() {
        let mut screen = screen(30, 6);
        screen.feed(b"earlier output\r\n", |_, _, _| {});
        draw_prompt(&mut screen, 30, false);
        for columns in [24, 18, 12, 20] {
            screen.resize(TermSize::new(columns, 6));
            draw_prompt(&mut screen, columns, true);
        }
        let text = text_of(&screen);
        assert_eq!(
            text.iter().filter(|line| line.starts_with('~')).count(),
            1,
            "{text:?}"
        );
        assert!(text.contains(&"earlier output".to_owned()), "{text:?}");
    }

    #[test]
    fn resizing_while_a_command_runs_keeps_its_output() {
        let mut screen = screen(30, 6);
        draw_prompt(&mut screen, 30, false);
        screen.feed(
            b"\x1b]133;C\x1b\\\r\nbuilding the project now\r\n",
            |_, _, _| {},
        );
        screen.resize(TermSize::new(12, 6));
        let text = text_of(&screen).join("\n");
        assert!(text.contains("building th"), "{text}");
    }

    fn round_trip(
        original: &mut Screen<VoidListener>,
        options: SnapshotOptions,
    ) -> Screen<VoidListener> {
        let bytes = original.snapshot(options);
        let size = TermSize::new(original.term().columns(), original.term().screen_lines());
        let mut copy = Screen::new(size, Config::default(), VoidListener::default());
        copy.feed(&bytes, |_, _, _| {});
        copy
    }

    fn both(screens: [&mut Screen<VoidListener>; 2], bytes: &[u8]) {
        for screen in screens {
            screen.feed(bytes, |_, _, _| {});
        }
    }

    #[test]
    fn a_scroll_region_survives_a_snapshot() {
        let mut original = screen(10, 6);
        original.feed(
            b"\x1b[6;1Hstatus\x1b[1;5r\x1b[1;1Hone\r\ntwo\r\nthree\r\nfour\r\nfive",
            |_, _, _| {},
        );
        let mut copy = round_trip(&mut original, SnapshotOptions::default());
        both([&mut original, &mut copy], b"\r\nsix");
        assert_eq!(text_of(&copy), text_of(&original));
        let text = text_of(&copy);
        assert_eq!(text[text.len() - 2..], ["six", "status"], "{text:?}");
    }

    #[test]
    fn the_cursor_returns_inside_the_region_in_origin_mode() {
        let mut original = screen(10, 6);
        original.feed(b"\x1b[2;5r\x1b[?6h\x1b[2;3Hab", |_, _, _| {});
        let mut copy = round_trip(&mut original, SnapshotOptions::default());
        assert_eq!(
            copy.term().grid().cursor.point,
            original.term().grid().cursor.point
        );
        both([&mut original, &mut copy], b"cd\x1b[1;1HX");
        assert_eq!(text_of(&copy), text_of(&original));
    }

    #[test]
    fn a_reset_or_resize_clears_the_region() {
        for undo in [&b"\x1bc"[..], b""] {
            let mut original = screen(10, 6);
            original.feed(b"\x1b[1;3r", |_, _, _| {});
            original.feed(undo, |_, _, _| {});
            if undo.is_empty() {
                original.resize(TermSize::new(10, 5));
            }
            original.feed(b"\x1b[5;1Hlast", |_, _, _| {});
            let mut copy = round_trip(&mut original, SnapshotOptions::default());
            both([&mut original, &mut copy], b"\r\nnext");
            assert_eq!(text_of(&copy), text_of(&original));
        }
    }

    #[test]
    fn markers_are_reported_with_grid_state_at_that_point() {
        let mut screen = screen(20, 5);
        let mut lines_at_marker = Vec::new();
        screen.feed(b"one\r\ntwo\x1b]133;D;0\x07\r\nthree", |term, _, marker| {
            if let Some(marker) = marker {
                lines_at_marker.push((marker.clone(), term.grid().cursor.point.line.0));
            }
        });
        assert_eq!(
            lines_at_marker,
            vec![(Marker::CommandEnd { exit_code: Some(0) }, 1)]
        );
    }

    #[test]
    fn every_byte_is_handed_to_exactly_one_segment() {
        let mut screen = screen(20, 5);
        let input = b"a\x1b]133;C\x07b\x1b]133;D\x07c";
        let mut seen = Vec::new();
        screen.feed(input, |_, segment, _| seen.extend_from_slice(segment));
        assert_eq!(seen, input);
    }

    #[test]
    fn snapshot_reproduces_text_colors_and_cursor() {
        let mut original = screen(20, 4);
        original.feed(
            b"\x1b[1;31mred\x1b[0m plain\r\n\x1b[38;2;1;2;3mrgb\x1b[0m \xe4\xb8\xad\xe6\x96\x87",
            |_, _, _| {},
        );
        let copy = round_trip(&mut original, SnapshotOptions::default());
        assert_eq!(text_of(&copy), text_of(&original));
        let cell = &copy.term().grid()[Line(0)][Column(0)];
        assert!(cell.flags.contains(Flags::BOLD));
        assert_eq!(cell.fg, original.term().grid()[Line(0)][Column(0)].fg);
        assert_eq!(
            copy.term().grid()[Line(1)][Column(0)].fg,
            original.term().grid()[Line(1)][Column(0)].fg
        );
        assert_eq!(
            copy.term().grid().cursor.point,
            original.term().grid().cursor.point
        );
    }

    #[test]
    fn snapshot_preserves_soft_wraps() {
        let mut original = screen(5, 3);
        original.feed(b"abcdefgh", |_, _, _| {});
        let copy = round_trip(&mut original, SnapshotOptions::default());
        assert!(
            copy.term().grid()[Line(0)][Column(4)]
                .flags
                .contains(Flags::WRAPLINE)
        );
        assert_eq!(text_of(&copy), text_of(&original));
    }

    #[test]
    fn snapshot_replays_scrollback_when_asked() {
        let mut original = screen(10, 2);
        original.feed(b"1\r\n2\r\n3\r\n4", |_, _, _| {});
        let without = round_trip(&mut original, SnapshotOptions { scrollback: false });
        assert_eq!(text_of(&without), vec!["3", "4"]);
        let with = round_trip(&mut original, SnapshotOptions { scrollback: true });
        assert_eq!(text_of(&with), vec!["1", "2", "3", "4"]);
    }

    #[test]
    fn snapshot_restores_modes() {
        let mut original = screen(10, 3);
        original.feed(
            b"\x1b[?2004h\x1b[?1h\x1b[?1000h\x1b[?1006h\x1b[?25l\x1b[5 q",
            |_, _, _| {},
        );
        let copy = round_trip(&mut original, SnapshotOptions::default());
        let wanted = TermMode::BRACKETED_PASTE
            | TermMode::APP_CURSOR
            | TermMode::MOUSE_REPORT_CLICK
            | TermMode::SGR_MOUSE;
        assert!(copy.term().mode().contains(wanted));
        assert!(!copy.term().mode().contains(TermMode::SHOW_CURSOR));
        assert_eq!(copy.term().cursor_style(), original.term().cursor_style());
    }

    #[test]
    fn alternate_screen_and_primary_beneath_it_survive() {
        let mut original = screen(12, 3);
        original.feed(b"shell$ vim\r\n\x1b[?1049h\x1b[Hediting", |_, _, _| {});
        let mut copy = round_trip(&mut original, SnapshotOptions::default());
        assert!(copy.term().mode().contains(TermMode::ALT_SCREEN));
        assert_eq!(text_of(&copy)[0], "editing");
        assert_eq!(
            text_of(&original)[0],
            "editing",
            "the host keeps its own alternate screen"
        );

        copy.feed(b"\x1b[?1049l", |_, _, _| {});
        original.feed(b"\x1b[?1049l", |_, _, _| {});
        assert_eq!(text_of(&copy)[0], "shell$ vim");
        assert_eq!(text_of(&copy), text_of(&original));
    }

    #[test]
    fn hyperlinks_survive() {
        let mut original = screen(20, 2);
        original.feed(
            b"\x1b]8;;https://example.com\x1b\\site\x1b]8;;\x1b\\ x",
            |_, _, _| {},
        );
        let copy = round_trip(&mut original, SnapshotOptions::default());
        let link = copy.term().grid()[Line(0)][Column(0)].hyperlink().unwrap();
        assert_eq!(link.uri(), "https://example.com");
        assert!(copy.term().grid()[Line(0)][Column(5)].hyperlink().is_none());
    }

    #[test]
    fn titles_are_sanitized() {
        assert_eq!(
            sanitize_title("ok\x1b]0;evil\x07\u{202e}txt"),
            "ok]0;eviltxt"
        );
        assert_eq!(sanitize_title(&"x".repeat(1000)).len(), MAX_TITLE_CHARS);
    }

    #[test]
    fn snapshots_leave_the_hosts_alternate_screen_untouched() {
        let mut original = screen(20, 4);
        original.feed(
            b"prompt\r\n\x1b[?1049h\x1b[2;3r\x1b[1;8Hvim\x1b[>1u",
            |_, _, _| {},
        );
        let before = original.term().grid().cursor.point;
        let copy = round_trip(&mut original, SnapshotOptions::default());
        assert_eq!(
            original.term().grid().cursor.point,
            before,
            "host cursor unchanged"
        );
        assert_eq!(
            copy.term().grid().cursor.point,
            before,
            "client cursor matches"
        );
        original.feed(b"\x1b[<u", |_, _, _| {});
        assert!(
            !original
                .term()
                .mode()
                .contains(TermMode::DISAMBIGUATE_ESC_CODES),
            "snapshots must not push keyboard modes onto the host"
        );
    }

    #[test]
    fn hyperlinks_end_with_their_line() {
        let mut original = screen(20, 3);
        original.feed(
            b"\x1b]8;;https://a.example\x1b\\link\x1b]8;;\x1b\\\r\nplain",
            |_, _, _| {},
        );
        let mut copy = round_trip(&mut original, SnapshotOptions::default());
        assert!(copy.term().grid()[Line(1)][Column(0)].hyperlink().is_none());
        copy.feed(b" more", |_, _, _| {});
        assert!(copy.term().grid()[Line(1)][Column(6)].hyperlink().is_none());
    }

    #[test]
    fn a_wide_character_with_a_pending_wrap_survives() {
        let mut original = screen(10, 2);
        original.feed("abcdefgh中".as_bytes(), |_, _, _| {});
        let copy = round_trip(&mut original, SnapshotOptions::default());
        assert_eq!(text_of(&copy), text_of(&original));
    }

    #[test]
    fn hostile_output_resets_the_screen_instead_of_panicking() {
        let mut original = screen(10, 2);
        let pushes = b"\x1b[>1u".repeat(4200);
        original.feed(&pushes, |_, _, _| {});
        original.feed(b"still alive", |_, _, _| {});
        assert!(text_of(&original).iter().any(|line| line.contains("still")));
    }
}
