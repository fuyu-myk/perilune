//! Plain-text capture of one command's output, tolerant of progress bars that
//! redraw a line with carriage returns.

use std::collections::VecDeque;

use alacritty_terminal::vte::{Params, Parser, Perform};

const MAX_LINES: usize = 5_000;
const MAX_LINE_CHARS: usize = 1024;

#[derive(Default)]
pub struct OutputCapture {
    parser: Parser,
    text: CapturedText,
}

impl OutputCapture {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.text, bytes);
    }

    pub fn finish(self) -> String {
        self.text.into_string()
    }
}

#[derive(Default)]
struct CapturedText {
    lines: VecDeque<Vec<char>>,
    current: Vec<char>,
    column: usize,
}

impl CapturedText {
    fn into_string(mut self) -> String {
        let last = std::mem::take(&mut self.current);
        if !last.is_empty() {
            self.lines.push_back(last);
        }
        let mut lines: Vec<String> = self
            .lines
            .into_iter()
            .map(|line| line.into_iter().collect::<String>())
            .collect();
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        lines
            .iter()
            .map(|line| line.trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn newline(&mut self) {
        self.lines.push_back(std::mem::take(&mut self.current));
        self.column = 0;
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
    }
}

impl Perform for CapturedText {
    fn print(&mut self, c: char) {
        if self.column >= MAX_LINE_CHARS {
            return;
        }
        if self.column < self.current.len() {
            self.current[self.column] = c;
        } else {
            self.current.resize(self.column, ' ');
            self.current.push(c);
        }
        self.column += 1;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.column = 0,
            0x08 => self.column = self.column.saturating_sub(1),
            b'\t' => {
                let next_stop = (self.column / 8 + 1) * 8;
                while self.column < next_stop.min(MAX_LINE_CHARS) {
                    self.print(' ');
                }
                self.column = next_stop;
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, _: &[u8], _: bool, action: char) {
        let first = params
            .iter()
            .next()
            .and_then(|param| param.first().copied())
            .unwrap_or(0);
        match action {
            'K' if first == 0 => self.current.truncate(self.column),
            'K' if first == 2 => self.current.clear(),
            'G' => self.column = usize::from(first.max(1)) - 1,
            'C' => self.column += usize::from(first.max(1)),
            'D' => self.column = self.column.saturating_sub(usize::from(first.max(1))),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(bytes: &[u8]) -> String {
        let mut capture = OutputCapture::default();
        capture.feed(bytes);
        capture.finish()
    }

    #[test]
    fn strips_colors_and_keeps_lines() {
        assert_eq!(capture(b"\x1b[32mok\x1b[0m\r\nsecond\r\n"), "ok\nsecond");
    }

    #[test]
    fn progress_bars_keep_their_final_state() {
        assert_eq!(capture(b"10%\r50%\r100% done\n"), "100% done");
        assert_eq!(capture(b"downloading...\r\x1b[Kfinished\n"), "finished");
    }

    #[test]
    fn titles_and_hyperlinks_do_not_leak_into_text() {
        assert_eq!(
            capture(b"\x1b]0;title\x07\x1b]8;;https://x\x07link\x1b]8;;\x07\n"),
            "link"
        );
    }

    #[test]
    fn a_tab_after_an_overlong_line_terminates() {
        let mut long = vec![b'x'; MAX_LINE_CHARS + 10];
        long.extend_from_slice(b"\tafter\n");
        assert_eq!(capture(&long).chars().count(), MAX_LINE_CHARS);
    }

    #[test]
    fn tabs_expand_to_stops() {
        assert_eq!(capture(b"a\tb\n"), "a       b");
    }

    #[test]
    fn line_count_is_bounded() {
        let many: Vec<u8> = (0..MAX_LINES + 50)
            .flat_map(|i| format!("{i}\n").into_bytes())
            .collect();
        let text = capture(&many);
        assert_eq!(text.lines().count(), MAX_LINES);
        assert!(text.ends_with(&(MAX_LINES + 49).to_string()));
    }
}
