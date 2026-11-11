//! Sending a window's tree, and what waits to be said, as focus allows.

use std::time::{Duration, Instant};

use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids::{self, Target};

use super::scene::Scene;
use super::{ANNOUNCE_EVERY, FOCUS_SETTLES, Reading, focus, speak, tree};

/// Sends `scene`'s tree through `send`, taking away the announcement sent last time. A
/// waiting announcement follows in an update of its own, so it is raised after the caret
/// and text changes it would otherwise come before, which a screen reader would read over
/// it. It waits a second after the one `announced_at`, and until focus has stayed put
/// a moment, however focus moved: what a screen reader says of focus moving would cut it
/// short too, so endings focus moved soon after are said once more unless something
/// newer waits. Endings are worded for where focus is as they go out. In the hold style
/// an ending due while focus on a pane settles does not wait: it takes focus as a status,
/// and hands it back after a moment, or a key once it has had a second. Returns whether
/// one went out.
pub(super) fn deliver(
    reading: &mut Reading,
    scene: &Scene,
    now: Instant,
    announced_at: Option<Instant>,
    mut send: impl FnMut(&mut TreeCache, tree::Built),
) -> bool {
    reading.announcement = None;
    let grouped = reading.style == focus::Style::Group;
    let mut built = tree::build_as(scene, &reading.texts, None, grouped);
    let natural = built.focus;
    // The first focus sent is where a screen reader starts, not a move.
    if reading
        .landed
        .replace(natural)
        .is_some_and(|landed| landed != natural)
    {
        // The move came after the last look, so anything since that look came after it.
        reading.landed_after = Some(reading.looked_at.unwrap_or(now));
        reading.held = None;
        let cut = reading
            .said
            .take()
            .filter(|(at, _)| now.saturating_duration_since(*at) < FOCUS_SETTLES);
        if reading.pending.is_none() {
            reading.pending = cut.map(|(_, said)| said);
        }
    }
    reading.looked_at = Some(now);
    let after = |at: Option<Instant>, since: Instant| at.is_some_and(|at| at > since);
    if let Some(held) = &reading.held {
        let held_for = now.saturating_duration_since(held.since);
        if held_for >= focus::HOLD
            || (held_for >= focus::HOLD_AT_LEAST && after(reading.typed, held.since))
        {
            reading.held = None;
        }
    }
    // Stepping into a pane's text counts only for the pane focus is on.
    let entered = reading
        .entered
        .filter(|(pane, _)| natural == ids::terminal(*pane))
        .map(|(_, at)| at);
    let into_text = [reading.typed, entered].into_iter().any(|at| {
        reading
            .landed_after
            .map_or(at.is_some(), |landed| after(at, landed))
    });
    let placed = focus::place(reading.style, natural, into_text);
    if let Some(held) = &reading.held {
        built = tree::build_as(scene, &reading.texts, Some(&held.status), grouped);
        built.focus = held.status.0;
        send_tree(reading, built, now, &mut send);
        return false;
    }
    built.focus = placed;
    send_tree(reading, built, now, &mut send);
    let since = |at: Option<Instant>, wait: Duration| {
        at.is_none_or(|at| now.saturating_duration_since(at) >= wait)
    };
    if !since(announced_at, ANNOUNCE_EVERY) {
        return false;
    }
    let settled = since(reading.focus_moved_at, FOCUS_SETTLES);
    // Only over a pane: a field or dialog with the keyboard keeps it.
    let on_pane = matches!(ids::target(natural), Some(Target::Terminal(_)));
    let hold = reading.style == focus::Style::Hold
        && on_pane
        && reading
            .pending
            .as_ref()
            .is_some_and(speak::Pending::is_ending);
    if !settled && !hold {
        return false;
    }
    let Some(next) = reading.pending.take() else {
        return false;
    };
    let Some((words, live)) = next.words(scene) else {
        return false;
    };
    reading.said = (next.is_ending() && !next.again).then(|| {
        let again = speak::Pending {
            again: true,
            ..next.clone()
        };
        (now, again)
    });
    let id = ids::announcement(next.sequence);
    if !settled {
        let status = focus::status(id, &words);
        let mut built = tree::build_as(scene, &reading.texts, Some(&status), grouped);
        built.focus = id;
        reading.held = Some(focus::Held { since: now, status });
        send_tree(reading, built, now, &mut send);
        return true;
    }
    let node = (id, perilune_a11y::speech::announcement(&words, live));
    let mut built = tree::build_as(scene, &reading.texts, Some(&node), grouped);
    built.focus = placed;
    reading.announcement = Some(node);
    send_tree(reading, built, now, &mut send);
    true
}

/// Sends a tree, noting when the focus a screen reader is told of moves. Every move
/// counts, the user's or not, into a pane's text or back from a status: a screen reader
/// speaks each, which would cut an announcement short.
fn send_tree(
    reading: &mut Reading,
    built: tree::Built,
    now: Instant,
    send: &mut impl FnMut(&mut TreeCache, tree::Built),
) {
    if reading
        .focus_sent
        .replace(built.focus)
        .is_some_and(|sent| sent != built.focus)
    {
        reading.focus_moved_at = Some(now);
    }
    send(&mut reading.cache, built);
}
