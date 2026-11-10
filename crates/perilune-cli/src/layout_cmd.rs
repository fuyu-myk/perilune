//! `peri layout`: open a named layout's tabs in Perilune, list or check layouts, and save
//! the current window as one.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Args;
use perilune_client::layout::{Planned, SpawnSpec, Start, TabPlan, plan};
use perilune_client::{Connection, live_sessions, spawn_host};
use perilune_config::layouts::{Direction, Layout, Tree, layout_names, layout_path};
use perilune_config::{Paths, SavedLayout};
use perilune_proto::{MarkKey, SessionId, SessionInfo};
use perilune_term::{TabTree, layout_sequence};

use crate::{announce, sessions};

#[derive(Debug, Args)]
pub struct LayoutArgs {
    /// The layout to open. Without one, the layouts are listed.
    name: Option<String>,
    /// Check the layout, or every layout, without opening anything.
    #[arg(long, conflicts_with = "save")]
    check: bool,
    /// Save this window's tabs and splits as a layout with this name.
    #[arg(long, value_name = "NAME", conflicts_with = "name")]
    save: Option<String>,
    /// Replace the layout of that name.
    #[arg(long, requires = "save")]
    force: bool,
}

pub fn run(paths: &Paths, args: LayoutArgs) -> Result<ExitCode> {
    if let Some(name) = args.save {
        let session = sessions::current_session()
            .context("run peri layout --save in a Perilune pane of the window to save")?;
        let live = live_sessions(paths)?;
        let path = save(paths, &name, args.force, session, &live, &home())?;
        println!(
            "Saved {name} to {}. Give a pane a command to run it when the layout opens.",
            path.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    match (args.name, args.check) {
        (name, true) => check(paths, name.as_deref()),
        (Some(name), false) => open(paths, &name),
        (None, false) => list(paths),
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn list(paths: &Paths) -> Result<ExitCode> {
    let names = layout_names(paths)?;
    if names.is_empty() {
        println!(
            "No layouts yet. Write one in {}, or save this window with peri layout --save <name>.",
            paths.layouts_dir().display()
        );
    }
    for name in names {
        println!("{name}");
    }
    Ok(ExitCode::SUCCESS)
}

fn check(paths: &Paths, name: Option<&str>) -> Result<ExitCode> {
    let names = match name {
        Some(name) => vec![name.to_owned()],
        None => layout_names(paths)?,
    };
    if names.is_empty() {
        println!("No layouts in {}.", paths.layouts_dir().display());
    }
    let mut failed = false;
    for name in names {
        match Layout::load(paths, &name) {
            Ok(_) => println!("{name} is valid"),
            Err(err) => {
                eprintln!("{err}");
                failed = true;
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn open(paths: &Paths, name: &str) -> Result<ExitCode> {
    if !announce::in_perilune() {
        bail!(
            "peri layout opens tabs in Perilune; run it in a Perilune pane, or pick \
             \"Open layout: {name}\" from the palette"
        );
    }
    if !std::io::stdout().is_terminal() {
        bail!("peri layout asks Perilune through the terminal, so its output cannot be redirected");
    }
    let layout = Layout::load(paths, name)?;
    // Only Perilune reaches other machines, so it opens such a layout itself, trusting the
    // request for the key only this pane's session has.
    if layout.reaches_hosts() {
        let key = crate::ssh_cmd::request_key(paths, "peri layout")?;
        let mut out = std::io::stdout();
        write!(out, "{}", named_layout_request(&key, name)).and_then(|()| out.flush())?;
        println!("Asked Perilune to open {name}");
        return Ok(ExitCode::SUCCESS);
    }
    let live = live_sessions(paths)?;
    let base = std::env::current_dir().context("reading the current directory")?;
    let mut opening = Vec::new();
    let mut attached = Vec::new();
    for tab in plan(&layout, &live, &base, &home())? {
        match tab {
            TabPlan::Open(tree) => opening.push(tree),
            TabPlan::Attached(id) => attached.push(id),
        }
    }
    let reattached = opening
        .iter()
        .flat_map(Tree::leaves)
        .filter(|planned| matches!(planned.start, Start::Attach(_)))
        .count();
    let tabs = start_all(
        opening,
        |spec| {
            let mut options = sessions::shell_options(paths);
            spec.apply(&mut options);
            Ok(spawn_host(paths, &options)?)
        },
        |id| {
            if let Err(err) = Connection::open(paths, id).and_then(|c| c.kill()) {
                eprintln!("peri: could not end session {id}: {err}");
            }
        },
    )?;
    // With nothing new to open, the tab already open comes forward.
    let request = match attached.first() {
        Some(id) if tabs.is_empty() => {
            let key = sessions::own_key(paths).unwrap_or_else(|err| {
                eprintln!("peri: could not ask this session for its key: {err}");
                None
            });
            sessions::open_request(*id, key.as_ref())
        }
        _ => layout_sequence(&tabs),
    };
    let mut out = std::io::stdout();
    write!(out, "{request}").and_then(|()| out.flush())?;
    println!("{}", summary(name, tabs.len(), reattached, attached.len()));
    Ok(ExitCode::SUCCESS)
}

fn named_layout_request(key: &MarkKey, name: &str) -> String {
    format!("\x1b]5379;layout-name;{};{name}\x1b\\", key.as_str())
}

fn summary(name: &str, opened: usize, reattached: usize, open_already: usize) -> String {
    if opened == 0 {
        return format!("{name} is already open");
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let mut text = format!("Opened {name}: {opened} tab{}", plural(opened));
    if reattached > 0 {
        text += &format!(
            ", {reattached} running session{} reattached",
            plural(reattached)
        );
    }
    if open_already > 0 {
        text += &format!(", {open_already} tab{} already open", plural(open_already));
    }
    text
}

/// Starts every new session the tabs need. Should one fail, those already started end.
fn start_all(
    tabs: Vec<Tree<Planned>>,
    mut spawn: impl FnMut(SpawnSpec) -> Result<SessionId>,
    mut end: impl FnMut(SessionId),
) -> Result<Vec<TabTree>> {
    let mut started = Vec::new();
    let mut leaf = |planned: Planned| -> Result<(SessionId, bool)> {
        let id = match planned.start {
            Start::Attach(id) => id,
            Start::Spawn(spec) => {
                let id = spawn(spec)?;
                started.push(id);
                id
            }
            Start::Remote(remote) => bail!("only Perilune can open a pane on {}", remote.host),
        };
        Ok((id, planned.focus))
    };
    let result: Result<Vec<_>> = tabs.into_iter().map(|tab| tab.try_map(&mut leaf)).collect();
    match result {
        Ok(tabs) => Ok(tabs.into_iter().map(tab_tree).collect()),
        Err(err) => {
            started.into_iter().for_each(&mut end);
            Err(err)
        }
    }
}

fn tab_tree(tree: Tree<(SessionId, bool)>) -> TabTree {
    match tree {
        Tree::Pane((id, focus)) => TabTree::Session {
            id: id.to_string(),
            focus,
        },
        Tree::Split {
            direction,
            ratio,
            first,
            second,
        } => TabTree::Split {
            down: direction == Direction::Down,
            permille: (ratio * 1000.0).round().clamp(1.0, 999.0) as u16,
            first: Box::new(tab_tree(*first)),
            second: Box::new(tab_tree(*second)),
        },
    }
}

/// Writes the window showing `session` as the layout `name`.
fn save(
    paths: &Paths,
    name: &str,
    force: bool,
    session: SessionId,
    live: &[SessionInfo],
    home: &Path,
) -> Result<PathBuf> {
    let path = layout_path(paths, name)?;
    if path.exists() && !force {
        bail!(
            "{} already exists; pass --force to replace it",
            path.display()
        );
    }
    let saved = SavedLayout::load(&paths.layout_file())
        .context("Perilune has not saved its windows yet; try again in a moment")?;
    let window = saved
        .window_of(session)
        .context("this pane's window is not saved yet; try again in a moment")?;
    let name_of = |id: SessionId| {
        live.iter()
            .find(|info| info.id == id)
            .and_then(|info| info.name.clone())
    };
    let text = Layout::from_saved(window, name_of, home).to_toml();
    Layout::parse(&text, &path).context("this window cannot be written as a layout")?;
    std::fs::create_dir_all(paths.layouts_dir())
        .with_context(|| format!("creating {}", paths.layouts_dir().display()))?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use perilune_config::{SavedNode, SavedWindow};
    use perilune_proto::SessionName;

    use super::*;

    fn id(text: &str) -> SessionId {
        text.parse().unwrap()
    }

    fn spec(command: &str) -> Start {
        Start::Spawn(SpawnSpec {
            cwd: "/".into(),
            name: None,
            command: Some(command.into()),
        })
    }

    fn split(first: Planned, second: Planned) -> Tree<Planned> {
        Tree::Split {
            direction: Direction::Down,
            ratio: 0.3,
            first: Box::new(Tree::Pane(first)),
            second: Box::new(Tree::Pane(second)),
        }
    }

    #[test]
    fn a_layout_reaching_hosts_is_asked_for_by_name_with_the_key() {
        let key: MarkKey = "0123456789abcdef0123456789abcdef".parse().unwrap();
        let request = named_layout_request(&key, "dev");
        let found = perilune_term::MarkerScanner::default().scan(request.as_bytes());
        let asked = perilune_term::Marker::OpenNamedLayout {
            key: key.as_str().into(),
            name: "dev".into(),
        };
        assert_eq!(
            found
                .into_iter()
                .map(|(_, marker)| marker)
                .collect::<Vec<_>>(),
            [asked]
        );
    }

    #[test]
    fn new_sessions_start_and_every_pane_is_sent_by_id() {
        let tabs = vec![split(
            Planned {
                start: Start::Attach(id("abcdefgh")),
                focus: false,
            },
            Planned {
                start: spec("make"),
                focus: true,
            },
        )];
        let mut commands = Vec::new();
        let sent = start_all(
            tabs,
            |spec| {
                commands.push(spec.command);
                Ok(id("ijklmnop"))
            },
            |_| panic!("nothing failed"),
        )
        .unwrap();
        assert_eq!(commands, [Some("make".to_owned())]);
        assert_eq!(
            sent[0].encode(),
            "D300(abcdefgh,*ijklmnop)",
            "attached as they are, started ones by their new id"
        );
    }

    #[test]
    fn a_layout_of_the_most_panes_reaches_the_app_whole() {
        let base = tempfile::tempdir().unwrap();
        let panes = vec!["{}"; perilune_config::layouts::MAX_PANES].join(", ");
        let text = format!("[[tab]]\nsplit = \"right\"\npanes = [{panes}]\n");
        let layout = Layout::parse(&text, Path::new("wide.toml")).unwrap();
        let trees = plan(&layout, &[], base.path(), base.path())
            .unwrap()
            .into_iter()
            .map(|tab| match tab {
                TabPlan::Open(tree) => tree,
                TabPlan::Attached(_) => panic!("nothing is running"),
            })
            .collect();
        let tabs = start_all(trees, |_| Ok(SessionId::random()), |_| {}).unwrap();
        let sequence = layout_sequence(&tabs);
        let markers = perilune_term::MarkerScanner::default().scan(sequence.as_bytes());
        let [(_, perilune_term::Marker::OpenLayout(sent))] = markers.as_slice() else {
            panic!("one layout request, got {markers:?}");
        };
        assert_eq!(sent, &tabs);
    }

    #[test]
    fn the_summary_says_what_opened_and_what_was_open_already() {
        assert_eq!(summary("dev", 2, 0, 0), "Opened dev: 2 tabs");
        assert_eq!(
            summary("dev", 1, 1, 2),
            "Opened dev: 1 tab, 1 running session reattached, 2 tabs already open"
        );
        assert_eq!(summary("dev", 0, 0, 1), "dev is already open");
    }

    #[test]
    fn a_failed_start_ends_the_sessions_already_started() {
        let tabs = vec![
            Tree::Pane(Planned {
                start: spec("one"),
                focus: false,
            }),
            split(
                Planned {
                    start: spec("two"),
                    focus: false,
                },
                Planned {
                    start: spec("three"),
                    focus: false,
                },
            ),
        ];
        let mut spawned = 0;
        let mut ended = Vec::new();
        let err = start_all(
            tabs,
            |_| {
                spawned += 1;
                match spawned {
                    1 => Ok(id("aaaaaaaa")),
                    2 => Ok(id("bbbbbbbb")),
                    _ => bail!("no more hosts"),
                }
            },
            |id| ended.push(id),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "no more hosts");
        assert_eq!(ended, [id("aaaaaaaa"), id("bbbbbbbb")]);
    }

    #[test]
    fn the_window_of_this_pane_is_saved_and_not_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().to_path_buf();
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(base.clone()),
            "PERILUNE_DATA_DIR" => Some(base.join("data")),
            _ => None,
        })
        .unwrap();
        let here = id("abcdefgh");
        let pane = |session: Option<SessionId>, cwd: &str| SavedNode::Pane {
            host: None,
            owner: None,
            name: None,
            session,
            cwd: Some(cwd.into()),
            watches: None,
        };
        let window = |tabs| SavedWindow {
            tabs,
            active: 0,
            ..SavedWindow::default()
        };
        let saved = SavedLayout {
            version: SavedLayout::VERSION,
            windows: vec![
                window(vec![pane(None, "/elsewhere")]),
                window(vec![
                    pane(Some(here), &format!("{}/code", base.display())),
                    pane(None, "/tmp"),
                ]),
            ],
            quick: None,
        };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        saved.save(&paths.layout_file()).unwrap();
        let live = [SessionInfo {
            id: here,
            name: Some("editor".parse::<SessionName>().unwrap()),
            host_pid: 1,
            shell_pid: 2,
            cwd: None,
            title: None,
            created_unix: 0,
            attached: true,
            foreground: None,
        }];

        let path = save(&paths, "dev", false, here, &live, &base).unwrap();
        let layout = Layout::load(&paths, "dev").unwrap();
        assert_eq!(path, paths.layouts_dir().join("dev.toml"));
        assert_eq!(layout.tabs.len(), 2);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("name = \"editor\""), "{text}");
        assert!(text.contains("cwd = \"~/code\""), "{text}");

        let again = save(&paths, "dev", false, here, &live, &base).unwrap_err();
        assert!(again.to_string().contains("pass --force"), "{again}");
        assert!(save(&paths, "dev", true, here, &live, &base).is_ok());
        let stranger = save(&paths, "x", false, id("zzzzzzzz"), &live, &base).unwrap_err();
        assert!(stranger.to_string().contains("not saved yet"), "{stranger}");
    }
}
