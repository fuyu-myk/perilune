//! Focus landing on a pane by its name, and stepping into its text, as macOS is told.

use std::time::{Duration, Instant};

use perilune_a11y::ids;

use super::events::{ALONE, ENDED, Told, Window, false_ended, value};
use super::{node, pane, split_window, write};
use crate::pane::Pane;

/// A split with `sleep 2; false` running in pane 1, focused.
fn split() -> (Window, Pane, Pane) {
    let one = pane(1, "$ sleep 2; false\r\n");
    let two = pane(2, "$ cat notes\r\nhello\r\n$ ");
    let mut window = Window::new(split_window(), &[(1, "sleep 2; false"), (2, "notes")]);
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
/// lines are each said as they come, focus on a pane's group or not.
#[test]
fn the_plain_cases_are_said_as_they_come() {
    let (mut window, one, two) = split();
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        100 => window.focus(2),
        2000 => end(window, &one, now),
        _ => {}
    });
    assert_eq!(said(&heard), [(2000, ENDED.to_owned())]);
    let (mut window, one, two) = split();
    let heard = run(&mut window, &[&one, &two], |window, tick, now| {
        if tick == 1000 {
            end(window, &one, now);
        }
    });
    assert_eq!(said(&heard), [(1000, ALONE.to_owned())]);
    let (mut window, one, two) = split();
    let heard = run(&mut window, &[&one, &two], |window, tick, _| match tick {
        500 => window.focus(2),
        1000 => window.reading.announce_words(2, "hello".to_owned()),
        _ => {}
    });
    assert_eq!(said(&heard), [(2000, "hello".to_owned())]);
}

/// A click says the pane's name, as its group takes focus, and the ending follows once
/// that is said. The first key at the pane moves focus into its text, which cuts the
/// ending short just after it went out, so it is said once more once focus settles.
#[test]
fn a_group_takes_focus_and_a_key_moves_it_into_the_text() {
    let (mut window, one, two) = split();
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
            (4300, vec![Told::Announce(ENDED.to_owned(), true)]),
            (4400, vec![Told::Destroyed(ids::announcement(1))]),
        ]
    );
    let tree = window.tree.as_ref().expect("a tree");
    let text = node(tree, ids::terminal(2));
    assert!(value(&text).is_none(), "no value to read out whole");
    assert!(text.is_read_only());
    assert!(
        text.document_range().text().contains("hello"),
        "the screen is there to read, a step in"
    );
}

/// A key typed at the pane just after a click, before the tree next looks, still moves
/// focus into its text; so does a screen reader stepping into the text itself.
#[test]
fn a_quick_key_or_a_step_into_the_text_moves_focus_past_the_group() {
    for step in [false, true] {
        let (mut window, one, two) = split();
        let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
            // The key comes after the click but before the tree looks.
            1000 => {
                window.focus(2);
                if !step {
                    window.carets.typed(2, now);
                }
            }
            2000 if step => window.reading.step(ids::terminal(2), now),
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

/// Stepping into one pane's text says nothing of another's: focus on pane 2 stays on its
/// group after a step into pane 1's.
#[test]
fn a_step_into_one_panes_text_leaves_anothers_group_focused() {
    let (mut window, one, two) = split();
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        1500 => window.reading.step(ids::terminal(1), now),
        _ => {}
    });
    assert!(
        heard
            .iter()
            .all(|(_, told)| !told.contains(&Told::Focus(ids::terminal(2)))),
        "{heard:?}"
    );
}

/// Stepping back out to a pane's group moves focus out of its text, even after keys; a
/// key or a step in afterwards moves it back.
#[test]
fn a_step_back_to_a_panes_group_moves_focus_out_of_its_text() {
    let (mut window, one, two) = split();
    let heard = run(&mut window, &[&one, &two], |window, tick, now| match tick {
        1000 => window.focus(2),
        1500 => window.carets.typed(2, now),
        2000 => window.reading.step(ids::pane(2), now),
        2500 => window.reading.step(ids::terminal(2), now),
        3000 => window.reading.step(ids::pane(2), now),
        3500 => window.carets.typed(2, now),
        _ => {}
    });
    let moves: Vec<(u64, Told)> = heard
        .into_iter()
        .flat_map(|(tick, told)| told.into_iter().map(move |told| (tick, told)))
        .filter(|(_, told)| matches!(told, Told::Focus(_)))
        .collect();
    let (group, text) = (ids::pane(2), ids::terminal(2));
    assert_eq!(
        moves,
        [
            (1000, Told::Focus(group)),
            (1500, Told::Focus(text)),
            (2000, Told::Focus(group)),
            (2500, Told::Focus(text)),
            (3000, Told::Focus(group)),
            (3500, Told::Focus(text)),
        ]
    );
}
