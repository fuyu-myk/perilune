use perilune_proto::{AgentRun, AgentStatus, SessionId, SessionInfo};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use super::*;
use crate::agents::InSession;

const TASK: &str = "Refactor the parser and its tests";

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
    })
}

fn in_session(state: AgentState) -> Entry {
    let id: SessionId = "abcdefgh".parse().expect("a session id");
    Entry::Session(InSession {
        session: SessionInfo {
            id,
            name: None,
            host_pid: 1,
            shell_pid: 2,
            cwd: None,
            title: None,
            created_unix: 0,
            attached: false,
            foreground: None,
        },
        status: AgentStatus {
            program: "claude".into(),
            state,
            task: Some("Review".into()),
            message: None,
            cwd: Some("/work/perilune".into()),
            started_unix: 0,
            since_unix: 0,
        },
        branch: None,
    })
}

struct Drawn {
    buffer: Buffer,
    hits: Hits,
}

/// The entries drawn in a terminal this wide, too narrow for the preview.
fn drawn(entries: Vec<Entry>, width: u16, height: u16) -> Drawn {
    let sections = [Section {
        title: "FINISHED",
        entries,
    }];
    let model = Model {
        sections: &sections,
        selected: 0,
        preview: None,
        status: "",
        now_unix: 120,
        pulse: true,
    };
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a test terminal");
    let mut hits = Hits::default();
    terminal
        .draw(|frame| hits = draw(frame, &model, &mut TableState::default()))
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

#[test]
fn long_cells_wrap_inside_their_column() {
    let drawn = drawn(vec![finished(TASK)], 60, 8);
    let rows: Vec<String> = (2..5).map(|y| line(&drawn.buffer, y)).collect();
    let text = rows.join("\n");
    assert!(text.contains("Refactor"), "{text}");
    assert!(text.contains("tests"), "{text}");
    assert!(!text.contains('…'), "{text}");
    assert!(
        text.contains("(main)"),
        "the branch moves under the folder: {text}"
    );
    assert_eq!(drawn.hits.entries[0].0.height, 3, "{text}");
}

#[test]
fn cells_past_three_lines_end_in_an_ellipsis() {
    let long = TASK.repeat(4);
    let drawn = drawn(vec![finished(&long)], 60, 8);
    let text: String = (2..6).map(|y| line(&drawn.buffer, y) + "\n").collect();
    assert!(text.contains('…'), "{text}");
    assert_eq!(drawn.hits.entries[0].0.height, 3, "{text}");
}

#[test]
fn cells_that_fit_stay_on_one_line() {
    let drawn = drawn(vec![finished(TASK)], 99, 6);
    let row = line(&drawn.buffer, 2);
    assert!(row.contains(TASK), "{row:?}");
    assert!(row.contains("perilune (main)"), "{row:?}");
    assert_eq!(drawn.hits.entries[0].0.height, 1);
}

#[test]
fn clicks_find_the_entry_under_them() {
    let drawn = drawn(vec![finished("one"), finished("two")], 80, 8);
    assert_eq!(drawn.hits.entry_at(10, 1), None, "the section title");
    assert_eq!(drawn.hits.entry_at(10, 2), Some(0));
    assert_eq!(drawn.hits.entry_at(10, 3), Some(1));
    assert_eq!(drawn.hits.entry_at(10, 6), None);
}

#[test]
fn working_agents_are_green_and_waiting_ones_orange() {
    let working = in_session(AgentState::Working);
    assert_eq!(dot_style(&working, true).fg, Some(Color::Green));
    assert_eq!(dot_style(&working, false).fg, Some(Color::Green));
    assert_ne!(dot_style(&working, true), dot_style(&working, false));
    for state in [AgentState::Waiting, AgentState::NeedsInput] {
        assert_eq!(dot_style(&in_session(state), true).fg, Some(ORANGE));
    }
}

#[test]
fn the_time_is_how_long_an_agent_has_idled() {
    assert_eq!(fields(&in_session(AgentState::Working), 120).time, "active");
    assert_eq!(
        fields(&in_session(AgentState::Waiting), 120).time,
        "idle 2m"
    );
    assert_eq!(fields(&finished(TASK), 120).time, "1m ago");
}
