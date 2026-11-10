use std::path::{Path, PathBuf};

use super::*;
use crate::{SavedNode, SavedWindow};

const EXAMPLE: &str = r#"
cwd = "~/code/shop"

[[tab]]
split = "right"
panes = [
  { name = "editor", command = "nvim", size = "60%" },
  { split = "down", panes = [
    { name = "server", command = "npm run dev", cwd = "web" },
    { command = "mkf rust/check core", focus = true },
  ] },
]

[[tab]]
command = "lazygit"
"#;

fn parse(text: &str) -> Result<Layout, ConfigError> {
    Layout::parse(text, Path::new("dev.toml"))
}

fn error(text: &str) -> String {
    parse(text)
        .expect_err("the layout should be refused")
        .to_string()
}

fn pane(command: &str) -> PaneSpec {
    PaneSpec {
        command: Some(command.into()),
        ..PaneSpec::default()
    }
}

#[test]
fn the_documented_example_parses_into_tabs_of_splits() {
    let layout = parse(EXAMPLE).unwrap();
    assert_eq!(layout.cwd.as_deref(), Some("~/code/shop"));
    assert_eq!(layout.tabs.len(), 2);
    let Node::Split(split) = &layout.tabs[0] else {
        panic!("the first tab is a split");
    };
    assert_eq!(split.direction, Direction::Right);
    assert_eq!(split.children[0].size, Some(60));
    assert_eq!(split.children[1].size, None);
    let editor = PaneSpec {
        name: Some("editor".parse().unwrap()),
        ..pane("nvim")
    };
    assert_eq!(split.children[0].node, Node::Pane(editor));
    let Node::Split(inner) = &split.children[1].node else {
        panic!("the second child is a split");
    };
    assert_eq!(inner.direction, Direction::Down);
    assert_eq!(
        inner.children[0].node,
        Node::Pane(PaneSpec {
            cwd: Some("web".into()),
            name: Some("server".parse().unwrap()),
            ..pane("npm run dev")
        })
    );
    assert_eq!(
        inner.children[1].node,
        Node::Pane(PaneSpec {
            focus: true,
            ..pane("mkf rust/check core")
        })
    );
    assert_eq!(layout.tabs[1], Node::Pane(pane("lazygit")));
}

#[test]
fn a_tab_becomes_two_way_splits_with_each_childs_share() {
    let layout = parse(EXAMPLE).unwrap();
    let trees = layout.trees();
    let Tree::Split {
        direction,
        ratio,
        first,
        second,
    } = &trees[0]
    else {
        panic!("a split");
    };
    assert_eq!(*direction, Direction::Right);
    assert!((ratio - 0.6).abs() < 1e-6, "{ratio}");
    assert_eq!(first.leaves()[0].command.as_deref(), Some("nvim"));
    let Tree::Split {
        direction, ratio, ..
    } = second.as_ref()
    else {
        panic!("a nested split");
    };
    assert_eq!(*direction, Direction::Down);
    assert!((ratio - 0.5).abs() < 1e-6, "{ratio}");
    let commands: Vec<_> = trees[0]
        .leaves()
        .iter()
        .filter_map(|pane| pane.command.as_deref())
        .collect();
    assert_eq!(commands, ["nvim", "npm run dev", "mkf rust/check core"]);
    assert_eq!(trees[1], Tree::Pane(&pane("lazygit")));
}

fn ratios(tree: &Tree<&PaneSpec>) -> Vec<f32> {
    match tree {
        Tree::Pane(_) => Vec::new(),
        Tree::Split {
            ratio,
            first,
            second,
            ..
        } => [ratios(first), vec![*ratio], ratios(second)].concat(),
    }
}

#[test]
fn unsized_panes_share_what_the_sized_ones_leave() {
    let even = parse(
        r#"[[tab]]
split = "down"
panes = [{ command = "a" }, { command = "b" }, { command = "c" }]
"#,
    )
    .unwrap();
    let found = ratios(&even.trees()[0]);
    assert!((found[0] - 1.0 / 3.0).abs() < 1e-6, "{found:?}");
    assert!((found[1] - 0.5).abs() < 1e-6, "{found:?}");

    let mixed = parse(
        r#"[[tab]]
split = "right"
panes = [{ command = "a", size = "20%" }, { command = "b" }, { command = "c", size = "40%" }]
"#,
    )
    .unwrap();
    let found = ratios(&mixed.trees()[0]);
    assert!((found[0] - 0.2).abs() < 1e-6, "{found:?}");
    assert!((found[1] - 0.4 / 0.8).abs() < 1e-6, "{found:?}");
}

#[test]
fn toml_mistakes_name_the_line() {
    let message = error("[[tab]]\ncomand = \"nvim\"\n");
    assert!(message.starts_with("dev.toml:2:"), "{message}");
    assert!(message.contains("unknown field `comand`"), "{message}");
    let message = error("[[tab]]\nsplit = \"left\"\npanes = []\n");
    assert!(message.starts_with("dev.toml:2:"), "{message}");
    assert!(message.contains("left"), "{message}");
}

#[test]
fn bad_layouts_say_which_pane_is_wrong() {
    let cases: &[(&str, &str)] = &[
        ("", "dev.toml: a layout needs at least one [[tab]]"),
        (
            "[[tab]]\npanes = [{}, {}]\n",
            "tab 1: `panes` needs `split = \"right\"` or `split = \"down\"`",
        ),
        (
            "[[tab]]\nsplit = \"down\"\n",
            "tab 1: `split` needs a `panes` list",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{}]\n",
            "tab 1: a split needs at least two panes",
        ),
        (
            "[[tab]]\nsplit = \"down\"\ncommand = \"ls\"\npanes = [{}, {}]\n",
            "tab 1: a split can't have `command`; put it on one of its panes",
        ),
        (
            "[[tab]]\nsize = \"50%\"\n",
            "tab 1: `size` only applies to the panes of a split",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{}, { size = \"120%\" }]\n",
            "tab 1, pane 2: `size` must be a percentage from 1% to 99%, like \"30%\"",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{ size = \"half\" }, {}]\n",
            "tab 1, pane 1: `size` must be a percentage",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{ size = \"40%\" }, { size = \"50%\" }]\n",
            "tab 1: every pane has a `size`, so they must add up to 100%, not 90%",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{ size = \"60%\" }, { size = \"40%\" }, {}]\n",
            "tab 1: the sizes add up to 100%, leaving no room for the panes without one",
        ),
        (
            "[[tab]]\nsplit = \"down\"\npanes = [{ focus = true }, { focus = true }]\n",
            "tab 1: only one pane can have `focus = true`",
        ),
        (
            "[[tab]]\nsplit = \"right\"\npanes = [{}, { split = \"down\", panes = [{}, { name = \"api\" }] }]\n[[tab]]\nname = \"api\"\n",
            "tab 2: the name \"api\" is already used by tab 1, pane 2.2",
        ),
        (
            "[[tab]]\nname = \"  \"\n",
            "tab 1: `name`: session names cannot be empty",
        ),
        ("[[tab]]\ncommand = \" \"\n", "tab 1: `command` is empty"),
        (
            "[[tab]]\ncommand = \"make\\nmake test\"\n",
            "tab 1: `command` must be one line; join commands with && or ;",
        ),
        ("[[tab]]\ncwd = \"\"\n", "tab 1: `cwd` is empty"),
        (
            "cwd = \"code/shop\"\n[[tab]]\n",
            "dev.toml: `cwd` must be absolute or start with ~, not \"code/shop\"",
        ),
    ];
    for (text, expected) in cases {
        let message = error(text);
        assert!(
            message.contains(expected),
            "{text:?}\n  expected {expected:?}\n  got      {message:?}"
        );
    }
}

#[test]
fn splits_cannot_nest_without_end_or_open_too_many_panes() {
    let mut nested = String::from("{}");
    for _ in 0..MAX_DEPTH {
        nested = format!("{{ split = \"down\", panes = [{{}}, {nested}] }}");
    }
    let message = error(&format!(
        "[[tab]]\nsplit = \"right\"\npanes = [{{}}, {nested}]\n"
    ));
    assert!(message.contains("splits nest at most 8 deep"), "{message}");

    let many = vec!["{}"; MAX_PANES + 1].join(", ");
    let message = error(&format!("[[tab]]\nsplit = \"right\"\npanes = [{many}]\n"));
    assert!(
        message.contains("a layout opens at most 64 panes"),
        "{message}"
    );
}

#[test]
fn panes_start_in_their_folder_relative_to_the_layouts() {
    let home = Path::new("/home/me");
    let base = Path::new("/where/opened");
    let layout = parse(EXAMPLE).unwrap();
    let trees = layout.trees();
    let leaves = trees[0].leaves();
    assert_eq!(
        layout.directory(leaves[0], base, home),
        PathBuf::from("/home/me/code/shop")
    );
    assert_eq!(
        layout.directory(leaves[1], base, home),
        PathBuf::from("/home/me/code/shop/web")
    );
    let elsewhere = PaneSpec {
        cwd: Some("/tmp".into()),
        ..PaneSpec::default()
    };
    assert_eq!(
        layout.directory(&elsewhere, base, home),
        PathBuf::from("/tmp")
    );
    let homeward = PaneSpec {
        cwd: Some("~".into()),
        ..PaneSpec::default()
    };
    assert_eq!(layout.directory(&homeward, base, home), home);

    let floating = parse("[[tab]]\ncwd = \"docs\"\n").unwrap();
    let Node::Pane(docs) = &floating.tabs[0] else {
        panic!("a pane");
    };
    assert_eq!(
        floating.directory(docs, base, home),
        PathBuf::from("/where/opened/docs"),
        "without a layout cwd, panes start where it was opened"
    );
}

#[test]
fn layouts_are_found_and_loaded_by_name() {
    let config = tempfile::tempdir().unwrap();
    let paths = Paths::from_lookup(|key| match key {
        "HOME" => Some(config.path().to_path_buf()),
        "XDG_CONFIG_HOME" => Some(config.path().to_path_buf()),
        _ => None,
    })
    .unwrap();
    assert_eq!(layout_names(&paths).unwrap(), Vec::<String>::new());
    let dir = paths.layouts_dir();
    fs::create_dir_all(&dir).unwrap();
    for file in [
        "dev.toml",
        "api.v2.toml",
        ".hidden.toml",
        "notes.txt",
        "a b.toml",
    ] {
        fs::write(dir.join(file), "[[tab]]\n").unwrap();
    }
    assert_eq!(layout_names(&paths).unwrap(), ["api.v2", "dev"]);
    assert_eq!(Layout::load(&paths, "dev").unwrap().tabs.len(), 1);
    let missing = Layout::load(&paths, "web").unwrap_err().to_string();
    assert!(missing.contains("no layout named \"web\""), "{missing}");
    let escape = Layout::load(&paths, "../config").unwrap_err().to_string();
    assert!(escape.contains("is not a layout name"), "{escape}");
}

#[test]
fn the_schema_describes_panes_and_splits() {
    let schema = Layout::json_schema();
    for key in [
        "\"tab\"",
        "\"split\"",
        "\"panes\"",
        "\"command\"",
        "\"host\"",
        "\"focus\"",
    ] {
        assert!(schema.contains(key), "{key} missing from the schema");
    }
}

#[test]
fn written_layouts_read_back_the_same() {
    let layout = parse(EXAMPLE).unwrap();
    let text = layout.to_toml();
    assert_eq!(parse(&text).unwrap(), layout, "{text}");
    let tricky = Layout {
        cwd: None,
        tabs: vec![Node::Pane(PaneSpec {
            command: Some(r#"echo "a\b" 'c' # d"#.into()),
            cwd: Some("~/dir with space".into()),
            name: Some("quote \" name".parse().unwrap()),
            host: None,
            focus: true,
        })],
    };
    let text = tricky.to_toml();
    assert_eq!(parse(&text).unwrap(), tricky, "{text}");
}

#[test]
fn a_saved_window_becomes_a_layout_with_names_and_home_relative_folders() {
    use perilune_proto::SessionId;

    let home = Path::new("/home/me");
    let editor: SessionId = "abcdefgh".parse().unwrap();
    let server: SessionId = "ijklmnop".parse().unwrap();
    let twin: SessionId = "qrstuvwx".parse().unwrap();
    let pane = |session: Option<SessionId>, cwd: Option<&str>| SavedNode::Pane {
        host: None,
        owner: None,
        name: None,
        session,
        cwd: cwd.map(str::to_owned),
        viewer: false,
    };
    let split =
        |vertical: bool, ratio: f32, first: SavedNode, second: SavedNode| SavedNode::Split {
            vertical,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        };
    let window = SavedWindow {
        tabs: vec![
            split(
                true,
                0.5,
                pane(Some(editor), Some("/home/me/code")),
                split(
                    true,
                    0.5,
                    split(
                        false,
                        0.5,
                        pane(Some(server), Some("/home/me/code/web")),
                        pane(Some(twin), None),
                    ),
                    pane(None, Some("/tmp")),
                ),
            ),
            pane(None, Some("/home/me")),
        ],
        active: 0,
        ..SavedWindow::default()
    };
    let names = |id: SessionId| -> Option<SessionName> {
        match id.as_str() {
            "abcdefgh" => Some("editor".parse().unwrap()),
            // Two sessions may share a name, but a layout's names must differ.
            "ijklmnop" | "qrstuvwx" => Some("server".parse().unwrap()),
            _ => None,
        }
    };
    let layout = Layout::from_saved(&window, names, home);
    let expected = r#"[[tab]]
split = "right"
panes = [
  { name = "editor", cwd = "~/code", size = "50%" },
  { split = "down", size = "25%", panes = [
    { name = "server", cwd = "~/code/web" },
    {},
  ] },
  { cwd = "/tmp", size = "25%" },
]

[[tab]]
cwd = "~"
"#;
    assert_eq!(layout.to_toml(), expected);
    assert_eq!(parse(expected).unwrap(), layout);
}

#[test]
fn panes_on_other_machines_name_their_host_and_start_from_its_home() {
    let layout = parse(
        r#"
cwd = "~/code"
[[tab]]
split = "right"
panes = [
  { name = "api", host = "me@devbox", cwd = "~/srv/api", command = "make run" },
  { name = "api" },
  { host = "devbox" },
]
"#,
    )
    .unwrap();
    assert!(layout.reaches_hosts());
    let trees = layout.trees();
    let panes = trees[0].leaves();
    assert_eq!(
        **panes[0],
        PaneSpec {
            name: Some("api".parse().unwrap()),
            host: Some("me@devbox".parse().unwrap()),
            cwd: Some("~/srv/api".into()),
            ..pane("make run")
        }
    );
    assert_eq!(panes[1].host, None, "a name may be on each machine once");
    assert!(!parse(EXAMPLE).unwrap().reaches_hosts());
    assert_eq!(parse(&layout.to_toml()).unwrap(), layout);

    let hostile = error("[[tab]]\nhost = \"-oProxyCommand=sh\"\n");
    assert!(hostile.contains("tab 1: `host`"), "{hostile}");
    let relative = error("[[tab]]\nhost = \"devbox\"\ncwd = \"web\"\n");
    assert!(
        relative.contains("must be absolute or start with ~"),
        "{relative}"
    );
    let split = error("[[tab]]\nsplit = \"right\"\nhost = \"devbox\"\npanes = [{}, {}]\n");
    assert!(split.contains("a split can't have `host`"), "{split}");
    let twice = error(
        "[[tab]]\nsplit = \"down\"\npanes = [{ name = \"a\", host = \"devbox\" }, \
         { name = \"a\", host = \"devbox\" }]\n",
    );
    assert!(twice.contains("already used"), "{twice}");
}

#[test]
fn a_remote_pane_is_saved_on_its_host_in_its_folder_there() {
    use perilune_proto::SessionId;

    let session: SessionId = "abcdefgh".parse().unwrap();
    let window = SavedWindow {
        tabs: vec![SavedNode::Pane {
            session: Some(session),
            cwd: Some("/home/me/code".into()),
            host: Some("devbox".parse().unwrap()),
            owner: None,
            name: None,
            viewer: false,
        }],
        active: 0,
        ..SavedWindow::default()
    };
    // Its id names a session there, whose name is not known here.
    let names = |_: SessionId| -> Option<SessionName> { Some("editor".parse().unwrap()) };
    let layout = Layout::from_saved(&window, names, Path::new("/home/me"));
    let expected = "[[tab]]\nhost = \"devbox\"\ncwd = \"/home/me/code\"\n";
    assert_eq!(layout.to_toml(), expected);
    assert_eq!(parse(expected).unwrap(), layout);
}
