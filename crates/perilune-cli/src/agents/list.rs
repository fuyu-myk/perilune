//! The list of agents: a table grouped by state, each subagent tied to its agent by the
//! lanes of a graph on the left. Every cell wraps inside its column, and the selected row
//! keeps its colours, darker on the light bar.

use perilune_client::claude::Subagent;
use perilune_client::folder_name;
use perilune_proto::AgentState;
use perilune_safety::text::strip;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use unicode_width::UnicodeWidthStr;

use super::Entry;
use super::graph::{self, Node, Piece};
use super::panel::{Focus, Panel, Pick};
use super::view::{Hits, ORANGE, dot_style, fields, sub_look};
use super::wrap::wrap_fit;
use crate::sessions::truncate;

const COLUMN_SPACING: u16 = 1;
/// A row grows to this many lines before its cells are cut.
const MAX_ROW_LINES: usize = 3;
const PROGRAM: u16 = 9;
const FOLD: &str = "▾ ";
const FOLDED: &str = "▸ ";
const NO_FOLD: &str = "  ";

/// Colours for a row: as they are, or darker on the light bar of the selected row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tone {
    pub light: bool,
}

impl Tone {
    pub const PLAIN: Tone = Tone { light: false };
    const BAR: Color = Color::Indexed(7);
    const ON_BAR: Color = Color::Indexed(0);
    /// One colour per level of the graph, and the same darker for the light bar.
    const LANES: [Color; 4] = [Color::Cyan, Color::Magenta, Color::Blue, Color::Yellow];
    const LANES_ON_BAR: [Color; 4] = [
        Color::Indexed(30),
        Color::Indexed(127),
        Color::Indexed(25),
        Color::Indexed(136),
    ];

    pub fn green(self) -> Color {
        if self.light {
            Color::Indexed(28)
        } else {
            Color::Green
        }
    }

    pub fn orange(self) -> Color {
        if self.light {
            Color::Indexed(166)
        } else {
            ORANGE
        }
    }

    pub fn red(self) -> Color {
        if self.light {
            Color::Indexed(124)
        } else {
            Color::Red
        }
    }

    fn lane(self, lane: usize) -> Color {
        let lanes = if self.light {
            Self::LANES_ON_BAR
        } else {
            Self::LANES
        };
        lanes[lane % lanes.len()]
    }
}

/// The table's columns: graph, program, task, session, folder, idle time.
fn columns(graph: u16, fold: bool) -> [Constraint; 6] {
    let program = PROGRAM + if fold { 2 } else { 0 };
    [
        Constraint::Length(graph),
        Constraint::Length(program),
        Constraint::Fill(3),
        Constraint::Length(12),
        Constraint::Fill(2),
        Constraint::Length(8),
    ]
}

/// Each column's width as the table lays them out, so cells can be wrapped to fit.
fn column_widths(area: Rect, columns: [Constraint; 6]) -> [usize; 6] {
    let laid = Layout::horizontal(columns)
        .flex(Flex::Start)
        .spacing(COLUMN_SPACING)
        .split(Rect::new(0, 0, area.width, 1));
    std::array::from_fn(|index| usize::from(laid[index].width))
}

/// What every row of the table needs to know, beyond its own agent.
struct Look<'a> {
    widths: [usize; 6],
    fold: bool,
    pulse: bool,
    now_unix: u64,
    drawn: &'a graph::Drawn,
    tone: Tone,
}

pub fn draw(frame: &mut Frame, panel: &mut Panel, area: Rect, pulse: bool, hits: &mut Hits) {
    hits.list = area;
    let nodes: Vec<Node> = panel
        .rows
        .iter()
        .map(|pick| Node {
            entry: pick.entry,
            depth: pick.sub.as_ref().map(|(_, depth)| *depth),
        })
        .collect();
    let graph_width = graph::width(&nodes);
    let fold = panel.rows.iter().any(|pick| pick.fold.is_some());
    let layout = columns(graph_width, fold);
    let widths = column_widths(area, layout);
    let drawn = graph::draw(&nodes);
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
        let selected = index == panel.selected;
        if selected {
            selected_row = Some(rows.len());
        }
        let look = Look {
            widths,
            fold,
            pulse,
            now_unix: panel.now_unix,
            drawn: &drawn[index],
            tone: Tone {
                light: selected && panel.focus == Focus::List,
            },
        };
        let shaped = match (panel.entry_at(pick.entry), panel.subagent_of(pick)) {
            (_, Some(agent)) => sub_row(agent, pick, &look),
            (Some(entry), None) => entry_row(entry, pick, &look),
            (None, None) => continue,
        };
        let (row, height) = shaped;
        rows.push(if selected {
            row.style(bar(panel.focus))
        } else {
            row
        });
        shapes.push((height, Some(index)));
    }
    if rows.is_empty() {
        let note = " No agents running, finished lately or found elsewhere.";
        frame.render_widget(Paragraph::new(note).dim(), area);
        return;
    }
    panel.table.select(selected_row);
    let table = Table::new(rows, layout)
        .flex(Flex::Start)
        .column_spacing(COLUMN_SPACING);
    frame.render_stateful_widget(table, area, &mut panel.table);
    let fold_x = area.x + graph_width + COLUMN_SPACING;
    let mut y = area.y;
    for (height, row) in shapes.into_iter().skip(panel.table.offset()) {
        if y >= area.bottom() {
            break;
        }
        let shown = height.min(area.bottom() - y);
        if let Some(row) = row {
            hits.rows
                .push((Rect::new(area.x, y, area.width, shown), row));
            if panel.rows[row].fold.is_some() {
                hits.folds.push((Rect::new(fold_x, y, 2, 1), row));
            }
        }
        y += shown;
    }
}

/// The selected row's bar: light while the list has the keys, dark while the chat does.
fn bar(focus: Focus) -> Style {
    match focus {
        Focus::List => Style::new().bg(Tone::BAR).fg(Tone::ON_BAR),
        Focus::Detail => Style::new().bg(Color::DarkGray),
    }
}

/// The graph's cell: the row's own line, with its dot, then the lanes that run on beside
/// its wrapped lines.
fn graph_cell(look: &Look, dot: Span<'static>, height: usize) -> Cell<'static> {
    let spans = |pieces: &[Piece]| -> Line<'static> {
        pieces
            .iter()
            .map(|piece| match piece {
                Piece::Lane(lane, text) => {
                    Span::styled(*text, Style::new().fg(look.tone.lane(*lane)))
                }
                Piece::Dot => dot.clone(),
                Piece::Blank => Span::raw(" "),
            })
            .collect()
    };
    let mut lines = vec![spans(&look.drawn.first)];
    lines.extend((1..height).map(|_| spans(&look.drawn.rest)));
    Cell::from(Text::from(lines))
}

/// The program column: a fold marker when the row has rows below it, then the name.
fn named(name: &str, pick: &Pick, look: &Look) -> String {
    let marker = match pick.fold {
        _ if !look.fold => "",
        Some(false) => FOLD,
        Some(true) => FOLDED,
        None => NO_FOLD,
    };
    truncate(&format!("{marker}{name}"), look.widths[1])
}

fn entry_row(entry: &Entry, pick: &Pick, look: &Look) -> (Row<'static>, u16) {
    let fields = fields(entry, look.now_unix);
    let widths = &look.widths;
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
        Some(AgentState::Working) => Style::new().fg(look.tone.green()),
        _ => Style::new(),
    };
    let dot = Span::styled(fields.glyph, dot_style(entry, look.pulse, look.tone));
    let row = Row::new([
        graph_cell(look, dot, height),
        Cell::from(named(&fields.program, pick, look)),
        Cell::from(Text::from_iter(task)),
        Cell::from(Text::from_iter(place)),
        Cell::from(Text::from(dir)),
        Cell::from(Line::styled(fields.time, time_style).alignment(Alignment::Right)),
    ]);
    let height = u16::try_from(height).unwrap_or(1);
    (row.height(height), height)
}

fn sub_row(agent: &Subagent, pick: &Pick, look: &Look) -> (Row<'static>, u16) {
    let (glyph, style, time) = sub_look(agent, look.now_unix, look.pulse, look.tone);
    let kind = strip(agent.kind.as_deref().unwrap_or("subagent"));
    let description = strip(agent.description.as_deref().unwrap_or("·"));
    let task = wrap_fit(&description, look.widths[2], MAX_ROW_LINES);
    let height = task.len().max(1);
    let place = if agent.background {
        "background"
    } else {
        "subagent"
    };
    let time_style = if time == "active" {
        Style::new().fg(look.tone.green())
    } else {
        Style::new()
    };
    let row = Row::new([
        graph_cell(look, Span::styled(glyph, style), height),
        Cell::from(named(&kind, pick, look)),
        Cell::from(Text::from_iter(task)),
        Cell::from(Span::raw(place).dim()),
        Cell::from(""),
        Cell::from(Line::styled(time, time_style).alignment(Alignment::Right)),
    ]);
    let height = u16::try_from(height).unwrap_or(1);
    (row.height(height), height)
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
