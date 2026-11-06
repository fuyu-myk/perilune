//! Separates image escape sequences from the rest of a program's output, since the
//! parser that draws text discards them.

use std::borrow::Cow;
use std::ops::Range;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const KITTY: &[u8] = b"\x1b_G";
const ITERM_FILE: &[u8] = b"\x1b]1337;File=";
/// Asks for the cell size in pixels, which image programs use to size their output.
const CELL_SIZE_QUERY: &[u8] = b"\x1b[16t";
/// One escape may carry a whole image; longer ones are dropped.
const MAX_SEQUENCE: usize = 48 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Piece {
    Text(Range<usize>),
    /// Everything after `ESC _ G`, up to the terminator.
    Kitty(Vec<u8>),
    /// Everything after `ESC ] 1337;File=`, up to the terminator.
    Iterm(Vec<u8>),
    CellSizeQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Kitty,
    Iterm,
}

#[derive(Debug)]
struct Open {
    kind: Kind,
    body: Vec<u8>,
    oversized: bool,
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
        if let Some(open) = self.open.as_ref().filter(|open| !open.oversized) {
            out.extend_from_slice(match open.kind {
                Kind::Kitty => KITTY,
                Kind::Iterm => ITERM_FILE,
            });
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
        while let Some(found) = bytes[index..].iter().position(|byte| *byte == ESC) {
            let at = index + found;
            let rest = &bytes[at..];
            let (kind, introducer) = if rest.starts_with(KITTY) {
                (Kind::Kitty, KITTY.len())
            } else if rest.starts_with(ITERM_FILE) {
                (Kind::Iterm, ITERM_FILE.len())
            } else if rest.starts_with(CELL_SIZE_QUERY) {
                push_text(&mut pieces, text_start..at);
                pieces.push(Piece::CellSizeQuery);
                index = at + CELL_SIZE_QUERY.len();
                text_start = index;
                continue;
            } else if [KITTY, ITERM_FILE, CELL_SIZE_QUERY]
                .iter()
                .any(|pattern| pattern.starts_with(rest))
            {
                push_text(&mut pieces, text_start..at);
                self.carry = rest.to_vec();
                return pieces;
            } else {
                index = at + 1;
                continue;
            };
            push_text(&mut pieces, text_start..at);
            let mut open = Open {
                kind,
                body: Vec::new(),
                oversized: false,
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
    let end = bytes
        .iter()
        .position(|byte| *byte == ESC || (open.kind == Kind::Iterm && *byte == BEL));
    let Some(end) = end else {
        append(open, bytes);
        return None;
    };
    append(open, &bytes[..end]);
    if bytes[end] == BEL {
        return Some(end + 1);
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
    if open.body.len() + bytes.len() > MAX_SEQUENCE {
        open.oversized = true;
        open.body = Vec::new();
    }
    if !open.oversized {
        open.body.extend_from_slice(bytes);
    }
}

fn finish(open: Open) -> Option<Piece> {
    if open.oversized {
        return None;
    }
    Some(match open.kind {
        Kind::Kitty => Piece::Kitty(open.body),
        Kind::Iterm => Piece::Iterm(open.body),
    })
}

#[cfg(test)]
mod tests {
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
                    Piece::CellSizeQuery => "cell-size?".to_owned(),
                });
            }
        }
        out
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
