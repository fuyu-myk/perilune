use perilune_safety::text::reveal_line;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::state::State;

/// Below this width the preview goes under the list instead of beside it.
const SIDE_PREVIEW_MIN_WIDTH: usize = 100;
const MIN_BELOW_PREVIEW_BODY: usize = 5;
const SELECTED_MARKER: &str = "> ";
const UNSELECTED_MARKER: &str = "  ";
const ELLIPSIS: &str = "…";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    Plain,
    Prompt,
    Counter,
    Header,
    Marker,
    Selected,
    Match,
    SelectedMatch,
    Border,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub spans: Vec<Span>,
}

impl Line {
    fn push(&mut self, text: &str, style: Style) {
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ if text.is_empty() => {}
            _ => self.spans.push(Span {
                text: text.to_owned(),
                style,
            }),
        }
    }

    fn pad(&mut self, columns: usize, style: Style) {
        self.push(&" ".repeat(columns), style);
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

/// A full screen of lines, each exactly the screen width, plus where the cursor goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    pub lines: Vec<Line>,
    pub cursor: (usize, usize),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub row: usize,
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Right,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    pub list: Rect,
    pub preview: Option<(Rect, Placement)>,
}

pub(crate) fn layout(width: usize, height: usize, header: bool, preview: bool) -> Layout {
    let top = (1 + usize::from(header)).min(height);
    let body = height - top;
    let whole = Rect {
        row: top,
        width,
        height: body,
    };
    if !preview {
        return Layout {
            list: whole,
            preview: None,
        };
    }
    if width >= SIDE_PREVIEW_MIN_WIDTH {
        let preview_width = width / 2;
        let list = Rect {
            width: width - preview_width - 1,
            ..whole
        };
        let side = Rect {
            width: preview_width,
            ..whole
        };
        return Layout {
            list,
            preview: Some((side, Placement::Right)),
        };
    }
    if body < MIN_BELOW_PREVIEW_BODY {
        return Layout {
            list: whole,
            preview: None,
        };
    }
    let list_height = (body - 1).div_ceil(2);
    let below = Rect {
        row: top + list_height + 1,
        width,
        height: body - 1 - list_height,
    };
    Layout {
        list: Rect {
            height: list_height,
            ..whole
        },
        preview: Some((below, Placement::Below)),
    }
}

pub(crate) fn render(state: &State) -> Frame {
    let (width, height) = (state.width, state.height);
    let layout = layout(width, height, state.header.is_some(), state.show_preview);
    let (query_line, cursor_column) = query_line(state, width);
    let mut lines = vec![query_line];
    if let Some(header) = &state.header {
        let mut line = Line::default();
        let used = push_fitted(&mut line, &reveal_line(header), width, |_| Style::Header);
        line.pad(width - used, Style::Plain);
        lines.push(line);
    }
    let body = (lines.len()..height).map(|row| body_line(state, &layout, row));
    lines.extend(body);
    lines.truncate(height);
    Frame {
        lines,
        cursor: (cursor_column.min(width.saturating_sub(1)), 0),
    }
}

fn query_line(state: &State, width: usize) -> (Line, usize) {
    let prompt = reveal_line(&state.prompt);
    let query = reveal_line(&state.query);
    let counter = format!(" {}/{}", state.matched, state.total);
    let mut line = Line::default();
    let mut used = push_fitted(&mut line, &prompt, width, |_| Style::Prompt);
    used += push_fitted(&mut line, &query, width - used, |_| Style::Plain);
    let cursor = used;
    let room = width - used;
    if counter.width() <= room {
        line.pad(room - counter.width(), Style::Plain);
        line.push(&counter, Style::Counter);
    } else {
        line.pad(room, Style::Plain);
    }
    (line, cursor)
}

fn body_line(state: &State, layout: &Layout, row: usize) -> Line {
    let mut line = Line::default();
    let list = layout.list;
    match layout.preview {
        Some((pane, Placement::Right)) => {
            list_row(&mut line, state, row - list.row, list.width);
            line.push("│", Style::Border);
            preview_row(&mut line, state, row - pane.row, pane.width);
        }
        Some((pane, Placement::Below)) if row >= list.row + list.height => {
            if row < pane.row {
                line.push(&"─".repeat(pane.width), Style::Border);
            } else {
                preview_row(&mut line, state, row - pane.row, pane.width);
            }
        }
        _ => list_row(&mut line, state, row - list.row, list.width),
    }
    line
}

fn list_row(line: &mut Line, state: &State, row: usize, width: usize) {
    let Some(item) = state.rows.get(row) else {
        line.pad(width, Style::Plain);
        return;
    };
    let selected = state.offset + row == state.selected;
    let (marker, marker_style, text_style, match_style) = if selected {
        (
            SELECTED_MARKER,
            Style::Marker,
            Style::Selected,
            Style::SelectedMatch,
        )
    } else {
        (UNSELECTED_MARKER, Style::Plain, Style::Plain, Style::Match)
    };
    let mut used = push_fitted(line, marker, width, |_| marker_style);
    used += push_fitted(line, &item.text, width - used, |index| {
        if item.highlights.binary_search(&index).is_ok() {
            match_style
        } else {
            text_style
        }
    });
    line.pad(width - used, text_style);
}

fn preview_row(line: &mut Line, state: &State, row: usize, width: usize) {
    let text = state.preview.get(row).map_or("", String::as_str);
    let used = push_fitted(line, text, width, |_| Style::Plain);
    line.pad(width - used, Style::Plain);
}

/// Appends as much of `text` as fits in `width` columns, ending in an ellipsis when cut, and
/// returns the columns used. `style_of` styles each char by its index.
fn push_fitted(
    line: &mut Line,
    text: &str,
    width: usize,
    style_of: impl Fn(usize) -> Style,
) -> usize {
    let columns_of = |c: char| c.width().unwrap_or(0);
    let fits = text.chars().map(columns_of).sum::<usize>() <= width;
    let budget = if fits { width } else { width.saturating_sub(1) };
    let mut used = 0;
    for (index, c) in text.chars().enumerate() {
        if used + columns_of(c) > budget {
            if width > 0 {
                line.push(ELLIPSIS, style_of(index));
                used += 1;
            }
            break;
        }
        line.push(c.encode_utf8(&mut [0; 4]), style_of(index));
        used += columns_of(c);
    }
    used
}

#[cfg(test)]
mod tests;
