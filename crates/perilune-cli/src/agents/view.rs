//! Draws the agents: a table grouped by state on the left and, when the terminal is wide
//! enough, a preview of the selected one on the right.

use std::path::Path;

use perilune_proto::AgentState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};

use super::{Entry, Section};

/// Below this width the preview is left out.
const PREVIEW_FROM: u16 = 100;
const HINTS: &str = "↑↓ choose · ↵ open · r refresh · q quit ";

/// What the preview pane shows.
pub struct Preview {
    pub title: String,
    pub lines: Vec<Line<'static>>,
}

pub struct Model<'a> {
    pub sections: &'a [Section],
    /// Index among the entries, not counting section titles.
    pub selected: usize,
    pub preview: Option<&'a Preview>,
    pub status: &'a str,
    pub now_unix: u64,
}

/// How many lines the preview has room for in a terminal of this size, if any.
pub fn preview_height(area: Rect) -> Option<usize> {
    (area.width >= PREVIEW_FROM).then(|| usize::from(area.height.saturating_sub(4)))
}

pub fn draw(frame: &mut Frame, model: &Model, table: &mut TableState) {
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
            Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)]).areas(body);
        (list, Some(preview))
    } else {
        (body, None)
    };
    draw_table(frame, model, table, list);
    if let (Some(area), Some(preview)) = (preview, model.preview) {
        let block = Block::bordered()
            .border_style(Style::new().dim())
            .title(format!(" {} ", preview.title));
        frame.render_widget(Paragraph::new(preview.lines.clone()).block(block), area);
    }
}

fn draw_table(frame: &mut Frame, model: &Model, state: &mut TableState, area: Rect) {
    let mut rows = Vec::new();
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
        for entry in &section.entries {
            if index == model.selected {
                selected_row = Some(rows.len());
            }
            rows.push(row(entry, model.now_unix));
            index += 1;
        }
    }
    if rows.is_empty() {
        let note = " No agents running, finished lately or found elsewhere.";
        frame.render_widget(Paragraph::new(note).dim(), area);
        return;
    }
    state.select(selected_row);
    let widths = [
        Constraint::Length(1),
        Constraint::Length(9),
        Constraint::Fill(3),
        Constraint::Length(14),
        Constraint::Fill(2),
        Constraint::Length(8),
    ];
    let table = Table::new(rows, widths)
        .column_spacing(1)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(table, area, state);
}

/// One entry's columns as text, for the table and for `--list`.
pub struct Fields {
    pub glyph: &'static str,
    pub colour: Color,
    pub program: String,
    pub task: String,
    pub place: String,
    pub dir: String,
    pub branch: Option<String>,
    pub time: String,
}

pub fn fields(entry: &Entry, now_unix: u64) -> Fields {
    let (glyph, colour) = glyph(entry);
    let (program, task, place, dir, branch, time) = match entry {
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
            ago(now_unix, agent.status.since_unix),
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
            format!("{} ago", ago(now_unix, run.ended_unix)),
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
            ago(now_unix, agent.agent.started_unix),
        ),
    };
    Fields {
        glyph,
        colour,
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

/// The folder's own name, which is what fits a narrow column and tells projects apart.
fn folder(dir: &str) -> &str {
    dir.trim_end_matches('/')
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(dir)
}

fn row(entry: &Entry, now_unix: u64) -> Row<'static> {
    let fields = fields(entry, now_unix);
    let mut dir = vec![Span::raw(folder(&fields.dir).to_owned())];
    if let Some(branch) = fields.branch {
        dir.push(format!(" ({branch})").dim());
    }
    Row::new([
        Cell::from(Span::styled(fields.glyph, Style::new().fg(fields.colour))),
        Cell::from(fields.program),
        Cell::from(fields.task),
        Cell::from(fields.place),
        Cell::from(Line::from(dir)),
        Cell::from(Line::from(fields.time).alignment(Alignment::Right)),
    ])
}

fn glyph(entry: &Entry) -> (&'static str, Color) {
    match entry {
        Entry::Session(agent) => match agent.status.state {
            AgentState::NeedsInput => ("●", Color::Yellow),
            AgentState::Working => ("◐", Color::Cyan),
            AgentState::Waiting => ("○", Color::Reset),
        },
        Entry::Finished(run) if run.exit_code.unwrap_or(0) == 0 => ("✓", Color::Green),
        Entry::Finished(_) => ("✗", Color::Red),
        Entry::Elsewhere(_) => ("·", Color::DarkGray),
    }
}

/// "12s", "4m", "3h", "2d".
pub fn ago(now_unix: u64, then_unix: u64) -> String {
    let seconds = now_unix.saturating_sub(then_unix);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_show_the_folder_not_the_whole_path() {
        assert_eq!(folder("~/Documents/Coding/perilune"), "perilune");
        assert_eq!(folder("/work/"), "work");
        assert_eq!(folder("~"), "~");
    }

    #[test]
    fn ages_read_in_the_largest_whole_unit() {
        assert_eq!(ago(100, 88), "12s");
        assert_eq!(ago(10_000, 9_700), "5m");
        assert_eq!(ago(100_000, 90_000), "2h");
        assert_eq!(ago(400_000, 200_000), "2d");
    }
}
