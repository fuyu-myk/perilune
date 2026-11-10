//! What opening a named layout starts: each named pane reattaches the running session of
//! its name, and every other pane starts a session in its folder.

use std::path::{Path, PathBuf};

use perilune_config::layouts::{Layout, PaneSpec, Tree};
use perilune_proto::{SessionId, SessionInfo, SessionName};

use crate::SpawnOptions;

#[derive(Debug, Clone, PartialEq)]
pub enum TabPlan {
    /// The tab to open, with what each pane starts from.
    Open(Tree<Planned>),
    /// A named session of the tab is attached already, here or in another terminal, so
    /// the tab is not opened again and that session is shown instead.
    Attached(SessionId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub start: Start,
    pub focus: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    Attach(SessionId),
    Spawn(SpawnSpec),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpawnSpec {
    pub cwd: PathBuf,
    pub name: Option<SessionName>,
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlanError {
    #[error("{count} running sessions are named {name:?}; rename or end all but one first")]
    SharedName { name: String, count: usize },
    #[error("tab {tab}: {} is not a folder", dir.display())]
    NoFolder { tab: usize, dir: PathBuf },
}

impl SpawnSpec {
    /// Starts the session in its folder, under its name, typing its command.
    pub fn apply(self, options: &mut SpawnOptions) {
        options.cwd = Some(self.cwd);
        options.name = self.name;
        options.typed_command = self.command;
    }
}

/// Each tab of `layout`, with what every pane starts from. Relative folders start from
/// `base`, the folder the layout is opened from.
pub fn plan(
    layout: &Layout,
    live: &[SessionInfo],
    base: &Path,
    home: &Path,
) -> Result<Vec<TabPlan>, PlanError> {
    let mut tabs = Vec::new();
    for (index, tree) in layout.trees().into_iter().enumerate() {
        let mut attached = None;
        for pane in tree.leaves() {
            if let Some(info) = running(pane, live)?.filter(|info| info.attached) {
                attached = Some(info.id);
                break;
            }
        }
        tabs.push(match attached {
            Some(id) => TabPlan::Attached(id),
            None => TabPlan::Open(open(layout, tree, index, live, base, home)?),
        });
    }
    Ok(tabs)
}

fn open(
    layout: &Layout,
    tree: Tree<&PaneSpec>,
    index: usize,
    live: &[SessionInfo],
    base: &Path,
    home: &Path,
) -> Result<Tree<Planned>, PlanError> {
    tree.try_map(&mut |pane: &PaneSpec| {
        let start = match running(pane, live)? {
            Some(info) => Start::Attach(info.id),
            None => {
                let cwd = layout.directory(pane, base, home);
                if !cwd.is_dir() {
                    return Err(PlanError::NoFolder {
                        tab: index + 1,
                        dir: cwd,
                    });
                }
                Start::Spawn(SpawnSpec {
                    cwd,
                    name: pane.name.clone(),
                    command: pane.command.clone(),
                })
            }
        };
        Ok(Planned {
            start,
            focus: pane.focus,
        })
    })
}

/// The running session a named pane reattaches.
fn running<'a>(
    pane: &PaneSpec,
    live: &'a [SessionInfo],
) -> Result<Option<&'a SessionInfo>, PlanError> {
    let Some(name) = &pane.name else {
        return Ok(None);
    };
    let named: Vec<&SessionInfo> = live
        .iter()
        .filter(|info| info.name.as_ref() == Some(name))
        .collect();
    match named.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(*only)),
        _ => Err(PlanError::SharedName {
            name: name.to_string(),
            count: named.len(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, name: Option<&str>) -> SessionInfo {
        SessionInfo {
            id: id.parse().unwrap(),
            name: name.map(|name| name.parse().unwrap()),
            host_pid: 1,
            shell_pid: 2,
            cwd: None,
            title: None,
            created_unix: 0,
            attached: false,
            foreground: None,
        }
    }

    fn layout(text: &str) -> Layout {
        Layout::parse(text, Path::new("dev.toml")).unwrap()
    }

    #[test]
    fn named_panes_reattach_and_the_rest_start_in_their_folders() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir(base.path().join("web")).unwrap();
        let layout = layout(
            r#"
[[tab]]
split = "right"
panes = [
  { name = "server", command = "npm run dev", cwd = "web" },
  { name = "tests", command = "cargo test", focus = true },
  { command = "lazygit" },
]
"#,
        );
        let live = [
            session("abcdefgh", Some("server")),
            session("ijklmnop", None),
        ];
        let tabs = plan(&layout, &live, base.path(), Path::new("/home")).unwrap();
        let leaves = opened(&tabs[0]).leaves();
        assert_eq!(
            leaves[0],
            &Planned {
                start: Start::Attach("abcdefgh".parse().unwrap()),
                focus: false,
            },
            "the running server is reattached, and its command not typed again"
        );
        assert_eq!(
            leaves[1],
            &Planned {
                start: Start::Spawn(SpawnSpec {
                    cwd: base.path().to_path_buf(),
                    name: Some("tests".parse().unwrap()),
                    command: Some("cargo test".into()),
                }),
                focus: true,
            }
        );
        let Start::Spawn(spec) = &leaves[2].start else {
            panic!("an unnamed pane always starts anew");
        };
        assert_eq!(spec.name, None);

        let mut options = SpawnOptions::new(perilune_proto::WinSize::cells(80, 24));
        spec.clone().apply(&mut options);
        assert_eq!(options.cwd.as_deref(), Some(base.path()));
        assert_eq!(options.typed_command.as_deref(), Some("lazygit"));
    }

    fn opened(tab: &TabPlan) -> &Tree<Planned> {
        match tab {
            TabPlan::Open(tree) => tree,
            TabPlan::Attached(id) => panic!("{id} is attached, so the tab stays shut"),
        }
    }

    #[test]
    fn a_tab_whose_named_session_is_attached_is_not_opened_again() {
        let layout = layout(
            "[[tab]]\nsplit = \"right\"\npanes = [{ command = \"npm run dev\" }, { name = \"editor\" }]\n[[tab]]\ncommand = \"lazygit\"\n",
        );
        let mut editor = session("abcdefgh", Some("editor"));
        editor.attached = true;
        let tabs = plan(&layout, &[editor], Path::new("/"), Path::new("/")).unwrap();
        assert_eq!(
            tabs[0],
            TabPlan::Attached("abcdefgh".parse().unwrap()),
            "nothing in it starts, or it would run unseen"
        );
        assert_eq!(opened(&tabs[1]).leaves().len(), 1);
    }

    #[test]
    fn a_name_two_sessions_share_is_refused() {
        let layout = layout("[[tab]]\nname = \"api\"\n");
        let live = [
            session("abcdefgh", Some("api")),
            session("ijklmnop", Some("api")),
        ];
        let err = plan(&layout, &live, Path::new("/"), Path::new("/")).unwrap_err();
        assert_eq!(
            err,
            PlanError::SharedName {
                name: "api".into(),
                count: 2
            }
        );
    }

    #[test]
    fn a_pane_whose_folder_is_missing_is_refused_unless_it_reattaches() {
        let base = tempfile::tempdir().unwrap();
        let layout = layout("[[tab]]\n[[tab]]\nname = \"api\"\ncwd = \"gone\"\n");
        let err = plan(&layout, &[], base.path(), Path::new("/")).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "tab 2: {} is not a folder",
                base.path().join("gone").display()
            )
        );
        let live = [session("abcdefgh", Some("api"))];
        assert!(plan(&layout, &live, base.path(), Path::new("/")).is_ok());
    }
}
