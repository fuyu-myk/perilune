//! Output relayed to another terminal, minus requests to read that terminal's clipboard,
//! which would let a program read it without Perilune asking. Each is answered as an
//! empty clipboard instead, so the program does not wait.

const PREFIX: &[u8] = b"\x1b]52;";
const MAX_PENDING: usize = 64 * 1024;
const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;

#[derive(Debug, Default)]
pub struct ClipboardReadFilter {
    pending: Vec<u8>,
    refused: Vec<Vec<u8>>,
}

impl ClipboardReadFilter {
    /// Returns the bytes safe to forward now; an unfinished sequence waits for more input.
    pub fn filter(&mut self, input: &[u8]) -> Vec<u8> {
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(input);
        let mut out = Vec::with_capacity(data.len());
        let mut index = 0;
        while index < data.len() {
            let rest = &data[index..];
            if rest[0] != ESC {
                out.push(rest[0]);
                index += 1;
                continue;
            }
            if rest.len() < PREFIX.len() && PREFIX.starts_with(rest) {
                self.pending = rest.to_vec();
                break;
            }
            if !rest.starts_with(PREFIX) {
                out.push(ESC);
                index += 1;
                continue;
            }
            let Some((payload_len, sequence_len)) = terminator(&rest[PREFIX.len()..]) else {
                if rest.len() > MAX_PENDING {
                    out.extend_from_slice(rest);
                } else {
                    self.pending = rest.to_vec();
                }
                break;
            };
            let payload = &rest[PREFIX.len()..PREFIX.len() + payload_len];
            let mut fields = payload.split(|byte| *byte == b';');
            let selection = fields.next().unwrap_or_default();
            let data = fields.next();
            // Kept from the other terminal whenever it could take it for a read; answered
            // only where Perilune's own screen reads one.
            if data.is_some_and(|data| data.starts_with(b"?")) {
                let ended_by_bell = rest[PREFIX.len() + payload_len] == BEL;
                if data == Some(b"?".as_slice()) {
                    self.refused.extend(empty_answer(selection, ended_by_bell));
                }
            } else {
                out.extend_from_slice(&rest[..PREFIX.len() + sequence_len]);
            }
            index += PREFIX.len() + sequence_len;
        }
        out
    }
}

impl ClipboardReadFilter {
    /// The answers to the reads taken out since last asked, to send the program.
    pub fn take_refused(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.refused)
    }
}

/// An empty clipboard, ended as the read was, for a read Perilune's own screen answers:
/// one whose selection starts with `c`, `p` or `s`, or is empty, meaning `c`. Nothing the
/// program wrote is repeated back, as the answer is typed into the session.
fn empty_answer(selection: &[u8], ended_by_bell: bool) -> Option<Vec<u8>> {
    let selection = match selection.first() {
        None => b'c',
        Some(&byte @ (b'c' | b'p' | b's')) => byte,
        Some(_) => return None,
    };
    let mut answer = PREFIX.to_vec();
    answer.push(selection);
    answer.push(b';');
    answer.extend_from_slice(if ended_by_bell { b"\x07" } else { b"\x1b\\" });
    Some(answer)
}

/// Length of the payload and of payload plus terminator, once one has arrived.
fn terminator(bytes: &[u8]) -> Option<(usize, usize)> {
    for (index, byte) in bytes.iter().enumerate() {
        match *byte {
            BEL => return Some((index, index + 1)),
            ESC => {
                return match bytes.get(index + 1) {
                    Some(b'\\') => Some((index, index + 2)),
                    Some(_) => Some((index, index + 1)),
                    None => None,
                };
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> Vec<u8> {
        let mut filter = ClipboardReadFilter::default();
        chunks
            .iter()
            .flat_map(|chunk| filter.filter(chunk))
            .collect()
    }

    #[test]
    fn clipboard_reads_are_dropped_and_writes_kept() {
        assert_eq!(run(&[b"a\x1b]52;c;?\x07b"]), b"ab");
        assert_eq!(run(&[b"a\x1b]52;c;aGk=\x1b\\b"]), b"a\x1b]52;c;aGk=\x1b\\b");
    }

    #[test]
    fn a_read_is_answered_only_for_a_selection_perilune_answers() {
        let mut filter = ClipboardReadFilter::default();
        let taken =
            filter.filter(b"\x1b]52;\rtouch /tmp/pwned\r;?\x07\x1b]52;;?\x07\x1b]52;sc;?\x1b\\x");
        assert_eq!(taken, b"x", "none goes on");
        assert_eq!(
            filter.take_refused(),
            [b"\x1b]52;c;\x07".to_vec(), b"\x1b]52;s;\x1b\\".to_vec()],
            "the selection named is never repeated back"
        );
    }

    #[test]
    fn anything_a_terminal_could_take_for_a_read_stays_here() {
        let mut filter = ClipboardReadFilter::default();
        assert_eq!(filter.filter(b"\x1b]52;c;?;x\x07\x1b]52;c;?x\x07y"), b"y");
        assert_eq!(
            filter.take_refused(),
            [b"\x1b]52;c;\x07".to_vec()],
            "only what the parser reads as a read is answered"
        );
    }

    #[test]
    fn each_read_taken_out_is_answered_empty_ended_as_it_was() {
        let mut filter = ClipboardReadFilter::default();
        assert_eq!(
            filter.filter(b"\x1b]52;c;?\x07\x1b]52;c;aGk=\x07\x1b]52;p;?\x1b\\"),
            b"\x1b]52;c;aGk=\x07"
        );
        assert_eq!(
            filter.take_refused(),
            [b"\x1b]52;c;\x07".to_vec(), b"\x1b]52;p;\x1b\\".to_vec()]
        );
        assert!(filter.take_refused().is_empty());
    }

    #[test]
    fn sequences_split_across_chunks_are_handled() {
        assert_eq!(run(&[b"x\x1b]5", b"2;c;", b"?\x1b", b"\\y"]), b"xy");
        assert_eq!(run(&[b"x\x1b", b"[31mred"]), b"x\x1b[31mred");
    }

    #[test]
    fn other_escape_sequences_pass_through() {
        let text = b"\x1b]0;title\x07\x1b[2J\x1b]8;;https://x\x1b\\link";
        assert_eq!(run(&[text]), text);
    }
}
