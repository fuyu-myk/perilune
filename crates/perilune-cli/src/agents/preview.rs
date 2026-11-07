//! A session's screen drawn small: its snapshot replayed into a terminal of its own size,
//! then the rows nearest the bottom of its content turned into styled lines.

use perilune_proto::WinSize;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::index::{Column, Line as GridLine};
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::term::cell::{Cell, Flags};
use perilune_term::alacritty_terminal::vte::ansi::{Color as CellColor, NamedColor};
use perilune_term::{Screen, TermSize};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

#[derive(Clone)]
struct Quiet;

impl EventListener for Quiet {}

/// Up to `height` lines, ending at the last row with text or the cursor, whichever is
/// lower. Columns past the pane are left for the widget to clip.
pub fn render(snapshot: &[u8], size: WinSize, height: usize) -> Vec<Line<'static>> {
    let size = size.clamped();
    let columns = usize::from(size.cols);
    let rows = usize::from(size.rows);
    let mut screen = Screen::new(TermSize::new(columns, rows), Config::default(), Quiet);
    screen.feed(snapshot, |_, _, _| {});
    let grid = screen.term().grid();
    let cell = |row: usize, column: usize| &grid[GridLine(row as i32)][Column(column)];
    let blank = |row: usize| {
        (0..columns).all(|column| {
            let cell = cell(row, column);
            cell.c == ' ' && cell.bg == CellColor::Named(NamedColor::Background)
        })
    };
    let cursor = usize::try_from(grid.cursor.point.line.0).unwrap_or(0);
    let last = (0..rows)
        .rev()
        .find(|row| !blank(*row))
        .unwrap_or(0)
        .max(cursor)
        .min(rows - 1);
    let first = (last + 1).saturating_sub(height);
    (first..=last)
        .map(|row| line((0..columns).map(|column| cell(row, column))))
        .collect()
}

/// Runs of cells with the same look become one span.
fn line<'a>(cells: impl Iterator<Item = &'a Cell>) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut current = Style::default();
    for cell in cells {
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let style = style_of(cell);
        if style != current && !text.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut text), current));
        }
        current = style;
        text.push(if cell.c.is_control() { ' ' } else { cell.c });
    }
    if !text.is_empty() {
        spans.push(Span::styled(text, current));
    }
    Line::from(spans)
}

fn style_of(cell: &Cell) -> Style {
    let mut style = Style::default();
    if let Some(color) = color(cell.fg) {
        style = style.fg(color);
    }
    if let Some(color) = color(cell.bg) {
        style = style.bg(color);
    }
    for (flag, modifier) in [
        (Flags::BOLD, Modifier::BOLD),
        (Flags::DIM, Modifier::DIM),
        (Flags::ITALIC, Modifier::ITALIC),
        (Flags::UNDERLINE, Modifier::UNDERLINED),
        (Flags::INVERSE, Modifier::REVERSED),
    ] {
        if cell.flags.contains(flag) {
            style = style.add_modifier(modifier);
        }
    }
    style
}

/// `None` keeps the terminal's own default colour.
fn color(color: CellColor) -> Option<Color> {
    Some(match color {
        CellColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        CellColor::Indexed(index) => Color::Indexed(index),
        CellColor::Named(named) => match named as usize {
            index @ 0..=15 => Color::Indexed(index as u8),
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn the_bottom_of_the_content_is_shown_with_its_colours() {
        let snapshot = b"\x1b[H\x1b[2Jone\r\ntwo\r\nthree\r\n\x1b[31mred\x1b[0m";
        let lines = render(snapshot, WinSize::cells(12, 10), 2);
        let shown: Vec<String> = lines
            .iter()
            .map(|line| text(line).trim_end().to_owned())
            .collect();
        assert_eq!(shown, ["three", "red"]);
        assert_eq!(lines[1].spans[0].style.fg, Some(Color::Indexed(1)));
    }

    #[test]
    fn wide_characters_take_one_place_in_the_text() {
        let lines = render("ab日本".as_bytes(), WinSize::cells(10, 2), 1);
        assert_eq!(text(&lines[0]).trim_end(), "ab日本");
    }
}
