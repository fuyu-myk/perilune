//! Draws the agents: a table grouped by state on the left and, when the terminal is wide
//! enough, a preview of the selected one on the right.

use std::path::Path;

use perilune_proto::AgentState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use unicode_width::UnicodeWidthStr;

use perilune_client::{ago, folder_name};

use crate::sessions::truncate;

use super::{Entry, Section};

/// Below this width the preview is left out.
const PREVIEW_FROM: u16 = 100;
const HINTS: &str = "↑↓ choose · ↵ open · r refresh · q quit ";
/// Glyph, program, task, session, folder, time.
const COLUMNS: [Constraint; 6] = [
    Constraint::Length(1),
    Constraint::Length(9),
    Constraint::Fill(3),
    Constraint::Length(14),
    Constraint::Fill(2),
    Constraint::Length(8),
];
const COLUMN_SPACING: u16 = 1;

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
            Layout::horizontal([Constraint::Percentage(60), Constraint::Fill(1)]).areas(body);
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
    let widths = column_widths(area);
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
            rows.push(row(entry, model.now_unix, &widths));
            index += 1;
        }
    }
    if rows.is_empty() {
        let note = " No agents running, finished lately or found elsewhere.";
        frame.render_widget(Paragraph::new(note).dim(), area);
        return;
    }
    state.select(selected_row);
    let table = Table::new(rows, COLUMNS)
        .flex(Flex::Start)
        .column_spacing(COLUMN_SPACING)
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

/// Each column's width as the table lays them out, so cells can be cut to fit.
fn column_widths(area: Rect) -> [usize; 6] {
    let columns = Layout::horizontal(COLUMNS)
        .flex(Flex::Start)
        .spacing(COLUMN_SPACING)
        .split(Rect::new(0, 0, area.width, 1));
    std::array::from_fn(|index| usize::from(columns[index].width))
}

fn row(entry: &Entry, now_unix: u64, widths: &[usize; 6]) -> Row<'static> {
    let fields = fields(entry, now_unix);
    let folder = truncate(folder_name(&fields.dir), widths[4]);
    let mut dir = vec![Span::raw(folder.clone())];
    if let Some(branch) = fields.branch.map(|branch| format!(" ({branch})"))
        && folder.width() + branch.width() <= widths[4]
    {
        dir.push(branch.dim());
    }
    Row::new([
        Cell::from(Span::styled(fields.glyph, Style::new().fg(fields.colour))),
        Cell::from(truncate(&fields.program, widths[1])),
        Cell::from(truncate(&fields.task, widths[2])),
        Cell::from(truncate(&fields.place, widths[3])),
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

#[cfg(test)]
mod tests {
    use perilune_proto::AgentRun;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    const TASK: &str = "Refactor the parser and its tests";

    fn finished() -> Section {
        Section {
            title: "FINISHED",
            entries: vec![Entry::Finished(AgentRun {
                program: "claude".into(),
                session: "abcdefgh".into(),
                session_name: Some("parser".into()),
                task: Some(TASK.into()),
                cwd: Some("/work/perilune".into()),
                branch: Some("main".into()),
                started_unix: 0,
                ended_unix: 60,
                exit_code: Some(0),
                last_lines: Vec::new(),
            })],
        }
    }

    /// The first entry's row in a terminal this wide, too narrow for the preview.
    fn entry_row(width: u16) -> String {
        let sections = [finished()];
        let model = Model {
            sections: &sections,
            selected: 0,
            preview: None,
            status: "",
            now_unix: 120,
        };
        let mut terminal = Terminal::new(TestBackend::new(width, 4)).expect("a test terminal");
        terminal
            .draw(|frame| draw(frame, &model, &mut TableState::default()))
            .expect("drawing into memory");
        let buffer = terminal.backend().buffer();
        (0..width).map(|x| buffer[(x, 2)].symbol()).collect()
    }

    #[test]
    fn cells_too_long_for_their_column_end_in_an_ellipsis() {
        let row = entry_row(60);
        assert!(row.contains("Refactor"), "{row:?}");
        assert!(!row.contains(TASK), "{row:?}");
        assert!(row.contains("…"), "{row:?}");
        assert!(row.contains("perilune"), "{row:?}");
        assert!(
            !row.contains("(main"),
            "a branch is shown whole or not at all: {row:?}"
        );
    }

    #[test]
    fn cells_that_fit_are_left_whole() {
        let row = entry_row(99);
        assert!(row.contains(TASK), "{row:?}");
        assert!(row.contains("perilune (main)"), "{row:?}");
        assert!(!row.contains("…"), "{row:?}");
    }
}
