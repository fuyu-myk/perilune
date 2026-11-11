//! What is said: command endings and new lines, and when.

use std::time::{Duration, Instant};

use accesskit_consumer::FullNodeId;
use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};
use perilune_a11y::accesskit::{Live, Role};
use perilune_a11y::accesskit::{NodeId, TreeId};
use perilune_a11y::ids;

use super::super::pane::{Carets, Look, PaneText};
use super::super::scene::Scene;
use super::super::speak::{self, Heard, Lines};
use super::super::{Reading, tree};
use super::{BODY, gather, look, pane, split_window, write};
use crate::marks::LastCommand;

fn ended(block: u64, name: &str, exit: i32) -> LastCommand {
    LastCommand {
        block,
        name: Some(name.into()),
        ended: true,
        exit: Some(exit),
    }
}
use crate::pane::Pane;
use crate::workspace::Tab;

/// Delivers `live`'s tree for `scene` to `tree` as push does, returning what each update
/// it took in changed, in order.
fn deliver(reading: &mut Reading, scene: &Scene, due: bool, tree: &mut Tree) -> Vec<Vec<Change>> {
    let now = Instant::now();
    let announced_at = (!due).then_some(now);
    deliver_at(reading, scene, now, announced_at, tree)
}

/// As `deliver`, at `now`, the last announcement having gone out `announced_at`.
fn deliver_at(
    reading: &mut Reading,
    scene: &Scene,
    now: Instant,
    announced_at: Option<Instant>,
    tree: &mut Tree,
) -> Vec<Vec<Change>> {
    let mut updates = Vec::new();
    super::super::deliver(reading, scene, now, announced_at, |cache, built| {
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
    text.refresh(&pane, grid, look(true, false));
    live.texts.insert(2, text);
    let first = tree::build(&scene, &live.texts, None);
    let mut tree = Tree::new(
        live.cache.update(ids::WINDOW, first.focus, first.nodes),
        true,
    );
    let record = ended(1, "false", 1);
    for sequence in [1, 2] {
        // The command ends: the prompt comes back and the caret follows it.
        write(&pane, "\r\n$ ");
        if let Some(text) = live.texts.get_mut(&2) {
            text.refresh(&pane, grid, look(true, false));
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
        Some(Role::MultilineTextInput)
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
fn an_ending_is_news_once_and_not_on_first_sight() {
    let mut endings = speak::Endings::default();
    assert_eq!(
        endings.take(1, Some(ended(3, "make", 0))),
        None,
        "what had ended when the pane was first seen"
    );
    assert_eq!(endings.take(1, Some(ended(3, "make", 0))), None);
    let next = ended(4, "make", 2);
    assert_eq!(endings.take(1, Some(next.clone())), Some(next));
    assert_eq!(endings.take(1, Some(ended(4, "make", 2))), None, "once");
    endings.retain(|pane| pane != 1);
    assert_eq!(
        endings.take(1, Some(ended(5, "ls", 0))),
        None,
        "back in view is a first sight"
    );
}

#[test]
fn an_ending_beside_moves_nothing_in_the_focused_pane() {
    let state = split_window();
    let scene = gather(&state);
    let one = pane(1, "$ sleep 2; false");
    let two = pane(2, "$ cat notes\r\nhello\r\n$ ");
    let grid = |id: u64| {
        scene
            .panes()
            .find(|placed| placed.pane == id)
            .expect("in view")
            .grid
    };
    let mut reading = Reading::default();
    for shown in [&one, &two] {
        let mut text = PaneText::default();
        text.refresh(shown, grid(shown.id), look(true, false));
        reading.texts.insert(shown.id, text);
    }
    let first = tree::build(&scene, &reading.texts, None);
    let mut tree = Tree::new(
        reading.cache.update(ids::WINDOW, first.focus, first.nodes),
        true,
    );
    // Pane 1's command ends: the session says so, and its prompt comes back.
    let now = Instant::now();
    let mut carets = Carets::default();
    carets.moves(1, now);
    write(&one, "\r\n$ ");
    for shown in [&one, &two] {
        let look = Look {
            follow: carets.follows(shown.id, now),
            lines: false,
            typed: None,
            now,
        };
        if let Some(text) = reading.texts.get_mut(&shown.id) {
            text.refresh(shown, grid(shown.id), look);
        }
    }
    assert!(!carets.follows(2, now));
    reading.announce(1, "pane 1: false failed, exit 1", Live::Assertive);
    let focused: Vec<FullNodeId> = reading.texts[&2]
        .runs
        .ids()
        .chain([ids::terminal(2)])
        .filter_map(|id: NodeId| tree.state().node_by_tree_local_id(id, TreeId::ROOT))
        .map(|node| node.id())
        .collect();
    let mut touched = Touched::default();
    super::super::deliver(&mut reading, &scene, now, None, |cache, built| {
        let update = cache.update(ids::WINDOW, built.focus, built.nodes);
        tree.update_and_process_changes(update, &mut touched);
    });
    assert!(!touched.0.is_empty(), "pane 1 and the words changed");
    assert!(
        touched.0.iter().all(|id| !focused.contains(id)),
        "nothing in pane 2 changed, so nothing there is read out"
    );
}

/// A click, unlike a key, tends to land as a command beside ends: focus moves in the same
/// look. Either way the ending is said once, assertively, after focus has settled, in an
/// update that touches nothing in the focused pane.
#[test]
fn an_ending_is_said_alike_whether_focus_moved_by_click_or_key() {
    let start = Instant::now();
    let at = |millis: u64| start + Duration::from_millis(millis);
    for clicked in [true, false] {
        let mut state = split_window();
        state.tabs[0].focus = state.tabs[0].handle_of(1).expect("pane 1");
        let in_one = gather(&state);
        state.tabs[0].focus = state.tabs[0].handle_of(2).expect("pane 2");
        let in_two = gather(&state);
        let mut reading = Reading::default();
        let first = tree::build(&in_one, &reading.texts, None);
        let mut tree = Tree::new(
            reading.cache.update(ids::WINDOW, first.focus, first.nodes),
            true,
        );
        deliver_at(&mut reading, &in_one, at(0), None, &mut tree);
        // By key, focus moved well before the ending; by click, as it came.
        let moved = if clicked { 2000 } else { 500 };
        deliver_at(&mut reading, &in_two, at(moved), None, &mut tree);
        reading.announce(1, "pane 1: false failed, exit 1", Live::Assertive);
        let words = [Change::Said(
            "pane 1: false failed, exit 1".to_owned(),
            Live::Assertive,
        )];
        let mut said = Vec::new();
        for tick in [2000, 2100, 2300, 3400, 3500] {
            for update in deliver_at(&mut reading, &in_two, at(tick), None, &mut tree) {
                if !update.is_empty() {
                    said.push((tick, update));
                }
            }
        }
        let when = if clicked { 3500 } else { 2000 };
        assert_eq!(said, [(when, words.to_vec())], "clicked: {clicked}");
    }
}

/// Every node a consumer saw change.
#[derive(Default)]
struct Touched(Vec<FullNodeId>);

impl TreeChangeHandler for Touched {
    fn node_added(&mut self, node: &NodeRef) {
        self.0.push(node.id());
    }
    fn node_updated(&mut self, _old: &NodeRef, new: &NodeRef) {
        self.0.push(new.id());
    }
    fn focus_moved(&mut self, _old: Option<&NodeRef>, _new: Option<&NodeRef>) {}
    fn node_removed(&mut self, _node: &NodeRef) {}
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
    let record = ended(2, "cargo test", 0);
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
/// heard.
fn hear(pane: &Pane, text: &mut PaneText, lines: &mut Lines, at: Instant) -> Option<String> {
    let grid = perilune_a11y::text::Grid {
        x: 0.0,
        y: 0.0,
        cell_width: 8.0,
        cell_height: 16.0,
    };
    text.refresh(pane, grid, look(false, true));
    lines.look(Some(pane.id), text.block, text.screen.as_ref(), 10_000, at)
}

#[test]
fn a_shell_without_marks_has_its_new_lines_said_but_not_on_the_alternate_screen() {
    let pane = pane(1, "$ ");
    let mut text = PaneText::default();
    let mut lines = Lines::default();
    let start = Instant::now();
    let later = |seconds: u64| start + Duration::from_secs(seconds);
    assert_eq!(
        hear(&pane, &mut text, &mut lines, start),
        None,
        "a first look"
    );
    write(&pane, "seq 3");
    assert_eq!(hear(&pane, &mut text, &mut lines, later(1)), None, "typing");
    lines.returned = true;
    write(&pane, "\r\n1\r\n2\r\n3\r\n$ ");
    assert_eq!(
        hear(&pane, &mut text, &mut lines, later(2)).as_deref(),
        Some("1\n2\n3"),
        "the command typed is not said again"
    );
    write(&pane, "\x1b[?1049hvim\r\nfile\r\nmore\r\n");
    assert_eq!(hear(&pane, &mut text, &mut lines, later(3)), None);
    assert!(text.screen.is_none(), "the alternate screen is silent");
    write(&pane, "\x1b[?1049l");
    assert_eq!(
        hear(&pane, &mut text, &mut lines, later(4)),
        None,
        "back, afresh"
    );
    write(&pane, "\r\ndone\r\n$ ");
    assert_eq!(
        hear(&pane, &mut text, &mut lines, later(5)).as_deref(),
        Some("$\ndone")
    );
}

#[test]
fn a_progress_bar_on_its_line_is_said_once_it_ends() {
    let pane = pane(1, "$ fetch\r\n");
    let mut text = PaneText::default();
    let mut lines = Lines::default();
    let start = Instant::now();
    hear(&pane, &mut text, &mut lines, start);
    for (second, percent) in [(1, "10%"), (2, "60%"), (3, "99%")] {
        write(&pane, &format!("\r{percent}"));
        let said = hear(
            &pane,
            &mut text,
            &mut lines,
            start + Duration::from_secs(second),
        );
        assert_eq!(said, None, "{percent} rewrites its line");
    }
    write(&pane, "\r100%\r\n$ ");
    assert_eq!(
        hear(&pane, &mut text, &mut lines, start + Duration::from_secs(4)).as_deref(),
        Some("100%")
    );
}
