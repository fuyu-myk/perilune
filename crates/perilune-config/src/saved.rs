//! The arrangement of windows, tabs and splits the app saves and reattaches on launch.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use perilune_proto::SessionId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub version: u32,
    pub windows: Vec<SavedWindow>,
    /// The quick terminal, which reopens on its shortcut rather than at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: Vec<SavedNode>,
    pub active: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_sidebar: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedNode {
    Pane {
        session: Option<SessionId>,
        cwd: Option<String>,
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

    /// Every saved session, the quick terminal's too when `with_quick`.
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
    pub fn sessions(&self) -> Vec<SessionId> {
        match self {
            SavedNode::Pane { session, .. } => session.iter().copied().collect(),
            SavedNode::Split { first, second, .. } => {
                [first.sessions(), second.sessions()].concat()
            }
        }
    }
}
