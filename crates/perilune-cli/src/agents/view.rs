//! Draws the panel: the list of agents and their subagents, the selected one in full
//! beside it (or over it on a narrow screen), and a footer for messages and questions.

use std::path::Path;

use perilune_proto::AgentState;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use perilune_client::Harness;
use perilune_client::ago;
use perilune_client::chat::ToolCall;
use perilune_client::claude::Subagent;
use perilune_safety::text::strip;

use super::Entry;
use super::actions::Action;
use super::conversation::{SubState, sub_state};
use super::detail::{self, DetailLook, Header, Tab};
use super::list::{self, Tone};
use super::panel::{Focus, Mode, Panel};
use super::wrap::{titled, wrap_fit};

/// Below this width the detail pane takes the whole screen when it is shown.
const SIDE_BY_SIDE_FROM: u16 = 100;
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
    /// The fold markers of rows with others below them.
    pub folds: Vec<(Rect, usize)>,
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
    let heading = header_lines(panel, area.width);
    let [header, body, footer_area] = Layout::vertical([
        Constraint::Length(u16::try_from(heading.len()).unwrap_or(1).max(1)),
        Constraint::Fill(1),
        Constraint::Length(u16::try_from(footer.len()).unwrap_or(1)),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(heading), header);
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
        list::draw(frame, panel, list, pulse, &mut hits);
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

/// The title and key hints, the hints wrapping under it when the terminal is narrow.
fn header_lines(panel: &Panel, width: u16) -> Vec<Line<'static>> {
    let hints = match (&panel.mode, panel.focus) {
        (Mode::Compose(_), _) => "↵ send · esc cancel",
        (Mode::Confirm { .. }, _) => "y yes · n no",
        (Mode::Browse, Focus::List) => "↑↓ choose · ↵ chat · tab pane · q quit",
        (Mode::Browse, Focus::Detail) => "↑↓ move · ↵ expand · g/G top/end · esc back",
    };
    titled(" Agents".bold(), hints, width)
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
        // Nothing to report takes no room.
        Mode::Browse if panel.status.is_empty() => Vec::new(),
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

/// A subagent's glyph, its style and its idle time.
pub fn sub_look(
    agent: &Subagent,
    now_unix: u64,
    pulse: bool,
    tone: Tone,
) -> (&'static str, Style, String) {
    match sub_state(agent, now_unix) {
        SubState::Working => ("●", working(pulse, tone), "active".to_owned()),
        SubState::Quiet => (
            "●",
            Style::new().fg(tone.orange()),
            format!("idle {}", ago(now_unix, agent.active_unix)),
        ),
        SubState::Done => ("✓", Style::new().fg(tone.green()).dim(), "done".to_owned()),
    }
}

fn working(pulse: bool, tone: Tone) -> Style {
    if pulse {
        Style::new().fg(tone.green()).bold()
    } else {
        Style::new().fg(tone.green()).dim()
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
        let (_, _, time) = sub_look(agent, now, pulse, Tone::PLAIN);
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
    match Harness::of(program) {
        Some(Harness::Claude) => {
            "Its conversation was not found among Claude Code's transcripts.".into()
        }
        Some(Harness::Codex) => {
            "Its conversation was not found among Codex's sessions; Codex writes one at the first prompt.".into()
        }
        Some(Harness::Gemini) => "Its conversation was not found among Gemini CLI's chats.".into(),
        None => format!(
            "Perilune reads conversations from Claude Code, Codex and Gemini CLI; {program} keeps its own, so only its screen can be shown."
        ),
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
        let (glyph, style, time) = sub_look(agent, panel.now_unix, pulse, Tone::PLAIN);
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
        .map(|conversation| {
            let harness = conversation.harness.name();
            format!(" · {harness} session {}", short(&conversation.id))
        })
        .unwrap_or_default();
    Some(Header {
        dot: Span::styled(fields.glyph, dot_style(entry, pulse, Tone::PLAIN)),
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

fn glyph(entry: &Entry) -> &'static str {
    match entry {
        Entry::Finished(run) => match run.exit_code {
            Some(0) => "✓",
            Some(_) => "✗",
            // No exit code came, as from a shell without Perilune's integration.
            None => "○",
        },
        _ if state_of(entry).is_some() => "●",
        _ => "·",
    }
}

/// Working agents pulse green; those waiting for you are orange.
pub fn dot_style(entry: &Entry, pulse: bool, tone: Tone) -> Style {
    match (entry, state_of(entry)) {
        (_, Some(AgentState::Working)) => working(pulse, tone),
        (_, Some(AgentState::NeedsInput)) => Style::new().fg(tone.orange()).bold(),
        (_, Some(AgentState::Waiting)) => Style::new().fg(tone.orange()),
        (Entry::Finished(run), None) => match run.exit_code {
            Some(0) => Style::new().fg(tone.green()),
            Some(_) => Style::new().fg(tone.red()),
            None => Style::new().fg(Color::DarkGray),
        },
        _ => Style::new().fg(Color::DarkGray),
    }
}

#[cfg(test)]
mod tests;
