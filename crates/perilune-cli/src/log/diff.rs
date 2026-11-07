//! A file's change side by side: the old text on the left and the new on the right, lines
//! removed and added paired up where they stand, each half wrapped inside its width.

use perilune_safety::text::strip;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::agents::wrap_text;

/// Columns for a line number, and the gap after it.
const NUMBER: usize = 5;
const REMOVED_BG: Color = Color::Indexed(52);
const ADDED_BG: Color = Color::Indexed(22);
const GUTTER: &str = "│";

/// One line of the side-by-side view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// Where a hunk starts, and the code it sits in when git names it.
    Hunk(String),
    Pair {
        old: Option<(u32, String)>,
        new: Option<(u32, String)>,
    },
    /// Something git says about the file, such as that it is binary.
    Note(String),
}

/// Pairs the lines of a unified diff, removals beside the additions that replaced them.
pub fn sides(diff: &str) -> Vec<Side> {
    let mut rows = Vec::new();
    let mut removed: Vec<(u32, String)> = Vec::new();
    let mut added: Vec<(u32, String)> = Vec::new();
    let (mut old_line, mut new_line) = (0u32, 0u32);
    let mut in_hunk = false;
    let flush = |rows: &mut Vec<Side>, removed: &mut Vec<(u32, String)>, added: &mut Vec<_>| {
        let count = removed.len().max(added.len());
        let mut removed = removed.drain(..);
        let mut added = added.drain(..);
        rows.extend((0..count).map(|_| Side::Pair {
            old: removed.next(),
            new: added.next(),
        }));
    };
    for line in diff.lines() {
        if let Some(header) = line.strip_prefix("@@") {
            flush(&mut rows, &mut removed, &mut added);
            (old_line, new_line) = starts(header);
            in_hunk = true;
            let place = header
                .split_once("@@")
                .map_or("", |(_, place)| place.trim());
            rows.push(Side::Hunk(strip(place)));
        } else if !in_hunk {
            if line.starts_with("Binary files") {
                rows.push(Side::Note("A binary file; its change is not shown.".into()));
            }
        } else if let Some(text) = line.strip_prefix('-') {
            removed.push((old_line, clean(text)));
            old_line += 1;
        } else if let Some(text) = line.strip_prefix('+') {
            added.push((new_line, clean(text)));
            new_line += 1;
        } else if line.starts_with('\\') {
            flush(&mut rows, &mut removed, &mut added);
            rows.push(Side::Note(strip(line.trim_start_matches('\\').trim())));
        } else {
            flush(&mut rows, &mut removed, &mut added);
            let text = clean(line.strip_prefix(' ').unwrap_or(line));
            rows.push(Side::Pair {
                old: Some((old_line, text.clone())),
                new: Some((new_line, text)),
            });
            old_line += 1;
            new_line += 1;
        }
    }
    flush(&mut rows, &mut removed, &mut added);
    rows
}

/// The first old and new line numbers in a hunk header: ` -12,3 +14,5 @@ fn main`.
fn starts(header: &str) -> (u32, u32) {
    let number = |sign: char| {
        header
            .split_whitespace()
            .find_map(|part| part.strip_prefix(sign))
            .and_then(|range| range.split(',').next())
            .and_then(|start| start.parse().ok())
            .unwrap_or(1)
    };
    (number('-'), number('+'))
}

fn clean(text: &str) -> String {
    strip(&text.replace('\t', "    "))
}

/// The view's lines for a width, each half wrapped inside its own.
pub fn lines(rows: &[Side], width: usize) -> Vec<Line<'static>> {
    let half = width.saturating_sub(1) / 2;
    let text_width = half.saturating_sub(NUMBER + 1);
    let mut lines = Vec::new();
    for row in rows {
        match row {
            Side::Hunk(place) => {
                let label = if place.is_empty() {
                    "⋯".to_owned()
                } else {
                    format!("⋯ {place}")
                };
                lines.push(Line::from(label).fg(Color::Blue));
            }
            Side::Note(note) => lines.push(Line::from(note.clone()).dim().italic()),
            Side::Pair { old, new } => {
                let changed = old.as_ref().map(|(_, text)| text)
                    != new.as_ref().map(|(_, text)| text)
                    || old.is_none()
                    || new.is_none();
                let left = half_lines(old.as_ref(), text_width, changed.then_some(REMOVED_BG));
                let right = half_lines(new.as_ref(), text_width, changed.then_some(ADDED_BG));
                let height = left.len().max(right.len());
                for index in 0..height {
                    let mut spans = left.get(index).cloned().unwrap_or_else(|| blank(half));
                    spans.push(Span::raw(GUTTER).dim());
                    spans.extend(right.get(index).cloned().unwrap_or_else(|| blank(half)));
                    lines.push(Line::from(spans));
                }
            }
        }
    }
    lines
}

fn blank(width: usize) -> Vec<Span<'static>> {
    vec![Span::raw(" ".repeat(width))]
}

/// One side of a pair: the line number on its first line, the text wrapped, and the
/// change's background across the whole half.
fn half_lines(
    line: Option<&(u32, String)>,
    width: usize,
    background: Option<Color>,
) -> Vec<Vec<Span<'static>>> {
    let Some((number, text)) = line else {
        return vec![blank(NUMBER + 1 + width)];
    };
    let style = background.map_or_else(Style::new, |bg| Style::new().bg(bg));
    wrap_text(text, width.max(1))
        .into_iter()
        .enumerate()
        .map(|(index, piece)| {
            let gutter = if index == 0 {
                format!("{number:>width$} ", width = NUMBER)
            } else {
                " ".repeat(NUMBER + 1)
            };
            let pad = width.saturating_sub(unicode_width::UnicodeWidthStr::width(piece.as_str()));
            vec![
                Span::raw(gutter).dim(),
                Span::styled(format!("{piece}{}", " ".repeat(pad)), style),
            ]
        })
        .collect()
}

/// Draws the change from line `scroll`, returning how many lines it has in all.
pub fn draw(frame: &mut Frame, area: Rect, rows: &[Side], scroll: usize) -> usize {
    let lines = lines(rows, usize::from(area.width));
    let total = lines.len();
    let shown: Vec<Line> = lines
        .into_iter()
        .skip(scroll)
        .take(usize::from(area.height))
        .collect();
    frame.render_widget(Paragraph::new(shown), area);
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@ fn main\n one\n-two\n+TWO\n+three\n four\n\\ No newline at end of file\n";

    #[test]
    fn removals_sit_beside_the_additions_that_replaced_them() {
        assert_eq!(
            sides(DIFF),
            [
                Side::Hunk("fn main".into()),
                Side::Pair {
                    old: Some((1, "one".into())),
                    new: Some((1, "one".into()))
                },
                Side::Pair {
                    old: Some((2, "two".into())),
                    new: Some((2, "TWO".into()))
                },
                Side::Pair {
                    old: None,
                    new: Some((3, "three".into()))
                },
                Side::Pair {
                    old: Some((3, "four".into())),
                    new: Some((4, "four".into()))
                },
                Side::Note("No newline at end of file".into()),
            ]
        );
    }

    #[test]
    fn escapes_in_the_file_never_reach_the_screen() {
        let diff = "@@ -1 +1 @@\n-\u{1b}[2Jold\n+new\u{7}\n";
        assert_eq!(
            sides(diff)[1],
            Side::Pair {
                old: Some((1, "old".into())),
                new: Some((1, "new".into()))
            }
        );
    }

    #[test]
    fn binary_files_say_so() {
        assert_eq!(
            sides("diff --git a/x b/x\nBinary files a/x and b/x differ\n"),
            [Side::Note("A binary file; its change is not shown.".into())]
        );
    }

    #[test]
    fn long_lines_wrap_inside_their_half() {
        let diff = format!("@@ -1 +1 @@\n-{}\n+short\n", "word ".repeat(20));
        let lines = lines(&sides(&diff), 60);
        assert!(lines.len() > 2, "the long old line wraps");
        for line in &lines {
            assert!(line.width() <= 60, "{line:?}");
        }
        let first = lines[1].to_string();
        assert!(first.contains("short"), "{first}");
    }
}
