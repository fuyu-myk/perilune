//! Output relayed to another terminal, minus requests to read that terminal's clipboard.
//! Answered, such a request would arrive as input to the program that asked.

const PREFIX: &[u8] = b"\x1b]52;";
const MAX_PENDING: usize = 64 * 1024;
const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;

#[derive(Debug, Default)]
pub struct ClipboardReadFilter {
    pending: Vec<u8>,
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
            let reads_clipboard =
                payload.splitn(2, |byte| *byte == b';').nth(1) == Some(b"?".as_slice());
            if !reads_clipboard {
                out.extend_from_slice(&rest[..PREFIX.len() + sequence_len]);
            }
            index += PREFIX.len() + sequence_len;
        }
        out
    }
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
