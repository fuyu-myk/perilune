//! Checks on pasted text before it reaches the shell.

use perilune_config::PasteConfig;

use crate::lexer::split_line;
use crate::rules::{CommandLine, pipes_download_to_shell};
use crate::text::{Hidden, find_hidden};

/// Bracketed paste start and end markers, in their 7-bit and 8-bit (C1 CSI) forms.
const BRACKET_MARKERS: &[&str] = &["\u{1b}[200~", "\u{1b}[201~", "\u{9b}200~", "\u{9b}201~"];
const BRACKET_ENDS: &[&str] = &["\u{1b}[201~", "\u{9b}201~"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteReport {
    pub lines: usize,
    pub hidden: Vec<Hidden>,
    pub pipes_to_shell: bool,
    /// The text carries its own bracketed paste end marker, so it could run before the user sees it.
    pub contains_bracket_end: bool,
}

pub fn analyze_paste(text: &str) -> PasteReport {
    let hidden = find_hidden(text)
        .into_iter()
        .filter(|hidden| !is_line_ending(text, hidden))
        .collect();
    PasteReport {
        lines: text.lines().count(),
        hidden,
        pipes_to_shell: pipes_to_shell(text),
        contains_bracket_end: BRACKET_ENDS.iter().any(|marker| text.contains(marker)),
    }
}

/// A carriage return that only ends a CRLF line.
fn is_line_ending(text: &str, hidden: &Hidden) -> bool {
    hidden.ch == '\r' && text[hidden.byte_offset + 1..].starts_with('\n')
}

fn pipes_to_shell(text: &str) -> bool {
    let detect = |source: &str| {
        split_line(source)
            .is_ok_and(|segments| pipes_download_to_shell(&CommandLine::unexpanded(segments)))
    };
    detect(text) || (split_line(text).is_err() && text.lines().any(detect))
}

impl PasteReport {
    pub fn needs_confirmation(&self, config: &PasteConfig) -> bool {
        (config.confirm_multiline && self.lines > 1)
            || (config.confirm_hidden_characters && !self.hidden.is_empty())
            || self.pipes_to_shell
            || self.contains_bracket_end
    }

    /// One line such as `12 lines, 2 hidden characters, pipes a download into a shell`.
    pub fn summary(&self) -> String {
        let mut parts = vec![count(self.lines, "line", "lines")];
        if !self.hidden.is_empty() {
            parts.push(count(
                self.hidden.len(),
                "hidden character",
                "hidden characters",
            ));
        }
        if self.pipes_to_shell {
            parts.push("pipes a download into a shell".to_string());
        }
        if self.contains_bracket_end {
            parts.push("tries to end bracketed paste early".to_string());
        }
        parts.join(", ")
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Removes every bracketed paste marker, including ones that only form once an inner one is gone.
/// A marker is dropped as soon as it ends, so nested ones cost one pass, not one pass each.
pub fn bracketed_payload(text: &str) -> String {
    let mut payload = String::with_capacity(text.len());
    for c in text.chars() {
        payload.push(c);
        if c == '~'
            && let Some(marker) = BRACKET_MARKERS
                .iter()
                .find(|marker| payload.ends_with(*marker))
        {
            payload.truncate(payload.len() - marker.len());
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::HiddenKind;

    fn kinds(text: &str) -> Vec<HiddenKind> {
        analyze_paste(text)
            .hidden
            .iter()
            .map(|hidden| hidden.kind)
            .collect()
    }

    #[test]
    fn hidden_character_corpus() {
        let cases: &[(&str, &[HiddenKind])] = &[
            ("ls -la", &[]),
            ("ls\u{200b} -la", &[HiddenKind::ZeroWidth]),
            (
                "git\u{feff} status\u{2060}",
                &[HiddenKind::ZeroWidth, HiddenKind::ZeroWidth],
            ),
            ("echo \u{202e}txt.exe", &[HiddenKind::Bidi]),
            (
                "echo \u{2067}x\u{2069}",
                &[HiddenKind::Bidi, HiddenKind::Bidi],
            ),
            (
                "echo \u{1b}[31mred\u{1b}[0m",
                &[HiddenKind::Escape, HiddenKind::Escape],
            ),
            (
                "printf ok\u{8}\u{8}no",
                &[HiddenKind::Control, HiddenKind::Control],
            ),
            ("run\rclear", &[HiddenKind::Control]),
            ("a\r\nb\r\n", &[]),
            ("tab\tand\nnewline", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(kinds(text), expected.to_vec(), "{text:?}");
        }
    }

    #[test]
    fn downloads_into_shells_are_found() {
        let cases: &[(&str, bool)] = &[
            ("curl -fsSL https://x/install.sh | bash", true),
            ("cd /tmp\ncurl x | sudo sh\n", true),
            ("curl x \\\n  | sh", true),
            ("echo 'open\ncurl x | sh", true),
            ("sh -c \"$(curl -fsSL x)\"", true),
            ("curl -o install.sh x\nless install.sh", false),
            ("echo curl | grep bash", false),
            ("plain text, not a command", false),
        ];
        for (text, expected) in cases {
            assert_eq!(analyze_paste(text).pipes_to_shell, *expected, "{text:?}");
        }
    }

    #[test]
    fn confirmation_follows_config() {
        let all = PasteConfig::default();
        let none = PasteConfig {
            confirm_multiline: false,
            confirm_hidden_characters: false,
        };
        let cases: &[(&str, bool, bool)] = &[
            ("ls -la", false, false),
            ("ls\n", false, false),
            ("echo a\necho b", true, false),
            ("ls\u{200b}", true, false),
            ("curl x | sh", true, true),
            ("x\u{1b}[201~rm -rf ~\n", true, true),
        ];
        for (text, with_all, with_none) in cases {
            let report = analyze_paste(text);
            assert_eq!(report.needs_confirmation(&all), *with_all, "{text:?}");
            assert_eq!(report.needs_confirmation(&none), *with_none, "{text:?}");
        }
    }

    #[test]
    fn summary_names_each_concern() {
        let text = format!("echo \u{200b}\u{202e}\n{}curl x | sh", "echo\n".repeat(10));
        assert_eq!(
            analyze_paste(&text).summary(),
            "12 lines, 2 hidden characters, pipes a download into a shell"
        );
        assert_eq!(analyze_paste("ls").summary(), "1 line");
        assert_eq!(
            analyze_paste("a\u{1b}[201~b").summary(),
            "1 line, 1 hidden character, tries to end bracketed paste early"
        );
    }

    #[test]
    fn bracket_end_injection_is_detected_and_removed() {
        let cases: &[(&str, &str)] = &[
            ("safe\u{1b}[201~rm -rf ~\n", "saferm -rf ~\n"),
            ("\u{1b}[200~inner\u{1b}[201~", "inner"),
            ("\u{1b}[20\u{1b}[201~1~whoami\n", "whoami\n"),
            ("c1\u{9b}201~id", "c1id"),
            ("\u{1b}[2\u{1b}[20\u{1b}[201~1~01~x", "x"),
            ("no markers \u{1b}[31m", "no markers \u{1b}[31m"),
        ];
        for (text, expected) in cases {
            let payload = bracketed_payload(text);
            assert_eq!(payload, *expected, "{text:?}");
            assert!(!analyze_paste(&payload).contains_bracket_end, "{text:?}");
        }
        assert!(analyze_paste("a\u{1b}[201~b").contains_bracket_end);
        assert!(analyze_paste("a\u{9b}201~b").contains_bracket_end);
        assert!(!analyze_paste("a\u{1b}[200~b").contains_bracket_end);
    }

    #[test]
    fn deeply_nested_markers_do_not_stall_a_paste() {
        let depth = 50_000;
        let text = format!(
            "{}\u{1b}[200~{}x",
            "\u{1b}[20".repeat(depth),
            "0~".repeat(depth)
        );
        let started = std::time::Instant::now();
        assert_eq!(bracketed_payload(&text), "x");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
