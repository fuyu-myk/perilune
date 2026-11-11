//! What is said: command endings and new lines, and when.

use std::time::{Duration, Instant};

use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};
use perilune_a11y::accesskit::{Live, Role};
use perilune_a11y::ids;
use perilune_proto::CommandRecord;

use super::super::pane::PaneText;
use super::super::scene::Scene;
use super::super::speak::{self, Heard, Lines};
use super::super::{Reading, tree};
use super::{BODY, gather, pane, split_window, write};
use crate::pane::Pane;
use crate::workspace::Tab;

/// Delivers `live`'s tree for `scene` to `tree` as push does, returning what each update
/// it took in changed, in order.
fn deliver(reading: &mut Reading, scene: &Scene, due: bool, tree: &mut Tree) -> Vec<Vec<Change>> {
    let mut updates = Vec::new();
    super::super::deliver(reading, scene, due, |cache, built| {
        updates.push(cache.update(ids::WINDOW, built.focus, built.nodes));
    });
    updates
        .into_iter()
        .map(|update| {
            let mut seen = Changes::default();
            tree.update_and_process_changes(update, &mut seen);
            seen.0
        })
        .collect()
}

#[test]
fn a_command_ending_is_said_assertively_after_the_caret_moves_and_again_when_repeated() {
    let state = split_window();
    let pane = pane(2, "$ false");
    let scene = gather(&state);
    let grid = scene
        .panes()
        .find(|placed| placed.pane == 2)
        .expect("pane 2")
        .grid;
    let mut live = Reading::default();
    let mut text = PaneText::default();
    text.refresh(&pane, grid, true, false);
    live.texts.insert(2, text);
    let first = tree::build(&scene, &live.texts, None);
    let mut tree = Tree::new(
        live.cache.update(ids::WINDOW, first.focus, first.nodes),
        true,
    );
    let record = CommandRecord {
        command: Some("false".to_owned()),
        exit_code: Some(1),
        duration_ms: 3,
    };
    for sequence in [1, 2] {
        // The command ends: the prompt comes back and the caret follows it.
        write(&pane, "\r\n$ ");
        if let Some(text) = live.texts.get_mut(&2) {
            text.refresh(&pane, grid, true, false);
        }
        live.announce(
            sequence,
            &speak::words(Heard::Focused, &record),
            Live::Assertive,
        );
        let updates = deliver(&mut live, &scene, true, &mut tree);
        assert_eq!(
            updates.len(),
            2,
            "the announcement comes in an update of its own"
        );
        assert!(
            updates[0].contains(&Change::Caret),
            "the caret moves first: {:?}",
            updates[0]
        );
        assert!(
            !updates[0]
                .iter()
                .any(|change| matches!(change, Change::Said(..)))
        );
        assert_eq!(
            updates[1],
            [Change::Said(
                "false failed, exit 1".to_owned(),
                Live::Assertive
            )],
            "then the words, added once more, so spoken once more"
        );
    }
    assert_eq!(
        tree.state().focus().map(|node| node.role()),
        Some(Role::Terminal)
    );
    let quiet = deliver(&mut live, &scene, true, &mut tree);
    assert_eq!(quiet, [Vec::new()], "nothing new, nothing said");
    let window = tree.state().root();
    assert!(
        window.children().all(|child| child.role() != Role::Label),
        "the words said are taken away with the next update"
    );
}

#[test]
fn announcements_wait_their_turn_and_the_latest_goes_out() {
    let scene = gather(&split_window());
    let mut reading = Reading::default();
    let first = tree::build(&scene, &reading.texts, None);
    let mut tree = Tree::new(
        reading.cache.update(ids::WINDOW, first.focus, first.nodes),
        true,
    );
    reading.announce(1, "make finished", Live::Assertive);
    reading.announce(2, "make failed, exit 2", Live::Assertive);
    let early = deliver(&mut reading, &scene, false, &mut tree);
    assert_eq!(early, [Vec::new()], "not yet a second since the last");
    assert!(reading.pending.is_some(), "kept for the next tick");
    let later = deliver(&mut reading, &scene, true, &mut tree);
    assert_eq!(
        later,
        [
            Vec::new(),
            vec![Change::Said(
                "make failed, exit 2".to_owned(),
                Live::Assertive
            )]
        ],
        "only the latest"
    );
}

#[test]
fn only_a_command_its_pane_trusted_is_said_and_only_once() {
    let record = |command: &str| CommandRecord {
        command: Some(command.to_owned()),
        exit_code: Some(0),
        duration_ms: 1,
    };
    let ran = Some((7, Some("make")));
    assert_eq!(speak::trusted(&record("make"), ran, None), Some(7));
    assert_eq!(
        speak::trusted(&record("tests"), ran, None),
        None,
        "output claiming another command ended"
    );
    assert_eq!(
        speak::trusted(&record("make"), ran, Some(7)),
        None,
        "said already"
    );
    assert_eq!(speak::trusted(&record("make"), ran, Some(6)), Some(7));
    assert_eq!(
        speak::trusted(&record("make"), Some((7, None)), None),
        None,
        "a start without the session's key"
    );
    assert_eq!(speak::trusted(&record("make"), None, None), None);
    let unnamed = CommandRecord {
        command: None,
        ..record("make")
    };
    assert_eq!(speak::trusted(&unnamed, Some((7, None)), None), None);
}

/// What a consumer saw change that a platform adapter would tell a screen reader of.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Said(String, Live),
    Caret,
    Text,
}

#[derive(Default)]
struct Changes(Vec<Change>);

impl TreeChangeHandler for Changes {
    fn node_added(&mut self, node: &NodeRef) {
        if let Some(value) = node.value().filter(|_| node.live() != Live::Off) {
            self.0.push(Change::Said(value, node.live()));
        }
    }
    fn node_updated(&mut self, old: &NodeRef, new: &NodeRef) {
        if old.data().text_selection() != new.data().text_selection() {
            self.0.push(Change::Caret);
        }
        if old.value() != new.value() {
            self.0.push(Change::Text);
        }
    }
    fn focus_moved(&mut self, _old: Option<&NodeRef>, _new: Option<&NodeRef>) {}
    fn node_removed(&mut self, _node: &NodeRef) {}
}

#[test]
fn only_panes_in_view_in_the_focused_window_are_heard() {
    let mut state = split_window();
    assert_eq!(speak::heard(&state, BODY, 2), Some(Heard::Focused));
    assert_eq!(speak::heard(&state, BODY, 1), Some(Heard::Beside(1)));
    let record = CommandRecord {
        command: Some("cargo test".to_owned()),
        exit_code: Some(0),
        duration_ms: 10,
    };
    assert_eq!(
        speak::words(Heard::Beside(1), &record),
        "pane 1: cargo finished"
    );
    state.tabs.push(Tab::new(3));
    assert_eq!(speak::heard(&state, BODY, 3), None, "a tab behind");
    state.floating = Some(4);
    assert_eq!(speak::heard(&state, BODY, 4), Some(Heard::Focused));
    assert_eq!(
        speak::heard(&state, BODY, 1),
        None,
        "covered by the floating pane"
    );
    state.floating = None;
    state.focused = false;
    assert_eq!(
        speak::heard(&state, BODY, 2),
        None,
        "another window has the keyboard"
    );
}

/// A pane's new lines as the window would say them: read with its screen as text, then
/// looked at.
fn look(pane: &Pane, text: &mut PaneText, lines: &mut Lines, at: Instant) -> Option<String> {
    let grid = perilune_a11y::text::Grid {
        x: 0.0,
        y: 0.0,
        cell_width: 8.0,
        cell_height: 16.0,
    };
    text.refresh(pane, grid, false, true);
    lines.look(Some(pane.id), text.screen.as_ref(), 10_000, at)
}

#[test]
fn a_shell_without_marks_has_its_new_lines_said_but_not_on_the_alternate_screen() {
    let pane = pane(1, "$ ");
    let mut text = PaneText::default();
    let mut lines = Lines::default();
    let start = Instant::now();
    let later = |seconds: u64| start + Duration::from_secs(seconds);
    assert_eq!(
        look(&pane, &mut text, &mut lines, start),
        None,
        "a first look"
    );
    write(&pane, "seq 3");
    assert_eq!(look(&pane, &mut text, &mut lines, later(1)), None, "typing");
    lines.returned = true;
    write(&pane, "\r\n1\r\n2\r\n3\r\n$ ");
    assert_eq!(
        look(&pane, &mut text, &mut lines, later(2)).as_deref(),
        Some("1\n2\n3"),
        "the command typed is not said again"
    );
    write(&pane, "\x1b[?1049hvim\r\nfile\r\nmore\r\n");
    assert_eq!(look(&pane, &mut text, &mut lines, later(3)), None);
    assert!(text.screen.is_none(), "the alternate screen is silent");
    write(&pane, "\x1b[?1049l");
    assert_eq!(
        look(&pane, &mut text, &mut lines, later(4)),
        None,
        "back, afresh"
    );
    write(&pane, "\r\ndone\r\n$ ");
    assert_eq!(
        look(&pane, &mut text, &mut lines, later(5)).as_deref(),
        Some("$\ndone")
    );
}

#[test]
fn a_progress_bar_on_its_line_is_said_once_it_ends() {
    let pane = pane(1, "$ fetch\r\n");
    let mut text = PaneText::default();
    let mut lines = Lines::default();
    let start = Instant::now();
    look(&pane, &mut text, &mut lines, start);
    for (second, percent) in [(1, "10%"), (2, "60%"), (3, "99%")] {
        write(&pane, &format!("\r{percent}"));
        let said = look(
            &pane,
            &mut text,
            &mut lines,
            start + Duration::from_secs(second),
        );
        assert_eq!(said, None, "{percent} rewrites its line");
    }
    write(&pane, "\r100%\r\n$ ");
    assert_eq!(
        look(&pane, &mut text, &mut lines, start + Duration::from_secs(4)).as_deref(),
        Some("100%")
    );
}
