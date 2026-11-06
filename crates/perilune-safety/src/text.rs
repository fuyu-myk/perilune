//! Text that came from somewhere untrusted (branch names, directory names,
//! history, pastes) made safe to show in a terminal.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenKind {
    Escape,
    Control,
    ZeroWidth,
    Bidi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden {
    pub byte_offset: usize,
    pub kind: HiddenKind,
    pub ch: char,
}

pub fn classify(c: char) -> Option<HiddenKind> {
    match c {
        '\u{1b}' => Some(HiddenKind::Escape),
        '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{180e}' => {
            Some(HiddenKind::ZeroWidth)
        }
        '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{061c}' => Some(HiddenKind::Bidi),
        c if c.is_control() => Some(HiddenKind::Control),
        _ => None,
    }
}

/// Every character that would not render as itself, ignoring ordinary newlines and tabs.
pub fn find_hidden(text: &str) -> Vec<Hidden> {
    text.char_indices()
        .filter(|(_, c)| !matches!(c, '\n' | '\t'))
        .filter_map(|(byte_offset, ch)| {
            classify(ch).map(|kind| Hidden {
                byte_offset,
                kind,
                ch,
            })
        })
        .collect()
}

/// Removes escape sequences and every hidden character, for prompt segments and titles.
pub fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            skip_escape_sequence(&mut chars);
        } else if classify(c).is_none() {
            out.push(c);
        }
    }
    out
}

fn skip_escape_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        Some('[') => {
            for c in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    break;
                }
            }
        }
        Some(']' | 'P' | '_' | '^') => {
            while let Some(c) = chars.next() {
                if c == '\u{7}' {
                    break;
                }
                if c == '\u{1b}' {
                    chars.next_if_eq(&'\\');
                    break;
                }
            }
        }
        _ => {}
    }
}

/// Replaces hidden characters with visible markers, so a reader sees exactly what is there.
pub fn reveal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match (c, classify(c)) {
            ('\n' | '\t', _) | (_, None) => out.push(c),
            ('\u{7f}', _) => out.push('␡'),
            (c, Some(HiddenKind::Escape | HiddenKind::Control)) if (c as u32) < 0x20 => {
                out.push(char::from_u32(0x2400 + c as u32).expect("control pictures exist for C0"));
            }
            (c, Some(_)) => out.push_str(&format!("⟨U+{:04X}⟩", c as u32)),
        }
    }
    out
}

/// Like [`reveal`], but a single line: newlines and tabs become markers too.
pub fn reveal_line(text: &str) -> String {
    reveal(text).replace('\n', "␤").replace('\t', "␉")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_removes_sequences_and_hidden_characters() {
        assert_eq!(strip("main\x1b]0;pwned\x07\x1b[31m!\u{202e}x"), "main!x");
        assert_eq!(strip("a\x1bPq#0\x1b\\b"), "ab");
        assert_eq!(strip("zero\u{200b}width"), "zerowidth");
        assert_eq!(strip("plain ✓ 中文"), "plain ✓ 中文");
    }

    #[test]
    fn reveal_marks_what_strip_would_hide() {
        assert_eq!(reveal("rm\x1b[2J"), "rm␛[2J");
        assert_eq!(reveal("ok\u{202e}"), "ok⟨U+202E⟩");
        assert_eq!(reveal("a\nb"), "a\nb");
        assert_eq!(reveal_line("a\nb\tc\x7f"), "a␤b␉c␡");
    }

    #[test]
    fn hidden_characters_are_located() {
        let found = find_hidden("ls\u{200b} \x1b");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].kind, HiddenKind::ZeroWidth);
        assert_eq!(found[1].kind, HiddenKind::Escape);
        assert!(find_hidden("line one\nline\ttwo").is_empty());
    }
}
