//! Art drawn beside the summary, checked so pasted text cannot hide, reorder or move output.

use std::fmt;

use perilune_safety::text::{HiddenKind, classify};
use unicode_width::UnicodeWidthStr;

pub const MAX_LINES: usize = 40;
pub const MAX_COLUMNS: usize = 80;

/// The moon drawn when `fetch.art` is empty.
pub const MOON: &str = "      ⣀⣤⠴⠶⠶⠶⠶⠦⣤⣀
   ⢀⡴⠛⠁        ⠈⠛⢦⡀
  ⣴⠋ ⢀⣤⣤⣄         ⠙⣦
 ⣼⠁  ⣿⠁ ⢹⡇    ⣶⠛⢳⡄ ⠈⣧
⢰⡇   ⠙⠷⠶⠞⠁    ⠻⠶⠾⠃  ⢸⡆
⢸⡇         ⢀⣀⣀⡀     ⢸⡇
⠸⡇   ⢀⣀⡀  ⢰⡟⠉⠉⠻⣦    ⢸⠇
 ⢻⡀ ⢰⣏⠉⣿  ⠸⣇⡀ ⣠⡟   ⢀⡟
  ⠻⣄ ⠙⠛⠁   ⠉⠛⠛⠉   ⣠⠟
   ⠈⠳⣤⡀        ⢀⣤⠞⠁
      ⠉⠛⠲⠶⠶⠶⠶⠖⠛⠉";

/// Art that is safe to print: one entry per row, trailing whitespace removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Art {
    pub lines: Vec<String>,
    /// Width of the widest row in terminal cells.
    pub width: usize,
}

impl Art {
    pub fn moon() -> Art {
        check(MOON).expect("the built-in moon passes its own check")
    }
}

/// Something in the art that would not print as itself. Lines and columns count from 1,
/// and columns count characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtIssue {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ArtIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

/// Accepts plain ASCII or Unicode art of at most [`MAX_LINES`] by [`MAX_COLUMNS`] cells.
/// Every character that is invisible, moves the cursor or changes text direction is
/// reported, in reading order.
pub fn check(text: &str) -> Result<Art, Vec<ArtIssue>> {
    let mut issues = Vec::new();
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .enumerate()
        .map(|(index, line)| {
            issues.extend(hidden_characters(index + 1, line));
            line.trim_end().to_owned()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    for (index, line) in lines.iter().enumerate() {
        if let Some(column) = column_past_limit(line) {
            issues.push(ArtIssue {
                line: index + 1,
                column,
                message: format!(
                    "this line is {} columns wide; the limit is {MAX_COLUMNS}",
                    line.width()
                ),
            });
        }
    }
    if lines.len() > MAX_LINES {
        issues.push(ArtIssue {
            line: MAX_LINES + 1,
            column: 1,
            message: format!(
                "art is {} lines tall; the limit is {MAX_LINES}",
                lines.len()
            ),
        });
    }
    if !issues.is_empty() {
        issues.sort_by_key(|issue| (issue.line, issue.column));
        return Err(issues);
    }
    let width = lines.iter().map(|line| line.width()).max().unwrap_or(0);
    Ok(Art { lines, width })
}

fn hidden_characters(line: usize, text: &str) -> impl Iterator<Item = ArtIssue> + '_ {
    text.chars().enumerate().filter_map(move |(index, ch)| {
        describe(ch).map(|reason| ArtIssue {
            line,
            column: index + 1,
            message: format!("U+{:04X} {reason}", u32::from(ch)),
        })
    })
}

fn describe(ch: char) -> Option<&'static str> {
    if ch == '\t' {
        return Some("is a tab, which has no fixed width; use spaces");
    }
    match classify(ch) {
        Some(HiddenKind::Escape) => Some("starts an escape sequence"),
        Some(HiddenKind::Control) => Some("is a control character"),
        Some(HiddenKind::ZeroWidth) => Some("is a zero-width character"),
        Some(HiddenKind::Bidi) => Some("changes text direction"),
        None => match ch {
            '\u{2028}' | '\u{2029}' => Some("breaks the line"),
            '\u{00ad}'
            | '\u{034f}'
            | '\u{115f}'
            | '\u{1160}'
            | '\u{2061}'..='\u{2064}'
            | '\u{3164}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}' => Some("is invisible"),
            _ => None,
        },
    }
}

/// The column of the first character that ends past [`MAX_COLUMNS`] cells. Prefixes are
/// measured whole, since sequences such as an emoji with a variation selector are wider
/// than their characters added up.
fn column_past_limit(line: &str) -> Option<usize> {
    if line.width() <= MAX_COLUMNS {
        return None;
    }
    line.char_indices()
        .position(|(offset, ch)| line[..offset + ch.len_utf8()].width() > MAX_COLUMNS)
        .map(|index| index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issues(text: &str) -> Vec<String> {
        check(text)
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn plain_art_is_trimmed_and_measured() {
        let art = check("  /\\  \n /  \\   \n").unwrap();
        assert_eq!(art.lines, ["  /\\", " /  \\"]);
        assert_eq!(art.width, 5);
        assert_eq!(check("").unwrap().lines, Vec::<String>::new());
    }

    #[test]
    fn crlf_line_endings_are_accepted() {
        assert_eq!(check("ab\r\ncd\r\n").unwrap().lines, ["ab", "cd"]);
    }

    #[test]
    fn leading_blank_rows_are_kept_and_trailing_ones_dropped() {
        assert_eq!(check("\n x\n\n\n").unwrap().lines, ["", " x"]);
    }

    #[test]
    fn braille_is_one_cell_and_wide_characters_two() {
        assert_eq!(check("⣿⣿⣿").unwrap().width, 3);
        assert_eq!(check("月が").unwrap().width, 4);
        assert_eq!(check("a\n月月月\nbb").unwrap().width, 6);
    }

    #[test]
    fn control_characters_and_escapes_are_rejected() {
        assert_eq!(
            issues("ok\nred\x1b[31m\nbell\x07"),
            [
                "line 2, column 4: U+001B starts an escape sequence",
                "line 3, column 5: U+0007 is a control character",
            ]
        );
        assert_eq!(
            issues("a\rb"),
            ["line 1, column 2: U+000D is a control character"]
        );
    }

    #[test]
    fn tabs_are_rejected() {
        assert_eq!(
            issues("x\ty"),
            ["line 1, column 2: U+0009 is a tab, which has no fixed width; use spaces"]
        );
    }

    #[test]
    fn bidi_and_invisible_characters_are_rejected() {
        assert_eq!(
            issues("one\ntwo\nmoon\u{202e}x"),
            ["line 3, column 5: U+202E changes text direction"]
        );
        assert_eq!(
            issues("a\u{200b}b\u{feff}"),
            [
                "line 1, column 2: U+200B is a zero-width character",
                "line 1, column 4: U+FEFF is a zero-width character",
            ]
        );
        assert_eq!(
            issues("soft\u{00ad}hyphen"),
            ["line 1, column 5: U+00AD is invisible"]
        );
        assert_eq!(
            issues("a\u{2028}b"),
            ["line 1, column 2: U+2028 breaks the line"]
        );
    }

    #[test]
    fn size_limits_are_enforced() {
        assert!(check(&"x".repeat(MAX_COLUMNS)).is_ok());
        assert_eq!(
            issues(&"x".repeat(MAX_COLUMNS + 1)),
            ["line 1, column 81: this line is 81 columns wide; the limit is 80"]
        );
        assert_eq!(
            issues(&format!("ok\n{}", "月".repeat(41))),
            ["line 2, column 41: this line is 82 columns wide; the limit is 80"]
        );
        assert!(check(&"x\n".repeat(MAX_LINES)).is_ok());
        assert_eq!(
            issues(&"x\n".repeat(MAX_LINES + 1)),
            ["line 41, column 1: art is 41 lines tall; the limit is 40"]
        );
    }

    #[test]
    fn emoji_sequences_are_measured_as_the_terminal_draws_them() {
        let cloud = "☁\u{fe0f}";
        assert_eq!(check(cloud).unwrap().width, 2);
        assert!(check(&cloud.repeat(40)).is_ok());
        assert_eq!(
            issues(&cloud.repeat(41)),
            ["line 1, column 81: this line is 82 columns wide; the limit is 80"]
        );
    }

    #[test]
    fn trailing_spaces_do_not_count_towards_the_width() {
        let padded = format!("{}{}", "x".repeat(MAX_COLUMNS), " ".repeat(10));
        assert_eq!(check(&padded).unwrap().width, MAX_COLUMNS);
    }

    #[test]
    fn the_moon_is_valid() {
        let moon = Art::moon();
        assert_eq!(moon.lines.len(), 11);
        assert_eq!(moon.width, 22);
    }
}
