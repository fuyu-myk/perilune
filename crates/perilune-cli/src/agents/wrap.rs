//! Text broken into lines that fit a width: at spaces where it can, inside a word only when
//! the word is wider than a line.

use ratatui::style::Stylize;
use ratatui::text::{Line as StyledLine, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const ELLIPSIS: char = '…';
const TAB: &str = "    ";

/// `text` in lines of at most `width` columns. Each line of the text starts a new one, and
/// spaces where a line breaks are dropped.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim_end_matches('\r').replace('\t', TAB);
        let mut line = Line::new(width);
        for token in tokens(&paragraph) {
            line.push_token(token, &mut lines);
        }
        lines.push(line.finish());
    }
    lines
}

/// A title with its key hints dimmed at the right edge when both fit in `width`, else the
/// hints wrapped under it, breaking between hints.
pub fn titled(title: Span<'static>, hints: &str, width: u16) -> Vec<StyledLine<'static>> {
    let width = usize::from(width);
    let hints = hints.trim_end();
    let room = width.saturating_sub(title.width());
    if hints.width() + 2 <= room {
        let pad = " ".repeat(room - hints.width() - 1);
        return vec![StyledLine::from(vec![
            title,
            Span::raw(pad),
            format!("{hints} ").dim(),
        ])];
    }
    let mut lines = vec![StyledLine::from(title)];
    let mut line = String::new();
    for hint in hints.split(" · ") {
        let longer = if line.is_empty() {
            format!(" {hint}")
        } else {
            format!("{line} · {hint}")
        };
        if line.is_empty() || longer.width() <= width {
            line = longer;
        } else {
            lines.push(StyledLine::from(std::mem::take(&mut line).dim()));
            line = format!(" {hint}");
        }
    }
    if !line.is_empty() {
        lines.push(StyledLine::from(line.dim()));
    }
    lines
}

/// At most `max` lines of `text` wrapped to `width`, the last ending in an ellipsis when
/// some were left out.
pub fn wrap_fit(text: &str, width: usize, max: usize) -> Vec<String> {
    let mut lines = wrap(text, width);
    if lines.len() > max {
        lines.truncate(max);
        if let Some(last) = lines.last_mut() {
            *last = with_ellipsis(last, width);
        }
    }
    lines
}

/// `line` cut to leave room for an ellipsis in `width` columns, then the ellipsis.
pub fn with_ellipsis(line: &str, width: usize) -> String {
    let mut cut = String::new();
    let mut used = 0;
    for c in line.chars() {
        let columns = c.width().unwrap_or(0);
        if used + columns + 1 > width {
            break;
        }
        used += columns;
        cut.push(c);
    }
    if width > 0 {
        cut.push(ELLIPSIS);
    }
    cut
}

/// A styled line cut into pieces of `width` columns, as a terminal would wrap it. Trailing
/// spaces without a background are dropped first so padding does not wrap.
pub fn split_styled(line: &StyledLine<'static>, width: usize) -> Vec<StyledLine<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut spans: Vec<Span<'static>> = line.spans.clone();
    while let Some(last) = spans.last_mut() {
        if last.style.bg.is_some() {
            break;
        }
        let trimmed = last.content.trim_end_matches(' ');
        if !trimmed.is_empty() {
            last.content = trimmed.to_owned().into();
            break;
        }
        spans.pop();
    }
    let mut pieces = vec![Vec::new()];
    let mut used = 0;
    for span in spans {
        let mut text = String::new();
        for c in span.content.chars() {
            let columns = c.width().unwrap_or(0);
            if used + columns > width && used > 0 {
                if let Some(piece) = pieces.last_mut() {
                    piece.push(Span::styled(std::mem::take(&mut text), span.style));
                }
                pieces.push(Vec::new());
                used = 0;
            }
            text.push(c);
            used += columns;
        }
        if let Some(piece) = pieces.last_mut() {
            piece.push(Span::styled(text, span.style));
        }
    }
    pieces
        .into_iter()
        .map(|spans| StyledLine::from(spans).style(line.style))
        .collect()
}

/// Runs of spaces and runs of everything else, in order.
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let spaces = first == ' ';
        let end = rest
            .char_indices()
            .find(|(_, c)| (*c == ' ') != spaces)
            .map_or(rest.len(), |(index, _)| index);
        let (token, after) = rest.split_at(end);
        rest = after;
        Some(token)
    })
}

struct Line {
    width: usize,
    text: String,
    used: usize,
}

impl Line {
    fn new(width: usize) -> Self {
        Self {
            width,
            text: String::new(),
            used: 0,
        }
    }

    fn push_token(&mut self, token: &str, lines: &mut Vec<String>) {
        let columns = token.width();
        if self.used + columns <= self.width {
            self.text.push_str(token);
            self.used += columns;
        } else if token.starts_with(' ') {
            lines.push(self.finish());
        } else if columns <= self.width {
            lines.push(self.finish());
            self.text.push_str(token);
            self.used = columns;
        } else {
            for c in token.chars() {
                let columns = c.width().unwrap_or(0);
                if self.used + columns > self.width && self.used > 0 {
                    lines.push(self.finish());
                }
                self.text.push(c);
                self.used += columns;
            }
        }
    }

    fn finish(&mut self) -> String {
        self.used = 0;
        let line = std::mem::take(&mut self.text);
        line.trim_end_matches(' ').to_owned()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hints_sit_beside_the_title_or_wrap_under_it() {
        let hints = "↵ open · c checkout · q quit ";
        let text = |lines: &[StyledLine]| -> Vec<String> {
            lines.iter().map(ToString::to_string).collect()
        };
        let wide = titled(Span::raw(" History"), hints, 50);
        assert_eq!(
            text(&wide),
            [format!(
                " History{}↵ open · c checkout · q quit ",
                " ".repeat(13)
            )]
        );
        let narrow = titled(Span::raw(" History"), hints, 20);
        assert_eq!(
            text(&narrow),
            [" History", " ↵ open · c checkout", " q quit"]
        );
        assert!(narrow.iter().all(|line| line.width() <= 20));
    }

    use super::*;

    #[test]
    fn words_move_to_the_next_line_whole() {
        assert_eq!(
            wrap("Refactor the parser and its tests", 12),
            ["Refactor the", "parser and", "its tests"]
        );
    }

    #[test]
    fn words_wider_than_a_line_are_broken() {
        assert_eq!(
            wrap("a/very/long/path.rs", 8),
            ["a/very/l", "ong/path", ".rs"]
        );
    }

    #[test]
    fn line_breaks_and_indentation_are_kept() {
        assert_eq!(
            wrap("fn main() {\n    run();\n}", 20),
            ["fn main() {", "    run();", "}"]
        );
        assert_eq!(wrap("\ta", 10), ["    a"]);
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn wide_characters_count_twice() {
        let lines = wrap("中文中文中文", 5);
        assert_eq!(lines, ["中文", "中文", "中文"]);
        assert!(lines.iter().all(|line| line.width() <= 5));
    }

    #[test]
    fn styled_lines_split_at_the_width_keeping_styles() {
        use ratatui::style::{Color, Style};
        let red = Style::new().fg(Color::Red);
        let line = StyledLine::from(vec![
            Span::raw("abc"),
            Span::styled("defg", red),
            Span::raw("   "),
        ]);
        let pieces = split_styled(&line, 4);
        let text: Vec<String> = pieces.iter().map(ToString::to_string).collect();
        assert_eq!(text, ["abcd", "efg"]);
        assert_eq!(pieces[1].spans[0].style, red);
        assert_eq!(split_styled(&StyledLine::raw("    "), 4).len(), 1);
    }

    #[test]
    fn fitting_cuts_the_last_line_with_an_ellipsis() {
        assert_eq!(
            wrap_fit("Refactor the parser and its tests", 12, 2),
            ["Refactor the", "parser and…"]
        );
        assert_eq!(wrap_fit("short", 12, 2), ["short"]);
        assert_eq!(wrap("anything", 0), Vec::<String>::new());
    }
}
