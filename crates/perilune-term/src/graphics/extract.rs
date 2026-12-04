//! Separates image escape sequences from the rest of a program's output, since the
//! parser that draws text discards them, along with the few sequences whose effect the
//! terminal keeps to itself and a snapshot needs to repeat.

use std::borrow::Cow;
use std::ops::Range;

use alacritty_terminal::term::MARGINS_FOLLOW;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
/// The 8-bit string terminator.
const ST: u8 = 0x9c;
const KITTY: &[u8] = b"\x1b_G";
const ITERM_FILE: &[u8] = b"\x1b]1337;File=";
/// A device control string, which is a Sixel image when its parameters end in `q`.
const DCS: &[u8] = b"\x1bP";
const RESET: &[u8] = b"\x1bc";
/// DECRQSS, which asks for a setting as the sequence that would make it.
const STATUS_REQUEST: &[u8] = b"\x1bP$q";
/// The longest setting name worth answering; longer requests are dropped unread.
const MAX_STATUS_REQUEST: usize = 32;
/// DECID, an old way to ask for the device attributes.
const IDENTIFY: &[u8] = b"\x1bZ";
/// Longer Sixel introducers, and control sequences other than SGR, are left to the parser.
const MAX_INTRODUCER: usize = 24;
/// Longer control sequences are left to the parser. Room for an SGR that sets every
/// attribute and three colours.
const MAX_CONTROL_SEQUENCE: usize = 128;
/// One escape may carry a whole image; longer ones are dropped.
pub(super) const MAX_SEQUENCE: usize = 48 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Piece {
    Text(Range<usize>),
    /// Everything after `ESC _ G`, up to the terminator.
    Kitty(Vec<u8>),
    /// Everything after `ESC ] 1337;File=`, up to the terminator.
    Iterm(Vec<u8>),
    /// Everything after `ESC P`, up to the terminator: the parameters, `q`, then the data.
    Sixel(Vec<u8>),
    /// `CSI 16 t`, which asks for the cell size in pixels that image programs use to size
    /// their output.
    CellSizeQuery,
    /// `CSI c`, `CSI 0 c` or `ESC Z`, which ask what the terminal is.
    DeviceAttributes,
    /// XTVERSION, `CSI > q` or `CSI > 0 q`, which asks the terminal's name and version.
    VersionQuery,
    /// DECXCPR, `CSI ? 6 n`, which asks where the cursor is and on which page.
    ExtendedCursorQuery,
    /// `CSI ? 996 n`, which asks whether the terminal is light or dark.
    ColorSchemeQuery,
    /// Everything after `ESC P $ q`, up to the terminator: the setting DECRQSS asks for.
    StatusRequest(Vec<u8>),
    /// XTSMGRAPHICS, `CSI ? item ; action ; value S`, which asks about images.
    GraphicsAttributes {
        item: u16,
        action: u16,
    },
    /// Follows the text holding `CSI top ; bottom r`, read as the parser reads it: a
    /// missing or zero top is 1, and a missing or zero bottom is the last line.
    ScrollRegion {
        top: u16,
        bottom: Option<u16>,
    },
    /// Follows the text holding `ESC c`, which resets the terminal.
    Reset,
    /// A sequence the parser would misread, as the bytes it should read in its place: an
    /// SGR holding overline, which the parser drops, or `CSI left ; right s`, whose values
    /// it drops.
    Rewritten(Vec<u8>),
}

/// What an escape at the start of some bytes is, as far as the extractor cares.
enum Found {
    /// The start of a sequence whose body runs to its terminator, after this many bytes.
    Open(Kind, usize),
    /// A sequence this long, taken out of the text.
    Lifted(Piece, usize),
    /// A sequence this long, left in the text and reported after it.
    Kept(Piece, usize),
    /// The bytes end partway through what may be one of these.
    Partial,
    Other,
}

/// Looks only at the byte after `ESC` to decide what to check, so the escapes that fill
/// ordinary output cost little.
fn recognize(rest: &[u8]) -> Found {
    match rest.get(1) {
        None => Found::Partial,
        Some(b'_') => introduced_by(rest, KITTY, Kind::Kitty),
        Some(b']') => introduced_by(rest, ITERM_FILE, Kind::Iterm),
        Some(b'P') => device_control(rest),
        Some(b'[') => control_sequence(rest),
        // These stay in the text, so the parser keeps them in order, even inside a
        // synchronized update; the piece after them only reports them.
        Some(b'c') => Found::Kept(Piece::Reset, RESET.len()),
        Some(b'Z') => Found::Lifted(Piece::DeviceAttributes, IDENTIFY.len()),
        Some(_) => Found::Other,
    }
}

fn introduced_by(rest: &[u8], introducer: &[u8], kind: Kind) -> Found {
    if rest.starts_with(introducer) {
        Found::Open(kind, introducer.len())
    } else if introducer.starts_with(rest) {
        Found::Partial
    } else {
        Found::Other
    }
}

/// `ESC P $ q` asks for a setting; any other device control string may be a Sixel image.
fn device_control(rest: &[u8]) -> Found {
    match introduced_by(rest, STATUS_REQUEST, Kind::Status) {
        Found::Other => sixel(rest),
        found => found,
    }
}

/// Matches `ESC P`, then digits and `;` up to `q`. The parameters stay in the body.
fn sixel(rest: &[u8]) -> Found {
    let window = &rest[..rest.len().min(MAX_INTRODUCER)];
    let end = window[DCS.len()..]
        .iter()
        .find(|byte| !matches!(byte, b'0'..=b'9' | b';'));
    match end {
        Some(b'q') => Found::Open(Kind::Sixel, DCS.len()),
        Some(_) => Found::Other,
        None if rest.len() < MAX_INTRODUCER => Found::Partial,
        None => Found::Other,
    }
}

/// Matches `ESC [`, an optional `?` or `>`, then digits, `;` and `:` up to the final byte.
fn control_sequence(rest: &[u8]) -> Found {
    let window = &rest[..rest.len().min(MAX_CONTROL_SEQUENCE)];
    let prefix = window
        .get(2)
        .copied()
        .filter(|byte| matches!(byte, b'?' | b'>'));
    let start = 2 + usize::from(prefix.is_some());
    let Some(offset) = window[start..]
        .iter()
        .position(|byte| !matches!(byte, b'0'..=b'9' | b';' | b':'))
    else {
        return if rest.len() < MAX_CONTROL_SEQUENCE {
            Found::Partial
        } else {
            Found::Other
        };
    };
    let end = start + offset;
    // Only an SGR, which may hold an overline, is read past the window kept for the rest.
    if end >= MAX_INTRODUCER && rest[end] != b'm' {
        return Found::Other;
    }
    let params = &rest[start..end];
    let len = end + 1;
    let first = || {
        first_value(
            params
                .split(|byte| *byte == b';')
                .next()
                .unwrap_or_default(),
        )
    };
    match (prefix, rest[end]) {
        (None, b'r') => {
            let (top, bottom) = region_params(params);
            Found::Kept(Piece::ScrollRegion { top, bottom }, len)
        }
        // DECSLRM while mode 69 is on, else saving the cursor, which only the terminal can
        // tell when it reads it, so it reads the values as a scroll region's marked as such.
        (None, b's') => {
            let mut bytes = format!("\x1b[?{MARGINS_FOLLOW}h\x1b[").into_bytes();
            bytes.extend_from_slice(params);
            bytes.push(b'r');
            Found::Lifted(Piece::Rewritten(bytes), len)
        }
        (None, b't') if params == b"16" => Found::Lifted(Piece::CellSizeQuery, len),
        // The parser answers whenever the first value is 0.
        (None, b'c') if first() == 0 => Found::Lifted(Piece::DeviceAttributes, len),
        (Some(b'>'), b'q') if params.iter().all(|byte| *byte == b'0') => {
            Found::Lifted(Piece::VersionQuery, len)
        }
        (Some(b'?'), b'n') if params == b"6" => Found::Lifted(Piece::ExtendedCursorQuery, len),
        (Some(b'?'), b'n') if params == b"996" => Found::Lifted(Piece::ColorSchemeQuery, len),
        (None, b'm') => match crate::overline::rewrite(params) {
            Some(bytes) => Found::Lifted(Piece::Rewritten(bytes), len),
            None => Found::Other,
        },
        (Some(b'?'), b'S') => {
            let mut values = params.split(|byte| *byte == b';').map(first_value);
            match (values.next(), values.next()) {
                (Some(item), Some(action)) => {
                    Found::Lifted(Piece::GraphicsAttributes { item, action }, len)
                }
                _ => Found::Other,
            }
        }
        _ => Found::Other,
    }
}

/// The first value of each of the first two parameters, saturating like the parser.
fn region_params(params: &[u8]) -> (u16, Option<u16>) {
    let mut values = params.split(|byte| *byte == b';').map(first_value);
    let top = values.next().filter(|top| *top != 0).unwrap_or(1);
    let bottom = values.next().filter(|bottom| *bottom != 0);
    (top, bottom)
}

/// A parameter's value before any `:` sub-parameters, saturating like the parser.
fn first_value(param: &[u8]) -> u16 {
    param
        .split(|byte| *byte == b':')
        .next()
        .unwrap_or_default()
        .iter()
        .fold(0u16, |value, digit| {
            value
                .saturating_mul(10)
                .saturating_add(u16::from(digit - b'0'))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Kitty,
    Iterm,
    Sixel,
    Status,
}

impl Kind {
    fn introducer(self) -> &'static [u8] {
        match self {
            Kind::Kitty => KITTY,
            Kind::Iterm => ITERM_FILE,
            Kind::Sixel => DCS,
            Kind::Status => STATUS_REQUEST,
        }
    }

    /// The most a body may hold before it is dropped.
    fn limit(self) -> usize {
        match self {
            Kind::Status => MAX_STATUS_REQUEST,
            Kind::Kitty | Kind::Iterm | Kind::Sixel => MAX_SEQUENCE,
        }
    }
}

#[derive(Debug)]
struct Open {
    kind: Kind,
    body: Vec<u8>,
    /// Too long, or abandoned by CAN or SUB: nothing comes of it.
    dropped: bool,
    /// A status request too long to be real, answered as one asking for nothing.
    refused: bool,
    after_escape: bool,
}

#[derive(Debug, Default)]
pub struct Extractor {
    carry: Vec<u8>,
    open: Option<Open>,
}

impl Extractor {
    /// Splits `input` into text to draw and complete image sequences. Text pieces are
    /// ranges into the returned buffer, which also holds bytes carried over from the
    /// previous call.
    pub fn split<'a>(&mut self, input: &'a [u8]) -> (Cow<'a, [u8]>, Vec<Piece>) {
        let mut pieces = Vec::new();
        let ended_by_escape = self.open.as_ref().is_some_and(|open| open.after_escape)
            && input.first().is_some_and(|byte| *byte != b'\\');
        if ended_by_escape && let Some(open) = self.open.take() {
            pieces.extend(finish(open));
            self.carry = vec![ESC];
        }
        let data: Cow<'a, [u8]> = if self.carry.is_empty() {
            Cow::Borrowed(input)
        } else {
            let mut joined = std::mem::take(&mut self.carry);
            joined.extend_from_slice(input);
            Cow::Owned(joined)
        };
        pieces.extend(self.scan(&data));
        (data, pieces)
    }

    /// The bytes of a sequence still waiting for its end, so another parser can be
    /// brought to the same point.
    pub fn pending(&self) -> Vec<u8> {
        let mut out = self.carry.clone();
        if let Some(open) = self.open.as_ref().filter(|open| !open.dropped) {
            out.extend_from_slice(open.kind.introducer());
            out.extend_from_slice(&open.body);
            if open.after_escape {
                out.push(ESC);
            }
        }
        out
    }

    fn scan(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut index = 0;
        if let Some(open) = self.open.as_mut() {
            match continue_sequence(open, bytes) {
                Some(consumed) => {
                    let open = self
                        .open
                        .take()
                        .expect("an open sequence was just continued");
                    pieces.extend(finish(open));
                    index = consumed;
                }
                None => return pieces,
            }
        }
        let mut text_start = index;
        while let Some(found) = memchr::memchr(ESC, &bytes[index..]) {
            let at = index + found;
            match recognize(&bytes[at..]) {
                Found::Other => index = at + 1,
                Found::Partial => {
                    push_text(&mut pieces, text_start..at);
                    self.carry = bytes[at..].to_vec();
                    return pieces;
                }
                Found::Lifted(piece, len) => {
                    push_text(&mut pieces, text_start..at);
                    pieces.push(piece);
                    index = at + len;
                    text_start = index;
                }
                Found::Kept(piece, len) => {
                    index = at + len;
                    push_text(&mut pieces, text_start..index);
                    pieces.push(piece);
                    text_start = index;
                }
                Found::Open(kind, introducer) => {
                    push_text(&mut pieces, text_start..at);
                    let mut open = Open {
                        kind,
                        body: Vec::new(),
                        dropped: false,
                        refused: false,
                        after_escape: false,
                    };
                    let body_start = at + introducer;
                    match continue_sequence(&mut open, &bytes[body_start..]) {
                        Some(consumed) => {
                            pieces.extend(finish(open));
                            index = body_start + consumed;
                            text_start = index;
                        }
                        None => {
                            self.open = Some(open);
                            return pieces;
                        }
                    }
                }
            }
        }
        push_text(&mut pieces, text_start..bytes.len());
        pieces
    }
}

fn push_text(pieces: &mut Vec<Piece>, range: Range<usize>) {
    if !range.is_empty() {
        pieces.push(Piece::Text(range));
    }
}

/// Appends to the sequence until its terminator; returns how many bytes it used, or
/// `None` when the input ran out first.
fn continue_sequence(open: &mut Open, bytes: &[u8]) -> Option<usize> {
    if open.after_escape {
        if bytes.is_empty() {
            return None;
        }
        open.after_escape = false;
        return Some(1);
    }
    // As in the parser: every string ends at ESC, CAN or SUB, an OSC also at BEL, and a
    // device control string also at the 8-bit ST.
    let stop = memchr::memchr3(ESC, CAN, SUB, bytes).unwrap_or(bytes.len());
    let also = match open.kind {
        Kind::Kitty => None,
        Kind::Iterm => Some(BEL),
        Kind::Sixel | Kind::Status => Some(ST),
    };
    let end = also
        .and_then(|byte| memchr::memchr(byte, &bytes[..stop]))
        .unwrap_or(stop);
    let Some(&last) = bytes.get(end) else {
        append(open, bytes);
        return None;
    };
    append(open, &bytes[..end]);
    match last {
        // CAN and SUB abandon the sequence, then run as text.
        CAN | SUB => {
            open.dropped = true;
            return Some(end);
        }
        BEL | ST => return Some(end + 1),
        _ => {}
    }
    match bytes.get(end + 1) {
        Some(b'\\') => Some(end + 2),
        Some(_) => Some(end),
        None => {
            open.after_escape = true;
            None
        }
    }
}

fn append(open: &mut Open, bytes: &[u8]) {
    if open.dropped || open.refused {
        return;
    }
    if open.body.len() + bytes.len() > open.kind.limit() {
        open.body = Vec::new();
        // A refused request still ends whatever came before it, as its escape would.
        match open.kind {
            Kind::Status => open.refused = true,
            Kind::Kitty | Kind::Iterm | Kind::Sixel => open.dropped = true,
        }
        return;
    }
    open.body.extend_from_slice(bytes);
}

fn finish(open: Open) -> Option<Piece> {
    if open.dropped {
        return None;
    }
    Some(match open.kind {
        Kind::Kitty => Piece::Kitty(open.body),
        Kind::Iterm => Piece::Iterm(open.body),
        Kind::Sixel => Piece::Sixel(open.body),
        Kind::Status => Piece::StatusRequest(open.body),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn scroll_regions_and_resets_are_picked_out_even_when_split() {
        let mut extractor = Extractor::default();
        let (_, pieces) = extractor.split(b"a\x1b[2;");
        assert_eq!(pieces, vec![Piece::Text(0..1)]);
        let (data, pieces) = extractor.split(b"9rb\x1bc\x1b[r");
        assert_eq!(
            pieces,
            vec![
                Piece::Text(0..6),
                Piece::ScrollRegion {
                    top: 2,
                    bottom: Some(9)
                },
                Piece::Text(6..9),
                Piece::Reset,
                Piece::Text(9..12),
                Piece::ScrollRegion {
                    top: 1,
                    bottom: None
                },
            ]
        );
        assert_eq!(&data[..], b"\x1b[2;9rb\x1bc\x1b[r");
    }

    #[test]
    fn other_sequences_ending_in_r_are_left_alone() {
        let mut extractor = Extractor::default();
        let input = b"\x1b[?1;2r\x1b[1;31mred\x1b[2 r";
        let (data, pieces) = extractor.split(input);
        assert_eq!(pieces, vec![Piece::Text(0..input.len())]);
        assert_eq!(&data[..], input);
    }

    use super::*;

    /// Feeds the chunks in order and reassembles what each piece stands for.
    fn run(chunks: &[&[u8]]) -> Vec<String> {
        let mut extractor = Extractor::default();
        let mut out = Vec::new();
        for chunk in chunks {
            let (data, pieces) = extractor.split(chunk);
            for piece in pieces {
                out.push(match piece {
                    Piece::Text(range) => format!("text:{}", String::from_utf8_lossy(&data[range])),
                    Piece::Kitty(body) => format!("kitty:{}", String::from_utf8_lossy(&body)),
                    Piece::Iterm(body) => format!("iterm:{}", String::from_utf8_lossy(&body)),
                    Piece::Sixel(body) => format!("sixel:{}", String::from_utf8_lossy(&body)),
                    Piece::CellSizeQuery => "cell-size?".to_owned(),
                    Piece::DeviceAttributes => "attributes?".to_owned(),
                    Piece::VersionQuery => "version?".to_owned(),
                    Piece::ExtendedCursorQuery => "cursor-page?".to_owned(),
                    Piece::ColorSchemeQuery => "scheme?".to_owned(),
                    Piece::StatusRequest(body) => {
                        format!("status:{}", String::from_utf8_lossy(&body))
                    }
                    Piece::GraphicsAttributes { item, action } => {
                        format!("graphics:{item}:{action}")
                    }
                    Piece::ScrollRegion { top, bottom } => format!("region:{top}:{bottom:?}"),
                    Piece::Reset => "reset".to_owned(),
                    Piece::Rewritten(bytes) => {
                        format!("rewritten:{}", String::from_utf8_lossy(&bytes))
                    }
                });
            }
        }
        out
    }

    #[test]
    fn an_sgr_with_overline_is_rewritten_and_others_are_left_alone() {
        assert_eq!(
            run(&[b"a\x1b[1;31mb\x1b[1;5", b"3mc"]),
            [
                "text:a\x1b[1;31mb",
                "rewritten:\x1b[1m\x1b[?53053h",
                "text:c"
            ]
        );
    }

    #[test]
    fn a_saved_cursor_or_margins_go_to_the_terminal_to_tell_apart() {
        assert_eq!(
            run(&[b"a\x1b[s", b"b\x1b[3;", b"6sc\x1b[?s"]),
            [
                "text:a",
                "rewritten:\x1b[?53069h\x1b[r",
                "text:b",
                "rewritten:\x1b[?53069h\x1b[3;6r",
                "text:c\x1b[?s",
            ]
        );
    }

    #[test]
    fn only_an_sgr_is_read_past_the_introducer_window() {
        let values = ["2"; 33].join(";");
        let long = format!("\x1b[{values}r");
        assert!(long.len() <= MAX_CONTROL_SEQUENCE);
        assert_eq!(
            run(&[long.as_bytes()]),
            [format!("text:{long}")],
            "the parser ignores a region of 33 values, so it is not kept"
        );
    }

    #[test]
    fn image_sequences_are_lifted_out_of_the_text() {
        assert_eq!(
            run(&[b"a\x1b_Ga=T,f=100;QUJD\x1b\\b\x1b]1337;File=inline=1:QUJD\x07c"]),
            [
                "text:a",
                "kitty:a=T,f=100;QUJD",
                "text:b",
                "iterm:inline=1:QUJD",
                "text:c"
            ]
        );
    }

    #[test]
    fn cell_size_queries_are_lifted_out_even_when_split() {
        assert_eq!(
            run(&[b"a\x1b[1", b"6tb"]),
            ["text:a", "cell-size?", "text:b"]
        );
        assert_eq!(run(&[b"\x1b[14t"]), ["text:\x1b[14t"]);
    }

    #[test]
    fn an_escape_ending_a_sequence_at_a_read_boundary_starts_the_next_one() {
        assert_eq!(
            run(&[b"\x1b_Gi=1;AA\x1b", b"[31mred"]),
            ["kitty:i=1;AA", "text:\x1b[31mred"]
        );
        assert_eq!(
            run(&[b"\x1b_Gi=1;AA\x1b", b"\\z"]),
            ["kitty:i=1;AA", "text:z"]
        );
    }

    #[test]
    fn a_half_received_sequence_can_be_handed_to_another_parser() {
        let mut first = Extractor::default();
        first.split(b"text\x1b_Ga=T;QUJ");
        let mut second = Extractor::default();
        second.split(&first.pending());
        let (_, pieces) = second.split(b"D\x1b\\");
        assert_eq!(pieces, [Piece::Kitty(b"a=T;QUJD".to_vec())]);
    }

    #[test]
    fn sixel_images_are_lifted_out_with_their_parameters() {
        assert_eq!(
            run(&[b"a\x1bP0;1;0q\"1;1;2;6#0~~\x1b\\b\x1bPq-\x1b\\"]),
            ["text:a", "sixel:0;1;0q\"1;1;2;6#0~~", "text:b", "sixel:q-"]
        );
    }

    #[test]
    fn other_device_control_strings_stay_in_the_text() {
        let text = b"\x1bP+q544e\x1b\\\x1bP=1s\x1b\\\x1bP1;2|x\x1b\\\x1bP$x\x1b\\";
        assert_eq!(
            run(&[text]),
            [format!("text:{}", String::from_utf8_lossy(text))]
        );
    }

    /// Joins neighbouring text, which splitting a read can divide.
    fn joined(pieces: Vec<String>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for piece in pieces {
            match (out.last_mut(), piece.strip_prefix("text:")) {
                (Some(last), Some(text)) if last.starts_with("text:") => last.push_str(text),
                _ => out.push(piece),
            }
        }
        out
    }

    #[test]
    fn sequences_split_at_any_byte_come_out_the_same() {
        let input: &[u8] =
            b"a\x1b[31mb\x1bP0;1;0q#1;2;100;0;0!3~-@\x1b\\c\x1b_Gi=1;AA\x1b\\d\x1b[c\x1b[?2;1;0Se";
        let whole = joined(run(&[input]));
        assert_eq!(whole.len(), 8, "{whole:?}");
        for at in 0..=input.len() {
            let (first, second) = input.split_at(at);
            assert_eq!(joined(run(&[first, second])), whole, "split at {at}");
        }
        let bytes: Vec<&[u8]> = input.chunks(1).collect();
        assert_eq!(joined(run(&bytes)), whole, "a byte at a time");
    }

    #[test]
    fn device_attribute_queries_are_lifted_out() {
        assert_eq!(
            run(&[b"a\x1b[cb\x1b[0c\x1bZ"]),
            [
                "text:a",
                "attributes?",
                "text:b",
                "attributes?",
                "attributes?"
            ]
        );
        let others = b"\x1b[>c\x1b[1c\x1b[?c\x1b[>0c";
        assert_eq!(
            run(&[others]),
            [format!("text:{}", String::from_utf8_lossy(others))]
        );
    }

    #[test]
    fn version_queries_are_lifted_out() {
        assert_eq!(
            run(&[b"a\x1b[>qb\x1b[>0q"]),
            ["text:a", "version?", "text:b", "version?"]
        );
        let others = b"\x1b[q\x1b[>1q\x1b[>4;1m\x1b[2 q\x1b[?q";
        assert_eq!(
            run(&[others]),
            [format!("text:{}", String::from_utf8_lossy(others))]
        );
    }

    #[test]
    fn status_requests_are_lifted_out_whole() {
        assert_eq!(
            run(&[b"a\x1bP$qm\x1b\\b\x1bP$q q\x9cc"]),
            ["text:a", "status:m", "text:b", "status: q", "text:c"]
        );
        assert_eq!(
            run(&[b"\x1bP", b"$", b"q\"p", b"\x1b", b"\\"]),
            ["status:\"p"]
        );
        let long = [&b"\x1bP$q"[..], &[b'x'; 100], b"\x1b\\after"].concat();
        assert_eq!(
            run(&[&long]),
            ["status:", "text:after"],
            "too long to be real, so it is refused unread"
        );
        assert_eq!(run(&[b"\x1bPq#1~\x1b\\"]), ["sixel:q#1~"]);
    }

    #[test]
    fn extended_cursor_queries_are_lifted_out() {
        assert_eq!(run(&[b"a\x1b[?6nb"]), ["text:a", "cursor-page?", "text:b"]);
        let others = b"\x1b[6n\x1b[?5n\x1b[?6;1n";
        assert_eq!(
            run(&[others]),
            [format!("text:{}", String::from_utf8_lossy(others))]
        );
    }

    #[test]
    fn device_attributes_are_lifted_however_the_parser_would_read_them() {
        assert_eq!(
            run(&[b"\x1b[00c\x1b[;c\x1b[0;1c\x1b[0:1c"]),
            ["attributes?"; 4]
        );
    }

    #[test]
    fn cancel_and_substitute_abandon_a_sequence_as_the_parser_does() {
        assert_eq!(
            run(&[b"a\x1bPq#1~\x18hello\x1b[0m"]),
            ["text:a", "text:\x18hello\x1b[0m"]
        );
        assert_eq!(run(&[b"\x1b_Gi=1;AA", b"\x1aZ"]), ["text:\x1aZ"]);
        assert_eq!(run(&[b"\x1b]1337;File=inline=1:QUJD\x18x"]), ["text:\x18x"]);
        assert_eq!(
            run(&[b"\x1bPq#1~\x9cafter\x1b_Ga;\x9c\x1b\\"]),
            ["sixel:q#1~", "text:after", "kitty:a;\u{fffd}"]
        );
    }

    #[test]
    fn graphics_attribute_queries_need_an_item_and_an_action() {
        assert_eq!(
            run(&[b"\x1b[?1;1S\x1b[?2;1;0S\x1b[?2;4S"]),
            ["graphics:1:1", "graphics:2:1", "graphics:2:4"]
        );
        let others = b"\x1b[?1S\x1b[1;1S\x1b[?1;1h";
        assert_eq!(
            run(&[others]),
            [format!("text:{}", String::from_utf8_lossy(others))]
        );
    }

    #[test]
    fn other_escapes_stay_in_the_text() {
        let text = b"\x1b[31mred\x1b]0;title\x07\x1b_Xother\x1b\\";
        assert_eq!(
            run(&[text]),
            [format!("text:{}", String::from_utf8_lossy(text))]
        );
    }

    #[test]
    fn sequences_split_across_reads_are_joined() {
        assert_eq!(
            run(&[b"x\x1b", b"_Gi=1;AA", b"AA\x1b", b"\\y"]),
            ["text:x", "kitty:i=1;AAAA", "text:y"]
        );
        assert_eq!(
            run(&[b"x\x1b]13", b"37;File=inline=1:Zg==\x1b\\"]),
            ["text:x", "iterm:inline=1:Zg=="]
        );
        assert_eq!(
            run(&[b"x\x1b]13", b"1;y\x07"]),
            ["text:x", "text:\x1b]131;y\x07"]
        );
    }
}
