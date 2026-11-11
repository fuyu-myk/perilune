//! Trees built from app state and read back through AccessKit's consumer, with no
//! platform reader involved.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};
use iced::widget::pane_grid::Axis;
use iced::{Rectangle, Size};
use perilune_a11y::accesskit::{Action, ActionRequest, Affine, Live, NodeId, Role, TreeId};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;
use perilune_config::{Paths, Theme};
use perilune_proto::{CommandRecord, SessionId, WinSize};
use perilune_term::alacritty_terminal::term::Config as TermConfig;

use super::actions::{self, Act};
use super::pane::PaneText;
use super::scene::{self, Frame, PaneFacts, Scene, Source};
use super::speak::{self, Heard, Lines};
use super::tree;
use crate::colors::RenderPalette;
use crate::pane::{Origin, Pane, PaneId, StartOptions};
use crate::workspace::{Tab, WindowState};

const BAND: Rectangle = Rectangle {
    x: 0.0,
    y: 28.0,
    width: 960.0,
    height: 32.0,
};
const BODY: Rectangle = Rectangle {
    x: 0.0,
    y: 60.0,
    width: 960.0,
    height: 580.0,
};

/// The app as a scene sees it: panes named "shell N", and tabs watched or marked as set.
#[derive(Default)]
struct Fake {
    watched: HashMap<PaneId, usize>,
    marked: HashSet<PaneId>,
}

impl Source for Fake {
    fn tab_title(&self, tab: &Tab) -> String {
        tab.title(|| format!("shell {}", tab.focused_pane().unwrap_or_default()))
    }
    fn watchers(&self, tab: &Tab) -> usize {
        tab.panes().filter_map(|pane| self.watched.get(&pane)).sum()
    }
    fn marked(&self, tab: &Tab) -> bool {
        tab.panes().any(|pane| self.marked.contains(&pane))
    }
    fn pane(&self, pane: PaneId) -> Option<PaneFacts> {
        Some(PaneFacts {
            label: format!("shell {pane}"),
            watching: None,
            fit: None,
        })
    }
    fn measure(&self, text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }
}

fn frame(band: bool) -> Frame {
    Frame {
        title: "build · Perilune".to_owned(),
        body: BODY,
        band: band.then_some(BAND),
        padding: 4.0,
    }
}

fn gather(state: &WindowState) -> Scene {
    scene::gather(state, &frame(state.tabs.len() > 1), &Fake::default())
}

/// A pane whose session never connects, with `output` on its screen.
fn pane(id: PaneId, output: &str) -> Pane {
    let home = tempfile::tempdir().expect("a home");
    let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.path().into()))
        .expect("paths under it");
    let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).expect("a theme");
    let options = StartOptions {
        paths: &paths,
        size: WinSize::cells(20, 4),
        term_config: TermConfig::default(),
        palette: Arc::new(RwLock::new(RenderPalette::from_theme(&theme))),
        replay_scrollback: false,
        triggers: crate::triggers::SharedRules::new(&[]),
        login_path: crate::login_path::LoginPath::inherited(),
    };
    let session: SessionId = "abcdefgh".parse().expect("a session id");
    let pane = Pane::start(id, Origin::Attach(session), options);
    write(&pane, output);
    pane
}

fn write(pane: &Pane, output: &str) {
    pane.screen().feed(output.as_bytes(), |_, _, _| {});
}

/// One tab splitting panes 1 and 2 side by side, with 2 focused.
fn split_window() -> WindowState {
    let mut tab = Tab::new(1);
    tab.split(Axis::Vertical, 2);
    let mut state = WindowState::new();
    state.tabs = vec![tab];
    state.scale = 2.0;
    state
}

/// Each pane in view's text, read from `panes`.
fn texts(scene: &Scene, panes: &[&Pane], follow: bool) -> HashMap<PaneId, PaneText> {
    let mut texts = HashMap::new();
    for pane in panes {
        if let Some(placed) = scene.panes().find(|placed| placed.pane == pane.id) {
            let mut text = PaneText::default();
            text.refresh(pane, placed.grid, follow, false);
            texts.insert(pane.id, text);
        }
    }
    texts
}

fn consumer(scene: &Scene, texts: &HashMap<PaneId, PaneText>) -> Tree {
    let built = tree::build(scene, texts, None);
    Tree::new(
        TreeCache::default().update(ids::WINDOW, built.focus, built.nodes),
        true,
    )
}

fn node(tree: &Tree, id: NodeId) -> NodeRef<'_> {
    tree.state()
        .node_by_tree_local_id(id, TreeId::ROOT)
        .expect("the node is in the tree")
}

fn child_ids(node: &NodeRef<'_>) -> Vec<NodeId> {
    node.data().children().to_vec()
}

struct Ignore;

impl TreeChangeHandler for Ignore {
    fn node_added(&mut self, _node: &NodeRef) {}
    fn node_updated(&mut self, _old: &NodeRef, _new: &NodeRef) {}
    fn focus_moved(&mut self, _old: Option<&NodeRef>, _new: Option<&NodeRef>) {}
    fn node_removed(&mut self, _node: &NodeRef) {}
}

/// What a consumer was asked to speak, as a platform adapter would be.
#[derive(Default)]
struct Spoken {
    spoken: Vec<(String, Live)>,
}

impl TreeChangeHandler for Spoken {
    fn node_added(&mut self, node: &NodeRef) {
        if let Some(value) = node.value().filter(|_| node.live() != Live::Off) {
            self.spoken.push((value, node.live()));
        }
    }
    fn node_updated(&mut self, _old: &NodeRef, _new: &NodeRef) {}
    fn focus_moved(&mut self, _old: Option<&NodeRef>, _new: Option<&NodeRef>) {}
    fn node_removed(&mut self, _node: &NodeRef) {}
}

#[test]
fn the_window_is_titled_and_its_focused_pane_is_a_terminal_reading_its_screen() {
    let state = split_window();
    let pane = pane(2, "$ make\r\nok");
    let scene = gather(&state);
    let tree = consumer(&scene, &texts(&scene, &[&pane], true));
    let window = tree.state().root();
    assert_eq!(window.role(), Role::Window);
    assert_eq!(window.label().as_deref(), Some("build · Perilune"));
    assert_eq!(window.direct_transform(), Affine::scale(2.0));
    let terminal = tree.state().focus().expect("the focused pane");
    assert_eq!(terminal.role(), Role::Terminal);
    assert_eq!(terminal.label().as_deref(), Some("shell 2, pane 2 of 2"));
    assert_eq!(terminal.document_range().text(), "$ make\nok\n");
    let caret = terminal.text_selection_focus().expect("a caret");
    assert_eq!(caret.to_line_index(), 1, "on the cursor's line");
}

#[test]
fn the_first_tree_replaces_the_placeholder_a_reader_was_handed() {
    let state = split_window();
    let pane = pane(2, "$ ls");
    let scene = gather(&state);
    let mut tree = Tree::new(perilune_a11y::placeholder(), true);
    let built = tree::build(&scene, &texts(&scene, &[&pane], true), None);
    let first = TreeCache::default().update(ids::WINDOW, built.focus, built.nodes);
    tree.update_and_process_changes(first, &mut Ignore);
    assert_eq!(
        tree.state().root().label().as_deref(),
        Some("build · Perilune")
    );
    let terminal = tree.state().focus().expect("the focused pane");
    assert_eq!(terminal.document_range().text(), "$ ls\n");
}

#[test]
fn split_panes_are_terminals_in_reading_order_inside_the_padding() {
    let mut tab = Tab::new(1);
    tab.split(Axis::Horizontal, 2);
    tab.focus = tab.handle_of(1).expect("pane 1");
    tab.split(Axis::Vertical, 3);
    tab.broadcast = true;
    let mut state = WindowState::new();
    state.tabs = vec![tab];
    let scene = gather(&state);
    let tree = consumer(&scene, &HashMap::new());
    let panel = node(&tree, ids::TAB_PANEL);
    assert_eq!(panel.role(), Role::TabPanel);
    assert_eq!(
        child_ids(&panel),
        [ids::terminal(1), ids::terminal(3), ids::terminal(2)],
        "the top row first"
    );
    let right = node(&tree, ids::terminal(3));
    assert_eq!(right.label().as_deref(), Some("shell 3, pane 2 of 3"));
    assert_eq!(right.description().as_deref(), Some("broadcasting"));
    assert!(right.supports_action(Action::Focus, &|_| {
        accesskit_consumer::FilterResult::Include
    }));
    assert_eq!(tree.state().focus().map(|node| node.id()), Some(right.id()));
    let placed = scene
        .panes()
        .find(|placed| placed.pane == 3)
        .expect("pane 3");
    assert_eq!(placed.grid.x, f64::from(placed.bounds.x + 4.0));
    assert_eq!(placed.grid.y, f64::from(BODY.y + 4.0));
    assert!(placed.bounds.x > BODY.width / 2.0 - 10.0);
}

#[test]
fn a_zoomed_pane_is_the_only_terminal() {
    let mut state = split_window();
    let zoomed = state.tabs[0].handle_of(1).expect("pane 1");
    state.tabs[0].grid.maximize(zoomed);
    let tree = consumer(&gather(&state), &HashMap::new());
    let panel = node(&tree, ids::TAB_PANEL);
    assert_eq!(child_ids(&panel), [ids::terminal(1)]);
    let terminal = node(&tree, ids::terminal(1));
    assert_eq!(
        terminal.label().as_deref(),
        Some("shell 1"),
        "alone, no place"
    );
    assert_eq!(
        tree.state().focus().map(|node| node.id()),
        Some(tree.state().root_id()),
        "the hidden focused pane leaves focus on the window"
    );
}

/// Tabs 1, then the Build group of 2 and 3, then 4; 2 in front.
fn grouped_window() -> WindowState {
    let mut state = WindowState::new();
    state.tabs = (1..=4).map(Tab::new).collect();
    let group = state.new_group(1).expect("a group");
    state.rename_group(group, "Build");
    state.add_to_group(2, group);
    state.tabs[2].broadcast = true;
    state.active = 1;
    state
}

#[test]
fn tabs_and_chips_read_in_bar_order_with_selection_and_badges() {
    let state = grouped_window();
    let group = state.groups[0].id;
    let fake = Fake {
        watched: [(1, 2)].into(),
        marked: [3].into(),
    };
    let scene = scene::gather(&state, &frame(true), &fake);
    let tree = consumer(&scene, &HashMap::new());
    let list = node(&tree, ids::TAB_LIST);
    assert_eq!(list.role(), Role::TabList);
    let tab = |index: usize| ids::tab(state.tabs[index].id.get());
    assert_eq!(
        child_ids(&list),
        [tab(0), ids::chip(group.get()), tab(1), tab(2), tab(3)]
    );
    let first = node(&tree, tab(0));
    assert_eq!(first.role(), Role::Tab);
    assert_eq!(first.label().as_deref(), Some("shell 1"));
    assert_eq!(first.description().as_deref(), Some("2 watching"));
    assert_eq!(first.is_selected(), Some(false));
    let front = node(&tree, tab(1));
    assert_eq!(front.is_selected(), Some(true));
    assert_eq!(front.description().as_deref(), Some("Build group"));
    let third = node(&tree, tab(2));
    assert_eq!(
        third.description().as_deref(),
        Some("Build group, new activity, broadcasting")
    );
    let close = third.children().next().expect("a close button");
    assert_eq!(close.role(), Role::Button);
    assert_eq!(close.label().as_deref(), Some("Close tab"));
    let chip = node(&tree, ids::chip(group.get()));
    assert_eq!(chip.role(), Role::Button);
    assert_eq!(chip.label().as_deref(), Some("Build group, 2 tabs"));
    assert_eq!(chip.data().is_expanded(), Some(true));
    let bounds = first.bounding_box().expect("placed");
    assert!(bounds.y0 >= f64::from(BAND.y) && bounds.y1 <= f64::from(BAND.y + BAND.height));
}

#[test]
fn a_collapsed_group_shows_its_chip_alone() {
    let mut state = grouped_window();
    let group = state.groups[0].id;
    state.active = 0;
    state.toggle_collapsed(group);
    let tree = consumer(&gather(&state), &HashMap::new());
    let list = node(&tree, ids::TAB_LIST);
    let tab = |index: usize| ids::tab(state.tabs[index].id.get());
    assert_eq!(child_ids(&list), [tab(0), ids::chip(group.get()), tab(3)]);
    let chip = node(&tree, ids::chip(group.get()));
    assert_eq!(
        chip.label().as_deref(),
        Some("Build group, 2 tabs, collapsed")
    );
    assert_eq!(chip.data().is_expanded(), Some(false));
}

#[test]
fn each_window_has_a_tree_of_its_own() {
    let one = split_window();
    let mut two = WindowState::new();
    two.tabs = vec![Tab::new(5), Tab::new(6)];
    let first = consumer(&gather(&one), &HashMap::new());
    let second = consumer(&gather(&two), &HashMap::new());
    assert!(
        first
            .state()
            .has_node(first.state().focus_id().expect("focus"))
    );
    assert_eq!(
        second.state().focus().map(|node| node.label()),
        Some(Some("shell 5".to_owned()))
    );
    assert!(
        first
            .state()
            .node_by_tree_local_id(ids::TAB_LIST, TreeId::ROOT)
            .is_none(),
        "one tab, no tab bar"
    );
    let list = node(&second, ids::TAB_LIST);
    assert_eq!(
        child_ids(&list),
        [
            ids::tab(two.tabs[0].id.get()),
            ids::tab(two.tabs[1].id.get())
        ]
    );
    assert_ne!(two.tabs[0].id, one.tabs[0].id, "tabs never share ids");
}

fn request(action: Action, target_node: NodeId) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    }
}

#[test]
fn requests_become_what_a_click_would_do_on_the_node_meant() {
    let mut state = grouped_window();
    let group = state.groups[0].id;
    let tab_id = state.tabs[3].id.get();
    let decide = |state: &WindowState, action, node| actions::decide(state, &request(action, node));
    assert_eq!(
        decide(&state, Action::Click, ids::tab(tab_id)),
        Some(Act::SelectTab(3))
    );
    state.tabs.swap(0, 3);
    assert_eq!(
        decide(&state, Action::Click, ids::tab(tab_id)),
        Some(Act::SelectTab(0)),
        "a tab moved since is still found"
    );
    assert_eq!(
        decide(&state, Action::ShowContextMenu, ids::tab(tab_id)),
        Some(Act::TabMenu(0))
    );
    assert_eq!(
        decide(&state, Action::Click, ids::close_tab(tab_id)),
        Some(Act::CloseTab(0))
    );
    assert_eq!(
        decide(&state, Action::Click, ids::chip(group.get())),
        Some(Act::ToggleGroup(group))
    );
    assert_eq!(
        decide(&state, Action::ShowContextMenu, ids::chip(group.get())),
        Some(Act::GroupPanel(group))
    );
    assert_eq!(decide(&state, Action::Click, ids::tab(999)), None, "gone");
    assert_eq!(decide(&state, Action::Focus, ids::tab(tab_id)), None);
    assert_eq!(decide(&state, Action::Click, ids::WINDOW), None);

    let split = split_window();
    let handle = split.tabs[0].handle_of(1).expect("pane 1");
    assert_eq!(
        decide(&split, Action::Focus, ids::terminal(1)),
        Some(Act::FocusPane(handle))
    );
    assert_eq!(decide(&split, Action::Focus, ids::terminal(9)), None);
    assert_eq!(decide(&split, Action::Click, ids::terminal(1)), None);
}

#[test]
fn the_caret_stays_put_while_output_streams_and_follows_after_a_key() {
    let state = split_window();
    let pane = pane(2, "$ ");
    let scene = gather(&state);
    let grid = scene
        .panes()
        .find(|placed| placed.pane == 2)
        .expect("pane 2")
        .grid;
    let mut text = PaneText::default();
    text.refresh(&pane, grid, false, false);
    let first = text.runs.caret;
    assert!(first.is_some(), "the first read finds the cursor");
    write(&pane, "\r\nline\r\nmore");
    text.refresh(&pane, grid, false, false);
    assert_eq!(text.runs.caret, first, "output alone leaves the caret");
    text.refresh(&pane, grid, true, false);
    assert_ne!(
        text.runs.caret, first,
        "after a key it finds the cursor again"
    );
    assert_eq!(text.runs.caret.map(|caret| caret.character_index), Some(4));
}

#[test]
fn only_the_rows_that_changed_are_sent_again() {
    let state = split_window();
    let pane = pane(2, "one\r\ntwo\r\n");
    let scene = gather(&state);
    let grid = scene
        .panes()
        .find(|placed| placed.pane == 2)
        .expect("pane 2")
        .grid;
    let mut texts = HashMap::from([(2, PaneText::default())]);
    let refresh = |texts: &mut HashMap<PaneId, PaneText>| {
        if let Some(text) = texts.get_mut(&2) {
            text.refresh(&pane, grid, false, false);
        }
    };
    let mut cache = TreeCache::default();
    refresh(&mut texts);
    let first = tree::build(&scene, &texts, None);
    let mut tree = Tree::new(cache.update(ids::WINDOW, first.focus, first.nodes), true);
    refresh(&mut texts);
    let again = tree::build(&scene, &texts, None);
    let unchanged = cache.update(ids::WINDOW, again.focus, again.nodes);
    assert!(unchanged.nodes.is_empty(), "nothing changed, nothing sent");
    write(&pane, "\x1b[2;1Htwo!");
    refresh(&mut texts);
    let edited = tree::build(&scene, &texts, None);
    let update = cache.update(ids::WINDOW, edited.focus, edited.nodes);
    let sent: Vec<_> = update.nodes.iter().map(|(id, _)| *id).collect();
    assert_eq!(sent, [ids::run(2, 1, 0)], "only the second row");
    tree.update_and_process_changes(update, &mut Ignore);
    let terminal = tree.state().focus().expect("the terminal");
    assert_eq!(terminal.document_range().text(), "one\ntwo!\n\n");
}

#[test]
fn an_announcement_is_added_with_its_words_live_and_said_again_when_repeated() {
    let state = split_window();
    let scene = gather(&state);
    let mut cache = TreeCache::default();
    let empty = HashMap::new();
    let first = tree::build(&scene, &empty, None);
    let mut tree = Tree::new(cache.update(ids::WINDOW, first.focus, first.nodes), true);
    let record = CommandRecord {
        command: Some("make all".to_owned()),
        exit_code: Some(2),
        duration_ms: 1200,
    };
    let words = speak::words(Heard::Focused, &record);
    for sequence in [1, 2] {
        let said = (
            ids::announcement(sequence),
            perilune_a11y::speech::announcement(&words),
        );
        let built = tree::build(&scene, &empty, Some(&said));
        let update = cache.update(ids::WINDOW, built.focus, built.nodes);
        let mut spoken = Spoken::default();
        tree.update_and_process_changes(update, &mut spoken);
        assert_eq!(
            spoken.spoken,
            [("make failed, exit 2".to_owned(), Live::Polite)],
            "added once more, so spoken once more"
        );
    }
    let terminal = tree.state().focus().expect("focus stays");
    assert_eq!(terminal.role(), Role::Terminal);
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

#[test]
fn a_window_without_panes_keeps_focus_on_itself() {
    let mut state = WindowState::new();
    state.size = Size::new(400.0, 300.0);
    let tree = consumer(&gather(&state), &HashMap::new());
    let state = tree.state();
    assert_eq!(state.focus_id(), Some(state.root_id()));
    assert_eq!(child_ids(&state.root()), [ids::TAB_PANEL], "an empty panel");
}
