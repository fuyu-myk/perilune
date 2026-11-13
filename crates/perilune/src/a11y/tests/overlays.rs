//! What shows over a window and beside its panes, built from fixtures and read back
//! through AccessKit's consumer.

use std::collections::{HashMap, HashSet};

use iced::{Point, Rectangle, Size};
use perilune_a11y::accesskit::{Action, NodeId, Role};
use perilune_a11y::ids;

use super::super::Reading;
use super::super::extras::{
    Agents, Card, Dialog, Extras, FileRow, Files, Menu, MenuChoice, Notice, Palette, menu_of,
};
use super::{child_ids, consumer, gather, node, split_window};

fn spot() -> Rectangle {
    Rectangle::new(Point::new(10.0, 40.0), Size::new(100.0, 20.0))
}

fn palette() -> Palette {
    Palette {
        label: "Type a command".to_owned(),
        query: "spl".to_owned(),
        options: vec![
            ("Split right".to_owned(), "cmd-d".to_owned(), 41),
            ("Split down".to_owned(), String::new(), 42),
        ],
        selected: 1,
        bounds: spot(),
    }
}

fn files(focused: bool) -> Files {
    let row = |hash: u64, name: &str, depth, expanded, selected| FileRow {
        hash: Some(hash),
        name: name.to_owned(),
        depth,
        expanded,
        selected,
        bounds: spot(),
    };
    Files {
        label: "perilune".to_owned(),
        rows: vec![
            row(1, "src", 0, Some(true), false),
            row(2, "main.rs", 1, None, true),
            FileRow {
                hash: None,
                name: "Reading…".to_owned(),
                depth: 1,
                expanded: None,
                selected: false,
                bounds: spot(),
            },
        ],
        focused,
        cursor: Some(2),
        bounds: spot(),
    }
}

fn card(pane: u64, countdown: &str) -> Card {
    Card {
        pane,
        lines: vec![
            "Reconnecting to devbox…".to_owned(),
            "The link dropped.".to_owned(),
            countdown.to_owned(),
        ],
        news: "Reconnecting to devbox… The link dropped.".to_owned(),
        buttons: vec!["Retry Now".to_owned(), "Close".to_owned()],
        bounds: spot(),
    }
}

#[test]
fn the_palette_is_a_dialog_whose_field_points_at_the_option_selected() {
    let mut scene = gather(&split_window());
    scene.extras.palette = Some(palette());
    let tree = consumer(&scene, &HashMap::new());
    let field = tree.state().focus_in_tree();
    assert_eq!(
        field.role(),
        Role::SearchInput,
        "the field has the keyboard"
    );
    assert_eq!(field.value().as_deref(), Some("spl"));
    assert_eq!(
        field.data().active_descendant(),
        Some(ids::palette_option(42)),
        "by what the option is, not where"
    );
    let read = tree.state().focus().expect("what a screen reader reads");
    assert_eq!(
        read.label().as_deref(),
        Some("Split down"),
        "the option selected"
    );
    let list = node(&tree, ids::PALETTE_LIST);
    assert_eq!(list.role(), Role::ListBox);
    let options: Vec<(Option<String>, Option<bool>)> = list
        .children()
        .map(|option| (option.label(), option.is_selected()))
        .collect();
    assert_eq!(
        options,
        [
            (Some("Split right".to_owned()), Some(false)),
            (Some("Split down".to_owned()), Some(true))
        ]
    );
    let dialog = node(&tree, ids::PALETTE);
    assert_eq!(dialog.role(), Role::Dialog);
    assert!(dialog.is_modal());
}

#[test]
fn a_drawn_menu_lists_its_choices_by_line_with_their_headings() {
    use crate::drawn_menu::{DrawnMenu, Line};
    let mut menu = DrawnMenu::new(vec![
        Line::choice("tab:rename", "Rename Tab…"),
        Line::Separator,
        Line::Heading("Add Tab to Group".into()),
        Line::Choice {
            id: "tab:add-to:1".into(),
            label: "Reading".into(),
            indented: true,
        },
    ]);
    menu.selected = Some(3);
    menu.at = Some(Point::new(30.0, 40.0));
    let extra = menu_of(&menu, Size::new(800.0, 600.0));
    assert_eq!(
        extra.choices,
        [
            MenuChoice {
                line: 0,
                label: "Rename Tab…".into(),
                under: None,
                selected: false,
            },
            MenuChoice {
                line: 3,
                label: "Reading".into(),
                under: Some("Add Tab to Group".into()),
                selected: true,
            },
        ]
    );
    assert_eq!(extra.bounds.position(), Point::new(30.0, 40.0));
}

#[test]
fn a_drawn_menu_takes_the_keyboard_onto_its_choice() {
    let mut scene = gather(&split_window());
    scene.extras.palette = Some(palette());
    let choice = |line: u64, label: &str, selected| MenuChoice {
        line,
        label: label.to_owned(),
        under: (line == 3).then(|| "Add Tab to Group".to_owned()),
        selected,
    };
    scene.extras.menu = Some(Menu {
        choices: vec![choice(0, "Rename Tab…", false), choice(3, "Reading", false)],
        bounds: spot(),
    });
    let tree = consumer(&scene, &HashMap::new());
    let focus = tree.state().focus().expect("a choice has the keyboard");
    assert_eq!(focus.role(), Role::MenuItem);
    assert_eq!(
        focus.label().as_deref(),
        Some("Rename Tab…"),
        "the first, with none selected, over the palette it opened above"
    );
    let menu = node(&tree, ids::MENU);
    assert_eq!(menu.role(), Role::Menu);
    assert_eq!(child_ids(&menu), [ids::menu_item(0), ids::menu_item(3)]);
    let grouped = node(&tree, ids::menu_item(3));
    assert_eq!(grouped.description().as_deref(), Some("Add Tab to Group"));
    assert!(grouped.supports_action(Action::Click, &|_| {
        accesskit_consumer::FilterResult::Include
    }));

    scene.extras.menu.as_mut().unwrap().choices[1].selected = true;
    let tree = consumer(&scene, &HashMap::new());
    let focus = tree.state().focus().expect("a choice has the keyboard");
    assert_eq!(
        focus.label().as_deref(),
        Some("Reading"),
        "the one the arrows are on"
    );
}

#[test]
fn a_confirmation_is_a_dialog_whose_confirm_button_has_the_keyboard() {
    let mut scene = gather(&split_window());
    scene.extras.dialog = Some(Dialog {
        title: "End this session?".to_owned(),
        detail: "make is still running and will be stopped.".to_owned(),
        confirm: "End session".to_owned(),
        cancel: "Keep it".to_owned(),
        bounds: spot(),
    });
    let tree = consumer(&scene, &HashMap::new());
    let dialog = node(&tree, ids::DIALOG);
    assert_eq!(dialog.label().as_deref(), Some("End this session?"));
    assert_eq!(
        child_ids(&dialog),
        [ids::dialog_button(1), ids::dialog_button(0)]
    );
    let focus = tree.state().focus().expect("a button has the keyboard");
    assert_eq!(focus.label().as_deref(), Some("End session"));
    assert!(focus.supports_action(Action::Click, &|_| {
        accesskit_consumer::FilterResult::Include
    }));
}

#[test]
fn the_files_sidebar_is_a_tree_whose_selected_row_has_the_keyboard_when_it_does() {
    let mut scene = gather(&split_window());
    scene.extras.files = Some(files(true));
    let tree = consumer(&scene, &HashMap::new());
    let sidebar = node(&tree, ids::FILES);
    assert_eq!(sidebar.role(), Role::Tree);
    let rows: Vec<_> = sidebar.children().collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].data().is_expanded(), Some(true));
    assert_eq!(rows[1].data().level(), Some(2));
    assert_eq!(rows[1].is_selected(), Some(true));
    assert_eq!(
        tree.state().focus().map(|focus| focus.id()),
        Some(rows[1].id())
    );
    scene.extras.files = Some(files(false));
    let unfocused = consumer(&scene, &HashMap::new());
    assert_eq!(
        unfocused.state().focus().map(|focus| focus.role()),
        Some(Role::MultilineTextInput),
        "the pane keeps the keyboard"
    );
}

#[test]
fn agents_the_notice_and_a_pane_card_read_with_their_buttons() {
    let mut scene = gather(&split_window());
    scene.extras.agents = Some(Agents {
        rows: vec![
            ("working: claude · build, active".to_owned(), true, 7),
            ("elsewhere: codex · in Zed".to_owned(), false, 8),
        ],
        bounds: spot(),
    });
    scene.extras.notice = Some(Notice {
        text: "Could not start a session".to_owned(),
        action: Some("Settings".to_owned()),
        bounds: spot(),
    });
    scene.extras.cards = vec![card(1, "Trying again in 3 s (attempt 2).")];
    let tree = consumer(&scene, &HashMap::new());
    let agents = node(&tree, ids::AGENTS);
    assert_eq!(agents.role(), Role::List);
    assert_eq!(agents.children().count(), 2);
    let notice = node(&tree, ids::NOTICE);
    assert_eq!(notice.role(), Role::Status);
    assert_eq!(
        child_ids(&notice),
        [ids::notice_button(0), ids::notice_button(1)]
    );
    let panel = node(&tree, ids::TAB_PANEL);
    assert_eq!(
        child_ids(&panel),
        [ids::pane(1), ids::card(1), ids::pane(2)],
        "a card follows its pane"
    );
    let card = node(&tree, ids::card(1));
    assert_eq!(card.role(), Role::Status);
    let buttons: Vec<Option<String>> = card.children().map(|button| button.label()).collect();
    assert_eq!(
        buttons,
        [Some("Retry Now".to_owned()), Some("Close".to_owned())]
    );
}

#[test]
fn a_notice_and_a_cards_news_are_said_once_and_a_countdown_never() {
    let mut scene = gather(&split_window());
    let mut reading = Reading::default();
    let saved = Notice {
        text: "Saved".to_owned(),
        action: None,
        bounds: spot(),
    };
    let mut showing = scene.clone();
    showing.extras.notice = Some(saved.clone());
    assert_eq!(
        super::super::news(&mut reading, &showing),
        None,
        "what shows as a reader first looks is not news"
    );
    reading.scene = Some(scene.clone());
    reading.heard_notice = None;
    scene.extras.notice = Some(saved);
    scene.extras.cards = vec![card(1, "Trying again in 3 s (attempt 2).")];
    let first = super::super::news(&mut reading, &scene);
    assert_eq!(
        first.as_deref(),
        Some("Saved\nReconnecting to devbox… The link dropped.")
    );
    scene.extras.cards = vec![card(1, "Trying again in 2 s (attempt 2).")];
    assert_eq!(
        super::super::news(&mut reading, &scene),
        None,
        "a tick down"
    );
    scene.extras.notice = None;
    scene.extras.cards.clear();
    assert_eq!(super::super::news(&mut reading, &scene), None);
    scene.extras.cards = vec![card(1, "Trying now (attempt 3).")];
    assert!(
        super::super::news(&mut reading, &scene).is_some(),
        "a card back again is news"
    );
}

#[test]
fn every_node_added_hangs_from_the_window() {
    let mut scene = gather(&split_window());
    scene.extras = Extras {
        palette: Some(palette()),
        files: Some(files(false)),
        cards: vec![card(2, "")],
        ..Extras::default()
    };
    let built = super::super::tree::build(&scene, &HashMap::new(), None);
    let ids: Vec<NodeId> = built.nodes.iter().map(|(id, _)| *id).collect();
    let tree = consumer(&scene, &HashMap::new());
    for id in ids {
        let node = node(&tree, id);
        assert!(
            node.is_root() || node.parent().is_some(),
            "{id:?} hangs from nothing"
        );
    }
}

/// A live session's card and a finished run of the same session, or two runs alike, are
/// rows of their own, which a screen reader's tree insists on; each row keeps its id as
/// rows after it come and go.
#[test]
fn agent_cards_alike_are_rows_of_their_own_and_keep_their_ids() {
    use super::super::extras::agent_rows;
    let entries = |words: &[(&str, u64)]| {
        words
            .iter()
            .map(|(words, identity)| ((*words).to_owned(), (), *identity))
            .collect::<Vec<_>>()
    };
    let keys = |rows: Vec<(String, (), u64)>| rows.into_iter().map(|row| row.2).collect::<Vec<_>>();
    let three = keys(agent_rows(entries(&[
        ("working: claude · build, active", 7),
        ("finished: claude · build, 1m ago", 8),
        ("finished: claude · build, 1m ago", 8),
    ])));
    let distinct: HashSet<u64> = three.iter().copied().collect();
    assert_eq!(distinct.len(), 3, "{three:?}");
    let two = keys(agent_rows(entries(&[
        ("working: claude · build, active", 7),
        ("finished: claude · build, 2m ago", 8),
    ])));
    assert_eq!(two, three[..2], "ids hold however the words change");
    let mut scene = gather(&split_window());
    scene.extras.agents = Some(Agents {
        rows: three
            .iter()
            .map(|key| ("finished: claude · build".to_owned(), false, *key))
            .collect(),
        bounds: spot(),
    });
    let tree = consumer(&scene, &HashMap::new());
    assert_eq!(child_ids(&node(&tree, ids::AGENTS)).len(), 3);
}
