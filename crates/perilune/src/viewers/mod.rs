//! Watching sessions: viewer panes that follow a session without taking it over, and what
//! an owner's pane hears and does about the viewers of its own.

pub mod fit;

use iced::{Task, window};
use perilune_proto::{ClientMessage, SessionId, Viewer, ViewerId, Viewers};
use perilune_safety::text::strip;

use crate::app::{App, Message};
use crate::events::WatchNews;
use crate::lifecycle::Closing;
use crate::palette::{Choice, PaletteItem};
use crate::pane::{Origin, Pane, PaneId};
use crate::workspace::WindowState;

/// Something the owner does about its viewers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerOp {
    GiveControl(ViewerId),
    TakeBackControl,
    Disconnect(ViewerId),
    DisconnectAll,
}

impl ViewerOp {
    pub fn id(self) -> String {
        match self {
            ViewerOp::GiveControl(viewer) => format!("give:{}", viewer.0),
            ViewerOp::TakeBackControl => "take".to_owned(),
            ViewerOp::Disconnect(viewer) => format!("disconnect:{}", viewer.0),
            ViewerOp::DisconnectAll => "disconnect-all".to_owned(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let number = |text: &str| text.parse().ok().map(ViewerId);
        Some(match id {
            "take" => ViewerOp::TakeBackControl,
            "disconnect-all" => ViewerOp::DisconnectAll,
            other => match other.split_once(':')? {
                ("give", viewer) => ViewerOp::GiveControl(number(viewer)?),
                ("disconnect", viewer) => ViewerOp::Disconnect(number(viewer)?),
                _ => return None,
            },
        })
    }
}

/// A viewer by its label, with its number, since several can share a label.
pub fn viewer_name(viewer: &Viewer) -> String {
    format!("{} #{}", strip(&viewer.label), viewer.id.0)
}

/// What an owner can do about `viewers`, each with what a menu calls it.
pub fn ops(viewers: &Viewers) -> Vec<(ViewerOp, String)> {
    let mut ops: Vec<(ViewerOp, String)> = viewers
        .list
        .iter()
        .filter(|viewer| viewers.control != Some(viewer.id))
        .map(|viewer| {
            let op = ViewerOp::GiveControl(viewer.id);
            (op, format!("Give Control to {}", viewer_name(viewer)))
        })
        .collect();
    if viewers.control.is_some() {
        ops.push((ViewerOp::TakeBackControl, "Take Back Control".to_owned()));
    }
    ops.extend(viewers.list.iter().map(|viewer| {
        let op = ViewerOp::Disconnect(viewer.id);
        (op, format!("Disconnect {}", viewer_name(viewer)))
    }));
    if viewers.count() > 1 {
        ops.push((ViewerOp::DisconnectAll, "Disconnect All Viewers".to_owned()));
    }
    ops
}

/// The viewers in `after` that were not in `before`.
pub fn newcomers<'a>(before: &Viewers, after: &'a Viewers) -> Vec<&'a Viewer> {
    after
        .list
        .iter()
        .filter(|viewer| before.label_of(viewer.id).is_none())
        .collect()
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

/// The pane's badge: whether it watches read-only or has control, or for an owner, who
/// types in its place.
pub fn badge(pane: &Pane) -> Option<String> {
    match &pane.watching {
        Some(watching) if watching.control => Some("Watching · you have control".to_owned()),
        Some(_) => Some("Watching · read-only".to_owned()),
        None => {
            let typist = pane.viewers.control?;
            let name = pane
                .viewers
                .label_of(typist)
                .map_or_else(String::new, strip);
            Some(format!("{name} has control"))
        }
    }
}

/// Every running session on this machine, to watch, those shown here included.
pub fn watch_items(app: &App) -> Vec<PaletteItem> {
    let shown: Vec<SessionId> = app.panes.values().filter_map(Pane::session_id).collect();
    perilune_client::live_sessions(&app.paths)
        .unwrap_or_default()
        .into_iter()
        .map(|info| {
            let state = if shown.contains(&info.id) {
                "shown here"
            } else if info.attached {
                "attached elsewhere"
            } else {
                "detached"
            };
            let place = info
                .cwd
                .as_deref()
                .map(crate::palette::shorten_home)
                .unwrap_or_default();
            PaletteItem {
                label: format!("Watch {}", strip(&info.label())),
                detail: [state, &strip(&place)]
                    .iter()
                    .filter(|part| !part.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" · "),
                choice: Choice::Watch(info.id),
            }
        })
        .collect()
}

/// What can be done about the viewers of the focused pane's session.
pub fn viewer_items(app: &App, window: window::Id) -> Vec<PaletteItem> {
    let Some(pane) = app
        .windows
        .get(&window)
        .and_then(WindowState::focused_pane)
        .and_then(|pane| app.panes.get(&pane))
    else {
        return Vec::new();
    };
    ops(&pane.viewers)
        .into_iter()
        .map(|(op, label)| PaletteItem {
            label,
            detail: "viewers of this pane".to_owned(),
            choice: Choice::Viewers(pane.id, op),
        })
        .collect()
}

impl App {
    /// Opens a viewer pane for `session` in a new tab of `window`. Sessions that are not
    /// running are ignored.
    pub fn watch_session(&mut self, window: window::Id, session: SessionId) -> Task<Message> {
        if !self.windows.contains_key(&window) || !self.paths.socket_path(session.as_str()).exists()
        {
            return Task::none();
        }
        let pane = self.watch_pane(window, session);
        if let Some(state) = self.windows.get_mut(&window) {
            state.add_tab(pane);
        }
        self.save_layout();
        Task::none()
    }

    pub fn watch_pane(&mut self, window: window::Id, session: SessionId) -> PaneId {
        self.start_pane(Origin::Watch(session), Some(window))
    }

    pub fn on_watch(&mut self, pane: PaneId, news: WatchNews) -> Task<Message> {
        let Some(state) = self.panes.get_mut(&pane) else {
            return Task::none();
        };
        match news {
            WatchNews::Viewers(viewers) => {
                let joined: Vec<Viewer> = newcomers(&state.viewers, &viewers)
                    .into_iter()
                    .cloned()
                    .collect();
                state.viewers = viewers;
                if !joined.is_empty() && self.config.app.notifications.enabled {
                    let joined: Vec<&Viewer> = joined.iter().collect();
                    let (title, body) = join_notice(&self.tab_title_of(pane), &joined);
                    self.last_notification = Some(std::time::Instant::now());
                    crate::notify::show(&title, &body);
                }
            }
            WatchNews::Control(held) => {
                if let Some(watching) = state.watching.as_mut() {
                    watching.control = held;
                }
            }
            WatchNews::Dismissed => {
                let label = state.label();
                self.notice = Some(format!("The owner of {label} stopped you watching it.").into());
                return self.close_pane(pane, Closing::Detach);
            }
        }
        Task::none()
    }

    /// Lends control, takes it back, or sends viewers away, for the session `pane` owns.
    pub fn viewer_op(&mut self, pane: PaneId, op: ViewerOp) {
        let Some(state) = self.panes.get(&pane) else {
            return;
        };
        let messages = match op {
            ViewerOp::GiveControl(viewer) => vec![ClientMessage::GrantControl(viewer)],
            ViewerOp::TakeBackControl => vec![ClientMessage::TakeControl],
            ViewerOp::Disconnect(viewer) => vec![ClientMessage::DisconnectViewer(viewer)],
            ViewerOp::DisconnectAll => state
                .viewers
                .list
                .iter()
                .map(|viewer| ClientMessage::DisconnectViewer(viewer.id))
                .collect(),
        };
        let Some(sender) = state.sender.as_ref().filter(|_| state.watching.is_none()) else {
            return;
        };
        for message in messages {
            if let Err(err) = sender.send(&message) {
                eprintln!("perilune: could not reach the session's viewers: {err}");
                return;
            }
        }
    }

    /// How many watch the sessions the panes of `tab` own.
    pub fn watchers_of(&self, tab: &crate::workspace::Tab) -> usize {
        tab.panes()
            .filter_map(|pane| self.panes.get(&pane))
            .map(|pane| pane.viewers.count())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer(id: u64, label: &str) -> Viewer {
        Viewer {
            id: ViewerId(id),
            label: label.into(),
        }
    }

    #[test]
    fn op_ids_round_trip() {
        for op in [
            ViewerOp::GiveControl(ViewerId(7)),
            ViewerOp::TakeBackControl,
            ViewerOp::Disconnect(ViewerId(12)),
            ViewerOp::DisconnectAll,
        ] {
            assert_eq!(ViewerOp::from_id(&op.id()), Some(op));
        }
        for stray in ["give:", "give:x", "steal:1", "", "take:1"] {
            assert_eq!(ViewerOp::from_id(stray), None, "{stray}");
        }
    }

    #[test]
    fn the_owner_can_lend_control_to_any_viewer_without_it_and_take_it_back() {
        let none = Viewers::default();
        assert!(ops(&none).is_empty());
        let viewers = Viewers {
            list: vec![viewer(3, "peri view"), viewer(5, "Perilune window")],
            control: Some(ViewerId(5)),
        };
        let labels: Vec<String> = ops(&viewers).into_iter().map(|(_, label)| label).collect();
        assert_eq!(
            labels,
            [
                "Give Control to peri view #3",
                "Take Back Control",
                "Disconnect peri view #3",
                "Disconnect Perilune window #5",
                "Disconnect All Viewers",
            ]
        );
    }

    #[test]
    fn only_new_viewers_are_announced() {
        let before = Viewers {
            list: vec![viewer(3, "peri view")],
            control: None,
        };
        let after = Viewers {
            list: vec![viewer(3, "peri view"), viewer(4, "Perilune window")],
            control: None,
        };
        let joined = newcomers(&before, &after);
        assert_eq!(joined, [&viewer(4, "Perilune window")]);
        assert_eq!(
            join_notice("build", &joined),
            (
                "Someone is watching build".to_owned(),
                "Perilune window started watching.".to_owned()
            )
        );
        assert!(newcomers(&after, &before).is_empty(), "leaving is not news");
        let both = newcomers(&Viewers::default(), &after);
        assert_eq!(join_notice("build", &both).0, "2 are watching build");
    }

    #[test]
    fn labels_from_the_host_lose_hidden_characters() {
        let sneaky = viewer(1, "peri\u{202e}view");
        assert_eq!(viewer_name(&sneaky), "periview #1");
    }
}
