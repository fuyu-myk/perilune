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
            let mut fields = payload.splitn(2, |byte| *byte == b';');
            let selection = fields.next().unwrap_or_default();
            if fields.next() == Some(b"?".as_slice()) {
                let ended_by_bell = rest[PREFIX.len() + payload_len] == BEL;
                self.refused.push(empty_answer(selection, ended_by_bell));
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

/// An empty clipboard for `selection`, ended as the read was.
fn empty_answer(selection: &[u8], ended_by_bell: bool) -> Vec<u8> {
    let mut answer = PREFIX.to_vec();
    answer.extend_from_slice(selection);
    answer.push(b';');
    answer.extend_from_slice(if ended_by_bell { b"\x07" } else { b"\x1b\\" });
    answer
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
