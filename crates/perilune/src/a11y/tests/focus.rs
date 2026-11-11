//! Each way focus can land on a pane, as macOS is told of it.

use std::time::{Duration, Instant};

use perilune_a11y::ids;

use super::super::focus::Style;
use super::events::{ALONE, ENDED, Told, Window, false_ended};
use super::{pane, split_window, write};
use crate::pane::Pane;

const STYLES: [Style; 3] = [Style::Text, Style::Group, Style::Hold];

/// A split with `sleep 2; false` running in pane 1, focused, in `style`.
fn split(style: Style) -> (Window, Pane, Pane) {
    let one = pane(1, "$ sleep 2; false\r\n");
    let two = pane(2, "$ cat notes\r\nhello\r\n$ ");
    let mut window = Window::new(split_window(), &[(1, "sleep 2; false"), (2, "notes")]);
    window.reading.style = style;
    window.focus(1);
    (window, one, two)
}

/// Pane 1's command ends as the shell says so.
fn end(window: &mut Window, one: &Pane, now: Instant) {
    write(one, "$ ");
    window.names.insert(1, "fish".to_owned());
    window.carets.moves(1, now);
    window.reading.announce_endings(1, vec![(1, false_ended())]);
}

/// What macOS is told at each tick to 4.5 s, as `act` changes the window, each update's
/// notifications sorted.
fn run(
    window: &mut Window,
    panes: &[&Pane],
    mut act: impl FnMut(&mut Window, u64, Instant),
) -> Vec<(u64, Vec<Told>)> {
    let start = Instant::now();
    let mut heard = Vec::new();
    for tick in (0..=4500).step_by(100) {
        let now = start + Duration::from_millis(tick);
        act(window, tick, now);
        for mut told in window.look(panes, now) {
            if !told.is_empty() {
                told.sort();
                heard.push((tick, told));
            }
        }
    }
    heard
}

fn said(heard: &[(u64, Vec<Told>)]) -> Vec<(u64, String)> {
    heard
        .iter()
        .flat_map(|(tick, told)| {
            told.iter().filter_map(|told| match told {
                Told::Announce(words, _) => Some((*tick, words.clone())),
                _ => None,
            })
        })
        .collect()
}

/// Focus moved by a key well before an ending, the focused pane's own ending, and new
/// lines: each is said the same way in every style, and nothing takes focus to say it.
#[test]
fn in_every_style_the_plain_cases_sound_alike() {
    for style in STYLES {
        let (mut window, one, two) = split(style);
        let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
            100 => window.focus(2),
            2000 => end(window, &one, now),
            _ => {}
        });
        assert_eq!(said(&heard), [(2000, ENDED.to_owned())], "{style:?}");
        let (mut window, one, two) = split(style);
        let heard = run(&mut window, &[&one, &two], |window, tick, now| {
            if tick == 1000 {
                end(window, &one, now);
            }
        });
        assert_eq!(said(&heard), [(1000, ALONE.to_owned())], "{style:?}");
        let (mut window, one, two) = split(style);
        let heard = run(&mut window, &[&one, &two], |window, tick, _| match tick {
            500 => window.focus(2),
            1000 => window.reading.announce_words(2, "hello".to_owned()),
            _ => {}
        });
        assert_eq!(said(&heard), [(2000, "hello".to_owned())], "{style:?}");
        let announcement = ids::announcement(1);
        assert!(
            heard
                .iter()
                .all(|(_, told)| !told.contains(&Told::Focus(announcement))),
            "{style:?}"
        );
    }
}

/// In the group style a click says the pane's name, as its group takes focus, and the
/// ending follows once that is said. The first key at the pane moves focus into its text.
#[test]
fn a_group_takes_focus_and_a_key_moves_it_into_the_text() {
    let (mut window, one, two) = split(Style::Group);
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        2000 => end(window, &one, now),
        2800 => window.carets.typed(2, now),
        _ => {}
    });
    let first = ids::terminal(1);
    assert_eq!(
        heard,
        [
            (
                1000,
                vec![Told::Focus(ids::pane(2)), Told::Title(ids::TAB_PANEL)]
            ),
            (
                2000,
                vec![
                    Told::Value(first),
                    Told::SelectedText(first),
                    Told::Title(first),
                    Told::Title(ids::pane(1)),
                ]
            ),
            (2500, vec![Told::Announce(ENDED.to_owned(), true)]),
            (2600, vec![Told::Destroyed(ids::announcement(1))]),
            (2800, vec![Told::Focus(ids::terminal(2))]),
        ]
    );
}

/// In the hold style an ending due while focus settles takes focus as a status at once,
/// and hands it back to the pane two seconds later, or at the next key.
#[test]
fn an_ending_due_as_focus_settles_holds_focus_for_a_moment() {
    let status = ids::announcement(1);
    let second = ids::terminal(2);
    for (key, back) in [(None, 4000), (Some(2100), 3000), (Some(3500), 3500)] {
        let (mut window, one, two) = split(Style::Hold);
        let heard = run(&mut window, &[&one, &two], |window, tick, now| {
            match tick {
                1000 => window.focus(2),
                2000 => end(window, &one, now),
                _ => {}
            }
            if key == Some(tick) {
                window.carets.typed(2, now);
            }
        });
        let first = ids::terminal(1);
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
                (2000, vec![Told::Focus(status)]),
                (back, vec![Told::Focus(second), Told::Destroyed(status)]),
            ],
            "key at {key:?}"
        );
        let tree = window.tree.as_ref().expect("a tree");
        assert!(
            tree.state()
                .node_by_tree_local_id(status, perilune_a11y::accesskit::TreeId::ROOT)
                .is_none()
        );
    }
}

/// A key typed at the pane just after a click, before the tree next looks, still moves
/// focus into its text; so does a screen reader stepping into the text itself.
#[test]
fn a_quick_key_or_a_step_into_the_text_moves_focus_past_the_group() {
    for step in [false, true] {
        let (mut window, one, two) = split(Style::Group);
        let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
            // The key comes after the click but before the tree looks.
            1000 => {
                window.focus(2);
                if !step {
                    window.carets.typed(2, now);
                }
            }
            2000 if step => window.reading.entered = Some((2, now)),
            _ => {}
        });
        let moves: Vec<(u64, Told)> = heard
            .into_iter()
            .flat_map(|(tick, told)| told.into_iter().map(move |told| (tick, told)))
            .filter(|(_, told)| matches!(told, Told::Focus(_)))
            .collect();
        let expected = if step {
            vec![
                (1000, Told::Focus(ids::pane(2))),
                (2000, Told::Focus(ids::terminal(2))),
            ]
        } else {
            vec![(1000, Told::Focus(ids::terminal(2)))]
        };
        assert_eq!(moves, expected, "step: {step}");
    }
}

/// Focus moving during a hold ends it, and the ending, cut short, is held once more,
/// worded for where focus went.
#[test]
fn a_hold_ends_when_focus_moves_and_its_ending_is_held_once_more() {
    let (mut window, one, two) = split(Style::Hold);
    let mut label = None;
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        2000 => end(window, &one, now),
        2500 => window.focus(1),
        2600 => {
            label = window.tree.as_ref().and_then(|tree| {
                tree.state()
                    .node_by_tree_local_id(
                        ids::announcement(1),
                        perilune_a11y::accesskit::TreeId::ROOT,
                    )
                    .and_then(|status| status.label())
            });
        }
        _ => {}
    });
    let status = ids::announcement(1);
    let after: Vec<&(u64, Vec<Told>)> = heard.iter().filter(|(tick, _)| *tick >= 2500).collect();
    assert_eq!(
        after,
        [
            &(
                2500,
                vec![
                    Told::Focus(ids::terminal(1)),
                    Told::Title(ids::TAB_PANEL),
                    Told::Destroyed(status)
                ]
            ),
            &(2500, vec![Told::Focus(status)]),
            &(
                4500,
                vec![Told::Focus(ids::terminal(1)), Told::Destroyed(status)]
            ),
        ]
    );
    assert_eq!(label.as_deref(), Some(ALONE));
}

/// With a field over the window holding the keyboard, an ending waits for focus to settle
/// rather than take focus from the field.
#[test]
fn an_ending_never_takes_focus_from_a_field() {
    let (mut window, one, two) = split(Style::Hold);
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.extras.palette = Some(super::overlays::palette()),
        2000 => end(window, &one, now),
        _ => {}
    });
    assert!(
        heard
            .iter()
            .all(|(_, told)| !told.contains(&Told::Focus(ids::announcement(1)))),
        "{heard:?}"
    );
    assert_eq!(said(&heard), [(2500, ALONE.to_owned())]);
}

/// An ending due during a hold waits for it, then is held in turn.
#[test]
fn an_ending_due_during_a_hold_is_held_after_it() {
    let (mut window, one, two) = split(Style::Hold);
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        2000 => end(window, &one, now),
        2500 => window.reading.announce_endings(2, vec![(1, false_ended())]),
        _ => {}
    });
    let held: Vec<(u64, Told)> = heard
        .into_iter()
        .flat_map(|(tick, told)| told.into_iter().map(move |told| (tick, told)))
        .filter(|(_, told)| matches!(told, Told::Focus(_)))
        .collect();
    assert_eq!(
        held,
        [
            (1000, Told::Focus(ids::terminal(2))),
            (2000, Told::Focus(ids::announcement(1))),
            (4000, Told::Focus(ids::terminal(2))),
            (4000, Told::Focus(ids::announcement(2))),
        ]
    );
}

/// Stepping into one pane's text says nothing of another's: focus on pane 2 stays on its
/// group after a step into pane 1's.
#[test]
fn a_step_into_one_panes_text_leaves_anothers_group_focused() {
    let (mut window, one, two) = split(Style::Group);
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        1500 => window.reading.entered = Some((1, now)),
        _ => {}
    });
    assert!(
        heard
            .iter()
            .all(|(_, told)| !told.contains(&Told::Focus(ids::terminal(2)))),
        "{heard:?}"
    );
}
