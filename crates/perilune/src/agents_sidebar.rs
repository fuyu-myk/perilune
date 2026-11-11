//! The agents sidebar: every agent at a glance down the right of a window, grouped by
//! what it needs, in the terminal's font. Clicking one shows its session.

use iced::widget::{Column, Space, button, column, container, row, text};
use iced::{Background, Border, Color, Element, Fill, Font, Length, window};
use perilune_a11y::ids::hash_of;
use perilune_proto::{AgentRun, AgentState};
use perilune_safety::text::strip;

use crate::agents::Shown;
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

pub const WIDTH: f32 = 300.0;
/// Agents waiting for you are orange, as in `peri agents`.
const ORANGE: usize = 208;

/// Colours and the font the sidebar draws with.
struct Colors {
    font: Font,
    text: Color,
    muted: Color,
    panel: Color,
    hover: Color,
    border: Color,
    working: Color,
    waiting: Color,
    good: Color,
    bad: Color,
}

impl Colors {
    fn of(app: &App) -> Self {
        let palette = &app.palette;
        let alpha = crate::glass::background_alpha(&app.config);
        Self {
            font: app.widget_font,
            text: to_iced(palette.foreground),
            muted: to_iced(mix(palette.foreground, palette.background, 0.45)),
            panel: to_iced(mix(palette.background, palette.foreground, 0.04)).scale_alpha(alpha),
            hover: to_iced(mix(palette.background, palette.foreground, 0.1)),
            border: to_iced(mix(palette.background, palette.foreground, 0.14)),
            working: to_iced(palette.indexed[2]),
            waiting: to_iced(palette.indexed[ORANGE]),
            good: to_iced(palette.indexed[2]),
            bad: to_iced(palette.indexed[1]),
        }
    }

    /// A finished agent's dot: muted when its shell never reported an exit code.
    fn ended(&self, exit_code: Option<i32>) -> Color {
        match exit_code {
            Some(0) => self.good,
            Some(_) => self.bad,
            None => self.muted,
        }
    }
}

/// What one card shows.
struct Card {
    dot: Color,
    title: String,
    age: String,
    detail: Option<String>,
    place: String,
    open: Option<Message>,
    /// What the card stands for, the same as it moves between sections and its words
    /// change: a live session, one finished run, or an agent in another app.
    identity: u64,
}

/// Each agent card as a screen reader reads it: its section and what it says, the
/// session a click on it shows, when there is one, and what it stands for.
pub fn entries(
    app: &App,
    window: window::Id,
) -> Vec<(String, Option<perilune_proto::SessionId>, u64)> {
    let Some(shown) = &app.agents.shown else {
        return Vec::new();
    };
    let colors = Colors::of(app);
    sections(window, shown, &colors)
        .into_iter()
        .flat_map(|(section, cards)| {
            cards.into_iter().map(move |card| {
                let words = [
                    Some(card.title),
                    Some(card.age),
                    card.detail,
                    Some(card.place),
                ]
                .into_iter()
                .flatten()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
                let session = match card.open {
                    Some(Message::OpenAgent(_, session)) => Some(session),
                    _ => None,
                };
                (
                    format!("{}: {words}", section.to_lowercase()),
                    session,
                    card.identity,
                )
            })
        })
        .collect()
}

pub fn view<'a>(app: &App, window: window::Id) -> Element<'a, Message> {
    let colors = Colors::of(app);
    let font = colors.font;
    let close = button(text("×").size(15).color(colors.muted).font(font))
        .padding([0, 8])
        .style(button::text)
        .on_press(Message::Action(
            window,
            perilune_config::AppAction::AgentsSidebar,
        ));
    let header = row![
        text("Agents").size(14).color(colors.text).font(font),
        Space::new().width(Fill),
        close
    ]
    .align_y(iced::Center);
    let mut list = Column::new().spacing(4);
    match &app.agents.shown {
        None => {
            list = list.push(
                text("Looking for agents…")
                    .size(12)
                    .color(colors.muted)
                    .font(font),
            );
        }
        Some(shown) if shown.board.is_empty() => {
            list = list.push(
                text("No agents running, finished lately or found elsewhere.")
                    .size(12)
                    .color(colors.muted)
                    .font(font),
            );
        }
        Some(shown) => {
            for (title, cards) in sections(window, shown, &colors) {
                if cards.is_empty() {
                    continue;
                }
                let title = text(title).size(11).color(colors.muted).font(font);
                list = list.push(container(title).padding([8, 2]));
                for card in cards {
                    list = list.push(card_view(card, &colors));
                }
            }
        }
    }
    let panel = colors.panel;
    let border = colors.border;
    container(
        column![header, crate::chrome::quiet_scroll(list)]
            .spacing(8)
            .padding([10, 12]),
    )
    .width(Length::Fixed(WIDTH))
    .height(Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(panel)),
        border: Border {
            color: border,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn sections(window: window::Id, shown: &Shown, colors: &Colors) -> Vec<(&'static str, Vec<Card>)> {
    let now = shown.at_unix;
    let ago = |then: u64| perilune_client::ago(now, then);
    // Working agents are green, the rest orange; the time is how long one has idled.
    let live = |state: AgentState, since: u64| match state {
        AgentState::Working => (colors.working, "active".to_owned()),
        AgentState::NeedsInput | AgentState::Waiting => {
            (colors.waiting, format!("idle {}", ago(since)))
        }
    };
    let folder = |cwd: Option<&str>| {
        let Some(cwd) = cwd else {
            return String::new();
        };
        let name = strip(perilune_client::folder_name(cwd));
        match shown.branches.get(cwd) {
            Some(branch) => format!("{name} ({})", strip(branch)),
            None => name,
        }
    };
    let session = |agent: &perilune_client::SessionAgent| {
        let (dot, age) = live(agent.status.state, agent.status.since_unix);
        Card {
            dot,
            title: strip(&format!(
                "{} · {}",
                agent.status.program,
                agent.session.label()
            )),
            age,
            detail: agent
                .status
                .message
                .as_deref()
                .or(agent.status.task.as_deref())
                .map(strip),
            place: folder(agent.status.cwd.as_deref()),
            open: Some(Message::OpenAgent(window, agent.session.id)),
            identity: hash_of(&("session", agent.session.id)),
        }
    };
    let finished = |run: &AgentRun| {
        let live = run
            .session
            .parse::<perilune_proto::SessionId>()
            .ok()
            .filter(|id| shown.live.contains(id));
        Card {
            dot: colors.ended(run.exit_code),
            title: strip(&format!(
                "{} · {}",
                run.program,
                run.session_name.as_deref().unwrap_or(&run.session)
            )),
            age: format!("{} ago", ago(run.ended_unix)),
            detail: run.task.as_deref().map(strip),
            place: folder(run.cwd.as_deref()),
            open: live.map(|id| Message::OpenAgent(window, id)),
            identity: hash_of(&(
                "run",
                &run.session,
                &run.program,
                run.started_unix,
                run.ended_unix,
            )),
        }
    };
    let elsewhere = |agent: &perilune_client::ExternalAgent| {
        let (dot, age) = agent
            .activity
            .map_or((colors.muted, String::new()), |activity| {
                live(activity.state, activity.since_unix)
            });
        Card {
            dot,
            title: strip(&format!(
                "{} · in {}",
                agent.program,
                agent.app.as_deref().unwrap_or("another app")
            )),
            age,
            detail: None,
            place: folder(agent.cwd.as_deref().and_then(|cwd| cwd.to_str())),
            open: None,
            identity: hash_of(&("elsewhere", agent.pid, agent.started_unix)),
        }
    };
    let board = &shown.board;
    vec![
        ("NEEDS YOU", board.needs_you.iter().map(session).collect()),
        ("WORKING", board.working.iter().map(session).collect()),
        ("WAITING", board.waiting.iter().map(session).collect()),
        ("FINISHED", board.finished.iter().map(finished).collect()),
        ("ELSEWHERE", board.elsewhere.iter().map(elsewhere).collect()),
    ]
}

fn card_view<'a>(card: Card, colors: &Colors) -> Element<'a, Message> {
    let (font, text_color, muted, hover) = (colors.font, colors.text, colors.muted, colors.hover);
    let dimmed = card.open.is_none();
    let title_color = if dimmed { muted } else { text_color };
    let mut body = Column::new().spacing(2).push(
        row![
            text("●").size(10).color(card.dot).font(font),
            text(card.title)
                .size(13)
                .color(title_color)
                .font(font)
                .width(Fill),
            text(card.age).size(11).color(muted).font(font),
        ]
        .spacing(8)
        .align_y(iced::Center),
    );
    if let Some(detail) = card.detail {
        body = body.push(text(detail).size(12).color(title_color).font(font));
    }
    if !card.place.is_empty() {
        body = body.push(text(card.place).size(11).color(muted).font(font));
    }
    button(body)
        .padding([6, 8])
        .width(Fill)
        .on_press_maybe(card.open)
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered)
                .then_some(Background::Color(hover)),
            text_color,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        let grey = |level: f32| Color::from_rgb(level, level, level);
        Colors {
            font: Font::DEFAULT,
            text: grey(0.0),
            muted: grey(0.1),
            panel: grey(0.2),
            hover: grey(0.3),
            border: grey(0.4),
            working: grey(0.5),
            waiting: grey(0.6),
            good: grey(0.7),
            bad: grey(0.8),
        }
    }

    #[test]
    fn a_finished_agent_whose_exit_code_never_came_is_neither_good_nor_bad() {
        let colors = colors();
        assert_eq!(colors.ended(Some(0)), colors.good);
        assert_eq!(colors.ended(Some(2)), colors.bad);
        assert_eq!(colors.ended(None), colors.muted);
    }

    /// A session working now, two of its runs that finished, and two agents alike in
    /// another app: each card stands for something of its own.
    #[test]
    fn each_card_stands_for_something_of_its_own() {
        let id: perilune_proto::SessionId = "abcdefgh".parse().expect("a session id");
        let working = perilune_client::SessionAgent {
            session: perilune_proto::SessionInfo {
                id,
                name: None,
                host_pid: 1,
                shell_pid: 2,
                cwd: None,
                title: None,
                created_unix: 0,
                attached: true,
                foreground: None,
            },
            status: perilune_proto::AgentStatus {
                program: "claude".to_owned(),
                state: AgentState::Working,
                task: None,
                message: None,
                cwd: None,
                started_unix: 50,
                since_unix: 50,
                pid: None,
            },
        };
        let run = |started_unix, ended_unix| AgentRun {
            program: "claude".to_owned(),
            session: id.to_string(),
            session_name: None,
            task: None,
            cwd: None,
            branch: None,
            started_unix,
            ended_unix,
            exit_code: Some(0),
            last_lines: Vec::new(),
            conversation: None,
        };
        let elsewhere = |pid| perilune_client::ExternalAgent {
            program: "codex".to_owned(),
            pid,
            cwd: None,
            started_unix: 10,
            app: Some("Zed".to_owned()),
            activity: None,
        };
        let shown = Shown {
            board: perilune_client::Board {
                working: vec![working],
                finished: vec![run(10, 20), run(30, 40)],
                elsewhere: vec![elsewhere(7), elsewhere(8)],
                ..perilune_client::Board::default()
            },
            branches: std::collections::HashMap::new(),
            live: std::collections::HashSet::from([id]),
            at_unix: 100,
        };
        let identities: Vec<u64> = sections(window::Id::unique(), &shown, &colors())
            .into_iter()
            .flat_map(|(_, cards)| cards.into_iter().map(|card| card.identity))
            .collect();
        let distinct: std::collections::HashSet<u64> = identities.iter().copied().collect();
        assert_eq!(identities.len(), 5);
        assert_eq!(distinct.len(), 5, "{identities:?}");
    }
}
