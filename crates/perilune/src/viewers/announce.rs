//! Telling an owner when someone starts watching, once per viewer: a viewer that
//! reconnects, or an owner that does, is not news again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use perilune_proto::{Viewer, Viewers};
use perilune_safety::text::strip;

/// How long a viewer that left is still known, should it come back.
const REMEMBERED: Duration = Duration::from_secs(120);

/// The viewers an owner pane knows, by the token each keeps across reconnects.
#[derive(Debug, Default)]
pub struct Announced {
    watching: Vec<u64>,
    /// Viewers that left, and when.
    left: HashMap<u64, Instant>,
}

impl Announced {
    /// The viewers in `viewers` that are news at `now`, taking them all in as known.
    pub fn news<'a>(&mut self, viewers: &'a Viewers, now: Instant) -> Vec<&'a Viewer> {
        let tokens: Vec<u64> = viewers.list.iter().map(|viewer| viewer.token).collect();
        for gone in self.watching.iter().filter(|token| !tokens.contains(token)) {
            self.left.insert(*gone, now);
        }
        self.left
            .retain(|_, at| now.saturating_duration_since(*at) < REMEMBERED);
        let news = viewers
            .list
            .iter()
            .filter(|viewer| {
                !self.watching.contains(&viewer.token) && !self.left.contains_key(&viewer.token)
            })
            .collect();
        for token in &tokens {
            self.left.remove(token);
        }
        self.watching = tokens;
        news
    }
}

/// A notification about `joined` starting to watch the tab called `tab`.
pub fn join_notice(tab: &str, joined: &[&Viewer]) -> (String, String) {
    let tab = strip(tab);
    match joined {
        [one] => (
            format!("Someone is watching {tab}"),
            format!("{} started watching.", strip(&one.label)),
        ),
        many => (
            format!("{} are watching {tab}", many.len()),
            many.iter()
                .map(|viewer| strip(&viewer.label))
                .collect::<Vec<_>>()
                .join(", "),
        ),
    }
}

#[cfg(test)]
mod tests {
    use perilune_proto::ViewerId;

    use super::*;

    fn viewer(id: u64, token: u64, label: &str) -> Viewer {
        Viewer {
            id: ViewerId(id),
            label: label.into(),
            token,
        }
    }

    fn watching(list: Vec<Viewer>) -> Viewers {
        Viewers {
            list,
            control: None,
        }
    }

    #[test]
    fn only_viewers_not_seen_lately_are_news() {
        let mut announced = Announced::default();
        let start = Instant::now();
        let one = watching(vec![viewer(3, 30, "peri view")]);
        assert_eq!(announced.news(&one, start), [&one.list[0]]);
        assert!(announced.news(&one, start).is_empty(), "already known");
        let two = watching(vec![
            viewer(3, 30, "peri view"),
            viewer(4, 40, "Perilune window"),
        ]);
        assert_eq!(announced.news(&two, start), [&two.list[1]]);
        assert!(
            announced.news(&Viewers::default(), start).is_empty(),
            "leaving is not news"
        );
    }

    #[test]
    fn a_viewer_that_reconnects_is_not_news_but_one_long_gone_is() {
        let mut announced = Announced::default();
        let start = Instant::now();
        announced.news(&watching(vec![viewer(3, 30, "Perilune window")]), start);
        announced.news(&Viewers::default(), start + Duration::from_secs(1));
        let back = watching(vec![viewer(9, 30, "Perilune window")]);
        assert!(
            announced
                .news(&back, start + Duration::from_secs(5))
                .is_empty(),
            "a new connection, the same pane"
        );
        announced.news(&Viewers::default(), start + Duration::from_secs(6));
        let later = start + Duration::from_secs(6) + REMEMBERED;
        assert_eq!(announced.news(&back, later).len(), 1);
    }

    #[test]
    fn a_viewer_watching_for_long_stays_known() {
        let mut announced = Announced::default();
        let start = Instant::now();
        let one = watching(vec![viewer(3, 30, "peri view")]);
        announced.news(&one, start);
        let much_later = start + REMEMBERED * 10;
        let two = watching(vec![viewer(3, 30, "peri view"), viewer(4, 40, "peri view")]);
        assert_eq!(announced.news(&two, much_later), [&two.list[1]]);
    }

    #[test]
    fn notices_name_the_tab_and_who_joined() {
        let one = viewer(4, 40, "Perilune window");
        assert_eq!(
            join_notice("build", &[&one]),
            (
                "Someone is watching build".to_owned(),
                "Perilune window started watching.".to_owned()
            )
        );
        let other = viewer(5, 50, "peri view");
        assert_eq!(
            join_notice("build", &[&one, &other]).0,
            "2 are watching build"
        );
    }
}
