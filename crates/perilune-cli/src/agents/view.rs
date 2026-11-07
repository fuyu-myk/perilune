//! Draws the panel: agents and their subagents in a table grouped by state, the selected
//! one in full beside it (or over it on a narrow screen), and a footer for messages and
//! questions. Every cell wraps inside its column.

use std::path::Path;

use perilune_proto::AgentState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use unicode_width::UnicodeWidthStr;

use perilune_client::claude::{Subagent, ToolCall};
use perilune_client::{ago, folder_name};
use perilune_safety::text::strip;

use super::Entry;
use super::actions::Action;
use super::conversation::{SubState, sub_state};
use super::detail::{self, DetailLook, Header, Tab};
use super::panel::{Focus, Mode, Panel};
use super::wrap::wrap_fit;
use crate::sessions::truncate;

/// Below this width the detail pane takes the whole screen when it is shown.
const SIDE_BY_SIDE_FROM: u16 = 100;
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
/// A confirmation's question gets up to this many lines.
const MAX_QUESTION_LINES: usize = 4;
pub const ORANGE: Color = Color::Indexed(208);
const ACCENT: Color = Color::Cyan;

/// A session's screen, or a few lines about an agent that has none to show.
#[derive(Debug)]
pub struct Preview {
    pub lines: Vec<Line<'static>>,
    /// A terminal's screen, wrapped as a terminal would and kept to its bottom, rather than
    /// prose wrapped at spaces.
    pub screen: bool,
}

/// Where things were drawn, so a click or scroll can find what it landed on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hits {
    pub list: Rect,
    /// Rows of the list, by index into the panel's rows.
    pub rows: Vec<(Rect, usize)>,
    pub detail: Rect,
    /// Lines of the conversation, by the item they belong to.
    pub blocks: Vec<(Rect, usize)>,
    pub actions: Vec<(Rect, Action)>,
    pub tabs: Vec<(Rect, Tab)>,
    /// The yes and no of a confirmation.
    pub answers: Vec<(Rect, bool)>,
    pub back: Option<Rect>,
}

/// What lies under `(x, y)` among `hits`.
pub fn at<T: Copy>(hits: &[(Rect, T)], x: u16, y: u16) -> Option<T> {
    hits.iter()
        .find(|(rect, _)| rect.contains((x, y).into()))
        .map(|(_, thing)| *thing)
}

pub fn draw(frame: &mut Frame, panel: &mut Panel, pulse: bool) -> Hits {
    let mut hits = Hits::default();
    let area = frame.area();
    let footer = footer_lines(panel, area.width);
    let [header, body, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(u16::try_from(footer.len()).unwrap_or(1)),
    ])
    .areas(area);
    draw_header(frame, header, panel);
    let wide = body.width >= SIDE_BY_SIDE_FROM;
    panel.side_by_side = wide;
    let (list, detail) = if wide {
        let [list, detail] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Fill(1)]).areas(body);
        (Some(list), Some(detail))
    } else if panel.focus == Focus::Detail && panel.pick().is_some() {
        (None, Some(body))
    } else {
        (Some(body), None)
    };
    if let Some(list) = list {
        draw_table(frame, panel, list, pulse, &mut hits);
    }
    if let Some(area) = detail
        && panel.pick().is_some()
        && let Some(pane) = draw_detail(frame, panel, area, pulse, !wide, &mut hits)
    {
        panel.detail = pane;
    }
    draw_footer(frame, footer_area, footer, panel, &mut hits);
    hits
}

fn draw_header(frame: &mut Frame, area: Rect, panel: &Panel) {
    let hints = match (&panel.mode, panel.focus) {
        (Mode::Compose(_), _) => "↵ send · esc cancel ",
        (Mode::Confirm { .. }, _) => "y yes · n no ",
        (Mode::Browse, Focus::List) => "↑↓ choose · ↵ chat · tab pane · q quit ",
        (Mode::Browse, Focus::Detail) => "↑↓ move · ↵ expand · g/G top/end · esc back ",
    };
    let pad = usize::from(area.width).saturating_sub(7 + hints.width());
    frame.render_widget(
        Line::from(vec![
            " Agents".bold(),
            Span::raw(" ".repeat(pad)),
            hints.dim(),
        ]),
        area,
    );
}

/// The footer's lines: a message being written, a question, or the status.
fn footer_lines(panel: &Panel, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width);
    match &panel.mode {
        Mode::Compose(compose) => {
            let prompt = format!(" {}", strip(&compose.prompt));
            let room = width.saturating_sub(prompt.width() + 1);
            let text: String = {
                let chars: Vec<char> = compose.text.chars().collect();
                let mut used = 0;
                let start = chars
                    .iter()
                    .rposition(|c| {
                        used += unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
                        used > room
                    })
                    .map_or(0, |index| index + 1);
                chars[start..].iter().collect()
            };
            vec![Line::from(vec![
                Span::styled(prompt, Style::new().fg(ORANGE).bold()),
                Span::raw(text),
                Span::raw("█").fg(ACCENT),
            ])]
        }
        Mode::Confirm { question, .. } => {
            let mut lines: Vec<Line> = wrap_fit(
                &strip(question),
                width.saturating_sub(1),
                MAX_QUESTION_LINES,
            )
            .into_iter()
            .map(|line| Line::styled(format!(" {line}"), Style::new().fg(ORANGE)))
            .collect();
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled("[y] Yes", Style::new().fg(ACCENT).bold()),
                Span::raw("   "),
                Span::styled("[n] No", Style::new().bold()),
            ]));
            lines
        }
        Mode::Browse => vec![Line::from(format!(" {}", panel.status)).dim()],
    }
}

fn draw_footer(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    panel: &Panel,
    hits: &mut Hits,
) {
    if matches!(panel.mode, Mode::Confirm { .. }) && area.height > 0 {
        let y = area.bottom() - 1;
        hits.answers.push((Rect::new(area.x + 1, y, 7, 1), true));
        hits.answers.push((Rect::new(area.x + 11, y, 6, 1), false));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_table(frame: &mut Frame, panel: &mut Panel, area: Rect, pulse: bool, hits: &mut Hits) {
    hits.list = area;
    let widths = column_widths(area);
    let mut rows = Vec::new();
    // Each table row's height and the panel row it shows, if any.
    let mut shapes: Vec<(u16, Option<usize>)> = Vec::new();
    let mut selected_row = None;
    let mut section = None;
    for (index, pick) in panel.rows.iter().enumerate() {
        if section != Some(pick.section) {
            section = Some(pick.section);
            let title = panel
                .sections
                .get(pick.section)
                .map_or("", |section| section.title);
            rows.push(
                Row::new([Cell::from(""), Cell::from(title)]).style(Style::new().dim().bold()),
            );
            shapes.push((1, None));
        }
        if index == panel.selected {
            selected_row = Some(rows.len());
        }
        let shaped = match (
            panel.entry_at(pick.entry),
            panel.subagent_of(pick),
            &pick.sub,
        ) {
            (_, Some(agent), Some((_, depth))) => {
                sub_row(agent, *depth, panel.now_unix, &widths, pulse)
            }
            (Some(entry), _, _) => entry_row(entry, panel.now_unix, pulse, &widths),
            _ => continue,
        };
        rows.push(shaped.0);
        shapes.push((shaped.1, Some(index)));
    }
    if rows.is_empty() {
        let note = " No agents running, finished lately or found elsewhere.";
        frame.render_widget(Paragraph::new(note).dim(), area);
        return;
    }
    panel.table.select(selected_row);
    let highlight = if panel.focus == Focus::List {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().bg(Color::DarkGray)
    };
    let table = Table::new(rows, COLUMNS)
        .flex(Flex::Start)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(highlight);
    frame.render_stateful_widget(table, area, &mut panel.table);
    let mut y = area.y;
    for (height, row) in shapes.into_iter().skip(panel.table.offset()) {
        if y >= area.bottom() {
            break;
        }
        let shown = height.min(area.bottom() - y);
        if let Some(row) = row {
            hits.rows
                .push((Rect::new(area.x, y, area.width, shown), row));
        }
        y += shown;
    }
}

fn sub_row(
    agent: &Subagent,
    depth: usize,
    now_unix: u64,
    widths: &[usize; 6],
    pulse: bool,
) -> (Row<'static>, u16) {
    let (glyph, style, time) = sub_look(agent, now_unix, pulse);
    let kind = strip(agent.kind.as_deref().unwrap_or("subagent"));
    let branch = format!("{}└ {kind}", " ".repeat(depth));
    let description = strip(agent.description.as_deref().unwrap_or("·"));
    let task = wrap_fit(&description, widths[2], MAX_ROW_LINES);
    let height = u16::try_from(task.len().max(1)).unwrap_or(1);
    let place = if agent.background {
        "background"
    } else {
        "subagent"
    };
    let row = Row::new([
        Cell::from(Span::styled(glyph, style)),
        Cell::from(truncate(&branch, widths[1])),
        Cell::from(Text::from_iter(task)),
        Cell::from(Span::raw(place).dim()),
        Cell::from(""),
        Cell::from(Line::from(time).alignment(Alignment::Right)),
    ])
    .height(height);
    (row, height)
}

/// A subagent's glyph, its style and its idle time.
pub fn sub_look(agent: &Subagent, now_unix: u64, pulse: bool) -> (&'static str, Style, String) {
    match sub_state(agent, now_unix) {
        SubState::Working => ("●", working(pulse), "active".to_owned()),
        SubState::Quiet => (
            "●",
            Style::new().fg(ORANGE),
            format!("idle {}", ago(now_unix, agent.active_unix)),
        ),
        SubState::Done => ("✓", Style::new().fg(Color::Green).dim(), "done".to_owned()),
    }
}

fn working(pulse: bool) -> Style {
    if pulse {
        Style::new().fg(Color::Green).bold()
    } else {
        Style::new().fg(Color::Green).dim()
    }
}

/// Draws the selected agent's pane, and returns it with where it was scrolled to.
fn draw_detail(
    frame: &mut Frame,
    panel: &mut Panel,
    area: Rect,
    pulse: bool,
    alone: bool,
    hits: &mut Hits,
) -> Option<detail::Detail> {
    let header = header_of(panel, pulse, alone)?;
    // The pane is drawn from the panel's agents while it changes, so it is taken out.
    let mut pane = std::mem::take(&mut panel.detail);
    let panel = &*panel;
    let conversation = panel.entry().and_then(|entry| panel.conversation_of(entry));
    let now = panel.now_unix;
    let subagent_of = |call: &ToolCall| -> Option<String> {
        let conversation = conversation?;
        let agent = conversation.subagents.iter().find(|agent| {
            call.agent.as_deref() == Some(agent.id.as_str())
                || agent.tool_use.as_deref() == Some(call.id.as_str())
        })?;
        let (_, _, time) = sub_look(agent, now, pulse);
        Some(format!("subagent {} · {time}", agent.id))
    };
    let empty = empty_note(panel);
    let cwd = panel.entry().and_then(cwd_of);
    let look = DetailLook {
        header: &header,
        focused: panel.focus == Focus::Detail,
        pulse,
        subagent_of: &subagent_of,
        empty: &empty,
        cwd: cwd.as_deref(),
    };
    detail::draw(frame, area, &mut pane, &look, hits);
    Some(pane)
}

fn cwd_of(entry: &Entry) -> Option<String> {
    match entry {
        Entry::Session(agent) => agent.status.cwd.clone(),
        Entry::Finished(run) => run.cwd.clone(),
        Entry::Elsewhere(agent) => Some(agent.agent.cwd.as_deref()?.to_str()?.to_owned()),
    }
}

/// What the chat tab says when there is no conversation to show.
fn empty_note(panel: &Panel) -> String {
    let program = match panel.entry() {
        Some(Entry::Session(agent)) => agent.status.program.as_str(),
        Some(Entry::Finished(run)) => run.program.as_str(),
        Some(Entry::Elsewhere(agent)) => agent.agent.program.as_str(),
        None => "",
    };
    if program == "claude" {
        "Its conversation was not found among Claude Code's transcripts.".into()
    } else {
        format!(
            "Perilune reads conversations from Claude Code; {program} keeps its own, so only its screen can be shown."
        )
    }
}

fn header_of(panel: &Panel, pulse: bool, back: bool) -> Option<Header> {
    let pick = panel.pick()?;
    let entry = panel.entry_at(pick.entry)?;
    let actions = panel.actions();
    let tabs = panel.tabs();
    let fields = fields(entry, panel.now_unix);
    let place = match &fields.branch {
        Some(branch) if !fields.dir.is_empty() => format!("{} ({branch})", fields.dir),
        _ => fields.dir.clone(),
    };
    if let Some(agent) = panel.subagent_of(pick) {
        let (glyph, style, time) = sub_look(agent, panel.now_unix, pulse);
        let kind = agent.kind.clone().unwrap_or_else(|| "subagent".into());
        let title = match &agent.description {
            Some(description) => format!("{kind} · {description}"),
            None => kind,
        };
        let how = if agent.background {
            "in the background"
        } else {
            "in its turn"
        };
        return Some(Header {
            dot: Span::styled(glyph, style),
            title: strip(&title),
            time,
            about: format!(
                "Subagent of {} · {}, running {how} · id {}",
                fields.program, fields.place, agent.id
            ),
            actions,
            tabs,
            back,
        });
    }
    let conversation = panel
        .conversation_of(entry)
        .map(|conversation| format!(" · Claude session {}", short(&conversation.id)))
        .unwrap_or_default();
    Some(Header {
        dot: Span::styled(fields.glyph, dot_style(entry, pulse)),
        title: format!("{} · {}", fields.program, fields.place),
        time: fields.time.clone(),
        about: format!("{place}{conversation}"),
        actions,
        tabs,
        back,
    })
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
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
    // Names, titles and folders come from agents and the file system: nothing in them
    // may reach the terminal as an escape.
    Fields {
        glyph: glyph(entry),
        state,
        program: strip(&program),
        task: strip(&task.unwrap_or_else(|| "·".to_owned())),
        place: strip(&place),
        dir: dir
            .map(|dir| strip(&crate::pick::display_path(Path::new(&dir))))
            .unwrap_or_default(),
        branch: branch.map(|branch| strip(&branch)),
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

fn entry_row(
    entry: &Entry,
    now_unix: u64,
    pulse: bool,
    widths: &[usize; 6],
) -> (Row<'static>, u16) {
    let fields = fields(entry, now_unix);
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
        Cell::from(Span::styled(fields.glyph, dot_style(entry, pulse))),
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
        (_, Some(AgentState::Working)) => working(pulse),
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
