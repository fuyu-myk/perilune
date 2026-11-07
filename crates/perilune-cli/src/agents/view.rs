//! Draws the agents: a table grouped by state on the left and, when the terminal is wide
//! enough, a preview of the selected one on the right. Every cell wraps inside its column.

use std::path::Path;

use perilune_proto::AgentState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Wrap};
use unicode_width::UnicodeWidthStr;

use perilune_client::{ago, folder_name};

use super::wrap::{split_styled, wrap_fit};
use super::{Entry, Section};
use crate::sessions::truncate;

/// Below this width the preview is left out.
const PREVIEW_FROM: u16 = 100;
const HINTS: &str = "↑↓ choose · ↵ open · r refresh · q quit ";
/// Glyph, program, task, session, folder, idle time.
const COLUMNS: [Constraint; 6] = [
    Constraint::Length(1),
    Constraint::Length(9),
    Constraint::Fill(3),
    Constraint::Length(14),
    Constraint::Fill(2),
    Constraint::Length(8),
];
const COLUMN_SPACING: u16 = 1;
/// A row grows to this many lines before its cells are cut.
const MAX_ROW_LINES: usize = 3;
pub const ORANGE: Color = Color::Indexed(208);

/// What the preview pane shows.
pub struct Preview {
    pub title: String,
    pub lines: Vec<Line<'static>>,
    /// A terminal's screen, wrapped as a terminal would and kept to its bottom, rather than
    /// prose wrapped at spaces.
    pub screen: bool,
}

pub struct Model<'a> {
    pub sections: &'a [Section],
    /// Index among the entries, not counting section titles.
    pub selected: usize,
    pub preview: Option<&'a Preview>,
    pub status: &'a str,
    pub now_unix: u64,
    /// Which half of a working agent's pulse to draw.
    pub pulse: bool,
}

/// Where things were drawn, so a click or scroll can find what it landed on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hits {
    pub list: Rect,
    pub entries: Vec<(Rect, usize)>,
}

impl Hits {
    pub fn entry_at(&self, x: u16, y: u16) -> Option<usize> {
        self.entries
            .iter()
            .find(|(rect, _)| rect.contains((x, y).into()))
            .map(|(_, index)| *index)
    }
}

/// How many lines the preview has room for in a terminal of this size, if any.
pub fn preview_height(area: Rect) -> Option<usize> {
    (area.width >= PREVIEW_FROM).then(|| usize::from(area.height.saturating_sub(4)))
}

pub fn draw(frame: &mut Frame, model: &Model, table: &mut TableState) -> Hits {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    frame.render_widget(
        Line::from(vec![
            " Agents".bold(),
            Span::raw(
                " ".repeat(usize::from(header.width).saturating_sub(7 + HINTS.chars().count())),
            ),
            HINTS.dim(),
        ]),
        header,
    );
    frame.render_widget(Line::from(format!(" {}", model.status)).dim(), footer);
    let (list, preview) = if body.width >= PREVIEW_FROM {
        let [list, preview] =
            Layout::horizontal([Constraint::Percentage(60), Constraint::Fill(1)]).areas(body);
        (list, Some(preview))
    } else {
        (body, None)
    };
    let hits = draw_table(frame, model, table, list);
    if let (Some(area), Some(preview)) = (preview, model.preview) {
        draw_preview(frame, area, preview);
    }
    hits
}

fn draw_preview(frame: &mut Frame, area: Rect, preview: &Preview) {
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(Style::new().dim())
        .title(format!(" {} ", preview.title));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if !preview.screen {
        let text = Paragraph::new(preview.lines.clone()).wrap(Wrap { trim: false });
        frame.render_widget(text, inner);
        return;
    }
    let lines: Vec<Line> = preview
        .lines
        .iter()
        .flat_map(|line| split_styled(line, usize::from(inner.width)))
        .collect();
    let shown = lines.len().saturating_sub(usize::from(inner.height));
    frame.render_widget(Paragraph::new(lines[shown..].to_vec()), inner);
}

fn draw_table(frame: &mut Frame, model: &Model, state: &mut TableState, area: Rect) -> Hits {
    let widths = column_widths(area);
    let mut rows = Vec::new();
    // Each row's height and the entry it shows, if any.
    let mut shapes: Vec<(u16, Option<usize>)> = Vec::new();
    let mut selected_row = None;
    let mut index = 0;
    for section in model
        .sections
        .iter()
        .filter(|section| !section.entries.is_empty())
    {
        rows.push(
            Row::new([Cell::from(""), Cell::from(section.title)]).style(Style::new().dim().bold()),
        );
        shapes.push((1, None));
        for entry in &section.entries {
            if index == model.selected {
                selected_row = Some(rows.len());
            }
            let (row, height) = row(entry, model, &widths);
            rows.push(row);
            shapes.push((height, Some(index)));
            index += 1;
        }
    }
    let mut hits = Hits {
        list: area,
        entries: Vec::new(),
    };
    if rows.is_empty() {
        let note = " No agents running, finished lately or found elsewhere.";
        frame.render_widget(Paragraph::new(note).dim(), area);
        return hits;
    }
    state.select(selected_row);
    let table = Table::new(rows, COLUMNS)
        .flex(Flex::Start)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(table, area, state);
    let mut y = area.y;
    for (height, entry) in shapes.into_iter().skip(state.offset()) {
        if y >= area.bottom() {
            break;
        }
        let shown = height.min(area.bottom() - y);
        if let Some(entry) = entry {
            hits.entries
                .push((Rect::new(area.x, y, area.width, shown), entry));
        }
        y += shown;
    }
    hits
}

/// One entry's columns as text, for the table and for `--list`.
pub struct Fields {
    pub glyph: &'static str,
    pub state: Option<AgentState>,
    pub program: String,
    pub task: String,
    pub place: String,
    pub dir: String,
    pub branch: Option<String>,
    /// How long it has been idle, or when it ended.
    pub time: String,
}

/// How long an agent has idled, or that it is busy.
fn idle(state: AgentState, since_unix: u64, now_unix: u64) -> String {
    match state {
        AgentState::Working => "active".to_owned(),
        AgentState::NeedsInput | AgentState::Waiting => {
            format!("idle {}", ago(now_unix, since_unix))
        }
    }
}

pub fn fields(entry: &Entry, now_unix: u64) -> Fields {
    let (program, task, place, dir, branch) = match entry {
        Entry::Session(agent) => (
            agent.status.program.clone(),
            agent
                .status
                .message
                .clone()
                .or_else(|| agent.status.task.clone()),
            agent.session.label(),
            agent.status.cwd.clone(),
            agent.branch.clone(),
        ),
        Entry::Finished(run) => (
            run.program.clone(),
            run.task.clone().or_else(|| {
                run.exit_code
                    .filter(|code| *code != 0)
                    .map(|code| format!("exited {code}"))
            }),
            run.session_name
                .clone()
                .unwrap_or_else(|| run.session.clone()),
            run.cwd.clone(),
            run.branch.clone(),
        ),
        Entry::Elsewhere(agent) => (
            agent.agent.program.clone(),
            None,
            agent
                .agent
                .app
                .as_deref()
                .map_or_else(|| "elsewhere".to_owned(), |app| format!("in {app}")),
            agent
                .agent
                .cwd
                .as_deref()
                .map(|cwd| cwd.display().to_string()),
            agent.branch.clone(),
        ),
    };
    let state = state_of(entry);
    let time = match entry {
        Entry::Session(agent) => idle(agent.status.state, agent.status.since_unix, now_unix),
        Entry::Finished(run) => format!("{} ago", ago(now_unix, run.ended_unix)),
        Entry::Elsewhere(agent) => agent.agent.activity.map_or_else(
            || "·".to_owned(),
            |activity| idle(activity.state, activity.since_unix, now_unix),
        ),
    };
    Fields {
        glyph: glyph(entry),
        state,
        program,
        task: task.unwrap_or_else(|| "·".to_owned()),
        place,
        dir: dir
            .map(|dir| crate::pick::display_path(Path::new(&dir)))
            .unwrap_or_default(),
        branch,
        time,
    }
}

/// What a live agent is doing, when that is known.
fn state_of(entry: &Entry) -> Option<AgentState> {
    match entry {
        Entry::Session(agent) => Some(agent.status.state),
        Entry::Finished(_) => None,
        Entry::Elsewhere(agent) => agent.agent.activity.map(|activity| activity.state),
    }
}

/// Each column's width as the table lays them out, so cells can be wrapped to fit.
fn column_widths(area: Rect) -> [usize; 6] {
    let columns = Layout::horizontal(COLUMNS)
        .flex(Flex::Start)
        .spacing(COLUMN_SPACING)
        .split(Rect::new(0, 0, area.width, 1));
    std::array::from_fn(|index| usize::from(columns[index].width))
}

fn row(entry: &Entry, model: &Model, widths: &[usize; 6]) -> (Row<'static>, u16) {
    let fields = fields(entry, model.now_unix);
    let task = wrap_fit(&fields.task, widths[2], MAX_ROW_LINES);
    let place = wrap_fit(&fields.place, widths[3], MAX_ROW_LINES);
    let dir = dir_lines(
        folder_name(&fields.dir),
        fields.branch.as_deref(),
        widths[4],
    );
    let height = [task.len(), place.len(), dir.len(), 1]
        .into_iter()
        .max()
        .unwrap_or(1);
    let time_style = match fields.state {
        Some(AgentState::Working) => Style::new().fg(Color::Green),
        _ => Style::new(),
    };
    let row = Row::new([
        Cell::from(Span::styled(fields.glyph, dot_style(entry, model.pulse))),
        Cell::from(truncate(&fields.program, widths[1])),
        Cell::from(Text::from_iter(task)),
        Cell::from(Text::from_iter(place)),
        Cell::from(Text::from(dir)),
        Cell::from(Line::styled(fields.time, time_style).alignment(Alignment::Right)),
    ])
    .height(u16::try_from(height).unwrap_or(1));
    (row, u16::try_from(height).unwrap_or(1))
}

/// The folder wrapped to `width`, with the branch dimmed after it on the same line or the
/// next, or left out when neither has room.
fn dir_lines(folder: &str, branch: Option<&str>, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = wrap_fit(folder, width, MAX_ROW_LINES)
        .into_iter()
        .map(Line::from)
        .collect();
    let Some(branch) = branch else {
        return lines;
    };
    let after = format!(" ({branch})");
    let below = format!("({branch})");
    let count = lines.len();
    match lines.last_mut() {
        Some(last) if last.width() + after.width() <= width => last.push_span(after.dim()),
        _ if count < MAX_ROW_LINES && below.width() <= width => {
            lines.push(Line::from(below.dim()));
        }
        _ => {}
    }
    lines
}

fn glyph(entry: &Entry) -> &'static str {
    match entry {
        Entry::Finished(run) if run.exit_code.unwrap_or(0) == 0 => "✓",
        Entry::Finished(_) => "✗",
        _ if state_of(entry).is_some() => "●",
        _ => "·",
    }
}

/// Working agents pulse green; those waiting for you are orange.
pub fn dot_style(entry: &Entry, pulse: bool) -> Style {
    match (entry, state_of(entry)) {
        (_, Some(AgentState::Working)) if pulse => Style::new().fg(Color::Green).bold(),
        (_, Some(AgentState::Working)) => Style::new().fg(Color::Green).dim(),
        (_, Some(AgentState::NeedsInput)) => Style::new().fg(ORANGE).bold(),
        (_, Some(AgentState::Waiting)) => Style::new().fg(ORANGE),
        (Entry::Finished(run), None) if run.exit_code.unwrap_or(0) == 0 => {
            Style::new().fg(Color::Green)
        }
        (Entry::Finished(_), None) => Style::new().fg(Color::Red),
        _ => Style::new().fg(Color::DarkGray),
    }
}

#[cfg(test)]
mod tests;
