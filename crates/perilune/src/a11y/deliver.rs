//! Sending a window's tree, and what waits to be said, as focus allows.

use std::time::{Duration, Instant};

use perilune_a11y::accesskit::NodeId;
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids::{self, Target};

use super::scene::Scene;
use super::{ANNOUNCE_EVERY, FOCUS_SETTLES, Reading, speak, tree};
use crate::pane::PaneId;

/// Sends `scene`'s tree through `send`, taking away the announcement sent last time. A
/// waiting announcement follows in an update of its own, so it is raised after the caret
/// and text changes it would otherwise come before, which a screen reader would read over
/// it. It waits a second after the one `announced_at`, and until focus has stayed put
/// a moment, however focus moved: what a screen reader says of focus moving would cut it
/// short too, so endings focus moved soon after are said once more unless something
/// newer waits. Endings are worded for where focus is as they go out. Focus on a pane
/// lands on its group, named after it, until a key or a screen reader steps into its
/// text. Returns whether an announcement went out.
pub(super) fn deliver(
    reading: &mut Reading,
    scene: &Scene,
    now: Instant,
    announced_at: Option<Instant>,
    mut send: impl FnMut(&mut TreeCache, tree::Built),
) -> bool {
    reading.announcement = None;
    let mut built = tree::build(scene, &reading.texts, None);
    let natural = built.focus;
    // The first focus sent is where a screen reader starts, not a move.
    if reading
        .landed
        .replace(natural)
        .is_some_and(|landed| landed != natural)
    {
        // The move came after the last look, so anything since that look came after it.
        reading.landed_after = Some(reading.looked_at.unwrap_or(now));
    }
    reading.looked_at = Some(now);
    // Steps count only for the pane focus is on. Focus goes into its text once a key or a
    // step in comes after focus landed there, and after any step back out.
    let here = |step: Option<(PaneId, Instant)>| {
        step.filter(|(pane, _)| natural == ids::terminal(*pane))
            .map(|(_, at)| at)
    };
    let since = [reading.landed_after, here(reading.left)]
        .into_iter()
        .flatten()
        .max();
    let into_text = [reading.typed, here(reading.entered)]
        .into_iter()
        .flatten()
        .any(|at| since.is_none_or(|since| at > since));
    let placed = place(natural, into_text);
    // Any move a screen reader is told of cuts short what it was saying.
    if reading.focus_sent.is_some_and(|sent| sent != placed) {
        let cut = reading
            .said
            .take()
            .filter(|(at, _)| now.saturating_duration_since(*at) < FOCUS_SETTLES);
        if reading.pending.is_none() {
            reading.pending = cut.map(|(_, said)| said);
        }
    }
    built.focus = placed;
    send_tree(reading, built, now, &mut send);
    let since = |at: Option<Instant>, wait: Duration| {
        at.is_none_or(|at| now.saturating_duration_since(at) >= wait)
    };
    if !since(announced_at, ANNOUNCE_EVERY) || !since(reading.focus_moved_at, FOCUS_SETTLES) {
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
    let node = (
        ids::announcement(next.sequence),
        perilune_a11y::speech::announcement(&words, live),
    );
    let mut built = tree::build(scene, &reading.texts, Some(&node));
    built.focus = placed;
    reading.announcement = Some(node);
    send_tree(reading, built, now, &mut send);
    true
}

/// Where focus goes, given where it lands of its own accord: a pane's group, which a
/// screen reader names the pane by, until its text is stepped into. A focused text area
/// is read out whole, so focus moving between panes says only their names.
fn place(natural: NodeId, into_text: bool) -> NodeId {
    match ids::target(natural) {
        Some(Target::Terminal(pane)) if !into_text && natural == ids::terminal(pane) => {
            ids::pane(pane)
        }
        _ => natural,
    }
}

/// Sends a tree, noting when the focus a screen reader is told of moves. Every move
/// counts, the user's or a step into or out of a pane's text: a screen reader speaks
/// each, which would cut an announcement short.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panes_group_takes_focus_until_its_text_is_stepped_into() {
        let terminal = ids::terminal(2);
        assert_eq!(place(terminal, false), ids::pane(2));
        assert_eq!(place(terminal, true), terminal);
        assert_eq!(place(ids::PALETTE, false), ids::PALETTE);
    }
}
