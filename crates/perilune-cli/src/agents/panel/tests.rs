use crossterm::event::KeyEventState;
use perilune_proto::{AgentRun, AgentState};
use ratatui::layout::Rect;

use super::*;
use crate::agents::fixtures::{conversation, elsewhere, in_session, subagent};

const NOW: u64 = 100_000;

fn run(ended_unix: u64) -> Entry {
    Entry::Finished(AgentRun {
        program: "claude".into(),
        session: "abcdefgh".into(),
        session_name: None,
        task: None,
        cwd: None,
        branch: None,
        started_unix: 0,
        ended_unix,
        exit_code: Some(0),
        last_lines: Vec::new(),
        conversation: None,
    })
}

fn section(entries: Vec<Entry>) -> Vec<Section> {
    vec![Section {
        title: "AGENTS",
        entries,
    }]
}

/// A panel whose rows were drawn one per line from the third line down.
fn panel(entries: Vec<Entry>) -> Panel {
    let mut panel = Panel::new(section(entries), NOW);
    panel.hits = Hits {
        list: Rect::new(0, 1, 40, 10),
        rows: (0..panel.rows.len())
            .map(|index| {
                let y = 2 + u16::try_from(index).expect("a small index");
                (Rect::new(0, y, 40, 1), index)
            })
            .collect(),
        detail: Rect::new(41, 1, 40, 10),
        ..Hits::default()
    };
    panel
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

fn char_key(c: char) -> Event {
    key(KeyCode::Char(c))
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn click(column: u16, row: u16) -> Event {
    mouse(MouseEventKind::Down(MouseButton::Left), column, row)
}

#[test]
fn keys_move_the_selection_and_the_focus() {
    let now = Instant::now();
    let mut panel = panel(vec![run(1), run(2), run(3)]);
    for _ in 0..3 {
        panel.on_event(&key(KeyCode::Down), now);
    }
    assert_eq!(panel.selected, 2);
    panel.on_event(&key(KeyCode::Home), now);
    assert_eq!(panel.selected, 0);
    panel.on_event(&key(KeyCode::Enter), now);
    assert_eq!(panel.focus, Focus::Detail);
    assert_eq!(panel.on_event(&key(KeyCode::Esc), now), Command::Nothing);
    assert_eq!(panel.focus, Focus::List);
    assert_eq!(panel.on_event(&key(KeyCode::Esc), now), Command::Quit);
    assert_eq!(panel.on_event(&char_key('q'), now), Command::Quit);
}

#[test]
fn a_click_selects_and_a_second_quick_one_opens_the_session() {
    let now = Instant::now();
    let mut panel = panel(vec![
        in_session(AgentState::Working),
        in_session(AgentState::Waiting),
    ]);
    assert_eq!(panel.on_event(&click(5, 3), now), Command::Nothing);
    assert_eq!(panel.selected, 1);
    let soon = now + Duration::from_millis(100);
    assert_eq!(
        panel.on_event(&click(5, 3), soon),
        Command::Act(Action::Open)
    );
    let later = soon + Duration::from_secs(2);
    assert_eq!(panel.on_event(&click(5, 3), later), Command::Nothing);
    assert_eq!(panel.on_event(&click(5, 9), later), Command::Nothing);
    assert_eq!(panel.selected, 1);
}

#[test]
fn narrow_screens_open_the_chat_on_a_click() {
    let mut panel = panel(vec![run(1)]);
    panel.side_by_side = false;
    panel.on_event(&click(5, 2), Instant::now());
    assert_eq!(panel.focus, Focus::Detail);
}

#[test]
fn the_wheel_moves_the_selection_over_the_list_and_scrolls_the_chat() {
    let now = Instant::now();
    let mut panel = panel(vec![run(1), run(2), run(3)]);
    panel.on_event(&mouse(MouseEventKind::ScrollDown, 5, 4), now);
    assert_eq!(panel.selected, 1);
    panel.on_event(&mouse(MouseEventKind::ScrollUp, 5, 4), now);
    assert_eq!(panel.selected, 0);
    panel.on_event(&mouse(MouseEventKind::ScrollDown, 50, 4), now);
    assert_eq!(panel.selected, 0, "over the chat");
    panel.on_event(&mouse(MouseEventKind::ScrollDown, 90, 4), now);
    assert_eq!(panel.selected, 0, "over nothing");
}

#[test]
fn the_selection_stays_as_the_list_changes() {
    let mut panel = panel(vec![run(1), run(2), run(3)]);
    panel.on_event(&key(KeyCode::End), Instant::now());
    let chosen = panel.chosen().cloned();
    panel.replace(section(vec![run(9), run(3), run(5)]), NOW);
    assert_eq!(panel.selected, 1);
    assert_eq!(panel.chosen().cloned(), chosen);
}

#[test]
fn an_agent_that_finishes_stays_selected_as_its_finished_run() {
    let now = Instant::now();
    let mut panel = panel(vec![
        in_session(AgentState::Working),
        in_session(AgentState::Waiting),
    ]);
    panel.on_event(&key(KeyCode::Down), now);
    let mut other = in_session(AgentState::Working);
    if let Entry::Session(agent) = &mut other {
        agent.session.id = "zzzzzzzz".parse().expect("a session id");
    }
    let mut ended = run(5);
    if let Entry::Finished(finished) = &mut ended {
        finished.session = "abcdefgh".into();
    }
    panel.replace(section(vec![other, ended]), NOW);
    assert_eq!(panel.selected, 1, "the finished run of the same session");
    panel.replace(section(vec![elsewhere()]), NOW);
    assert_eq!(panel.status, "The agent you chose is gone.");
}

#[test]
fn action_keys_work_only_where_the_action_does() {
    let now = Instant::now();
    let mut panel = panel(vec![in_session(AgentState::Working), elsewhere()]);
    assert_eq!(
        panel.on_event(&char_key('x'), now),
        Command::Act(Action::Stop)
    );
    panel.on_event(&key(KeyCode::Down), now);
    assert_eq!(panel.on_event(&char_key('m'), now), Command::Nothing);
    assert!(
        panel.status.contains("Message is not possible"),
        "{}",
        panel.status
    );
}

fn composing(panel: &mut Panel) {
    panel.mode = Mode::Compose(Compose {
        prompt: "Message: ".into(),
        session: crate::agents::fixtures::session_id(),
        group: Some(4321),
        relay: None,
        text: String::new(),
    });
}

#[test]
fn a_message_is_written_then_sent_or_dropped() {
    let now = Instant::now();
    let mut panel = panel(vec![in_session(AgentState::Waiting)]);
    composing(&mut panel);
    for c in "fix it".chars() {
        panel.on_event(&char_key(c), now);
    }
    panel.on_event(&key(KeyCode::Backspace), now);
    panel.on_event(&Event::Paste("t\nnow\x1b".into()), now);
    let Command::Send(compose) = panel.on_event(&key(KeyCode::Enter), now) else {
        panic!("Enter sends");
    };
    assert_eq!(compose.text, "fix it now");
    assert_eq!(panel.mode, Mode::Browse);
    composing(&mut panel);
    panel.on_event(&char_key('x'), now);
    assert_eq!(panel.on_event(&key(KeyCode::Esc), now), Command::Nothing);
    assert_eq!(panel.mode, Mode::Browse);
    assert_eq!(panel.status, "Not sent.");
}

#[test]
fn questions_are_answered_by_key_or_click() {
    let now = Instant::now();
    let mut panel = panel(vec![in_session(AgentState::Working)]);
    let ask = |panel: &mut Panel| {
        panel.mode = Mode::Confirm {
            question: "Stop?".into(),
            op: Op::Open,
        };
    };
    ask(&mut panel);
    panel.on_event(&char_key('z'), now);
    assert!(
        matches!(panel.mode, Mode::Confirm { .. }),
        "other keys wait"
    );
    assert_eq!(panel.on_event(&char_key('y'), now), Command::Run(Op::Open));
    ask(&mut panel);
    panel.on_event(&key(KeyCode::Enter), now);
    assert!(
        matches!(panel.mode, Mode::Confirm { .. }),
        "Enter is not a yes"
    );
    assert_eq!(panel.on_event(&char_key('n'), now), Command::Nothing);
    assert_eq!(panel.mode, Mode::Browse);
    ask(&mut panel);
    panel.hits.answers = vec![
        (Rect::new(1, 11, 7, 1), true),
        (Rect::new(11, 11, 6, 1), false),
    ];
    assert_eq!(panel.on_event(&click(3, 11), now), Command::Run(Op::Open));
}

/// An agent with a finished reviewer that started a running explorer, and a finished
/// tester, each active just now.
fn family() -> Entry {
    let mut entry = in_session(AgentState::Working);
    let mut explorer = subagent("explore", true, false, NOW);
    explorer.parent = Some("review".into());
    let mut deeper = subagent("deeper", true, true, NOW);
    deeper.parent = Some("explore".into());
    if let Entry::Session(agent) = &mut entry {
        agent.conversation = Some(conversation(vec![
            subagent("review", false, true, NOW),
            explorer,
            deeper,
            subagent("test", false, true, NOW),
        ]));
    }
    entry
}

fn shown(panel: &Panel) -> Vec<(Option<&str>, Option<bool>)> {
    panel
        .rows
        .iter()
        .map(|pick| (pick.sub.as_ref().map(|(id, _)| id.as_str()), pick.fold))
        .collect()
}

#[test]
fn folding_hides_subagents_but_those_still_running() {
    let now = Instant::now();
    let mut panel = panel(vec![family()]);
    assert_eq!(
        shown(&panel),
        [
            (None, Some(false)),
            (Some("review"), Some(false)),
            (Some("explore"), Some(false)),
            (Some("deeper"), None),
            (Some("test"), None),
        ]
    );
    panel.on_event(&char_key(' '), now);
    assert_eq!(
        shown(&panel),
        [
            (None, Some(true)),
            (Some("review"), Some(false)),
            (Some("explore"), Some(false)),
        ],
        "the running explorer stays, with the row that leads to it"
    );
    panel.on_event(&key(KeyCode::Right), now);
    assert_eq!(panel.rows.len(), 5, "unfolded");
    assert_eq!(panel.focus, Focus::List);
    panel.on_event(&key(KeyCode::Down), now);
    panel.on_event(&key(KeyCode::Down), now);
    panel.on_event(&key(KeyCode::Left), now);
    assert_eq!(
        shown(&panel)[2],
        (Some("explore"), Some(true)),
        "a subagent folds its own"
    );
    assert_eq!(panel.rows.len(), 4);
    panel.on_event(&key(KeyCode::Left), now);
    assert_eq!(panel.selected, 1, "then left goes up to its parent");
    panel.on_event(&key(KeyCode::Right), now);
    panel.on_event(&key(KeyCode::Right), now);
    assert_eq!(
        panel.focus,
        Focus::Detail,
        "right on an open row opens the chat"
    );
}

#[test]
fn a_click_on_a_fold_marker_folds_its_row() {
    let mut panel = panel(vec![family()]);
    panel.hits.folds = vec![(Rect::new(4, 2, 2, 1), 0)];
    panel.on_event(&click(4, 2), Instant::now());
    assert_eq!(panel.rows[0].fold, Some(true));
}

#[test]
fn subagents_active_long_ago_are_left_out() {
    let mut panel = panel(vec![family()]);
    panel.subagent_window = 60;
    panel.replace(section(vec![family()]), NOW + 120);
    assert_eq!(
        panel.rows.len(),
        1,
        "quiet that long, even one not marked finished was stopped"
    );
    panel.subagent_window = 600;
    panel.replace(section(vec![family()]), NOW + 120);
    assert_eq!(panel.rows.len(), 5);
    panel.subagent_window = 0;
    panel.replace(section(vec![family()]), NOW);
    assert_eq!(panel.rows.len(), 1);
}

#[test]
fn subagents_are_rows_of_their_own_that_point_at_them() {
    let mut entry = in_session(AgentState::Working);
    if let Entry::Session(agent) = &mut entry {
        agent.conversation = Some(conversation(vec![
            subagent("a1", true, false, NOW),
            subagent("old", true, true, 0),
        ]));
    }
    let mut panel = panel(vec![entry]);
    assert_eq!(panel.rows.len(), 2, "the old finished one is left out");
    panel.on_event(&key(KeyCode::Down), Instant::now());
    let Some(Target::Sub { agent, .. }) = panel.target() else {
        panic!("the subagent is the target");
    };
    assert_eq!(agent.id, "a1");
    assert_eq!(
        panel.actions(),
        [Action::Stop, Action::Message, Action::Open]
    );
    panel.sync(&perilune_client::Homes::default());
    assert_eq!(
        panel.tabs(),
        [Tab::Chat],
        "subagents have no screen of their own"
    );
}

#[test]
fn a_conversation_found_while_its_agent_is_shown_opens_in_the_pane() {
    let homes = perilune_client::Homes::default();
    let mut panel = Panel::new(section(vec![in_session(AgentState::Working)]), NOW);
    panel.sync(&homes);
    assert!(panel.detail.transcript.is_none(), "nothing written yet");
    let Entry::Session(agent) = in_session(AgentState::Working) else {
        unreachable!("the fixture is an agent in a session")
    };
    let found = Entry::Session(crate::agents::InSession {
        conversation: Some(conversation(Vec::new())),
        ..agent
    });
    panel.replace(section(vec![found]), NOW);
    panel.sync(&homes);
    let shown = panel
        .detail
        .transcript
        .as_ref()
        .map(|transcript| transcript.path());
    assert_eq!(shown, Some(std::path::Path::new("/nowhere/cb5c-37.jsonl")));
}
