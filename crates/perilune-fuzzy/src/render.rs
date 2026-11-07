//! Draws the picker with ratatui: the query line, an optional header, the matches and, when
//! asked for, a preview beside or below them.

use perilune_safety::text::reveal_line;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout as Split, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, HighlightSpacing, List, ListItem, ListState, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::state::State;

/// Below this width the preview goes under the list instead of beside it.
const SIDE_PREVIEW_MIN_WIDTH: u16 = 100;
const MIN_BELOW_PREVIEW_BODY: u16 = 5;
const MARKER: &str = "> ";
const ELLIPSIS: char = '…';

pub(crate) const PROMPT: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD);
pub(crate) const COUNTER: Style = Style::new().fg(Color::DarkGray);
const HEADER: Style = COUNTER;
const BORDER: Style = COUNTER;
pub(crate) const MARKER_STYLE: Style = Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD);
pub(crate) const SELECTED: Style = Style::new()
    .bg(Color::DarkGray)
    .add_modifier(Modifier::BOLD);
pub(crate) const MATCH: Style = Style::new().fg(Color::Green).add_modifier(Modifier::BOLD);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Right,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    pub query: Rect,
    pub header: Option<Rect>,
    pub list: Rect,
    /// The preview's area, border included.
    pub preview: Option<(Rect, Placement)>,
}

pub(crate) fn layout(area: Rect, header: bool, preview: bool) -> Layout {
    let [query, header_area, body] = Split::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(header)),
        Constraint::Fill(1),
    ])
    .areas(area);
    let header = header.then_some(header_area);
    let only_list = Layout {
        query,
        header,
        list: body,
        preview: None,
    };
    if !preview {
        return only_list;
    }
    if body.width >= SIDE_PREVIEW_MIN_WIDTH {
        let [list, side] =
            Split::horizontal([Constraint::Fill(1), Constraint::Length(body.width / 2 + 1)])
                .areas(body);
        return Layout {
            list,
            preview: Some((side, Placement::Right)),
            ..only_list
        };
    }
    if body.height < MIN_BELOW_PREVIEW_BODY {
        return only_list;
    }
    let list_height = (body.height - 1).div_ceil(2);
    let [list, below] =
        Split::vertical([Constraint::Length(list_height), Constraint::Fill(1)]).areas(body);
    Layout {
        list,
        preview: Some((below, Placement::Below)),
        ..only_list
    }
}

pub(crate) fn draw(frame: &mut Frame, state: &State) {
    let layout = layout(frame.area(), state.header.is_some(), state.show_preview);
    let cursor = draw_query(frame, layout.query, state);
    if let (Some(area), Some(header)) = (layout.header, &state.header) {
        let (spans, _) = fitted(&reveal_line(header), area.width, |_| HEADER);
        frame.render_widget(Line::from(spans), area);
    }
    draw_list(frame, layout.list, state);
    if let Some((area, placement)) = layout.preview {
        draw_preview(frame, area, placement, &state.preview);
    }
    frame.set_cursor_position(cursor);
}

/// The prompt and query on the left, the match count on the right when it fits. Returns
/// where the cursor goes.
fn draw_query(frame: &mut Frame, area: Rect, state: &State) -> Position {
    let (mut spans, prompt) = fitted(&reveal_line(&state.prompt), area.width, |_| PROMPT);
    let (query, typed) = fitted(&reveal_line(&state.query), area.width - prompt, |_| {
        Style::new()
    });
    spans.extend(query);
    let used = prompt + typed;
    frame.render_widget(Line::from(spans), area);
    let counter = format!(" {}/{}", state.matched, state.total);
    let counter_width = u16::try_from(counter.width()).unwrap_or(u16::MAX);
    if counter_width <= area.width - used {
        let right = Rect {
            x: area.right() - counter_width,
            width: counter_width,
            ..area
        };
        frame.render_widget(Line::styled(counter, COUNTER), right);
    }
    Position::new(area.x + used.min(area.width.saturating_sub(1)), area.y)
}

fn draw_list(frame: &mut Frame, area: Rect, state: &State) {
    let room = area.width.saturating_sub(MARKER.len() as u16);
    let items: Vec<ListItem> = state
        .rows
        .iter()
        .map(|row| {
            let (spans, _) = fitted(&row.text, room, |index| {
                if row.highlights.binary_search(&index).is_ok() {
                    MATCH
                } else {
                    Style::new()
                }
            });
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .highlight_symbol(Line::styled(MARKER, MARKER_STYLE))
        .highlight_style(SELECTED)
        .highlight_spacing(HighlightSpacing::Always);
    let mut list_state =
        ListState::default().with_selected(state.selected.checked_sub(state.offset));
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn draw_preview(frame: &mut Frame, area: Rect, placement: Placement, preview: &[String]) {
    let borders = match placement {
        Placement::Right => Borders::LEFT,
        Placement::Below => Borders::TOP,
    };
    let block = Block::new().borders(borders).border_style(BORDER);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines: Vec<Line> = preview
        .iter()
        .take(usize::from(inner.height))
        .map(|text| Line::from(fitted(text, inner.width, |_| Style::new()).0))
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// As much of `text` as fits in `width` columns, ending in an ellipsis when cut, with each
/// char styled by its index. Also returns the columns used.
fn fitted(text: &str, width: u16, style_of: impl Fn(usize) -> Style) -> (Vec<Span<'static>>, u16) {
    let width = usize::from(width);
    let columns_of = |c: char| c.width().unwrap_or(0);
    let budget = if text.chars().map(columns_of).sum::<usize>() <= width {
        width
    } else {
        width.saturating_sub(1)
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut push = |c: char, style: Style| match spans.last_mut() {
        Some(last) if last.style == style => last.content.to_mut().push(c),
        _ => spans.push(Span::styled(c.to_string(), style)),
    };
    let mut used = 0;
    for (index, c) in text.chars().enumerate() {
        if used + columns_of(c) > budget {
            if width > 0 {
                push(ELLIPSIS, style_of(index));
                used += 1;
            }
            break;
        }
        push(c, style_of(index));
        used += columns_of(c);
    }
    (spans, u16::try_from(used).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests;
