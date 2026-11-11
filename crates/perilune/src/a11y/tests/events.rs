//! What macOS is told of each update, by the rules accesskit_macos 0.27.2's event
//! generator follows, so a sequence a screen reader hears can be pinned without one.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use accesskit_consumer::{FilterResult, NodeRef, Tree, TreeChangeHandler, common_filter};
use perilune_a11y::accesskit::{Live, NodeId, Role, Toggled};
use perilune_a11y::ids;

use super::super::Reading;
use super::super::pane::{Carets, Look};
use super::super::scene::{self, PaneFacts, Source};
use super::{frame, node, pane, split_window, write};
use crate::marks::LastCommand;
use crate::pane::{Pane, PaneId};
use crate::workspace::{Tab, WindowState};

/// One notification, on the node it names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Told {
    Focus(NodeId),
    Value(NodeId),
    SelectedText(NodeId),
    Title(NodeId),
    SelectedRows(NodeId),
    Destroyed(NodeId),
    /// Words to say, and whether they interrupt.
    Announce(String, bool),
}

#[derive(PartialEq)]
enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
}

fn in_value(role: Role) -> bool {
    matches!(
        role,
        Role::Label
            | Role::ListBoxOption
            | Role::ListMarker
            | Role::MenuListOption
            | Role::TitleBar
    )
}

fn title(node: &NodeRef) -> Option<String> {
    if (node.is_root() && node.role() == Role::Window) || in_value(node.role()) {
        return None;
    }
    node.label()
}

fn label(node: &NodeRef) -> Option<String> {
    if node.label_comes_from_value() {
        node.value()
    } else {
        node.label()
    }
}

/// The node's AXValue.
fn value(node: &NodeRef) -> Option<Value> {
    if let Some(toggled) = node.toggled() {
        return Some(Value::Bool(toggled != Toggled::False));
    }
    if node.role() == Role::Tab {
        return Some(Value::Bool(node.is_selected().unwrap_or(false)));
    }
    if in_value(node.role())
        && let Some(label) = node.label()
    {
        return Some(Value::Text(label));
    }
    node.value()
        .map(Value::Text)
        .or_else(|| node.numeric_value().map(Value::Number))
}

fn local(node: &NodeRef) -> NodeId {
    node.locate().0
}

/// The notifications one update raises, in the order raised. Of a node going, only one
/// that was in the tree a reader sees is told: macOS tells it of those a reader asked for.
#[derive(Default)]
struct MacOs {
    told: Vec<Told>,
    text_changed: HashSet<NodeId>,
    rows_changed: HashSet<NodeId>,
}

impl MacOs {
    fn text_changed(&mut self, node: &NodeRef) {
        if node.role() != Role::TextRun {
            return;
        }
        let Some(parent) = node.filtered_parent(&common_filter) else {
            return;
        };
        if parent.supports_text_ranges() && self.text_changed.insert(local(&parent)) {
            self.told.insert(0, Told::Value(local(&parent)));
        }
    }

    fn rows_changed(&mut self, node: &NodeRef) {
        if !node.is_item_like() || node.role() == Role::Tab {
            return;
        }
        if let Some(container) = node.selection_container(&common_filter)
            && self.rows_changed.insert(local(&container))
        {
            self.told.push(Told::SelectedRows(local(&container)));
        }
    }
}

impl TreeChangeHandler for MacOs {
    fn node_added(&mut self, node: &NodeRef) {
        self.text_changed(node);
        if common_filter(node) != FilterResult::Include {
            return;
        }
        if node.is_selected() == Some(true) {
            self.rows_changed(node);
        }
        if let Some(label) = label(node).filter(|_| node.live() != Live::Off) {
            let assertive = node.live() == Live::Assertive;
            self.told.push(Told::Announce(label, assertive));
        }
    }

    fn node_updated(&mut self, old: &NodeRef, new: &NodeRef) {
        if old.raw_value() != new.raw_value() {
            self.text_changed(new);
        }
        let was = common_filter(old);
        if common_filter(new) != FilterResult::Include {
            if was == FilterResult::Include && old.is_selected() == Some(true) {
                self.rows_changed(old);
            }
            // Only a node a reader could have been handed is told it went: never a run.
            if was == FilterResult::Include {
                self.told.push(Told::Destroyed(local(new)));
            }
            return;
        }
        let id = local(new);
        if title(old) != title(new) {
            self.told.push(Told::Title(id));
        }
        let now = value(new);
        if value(old) != now {
            if !new.is_focused() && matches!(now, Some(Value::Bool(_))) {
                self.told.insert(0, Told::Value(id));
            } else {
                self.told.push(Told::Value(id));
            }
        }
        if old.supports_text_ranges()
            && new.supports_text_ranges()
            && old.raw_text_selection() != new.raw_text_selection()
        {
            self.told.push(Told::SelectedText(id));
        }
        if let Some(words) = label(new).filter(|_| new.live() != Live::Off)
            && (Some(&words) != label(old).as_ref()
                || new.live() != old.live()
                || was != FilterResult::Include)
        {
            let assertive = new.live() == Live::Assertive;
            self.told.push(Told::Announce(words, assertive));
        }
        if new.is_selected() != old.is_selected()
            || (was != FilterResult::Include && new.is_selected() == Some(true))
        {
            self.rows_changed(new);
        }
    }

    fn focus_moved(&mut self, _old: Option<&NodeRef>, new: Option<&NodeRef>) {
        if let Some(new) = new.filter(|new| common_filter(new) == FilterResult::Include) {
            self.told.push(Told::Focus(local(new)));
        }
    }

    fn node_removed(&mut self, node: &NodeRef) {
        self.text_changed(node);
        if node.is_selected() == Some(true) {
            self.rows_changed(node);
        }
        if common_filter(node) == FilterResult::Include {
            self.told.push(Told::Destroyed(local(node)));
        }
    }
}

/// Panes named as `names` says; an unnamed tab is named after its focused pane.
struct Named<'a>(&'a HashMap<PaneId, String>);

impl Source for Named<'_> {
    fn tab_title(&self, tab: &Tab) -> String {
        tab.title(|| {
            tab.focused_pane()
                .and_then(|pane| self.0.get(&pane).cloned())
                .unwrap_or_default()
        })
    }
    fn watchers(&self, _tab: &Tab) -> usize {
        0
    }
    fn marked(&self, _tab: &Tab) -> bool {
        false
    }
    fn pane(&self, pane: PaneId) -> Option<PaneFacts> {
        Some(PaneFacts {
            label: self.0.get(&pane)?.clone(),
            watching: None,
            fit: None,
        })
    }
    fn measure(&self, text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }
}

/// A window a screen reader reads, looked at as `push` looks: each pane's text read
/// again, then the tree delivered, with what macOS was told of each update kept.
pub(super) struct Window {
    state: WindowState,
    pub(super) names: HashMap<PaneId, String>,
    pub(super) carets: Carets,
    pub(super) reading: Reading,
    pub(super) tree: Option<Tree>,
    /// What shows over the window and beside its panes, as the app would gather it.
    pub(super) extras: super::super::extras::Extras,
}

impl Window {
    pub(super) fn new(state: WindowState, names: &[(PaneId, &str)]) -> Self {
        Self {
            state,
            names: names
                .iter()
                .map(|(pane, name)| (*pane, (*name).to_owned()))
                .collect(),
            carets: Carets::default(),
            reading: Reading::default(),
            tree: None,
            extras: super::super::extras::Extras::default(),
        }
    }

    pub(super) fn focus(&mut self, pane: PaneId) {
        self.state.tabs[0].focus = self.state.tabs[0].handle_of(pane).expect("in the tab");
    }

    /// One look at `now`, returning what each update told macOS.
    pub(super) fn look(&mut self, panes: &[&Pane], now: Instant) -> Vec<Vec<Told>> {
        let mut scene = scene::gather(&self.state, &frame(false), &Named(&self.names));
        scene.extras = self.extras.clone();
        for shown in panes {
            let placed = scene
                .panes()
                .find(|placed| placed.pane == shown.id)
                .expect("in view");
            let look = Look {
                follow: self.carets.follows(shown.id, now),
                lines: scene.focused == Some(shown.id),
                typed: self.carets.typed_at(shown.id),
                now,
            };
            let text = self.reading.texts.entry(shown.id).or_default();
            if text.refresh(shown, placed.grid, look) {
                self.carets.changed(shown.id);
            }
        }
        self.reading.typed = scene.focused.and_then(|pane| self.carets.typed_at(pane));
        let mut updates = Vec::new();
        super::super::deliver::deliver(&mut self.reading, &scene, now, None, |cache, built| {
            updates.push(cache.update(ids::WINDOW, built.focus, built.nodes));
        });
        let mut told = Vec::new();
        for update in updates {
            match self.tree.as_mut() {
                None => self.tree = Some(Tree::new(update, true)),
                Some(tree) => {
                    let mut mac = MacOs::default();
                    tree.update_and_process_changes(update, &mut mac);
                    told.push(mac.told);
                }
            }
        }
        told
    }
}

pub(super) const ENDED: &str = "pane 1: false failed, exit 1";
/// The same, said in pane 1 itself.
pub(super) const ALONE: &str = "false failed, exit 1";

/// `false`, ended as the shell's plugin said.
pub(super) fn false_ended() -> LastCommand {
    LastCommand {
        block: 4,
        name: Some("false".into()),
        ended: true,
        exit: Some(1),
    }
}

/// `sleep 2; false` runs in pane 1; a second later a click focuses pane 2; a second after
/// that the command ends. Pane 2 is told of focus once and of nothing else, and the
/// ending is said on its own once focus has had time to be spoken.
#[test]
fn a_click_on_another_pane_is_told_once_and_the_ending_follows_once_it_is_spoken() {
    let start = Instant::now();
    let at = |millis: u64| start + Duration::from_millis(millis);
    let one = pane(1, "$ sleep 2; false\r\n");
    let two = pane(2, "$ cat notes\r\nhello\r\n$ ");
    let mut window = Window::new(split_window(), &[(1, "sleep 2; false"), (2, "notes")]);
    window.focus(1);
    window.carets.typed(1, at(0));
    let mut heard = Vec::new();
    for tick in (0..=3000).step_by(100) {
        let now = at(tick);
        if tick == 1000 {
            window.focus(2);
        }
        if tick == 2000 {
            write(&one, "$ ");
            window.names.insert(1, "fish".to_owned());
            window.carets.moves(1, now);
            window.reading.announce_endings(1, vec![(1, false_ended())]);
        }
        for mut told in window.look(&[&one, &two], now) {
            if !told.is_empty() {
                told.sort();
                heard.push((tick, told));
            }
        }
    }
    let (first, second) = (ids::terminal(1), ids::terminal(2));
    assert_eq!(
        heard,
        [
            (1000, vec![Told::Focus(second), Told::Title(ids::TAB_PANEL)]),
            (
                2000,
                vec![
                    Told::Value(first),
                    Told::SelectedText(first),
                    Told::Title(first)
                ]
            ),
            (2500, vec![Told::Announce(ENDED.to_owned(), true)]),
            (2600, vec![Told::Destroyed(ids::announcement(1))]),
        ]
    );
    let tree = window.tree.as_ref().expect("a tree");
    let focused = node(tree, second);
    assert!(
        value(&focused).is_none(),
        "focus says the pane's name, not its whole screen"
    );
    assert!(focused.is_read_only());
    assert!(
        focused.document_range().text().contains("hello"),
        "the screen is still there to read"
    );
}

/// Focus moving just after an ending went out cuts it short, so it is said once more
/// once focus settles, worded for where focus went; never a third time, and not at all
/// when focus moves well after.
#[test]
fn an_ending_cut_short_by_focus_moving_is_said_once_more_where_focus_went() {
    let start = Instant::now();
    let at = |millis: u64| start + Duration::from_millis(millis);
    // When focus moves, and what is said when.
    type Case = (&'static [u64], &'static [(u64, &'static str)]);
    let cases: [Case; 2] = [
        (&[300, 1900], &[(100, ALONE), (1800, ENDED)]),
        (&[2000], &[(100, ALONE)]),
    ];
    for (moves, expected) in cases {
        let one = pane(1, "$ false\r\n$ ");
        let two = pane(2, "$ ");
        let mut window = Window::new(split_window(), &[(1, "one"), (2, "two")]);
        window.focus(1);
        window.look(&[&one, &two], at(0));
        window.reading.announce_endings(1, vec![(1, false_ended())]);
        let mut said = Vec::new();
        for tick in (100..=5000).step_by(100) {
            if let Some(index) = moves.iter().position(|moved| *moved == tick) {
                window.focus(if index % 2 == 0 { 2 } else { 1 });
            }
            for told in window.look(&[&one, &two], at(tick)) {
                for told in told {
                    if let Told::Announce(words, _) = told {
                        said.push((tick, words));
                    }
                }
            }
        }
        let expected: Vec<(u64, String)> = expected
            .iter()
            .map(|(tick, words)| (*tick, (*words).to_owned()))
            .collect();
        assert_eq!(said, expected, "focus moved at {moves:?}");
    }
}
