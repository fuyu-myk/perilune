//! The arrangement of windows, tabs and splits the app saves and reattaches on launch.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use perilune_proto::{HostAlias, OwnerToken, SessionId, SessionName};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub version: u32,
    pub windows: Vec<SavedWindow>,
    /// The quick terminal, which reopens on its shortcut rather than at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: Vec<SavedNode>,
    pub active: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_sidebar: bool,
    /// Names given to tabs, by their place in `tabs`. Other tabs show their pane's title.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tab_names: BTreeMap<usize, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SavedGroup>,
}

/// A group of tabs, shown as a coloured chip before them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedGroup {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub color: GroupColor,
    /// Folded away behind its chip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// Its tabs, by their place in `tabs`.
    pub tabs: Vec<usize>,
}

/// The colours a tab group can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupColor {
    Grey,
    Blue,
    Red,
    Yellow,
    Green,
    Pink,
    Purple,
    Cyan,
    Orange,
}

impl GroupColor {
    /// In the order new groups take them.
    pub const ALL: [GroupColor; 9] = [
        GroupColor::Grey,
        GroupColor::Blue,
        GroupColor::Red,
        GroupColor::Yellow,
        GroupColor::Green,
        GroupColor::Pink,
        GroupColor::Purple,
        GroupColor::Cyan,
        GroupColor::Orange,
    ];

    pub fn name(self) -> &'static str {
        match self {
            GroupColor::Grey => "Grey",
            GroupColor::Blue => "Blue",
            GroupColor::Red => "Red",
            GroupColor::Yellow => "Yellow",
            GroupColor::Green => "Green",
            GroupColor::Pink => "Pink",
            GroupColor::Purple => "Purple",
            GroupColor::Cyan => "Cyan",
            GroupColor::Orange => "Orange",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedNode {
    Pane {
        session: Option<SessionId>,
        cwd: Option<String>,
        /// The host a remote pane's session runs on; its session and folder are there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<HostAlias>,
        /// The token a remote pane attaches its session with, so after a relaunch it takes
        /// the session back only from its own lost link.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<OwnerToken>,
        /// A remote pane's session name there, so one that ended starts again under it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<SessionName>,
        /// The session a viewer pane watches. It is kept apart from `session`, which a
        /// viewer pane leaves empty, so builds from before viewers start a fresh shell
        /// there rather than take the session over.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watches: Option<SessionId>,
    },
    Split {
        vertical: bool,
        ratio: f32,
        first: Box<SavedNode>,
        second: Box<SavedNode>,
    },
}

impl SavedLayout {
    pub const VERSION: u32 = 1;

    pub fn load(path: &Path) -> Option<SavedLayout> {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str::<SavedLayout>(&text)
            .ok()
            .filter(|layout| layout.version == Self::VERSION)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(&json)?;
        fs::rename(tmp, path)
    }

    /// Every saved session a pane owns, the quick terminal's too when `with_quick`.
    pub fn sessions(&self, with_quick: bool) -> impl Iterator<Item = SessionId> + '_ {
        self.windows
            .iter()
            .chain(self.quick.iter().filter(move |_| with_quick))
            .flat_map(|window| window.tabs.iter())
            .flat_map(SavedNode::sessions)
    }

    /// The window showing `session`.
    pub fn window_of(&self, session: SessionId) -> Option<&SavedWindow> {
        self.windows.iter().chain(self.quick.iter()).find(|window| {
            window
                .tabs
                .iter()
                .any(|tab| tab.sessions().contains(&session))
        })
    }
}

impl SavedNode {
    /// This machine's sessions its panes own; a remote pane's are on its host, and a
    /// viewer pane owns none.
    pub fn sessions(&self) -> Vec<SessionId> {
        match self {
            SavedNode::Pane {
                session,
                host: None,
                ..
            } => session.iter().copied().collect(),
            SavedNode::Pane { host: Some(_), .. } => Vec::new(),
            SavedNode::Split { first, second, .. } => {
                [first.sessions(), second.sessions()].concat()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(session: Option<&str>) -> SavedNode {
        SavedNode::Pane {
            session: session.map(|id| id.parse().unwrap()),
            cwd: Some("/tmp".into()),
            host: None,
            owner: None,
            name: None,
            watches: None,
        }
    }

    #[test]
    fn a_layout_saved_before_tab_names_and_groups_still_loads() {
        let old = r#"{
            "version": 1,
            "windows": [{
                "tabs": [{"kind": "pane", "session": null, "cwd": "/tmp"}],
                "active": 0
            }]
        }"#;
        let layout: SavedLayout = serde_json::from_str(old).unwrap();
        let window = &layout.windows[0];
        assert!(window.tab_names.is_empty());
        assert!(window.groups.is_empty());
        assert_eq!(window.tabs, [pane(None)]);
    }

    #[test]
    fn tab_names_and_groups_round_trip_and_are_left_out_when_unused() {
        let window = SavedWindow {
            tabs: vec![pane(None), pane(Some("abcdefgh")), pane(None)],
            active: 1,
            files_sidebar: false,
            tab_names: [(1, "build".to_owned())].into(),
            groups: vec![SavedGroup {
                name: "Reading".into(),
                color: GroupColor::Blue,
                collapsed: true,
                tabs: vec![1, 2],
            }],
        };
        let json = serde_json::to_string(&window).unwrap();
        assert!(json.contains(r#""color":"blue""#), "{json}");
        assert_eq!(serde_json::from_str::<SavedWindow>(&json).unwrap(), window);

        let plain = SavedWindow {
            tab_names: BTreeMap::new(),
            groups: vec![SavedGroup {
                name: String::new(),
                collapsed: false,
                ..window.groups[0].clone()
            }],
            ..window
        };
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("tab_names"), "{json}");
        assert!(!json.contains("collapsed"), "{json}");
        assert!(!json.contains("name"), "{json}");
        let bare = SavedWindow {
            groups: Vec::new(),
            ..plain
        };
        let json = serde_json::to_string(&bare).unwrap();
        assert!(!json.contains("groups"), "{json}");
    }

    #[test]
    fn a_remote_pane_keeps_its_host_and_layouts_without_hosts_still_load() {
        let remote = SavedNode::Pane {
            session: Some("abcdefgh".parse().unwrap()),
            cwd: Some("/home/me/project".into()),
            host: Some("me@devbox".parse().unwrap()),
            owner: Some(OwnerToken::random().unwrap()),
            name: Some("api".parse().unwrap()),
            watches: None,
        };
        let json = serde_json::to_string(&remote).unwrap();
        assert!(json.contains(r#""host":"me@devbox""#), "{json}");
        assert!(
            json.contains(r#""owner":["#),
            "its token comes back with it: {json}"
        );
        assert_eq!(serde_json::from_str::<SavedNode>(&json).unwrap(), remote);

        let local = serde_json::to_string(&pane(None)).unwrap();
        assert!(!local.contains("host"), "{local}");
        let old = r#"{"kind": "pane", "session": "abcdefgh", "cwd": "/tmp"}"#;
        assert_eq!(
            serde_json::from_str::<SavedNode>(old).unwrap(),
            pane(Some("abcdefgh"))
        );
        let hostile = r#"{"kind": "pane", "session": null, "cwd": null, "host": "-x"}"#;
        assert!(serde_json::from_str::<SavedNode>(hostile).is_err());
    }

    #[test]
    fn sessions_on_other_machines_are_not_this_machine_s() {
        let layout = SavedLayout {
            version: SavedLayout::VERSION,
            windows: vec![SavedWindow {
                tabs: vec![
                    pane(Some("aaaaaaaa")),
                    SavedNode::Pane {
                        session: Some("bbbbbbbb".parse().unwrap()),
                        cwd: None,
                        host: Some("devbox".parse().unwrap()),
                        owner: None,
                        name: None,
                        watches: None,
                    },
                ],
                ..SavedWindow::default()
            }],
            quick: None,
        };
        let ids: Vec<String> = layout.sessions(true).map(|id| id.to_string()).collect();
        assert_eq!(ids, ["aaaaaaaa"]);
        assert!(layout.window_of("bbbbbbbb".parse().unwrap()).is_none());
    }

    #[test]
    fn viewer_panes_round_trip_and_own_no_session() {
        let watching = SavedNode::Pane {
            session: None,
            cwd: Some("/tmp".into()),
            host: None,
            owner: None,
            name: None,
            watches: Some("abcdefgh".parse().unwrap()),
        };
        let json = serde_json::to_string(&watching).unwrap();
        assert!(json.contains(r#""watches":"abcdefgh""#), "{json}");
        assert_eq!(serde_json::from_str::<SavedNode>(&json).unwrap(), watching);
        assert!(watching.sessions().is_empty());
        let owning = serde_json::to_string(&pane(Some("abcdefgh"))).unwrap();
        assert!(!owning.contains("watches"), "{owning}");
    }

    /// The node as builds from before viewers read it.
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    enum OldNode {
        Pane {
            session: Option<SessionId>,
            cwd: Option<String>,
        },
    }

    #[test]
    fn builds_from_before_viewers_see_a_viewer_pane_as_a_fresh_shell() {
        let watching = SavedNode::Pane {
            session: None,
            cwd: Some("/tmp".into()),
            host: None,
            owner: None,
            name: None,
            watches: Some("abcdefgh".parse().unwrap()),
        };
        let json = serde_json::to_string(&watching).unwrap();
        assert_eq!(
            serde_json::from_str::<OldNode>(&json).unwrap(),
            OldNode::Pane {
                session: None,
                cwd: Some("/tmp".into())
            },
            "no session to take over, only a folder to start in"
        );
    }

    #[test]
    fn group_colors_have_names_and_a_fixed_order() {
        assert_eq!(GroupColor::ALL.len(), 9);
        assert_eq!(GroupColor::ALL[0], GroupColor::Grey);
        assert_eq!(GroupColor::Purple.name(), "Purple");
        let json = serde_json::to_string(&GroupColor::ALL).unwrap();
        assert_eq!(
            json,
            r#"["grey","blue","red","yellow","green","pink","purple","cyan","orange"]"#
        );
    }
}
