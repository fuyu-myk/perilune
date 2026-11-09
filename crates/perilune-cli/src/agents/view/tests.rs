use perilune_proto::AgentRun;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use ratatui::style::Modifier;

use super::*;
use crate::agents::Section;
use crate::agents::actions::Op;
use crate::agents::fixtures::{conversation, in_session, subagent};

const TASK: &str = "Refactor the parser and its tests";
const NOW: u64 = 120;

fn finished(task: &str) -> Entry {
    Entry::Finished(AgentRun {
        program: "claude".into(),
        session: "abcdefgh".into(),
        session_name: Some("parser".into()),
        task: Some(task.into()),
        cwd: Some("/work/perilune".into()),
        branch: Some("main".into()),
        started_unix: 0,
        ended_unix: 60,
        exit_code: Some(0),
        last_lines: Vec::new(),
        conversation: None,
    })
}

fn panel(entries: Vec<Entry>) -> Panel {
    Panel::new(
        vec![Section {
            title: "FINISHED",
            entries,
        }],
        NOW,
    )
}

struct Drawn {
    buffer: Buffer,
    hits: Hits,
}

fn drawn(panel: &mut Panel, width: u16, height: u16) -> Drawn {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a test terminal");
    let mut hits = Hits::default();
    terminal
        .draw(|frame| hits = draw(frame, panel, true))
        .expect("drawing into memory");
    Drawn {
        buffer: terminal.backend().buffer().clone(),
        hits,
    }
}

fn line(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

fn screen(buffer: &Buffer) -> String {
    (0..buffer.area.height)
        .map(|y| line(buffer, y) + "\n")
        .collect()
}

#[test]
fn long_cells_wrap_inside_their_column() {
    let drawn = drawn(&mut panel(vec![finished(TASK)]), 60, 8);
    let rows: Vec<String> = (2..5).map(|y| line(&drawn.buffer, y)).collect();
    let text = rows.join("\n");
    assert!(text.contains("Refactor"), "{text}");
    assert!(text.contains("tests"), "{text}");
    assert!(!text.contains('…'), "{text}");
    assert!(
        text.contains("(main)"),
        "the branch moves under the folder: {text}"
    );
    assert_eq!(drawn.hits.rows[0].0.height, 3, "{text}");
}

#[test]
fn cells_past_three_lines_end_in_an_ellipsis() {
    let long = TASK.repeat(4);
    let drawn = drawn(&mut panel(vec![finished(&long)]), 60, 8);
    assert!(screen(&drawn.buffer).contains('…'));
    assert_eq!(drawn.hits.rows[0].0.height, 3);
}

#[test]
fn cells_that_fit_stay_on_one_line() {
    let drawn = drawn(&mut panel(vec![finished(TASK)]), 99, 6);
    let row = line(&drawn.buffer, 2);
    assert!(row.contains(TASK), "{row:?}");
    assert!(row.contains("perilune (main)"), "{row:?}");
    assert_eq!(drawn.hits.rows[0].0.height, 1);
}

#[test]
fn clicks_find_the_row_under_them() {
    let drawn = drawn(&mut panel(vec![finished("one"), finished("two")]), 80, 8);
    assert_eq!(at(&drawn.hits.rows, 10, 1), None, "the section title");
    assert_eq!(at(&drawn.hits.rows, 10, 2), Some(0));
    assert_eq!(at(&drawn.hits.rows, 10, 3), Some(1));
    assert_eq!(at(&drawn.hits.rows, 10, 6), None);
}

#[test]
fn wide_screens_show_the_agent_beside_the_list_with_its_actions() {
    let mut panel = panel(vec![in_session(AgentState::Waiting)]);
    let drawn = drawn(&mut panel, 140, 16);
    let text = screen(&drawn.buffer);
    assert!(text.contains("claude · parser"), "{text}");
    assert!(text.contains("[i] Interrupt"), "{text}");
    assert!(text.contains("[x] Stop"), "{text}");
    let labels: Vec<Action> = drawn
        .hits
        .actions
        .iter()
        .map(|(_, action)| *action)
        .collect();
    assert_eq!(
        labels,
        [
            Action::Interrupt,
            Action::Message,
            Action::Stop,
            Action::Open
        ]
    );
    assert!(drawn.hits.detail.x > drawn.hits.list.x);
    assert_eq!(
        drawn.hits.list.bottom(),
        16,
        "no footer while there is nothing to say"
    );
    panel.status = "Sent.".into();
    let drawn = self::drawn(&mut panel, 140, 16);
    assert_eq!(drawn.hits.list.bottom(), 15);
    assert!(line(&drawn.buffer, 15).contains("Sent."));
}

#[test]
fn narrow_screens_show_the_agent_alone_with_a_way_back() {
    let mut panel = panel(vec![in_session(AgentState::Working)]);
    panel.focus = Focus::Detail;
    let drawn = drawn(&mut panel, 70, 12);
    assert!(line(&drawn.buffer, 1).contains("‹ Agents"));
    assert!(drawn.hits.back.is_some());
    assert!(drawn.hits.rows.is_empty(), "the list is out of sight");
}

#[test]
fn subagents_sit_under_their_agent() {
    let mut entry = in_session(AgentState::Working);
    if let Entry::Session(agent) = &mut entry {
        agent.conversation = Some(conversation(vec![subagent("a1", true, false, NOW)]));
    }
    let drawn = drawn(&mut panel(vec![entry]), 90, 8);
    let row = line(&drawn.buffer, 3);
    assert!(
        row.starts_with("┗━ ●"),
        "a branch from the agent's lane: {row:?}"
    );
    assert!(row.contains("Explore"), "{row:?}");
    assert!(row.contains("Find the parser"), "{row:?}");
    assert_eq!(
        drawn.buffer[(0, 3)].fg,
        Color::Cyan,
        "the first lane's colour"
    );
    assert!(row.contains("background"), "{row:?}");
    assert!(row.contains("active"), "{row:?}");
    assert_eq!(at(&drawn.hits.rows, 5, 3), Some(1));
}

#[test]
fn the_selected_row_keeps_its_colours_darker_on_the_bar() {
    let mut panel = panel(vec![in_session(AgentState::Working)]);
    let drawn = drawn(&mut panel, 90, 6);
    let row = line(&drawn.buffer, 2);
    let active = u16::try_from(row.find("active").expect("the idle time")).expect("narrow");
    let cell = &drawn.buffer[(active, 2)];
    assert_eq!(cell.fg, Color::Indexed(28), "green, darker");
    assert_eq!(cell.bg, Color::Indexed(7));
    assert!(!cell.modifier.contains(Modifier::REVERSED));
    assert_eq!(drawn.buffer[(0, 2)].fg, Color::Indexed(28), "the dot too");
    panel.focus = Focus::Detail;
    let drawn = self::drawn(&mut panel, 140, 6);
    assert_eq!(
        drawn.buffer[(0, 2)].fg,
        Color::Green,
        "plain on the dark bar"
    );
}

#[test]
fn questions_take_the_footer_with_buttons_for_the_answer() {
    let mut panel = panel(vec![in_session(AgentState::Working)]);
    panel.mode = Mode::Confirm {
        question: "Stop claude in parser?".into(),
        op: Op::Open,
    };
    let drawn = drawn(&mut panel, 80, 10);
    assert!(line(&drawn.buffer, 8).contains("Stop claude in parser?"));
    assert!(line(&drawn.buffer, 9).contains("[y] Yes"));
    assert_eq!(at(&drawn.hits.answers, 2, 9), Some(true));
    assert_eq!(at(&drawn.hits.answers, 12, 9), Some(false));
}

#[test]
fn working_agents_are_green_and_waiting_ones_orange() {
    let working = in_session(AgentState::Working);
    assert_eq!(
        dot_style(&working, true, Tone::PLAIN).fg,
        Some(Color::Green)
    );
    assert_eq!(
        dot_style(&working, false, Tone::PLAIN).fg,
        Some(Color::Green)
    );
    assert_ne!(
        dot_style(&working, true, Tone::PLAIN),
        dot_style(&working, false, Tone::PLAIN)
    );
    for state in [AgentState::Waiting, AgentState::NeedsInput] {
        assert_eq!(
            dot_style(&in_session(state), true, Tone::PLAIN).fg,
            Some(ORANGE)
        );
    }
}

#[test]
fn the_time_is_how_long_an_agent_has_idled() {
    assert_eq!(fields(&in_session(AgentState::Working), NOW).time, "active");
    assert_eq!(
        fields(&in_session(AgentState::Waiting), NOW).time,
        "idle 2m"
    );
    assert_eq!(fields(&finished(TASK), NOW).time, "1m ago");
}

#[test]
fn a_finished_agent_whose_exit_code_never_came_is_not_shown_as_a_success() {
    let ended = |exit_code| match finished(TASK) {
        Entry::Finished(run) => Entry::Finished(AgentRun { exit_code, ..run }),
        other => other,
    };
    let shown = |exit_code| {
        let entry = ended(exit_code);
        (glyph(&entry), dot_style(&entry, false, Tone::PLAIN).fg)
    };
    assert_eq!(shown(Some(0)), ("✓", Some(Tone::PLAIN.green())));
    assert_eq!(shown(Some(2)), ("✗", Some(Tone::PLAIN.red())));
    assert_eq!(shown(None), ("○", Some(Color::DarkGray)));
}
