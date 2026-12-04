//! Separates image escape sequences from the rest of a program's output, since the
//! parser that draws text discards them, along with the few sequences whose effect the
//! terminal keeps to itself and a snapshot needs to repeat.

use std::borrow::Cow;
use std::ops::Range;

use alacritty_terminal::term::{MARGINS_FOLLOW, OVERLINE};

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
    // Past the window kept for the rest, only what the screen follows is read: an SGR,
    // which may hold an overline, a scroll region, margins, and private modes, which may
    // name Perilune's own.
    let followed = matches!(
        (prefix, rest[end]),
        (None, b'm' | b'r' | b's') | (Some(b'?'), b'h' | b'l')
    );
    if end >= MAX_INTRODUCER && !followed {
        return Found::Other;
    }
    let params = &rest[start..end];
    if crate::overline::parser_ignores(params) {
        return Found::Other;
    }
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
        // Perilune's own modes carry what the parser drops, so a program's are left out.
        (Some(b'?'), action @ (b'h' | b'l')) => match without_own_modes(params, action) {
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

/// `CSI ? <params> <action>` without Perilune's own modes, or `None` when it names none.
fn without_own_modes(params: &[u8], action: u8) -> Option<Vec<u8>> {
    let own = |group: &&[u8]| matches!(first_value(group), OVERLINE | MARGINS_FOLLOW);
    let groups: Vec<&[u8]> = params.split(|byte| *byte == b';').collect();
    if !groups.iter().any(own) {
        return None;
    }
    let kept: Vec<&[u8]> = groups.into_iter().filter(|group| !own(group)).collect();
    if kept.is_empty() {
        return Some(Vec::new());
    }
    let mut bytes = b"\x1b[?".to_vec();
    bytes.extend_from_slice(&kept.join(&b';'));
    bytes.push(action);
    Some(bytes)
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
mod tests;
