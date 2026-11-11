//! Trees built from app state and read back through AccessKit's consumer, with no
//! platform reader involved.

use std::sync::{Arc, RwLock};

use iced::widget::pane_grid::Axis;
use iced::{Rectangle, Size};
use perilune_a11y::accesskit::{Affine, Live, Role};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;
use perilune_a11y::text::Runs;
use perilune_config::{Paths, Theme};
use perilune_proto::{CommandRecord, SessionId, WinSize};
use perilune_term::alacritty_terminal::term::Config as TermConfig;

use super::pane::PaneText;
use super::speak::{self, Heard};
use super::tree::{self, Scene};
use crate::colors::RenderPalette;
use crate::pane::{Origin, Pane, PaneId, StartOptions};
use crate::workspace::{Tab, WindowState};

const BODY: Rectangle = Rectangle {
    x: 0.0,
    y: 28.0,
    width: 800.0,
    height: 600.0,
};
const PADDING: f32 = 4.0;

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

/// A window whose front tab splits panes 1 and 2 side by side, with 2 focused.
fn split_window() -> WindowState {
    let mut tab = Tab::new(1);
    tab.split(Axis::Vertical, 2);
    let mut state = WindowState::new();
    state.tabs = vec![tab];
    state.scale = 2.0;
    state
}

fn scene(state: &WindowState, pane: &Pane) -> Scene {
    let focused = state.focused_pane().expect("a focused pane");
    Scene {
        title: "build · Perilune".to_owned(),
        size: state.size,
        scale: state.scale,
        focused: tree::place(state, BODY, PADDING, focused, pane.label(), None),
    }
}

fn read(pane: &Pane, scene: &Scene, follow: bool, text: &mut PaneText) -> Runs {
    let grid = scene.focused.as_ref().expect("placed").grid;
    text.refresh(pane, grid, follow);
    text.runs.clone()
}

fn consumer(cache: &mut TreeCache, scene: &Scene, runs: &Runs) -> accesskit_consumer::Tree {
    let built = tree::build(scene, runs, None);
    accesskit_consumer::Tree::new(cache.update(ids::WINDOW, built.focus, built.nodes), true)
}

#[test]
fn the_window_is_titled_and_its_focused_pane_is_a_terminal_reading_its_screen() {
    let state = split_window();
    let pane = pane(2, "$ make\r\nok");
    let scene = scene(&state, &pane);
    let runs = read(&pane, &scene, true, &mut PaneText::default());
    let tree = consumer(&mut TreeCache::default(), &scene, &runs);
    let state_tree = tree.state();
    let window = state_tree.root();
    assert_eq!(window.role(), Role::Window);
    assert_eq!(window.label().as_deref(), Some("build · Perilune"));
    assert_eq!(window.direct_transform(), Affine::scale(2.0));
    let terminal = state_tree.focus().expect("the focused pane");
    assert_eq!(terminal.role(), Role::Terminal);
    assert_eq!(terminal.label().as_deref(), Some("shell, pane 2 of 2"));
    assert_eq!(terminal.document_range().text(), "$ make\nok\n");
    let caret = terminal.text_selection_focus().expect("a caret");
    assert_eq!(caret.to_line_index(), 1, "on the cursor's line");
}

#[test]
fn the_first_tree_replaces_the_placeholder_a_reader_was_handed() {
    let state = split_window();
    let pane = pane(2, "$ ls");
    let scene = scene(&state, &pane);
    let runs = read(&pane, &scene, true, &mut PaneText::default());
    let mut tree = accesskit_consumer::Tree::new(perilune_a11y::placeholder(), true);
    let built = tree::build(&scene, &runs, None);
    let first = TreeCache::default().update(ids::WINDOW, built.focus, built.nodes);
    tree.update_and_process_changes(first, &mut Ignore);
    let state = tree.state();
    assert_eq!(state.root().label().as_deref(), Some("build · Perilune"));
    let terminal = state.focus().expect("the focused pane");
    assert_eq!(terminal.role(), Role::Terminal);
    assert_eq!(terminal.document_range().text(), "$ ls\n");
}

#[test]
fn the_terminal_sits_where_its_pane_does_with_text_inside_the_padding() {
    let state = split_window();
    let pane = pane(2, "x");
    let placed = scene(&state, &pane).focused.expect("placed");
    let regions = tree::regions(&state.tabs[0], BODY);
    assert_eq!(
        regions.iter().map(|(pane, _)| *pane).collect::<Vec<_>>(),
        [1, 2]
    );
    let right = regions[1].1;
    assert_eq!(placed.bounds, right);
    assert!(right.x > BODY.width / 2.0 - 10.0 && right.y == BODY.y);
    assert_eq!(placed.grid.x, f64::from(right.x + PADDING));
    assert_eq!(placed.grid.y, f64::from(right.y + PADDING));
    assert_eq!(placed.grid.cell_width, f64::from(state.cell.width));
}

#[test]
fn panes_read_top_to_bottom_then_left_to_right_and_a_zoomed_one_alone() {
    let mut tab = Tab::new(1);
    tab.split(Axis::Horizontal, 2);
    tab.focus = tab.handle_of(1).expect("pane 1");
    tab.split(Axis::Vertical, 3);
    let order: Vec<PaneId> = tree::regions(&tab, BODY)
        .into_iter()
        .map(|(pane, _)| pane)
        .collect();
    assert_eq!(order, [1, 3, 2], "the top row first");
    tab.grid.maximize(tab.handle_of(3).expect("pane 3"));
    let zoomed = tree::regions(&tab, BODY);
    assert_eq!(zoomed.len(), 1);
    assert_eq!(zoomed[0].0, 3);
    assert_eq!(zoomed[0].1, BODY);
}

#[test]
fn a_window_without_panes_keeps_focus_on_itself() {
    let scene = Scene {
        title: "Perilune".to_owned(),
        size: Size::new(400.0, 300.0),
        scale: 1.0,
        focused: None,
    };
    let tree = consumer(&mut TreeCache::default(), &scene, &Runs::default());
    let state = tree.state();
    assert_eq!(state.root().children().count(), 0);
    assert_eq!(state.focus_id(), Some(state.root_id()));
}

#[test]
fn the_caret_stays_put_while_output_streams_and_follows_after_a_key() {
    let state = split_window();
    let pane = pane(2, "$ ");
    let scene = scene(&state, &pane);
    let mut text = PaneText::default();
    let first = read(&pane, &scene, false, &mut text).caret;
    assert!(first.is_some(), "the first read finds the cursor");
    write(&pane, "\r\nline\r\nmore");
    let streaming = read(&pane, &scene, false, &mut text).caret;
    assert_eq!(streaming, first, "output alone leaves the caret");
    let typed = read(&pane, &scene, true, &mut text).caret;
    assert_ne!(typed, first, "after a key it finds the cursor again");
    assert_eq!(typed.map(|caret| caret.character_index), Some(4));
}

#[test]
fn only_the_rows_that_changed_are_sent_again() {
    let state = split_window();
    let pane = pane(2, "one\r\ntwo\r\n");
    let scene = scene(&state, &pane);
    let mut text = PaneText::default();
    let mut cache = TreeCache::default();
    let runs = read(&pane, &scene, false, &mut text);
    let first = tree::build(&scene, &runs, None);
    let mut tree =
        accesskit_consumer::Tree::new(cache.update(ids::WINDOW, first.focus, first.nodes), true);
    let again = tree::build(&scene, &read(&pane, &scene, false, &mut text), None);
    let unchanged = cache.update(ids::WINDOW, again.focus, again.nodes);
    assert!(unchanged.nodes.is_empty(), "nothing changed, nothing sent");
    write(&pane, "\x1b[2;1Htwo!");
    let edited = tree::build(&scene, &read(&pane, &scene, false, &mut text), None);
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
    let pane = pane(2, "$ make");
    let scene = scene(&state, &pane);
    let runs = read(&pane, &scene, true, &mut PaneText::default());
    let mut cache = TreeCache::default();
    let mut tree = consumer(&mut cache, &scene, &runs);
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
        let built = tree::build(&scene, &runs, Some(&said));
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

/// What a consumer was asked to speak, as a platform adapter would be.
#[derive(Default)]
struct Spoken {
    spoken: Vec<(String, Live)>,
}

impl accesskit_consumer::TreeChangeHandler for Spoken {
    fn node_added(&mut self, node: &accesskit_consumer::NodeRef) {
        if let Some(value) = node.value().filter(|_| node.live() != Live::Off) {
            self.spoken.push((value, node.live()));
        }
    }
    fn node_updated(
        &mut self,
        _old: &accesskit_consumer::NodeRef,
        _new: &accesskit_consumer::NodeRef,
    ) {
    }
    fn focus_moved(
        &mut self,
        _old: Option<&accesskit_consumer::NodeRef>,
        _new: Option<&accesskit_consumer::NodeRef>,
    ) {
    }
    fn node_removed(&mut self, _node: &accesskit_consumer::NodeRef) {}
}

struct Ignore;

impl accesskit_consumer::TreeChangeHandler for Ignore {
    fn node_added(&mut self, _node: &accesskit_consumer::NodeRef) {}
    fn node_updated(
        &mut self,
        _old: &accesskit_consumer::NodeRef,
        _new: &accesskit_consumer::NodeRef,
    ) {
    }
    fn focus_moved(
        &mut self,
        _old: Option<&accesskit_consumer::NodeRef>,
        _new: Option<&accesskit_consumer::NodeRef>,
    ) {
    }
    fn node_removed(&mut self, _node: &accesskit_consumer::NodeRef) {}
}
