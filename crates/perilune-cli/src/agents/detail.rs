//! The selected agent in full: what it is, what can be done to it, and its conversation
//! or its screen.

use std::collections::HashSet;
use std::path::PathBuf;

use perilune_client::chat::{Format, Transcript};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use super::actions::Action;
use super::chat::{self, Look};
use super::view::{Hits, Preview};
use super::wrap::{split_styled, wrap_fit};

const ACCENT: Color = Color::Cyan;
const GAP: u16 = 2;
/// Lines a wheel step scrolls.
pub const WHEEL_LINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Chat,
    Screen,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::Screen => "Screen",
        }
    }
}

/// What the detail pane is following and how it is scrolled.
#[derive(Debug)]
pub struct Detail {
    pub transcript: Option<Transcript>,
    pub screen: Option<Preview>,
    pub tab: Tab,
    pub expanded: HashSet<usize>,
    /// The item under the cursor, counting dropped ones; `None` follows the last.
    pub cursor: Option<usize>,
    pub scroll: usize,
    /// Keep the end in view as the conversation grows.
    pub follow: bool,
    /// Bring the cursor into view at the next draw.
    reveal: bool,
    /// Lines of conversation and the room for them, as last drawn.
    total: usize,
    height: usize,
    /// Bumped whenever an item is expanded or folded.
    expanded_rev: u64,
    /// The conversation's lines, kept until something they depend on changes.
    rendered: Option<(Rendering, Vec<ChatLine>)>,
    /// The transcript generation the cursor and expanded items belong to.
    generation: u64,
    /// The last error reading the conversation, so it is reported once.
    pub read_error: Option<String>,
}

/// A line of the conversation, with the item it belongs to.
type ChatLine = (Option<usize>, Line<'static>);

/// What the conversation's lines were drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rendering {
    version: u64,
    width: usize,
    expanded_rev: u64,
    pulse: bool,
}

impl Default for Detail {
    fn default() -> Self {
        Self::new(None, false)
    }
}

impl Detail {
    /// A fresh pane for a conversation at `transcript`, if there is one.
    pub fn new(transcript: Option<(PathBuf, Format)>, has_screen: bool) -> Self {
        let transcript = transcript.map(|(path, format)| Transcript::new(path, format));
        Self {
            tab: if transcript.is_none() && has_screen {
                Tab::Screen
            } else {
                Tab::Chat
            },
            transcript,
            screen: None,
            expanded: HashSet::new(),
            cursor: None,
            scroll: 0,
            follow: true,
            reveal: false,
            total: 0,
            height: 0,
            expanded_rev: 0,
            rendered: None,
            generation: 0,
            read_error: None,
        }
    }

    /// The first item's index and one past the last, counting dropped ones.
    fn span(&self) -> (usize, usize) {
        self.transcript.as_ref().map_or((0, 0), |transcript| {
            let first = transcript.dropped();
            (first, first + transcript.items().len())
        })
    }

    fn cursor_or_last(&self) -> Option<usize> {
        let (first, end) = self.span();
        (end > first).then(|| self.cursor.unwrap_or(end - 1).clamp(first, end - 1))
    }

    pub fn move_cursor(&mut self, by: isize) {
        let (first, end) = self.span();
        let Some(at) = self.cursor_or_last() else {
            return;
        };
        let to = at.saturating_add_signed(by).clamp(first, end - 1);
        self.follow = to + 1 == end;
        // At the end the cursor follows new items rather than staying on this one.
        self.cursor = (!self.follow).then_some(to);
        self.reveal = true;
    }

    /// Expands the item, or folds it back.
    pub fn toggle(&mut self, item: usize) {
        if !self.expanded.remove(&item) {
            self.expanded.insert(item);
        }
        self.expanded_rev += 1;
        self.cursor = Some(item);
        self.reveal = true;
        self.follow = false;
    }

    pub fn toggle_cursor(&mut self) {
        if let Some(item) = self.cursor_or_last() {
            self.toggle(item);
        }
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let end = self.total.saturating_sub(self.height);
        self.scroll = self.scroll.saturating_add_signed(lines).min(end);
        self.follow = self.scroll >= end;
    }

    pub fn page(&self) -> isize {
        isize::try_from(self.height.saturating_sub(2).max(1)).unwrap_or(1)
    }

    pub fn go_top(&mut self) {
        self.scroll = 0;
        self.follow = false;
        self.cursor = Some(self.span().0);
    }

    pub fn go_end(&mut self) {
        self.follow = true;
        self.cursor = None;
    }
}

/// What the header says about the agent.
pub struct Header {
    pub dot: Span<'static>,
    pub title: String,
    pub time: String,
    pub about: String,
    pub actions: Vec<Action>,
    pub tabs: Vec<Tab>,
    /// Drawn alone on a narrow screen, with a way back to the list.
    pub back: bool,
}

pub struct DetailLook<'a> {
    pub header: &'a Header,
    pub focused: bool,
    pub pulse: bool,
    pub subagent_of: &'a dyn Fn(&perilune_client::chat::ToolCall) -> Option<String>,
    pub empty: &'a str,
    pub cwd: Option<&'a str>,
}

pub fn draw(
    frame: &mut Frame,
    area: Rect,
    detail: &mut Detail,
    look: &DetailLook,
    hits: &mut Hits,
) {
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_style(Style::new().dim());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    hits.detail = inner;
    let [top, about, actions, tabs, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(inner);
    draw_title(frame, top, look.header, hits);
    let about_text = wrap_fit(&look.header.about, usize::from(about.width), 1).concat();
    frame.render_widget(Line::from(about_text).dim(), about);
    draw_actions(frame, actions, &look.header.actions, hits);
    draw_tabs(frame, tabs, &look.header.tabs, detail.tab, hits);
    match detail.tab {
        Tab::Chat => draw_chat(frame, body, detail, look, hits),
        Tab::Screen => draw_screen(frame, body, detail.screen.as_ref()),
    }
}

fn draw_title(frame: &mut Frame, area: Rect, header: &Header, hits: &mut Hits) {
    let mut spans = Vec::new();
    if header.back {
        let back = "‹ Agents ";
        hits.back = Some(Rect::new(area.x, area.y, back.width() as u16, 1));
        spans.push(Span::styled(back, Style::new().fg(ACCENT)));
    }
    spans.push(header.dot.clone());
    spans.push(Span::raw(" "));
    let used: usize = spans.iter().map(Span::width).sum();
    let room = usize::from(area.width).saturating_sub(used + header.time.width() + 1);
    spans.push(Span::raw(wrap_fit(&header.title, room, 1).concat()).bold());
    frame.render_widget(Line::from(spans), area);
    // A style on the line itself would cover the whole row, title and all.
    frame.render_widget(
        Line::from(Span::raw(header.time.clone()).dim())
            .alignment(ratatui::layout::Alignment::Right),
        area,
    );
}

fn draw_actions(frame: &mut Frame, area: Rect, actions: &[Action], hits: &mut Hits) {
    let mut spans = Vec::new();
    let mut x = area.x;
    for action in actions {
        let key = format!("[{}]", action.key());
        let label = format!(" {}", action.label());
        let width = (key.width() + label.width()) as u16;
        if x + width > area.right() {
            break;
        }
        hits.actions.push((Rect::new(x, area.y, width, 1), *action));
        spans.push(Span::styled(key, Style::new().fg(ACCENT).bold()));
        spans.push(Span::raw(label));
        spans.push(Span::raw(" ".repeat(usize::from(GAP))));
        x += width + GAP;
    }
    if actions.is_empty() {
        spans.push(Span::raw("Nothing can be done to it from here.").dim());
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_tabs(frame: &mut Frame, area: Rect, tabs: &[Tab], current: Tab, hits: &mut Hits) {
    let mut spans = Vec::new();
    let mut x = area.x;
    for tab in tabs {
        let label = tab.label();
        let width = label.width() as u16;
        hits.tabs.push((Rect::new(x, area.y, width, 1), *tab));
        let style = if *tab == current {
            Style::new().bold().underlined()
        } else {
            Style::new().dim()
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw("  "));
        x += width + GAP;
    }
    if tabs.len() > 1 {
        spans.push(Span::raw("s switches").dim());
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_chat(
    frame: &mut Frame,
    area: Rect,
    detail: &mut Detail,
    look: &DetailLook,
    hits: &mut Hits,
) {
    let Some(transcript) = &detail.transcript else {
        let note = Paragraph::new(look.empty).dim().wrap(Wrap { trim: true });
        frame.render_widget(note, area);
        return;
    };
    if transcript.generation != detail.generation {
        // The file was read again from the start; old indexes name other items.
        detail.generation = transcript.generation;
        detail.expanded.clear();
        detail.expanded_rev += 1;
        detail.cursor = None;
        detail.follow = true;
    }
    let width = usize::from(area.width.saturating_sub(1));
    let rendering = Rendering {
        version: transcript.version,
        width,
        expanded_rev: detail.expanded_rev,
        pulse: look.pulse,
    };
    if detail
        .rendered
        .as_ref()
        .is_none_or(|(drawn, _)| *drawn != rendering)
    {
        let chat_look = Look {
            width,
            expanded: &detail.expanded,
            pulse: look.pulse,
            subagent_of: look.subagent_of,
            cwd: look.cwd,
        };
        detail.rendered = Some((rendering, chat_lines(transcript, &chat_look)));
    }
    let Some((_, lines)) = &detail.rendered else {
        return;
    };
    let height = usize::from(area.height);
    detail.total = lines.len();
    detail.height = height;
    let end = lines.len().saturating_sub(height);
    let cursor = detail.cursor_or_last();
    if detail.follow {
        detail.scroll = end;
    } else if detail.reveal
        && let Some(cursor) = cursor
        && let Some(first) = lines.iter().position(|(item, _)| *item == Some(cursor))
    {
        let last = lines
            .iter()
            .rposition(|(item, _)| *item == Some(cursor))
            .unwrap_or(first);
        if first < detail.scroll {
            detail.scroll = first;
        } else if last >= detail.scroll + height {
            detail.scroll = (last + 1).saturating_sub(height).min(first);
        }
    }
    detail.reveal = false;
    detail.scroll = detail.scroll.min(end);
    let marked = Style::new().fg(ACCENT);
    let shown: Vec<Line> = lines
        .iter()
        .skip(detail.scroll)
        .take(height)
        .enumerate()
        .map(|(row, (item, line))| {
            if let Some(item) = item {
                let y = area.y + row as u16;
                hits.blocks
                    .push((Rect::new(area.x, y, area.width, 1), *item));
            }
            let gutter = if look.focused && *item == cursor && item.is_some() {
                Span::styled("▎", marked)
            } else {
                Span::raw(" ")
            };
            let mut spans = vec![gutter];
            spans.extend(line.spans.iter().cloned());
            Line::from(spans).style(line.style)
        })
        .collect();
    frame.render_widget(Paragraph::new(shown), area);
}

/// Every line of the conversation, each with the item it belongs to.
fn chat_lines(transcript: &Transcript, look: &Look) -> Vec<ChatLine> {
    let mut lines = Vec::new();
    if transcript.cut || transcript.dropped() > 0 {
        lines.push((None, Line::from("⋯ earlier messages are not shown").dim()));
        lines.push((None, Line::default()));
    }
    for block in chat::blocks(transcript.items(), transcript.dropped(), look) {
        lines.extend(block.lines.into_iter().map(|line| (Some(block.item), line)));
    }
    if transcript.items().is_empty() {
        lines.push((None, Line::from("Nothing said yet.").dim()));
    }
    lines
}

fn draw_screen(frame: &mut Frame, area: Rect, screen: Option<&Preview>) {
    let Some(screen) = screen else {
        frame.render_widget(Line::from("No screen to show.").dim(), area);
        return;
    };
    if !screen.screen {
        let text = Paragraph::new(screen.lines.clone()).wrap(Wrap { trim: false });
        frame.render_widget(text, area);
        return;
    }
    let lines: Vec<Line> = screen
        .lines
        .iter()
        .flat_map(|line| split_styled(line, usize::from(area.width)))
        .collect();
    let first = lines.len().saturating_sub(usize::from(area.height));
    frame.render_widget(Paragraph::new(lines[first..].to_vec()), area);
}

#[cfg(test)]
mod tests;
