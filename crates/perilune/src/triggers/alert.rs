//! What a matched line does once it reaches the app: a desktop notification and a dot on
//! the pane's tab, both only while the pane is out of sight.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use perilune_safety::text::strip;

use super::Hit;
use crate::app::App;
use crate::chrome::truncate;
use crate::pane::PaneId;
use crate::workspace::{Tab, WindowState};

/// A trigger notifies about one pane at most this often, so a run of matching lines sends
/// one notice rather than a flood. Notices of every kind also keep `notify`'s own gap.
const TRIGGER_GAP: Duration = Duration::from_secs(10);
const MAX_BODY_CHARS: usize = 120;

/// When a trigger last notified, about any pane. Trigger notices wait out the gap after
/// every notice but set only this one, so they never hold back a command's or an
/// agent's notice.
#[derive(Debug, Default)]
pub struct TriggerGap(Option<Instant>);

impl TriggerGap {
    /// Whether a trigger may notify at `now`, the last notice of any kind having gone out
    /// at `last_notice`.
    pub fn allows(&self, now: Instant, last_notice: Option<Instant>) -> bool {
        let clear = |at: Option<Instant>| {
            at.is_none_or(|at| now.duration_since(at) >= crate::notify::MIN_GAP)
        };
        clear(self.0) && clear(last_notice)
    }

    pub fn sent(&mut self, now: Instant) {
        self.0 = Some(now);
    }
}

/// When each trigger, by its place among `[[triggers]]`, last notified about a pane.
#[derive(Debug, Default)]
pub struct Notified(HashMap<usize, Instant>);

impl Notified {
    /// The first hit that may notify at `now`: one asking to, from a trigger that has not
    /// notified about this pane lately.
    pub fn pick<'a>(&self, hits: &'a [Hit], now: Instant) -> Option<&'a Hit> {
        hits.iter().find(|hit| {
            hit.notify
                && self
                    .0
                    .get(&hit.trigger)
                    .is_none_or(|at| now.duration_since(*at) >= TRIGGER_GAP)
        })
    }

    pub fn record(&mut self, trigger: usize, now: Instant) {
        self.0.insert(trigger, now);
    }
}

/// A notification's title and body: the trigger's name, or else the tab's title, and the
/// matched line without escape sequences or hidden characters, cut short.
pub fn notice(hit: &Hit, tab_title: &str) -> (String, String) {
    let title = hit.name.as_deref().unwrap_or(tab_title);
    let body = strip(&hit.line);
    (strip(title), truncate(body.trim(), MAX_BODY_CHARS))
}

impl App {
    /// Lines `pane` printed matched triggers that notify or mark the tab.
    pub fn on_triggered(&mut self, pane: PaneId) {
        let Some(hits) = self.panes.get(&pane).map(crate::pane::Pane::take_hits) else {
            return;
        };
        if self.in_sight(pane) {
            return;
        }
        let hits = hits.as_slice();
        if hits.iter().any(|hit| hit.mark_tab)
            && let Some(state) = self.panes.get_mut(&pane)
        {
            state.marked = true;
        }
        self.notify_triggered(pane, hits);
    }

    fn notify_triggered(&mut self, pane: PaneId, hits: &[Hit]) {
        let now = Instant::now();
        let allowed = self.trigger_gap.allows(now, self.last_notification);
        if !self.config.app.notifications.enabled || !allowed {
            return;
        }
        let Some(hit) = self
            .panes
            .get(&pane)
            .and_then(|state| state.notified.pick(hits, now))
        else {
            return;
        };
        let (title, body) = notice(hit, &self.tab_title_of(pane));
        self.trigger_gap.sent(now);
        if let Some(state) = self.panes.get_mut(&pane) {
            state.notified.record(hit.trigger, now);
        }
        crate::notify::show(&title, &body);
    }

    /// The title of the tab holding `pane`, or the pane's own label outside a tab.
    pub(crate) fn tab_title_of(&self, pane: PaneId) -> String {
        crate::workspace::find_window(self.windows.iter(), pane)
            .and_then(|(window, index)| self.windows.get(&window)?.tabs.get(index))
            .map(|tab| crate::tab_bar::title(self, tab))
            .or_else(|| self.panes.get(&pane).map(crate::pane::Pane::label))
            .unwrap_or_default()
    }

    /// Takes the dot off each tab in front of a focused window, which is being looked at.
    pub fn clear_seen_marks(&mut self) {
        for pane in seen(self.windows.values()) {
            if let Some(state) = self.panes.get_mut(&pane) {
                state.marked = false;
            }
        }
    }

    /// Whether a trigger marked any pane in `tab`.
    pub fn tab_marked(&self, tab: &Tab) -> bool {
        tab.panes()
            .any(|pane| self.panes.get(&pane).is_some_and(|state| state.marked))
    }
}

/// The panes of the tab in front of each focused window: looked at, so unmarked.
pub fn seen<'a>(windows: impl Iterator<Item = &'a WindowState>) -> impl Iterator<Item = PaneId> {
    windows
        .filter(|window| window.focused)
        .filter_map(WindowState::active_tab)
        .flat_map(Tab::panes)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::notify::MIN_GAP;

    fn hit(trigger: usize, notify: bool, line: &str) -> Hit {
        Hit {
            trigger,
            name: None,
            notify,
            mark_tab: !notify,
            line: line.to_owned(),
        }
    }

    #[test]
    fn each_trigger_notifies_about_a_pane_once_in_a_while() {
        let start = Instant::now();
        let mut notified = Notified::default();
        let hits = [
            hit(0, false, "marks only"),
            hit(1, true, "a"),
            hit(2, true, "b"),
        ];
        assert_eq!(notified.pick(&hits, start), Some(&hits[1]));
        notified.record(1, start);
        assert_eq!(
            notified.pick(&hits, start),
            Some(&hits[2]),
            "another trigger"
        );
        notified.record(2, start);
        assert_eq!(notified.pick(&hits, start + Duration::from_secs(1)), None);
        assert_eq!(notified.pick(&hits, start + TRIGGER_GAP), Some(&hits[1]));
    }

    #[test]
    fn trigger_notices_wait_for_any_notice_but_hold_back_only_their_own() {
        let start = Instant::now();
        let mut gap = TriggerGap::default();
        assert!(gap.allows(start, None));
        assert!(
            !gap.allows(start, Some(start)),
            "another notice just went out"
        );
        gap.sent(start);
        let soon = start + Duration::from_secs(1);
        assert!(!gap.allows(soon, None), "a trigger notice just went out");
        assert!(gap.allows(start + MIN_GAP, None));
    }

    #[test]
    fn a_notice_is_titled_by_its_trigger_or_its_tab_and_shows_the_line_cleaned() {
        let mut found = hit(0, true, "  \x1b[31merror\x1b[0m: disk\u{200b} full  ");
        assert_eq!(
            notice(&found, "build"),
            ("build".to_owned(), "error: disk full".to_owned())
        );
        found.name = Some(Arc::from("Disk\u{202e}"));
        assert_eq!(notice(&found, "build").0, "Disk");
        found.line = "x".repeat(500);
        assert_eq!(notice(&found, "build").1.chars().count(), MAX_BODY_CHARS);
    }

    #[test]
    fn only_the_tab_in_front_of_a_focused_window_is_seen() {
        let mut front = WindowState::new();
        front.tabs = vec![Tab::new(1), Tab::new(2)];
        front.focused = true;
        front.select(1);
        let mut behind = WindowState::new();
        behind.tabs = vec![Tab::new(3)];
        behind.focused = false;
        let seen: Vec<PaneId> = seen([&front, &behind].into_iter()).collect();
        assert_eq!(seen, [2]);
    }
}
