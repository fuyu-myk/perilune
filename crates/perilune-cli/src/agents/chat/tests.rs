use perilune_client::claude::Output;

use super::*;

fn call(name: &str, summary: &str, output: Option<(&str, bool)>) -> ToolCall {
    ToolCall {
        id: "t1".into(),
        name: name.into(),
        summary: summary.into(),
        input: String::new(),
        diff: Vec::new(),
        output: output.map(|(text, failed)| Output {
            text: text.into(),
            failed,
        }),
        agent: None,
    }
}

fn no_subagent(_: &ToolCall) -> Option<String> {
    None
}

/// The item's lines as text, and whether it can be expanded.
fn shown(item: &Item, open: bool) -> (Vec<String>, bool) {
    let expanded: HashSet<usize> = if open { [0].into() } else { HashSet::new() };
    let look = Look {
        width: 40,
        expanded: &expanded,
        pulse: true,
        subagent_of: &no_subagent,
        cwd: Some("/w"),
    };
    let block = blocks(std::slice::from_ref(item), 0, &look).remove(0);
    let text = block
        .lines
        .iter()
        .map(ToString::to_string)
        .filter(|line| !line.is_empty())
        .collect();
    (text, block.expandable)
}

fn numbered(count: usize) -> String {
    (1..=count)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn commands_show_the_end_of_their_output_until_expanded() {
    let item = Item::Tool(call("Bash", "cargo test", Some((&numbered(10), false))));
    let (lines, expandable) = shown(&item, false);
    assert_eq!(
        lines,
        [
            "● Bash cargo test",
            "  ⋯ 6 earlier lines",
            "  line 7",
            "  line 8",
            "  line 9",
            "  line 10"
        ]
    );
    assert!(expandable);
    let (lines, _) = shown(&item, true);
    assert_eq!(lines.len(), 11);
}

#[test]
fn escapes_in_output_never_reach_the_screen() {
    let item = Item::Tool(call(
        "Bash",
        "ls\x1b]0;title\x07",
        Some(("\x1b[31mred\x1b[0m\x1b[2J\x07done", false)),
    ));
    let (lines, _) = shown(&item, false);
    assert_eq!(lines, ["● Bash ls", "  reddone"]);
}

#[test]
fn edits_count_their_changes_and_show_the_first_lines_of_the_diff() {
    let mut edit = call("Edit", "src/lib.rs", Some(("ok", false)));
    edit.diff = std::iter::once("@@ -1,2 +1,12 @@".to_owned())
        .chain((0..10).map(|n| format!("+added {n}")))
        .chain(["-removed".to_owned()])
        .collect();
    let (lines, expandable) = shown(&Item::Tool(edit), false);
    assert_eq!(lines[0], "● Edit src/lib.rs +10 −1");
    assert_eq!(lines[1], "  @@ -1,2 +1,12 @@");
    assert_eq!(lines.last().map(String::as_str), Some("  ⋯ 4 more lines"));
    assert!(expandable);
}

#[test]
fn reads_hide_the_file_until_expanded() {
    let item = Item::Tool(call("Read", "src/lib.rs", Some((&numbered(3), false))));
    assert_eq!(
        shown(&item, false).0,
        ["● Read src/lib.rs", "  ⋯ 3 more lines"]
    );
    assert_eq!(shown(&item, true).0.len(), 4);
}

#[test]
fn thinking_is_one_line_until_expanded() {
    let item = Item::Thinking("First I look.\nThen I fix.".into());
    assert_eq!(shown(&item, false).0, ["∴ First I look."]);
    assert_eq!(
        shown(&item, true).0,
        ["∴ Thinking", "First I look.", "Then I fix."]
    );
}

#[test]
fn long_replies_and_prompts_are_cut_with_a_count() {
    let (lines, expandable) = shown(&Item::Reply(numbered(14)), false);
    assert_eq!(lines.len(), 11);
    assert_eq!(lines[10], "  ⋯ 4 more lines");
    assert!(expandable);
    let (lines, _) = shown(&Item::Prompt("Fix it".into()), false);
    assert_eq!(lines, ["› Fix it"]);
}

#[test]
fn wrapped_text_stays_inside_the_width() {
    let long = "word ".repeat(40);
    for item in [
        Item::Reply(long.clone()),
        Item::Prompt(long.clone()),
        Item::Tool(call("Bash", &long, Some((&long, false)))),
    ] {
        let (lines, _) = shown(&item, true);
        for line in lines {
            assert!(
                unicode_width::UnicodeWidthStr::width(line.as_str()) <= 40,
                "{line:?}"
            );
        }
    }
}

#[test]
fn calls_show_how_they_went() {
    let look = |item: &Item| {
        let expanded = HashSet::new();
        let look = Look {
            width: 40,
            expanded: &expanded,
            pulse: true,
            subagent_of: &no_subagent,
            cwd: None,
        };
        blocks(std::slice::from_ref(item), 0, &look).remove(0).lines[0].spans[0]
            .style
            .fg
    };
    assert_eq!(
        look(&Item::Tool(call("Bash", "x", None))),
        Some(Color::Green)
    );
    assert_eq!(
        look(&Item::Tool(call("Bash", "x", Some(("no", true))))),
        Some(Color::Red)
    );
    assert_eq!(
        look(&Item::Tool(call("Bash", "x", Some(("ok", false))))),
        Some(Color::DarkGray)
    );
}

#[test]
fn agent_calls_link_to_their_subagent() {
    let about = |call: &ToolCall| (call.name == "Agent").then(|| "Explore · working".to_owned());
    let expanded = HashSet::new();
    let look = Look {
        width: 40,
        expanded: &expanded,
        pulse: true,
        subagent_of: &about,
        cwd: None,
    };
    let item = Item::Tool(call("Agent", "Explore: Find it", None));
    let block = blocks(&[item], 0, &look).remove(0);
    assert_eq!(block.lines[1].to_string(), "  → Explore · working");
}

#[test]
fn paths_in_the_agents_folder_are_shown_relative_to_it() {
    let mut edit = call("Edit", "/w/src/lib_file.rs", Some(("ok", false)));
    edit.diff = vec!["-a".into(), "+b".into()];
    let (lines, _) = shown(&Item::Tool(edit.clone()), false);
    assert_eq!(lines[0], "● Edit src/lib_file.rs +1 −1");
    edit.summary = "/w/src/a_rather_long_file_name.rs".into();
    let (lines, _) = shown(&Item::Tool(edit), false);
    assert_eq!(lines[0], "● Edit src/a_rather_long_file_nam… +1 −1");
    assert_eq!(relative("/elsewhere/x", Some("/w")), "/elsewhere/x");
    assert_eq!(
        relative("/wide/x", Some("/w")),
        "/wide/x",
        "only whole folders"
    );
}

#[test]
fn mcp_tools_are_named_by_server_and_tool() {
    assert_eq!(
        display_name("mcp__github__create_issue"),
        "github · create_issue"
    );
    assert_eq!(display_name("Bash"), "Bash");
}
