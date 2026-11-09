use std::path::PathBuf;

use perilune_config::{PromptBlocks, PromptConfig, PromptLayout, Roles, StatusSegment};
use perilune_prompt::{
    ColorMode, GitInfo, Head, NoPlugins, PromptInput, StyledText, lay_out, render,
};

const ARROW: char = '\u{e0b0}';
const ARROW_BACK: char = '\u{e0b2}';
const ROUND_END: char = '\u{e0b4}';
const ROUND_START: char = '\u{e0b6}';
const SLANT_BACK: char = '\u{e0ba}';
const SLANT: char = '\u{e0bc}';

fn input(columns: u16) -> PromptInput {
    PromptInput {
        cwd: PathBuf::from("/Users/me/Coding/perilune"),
        home: Some(PathBuf::from("/Users/me")),
        pipestatus: vec![0],
        columns,
        user: "me".into(),
        hostname: "box".into(),
        now: (14, 5, 0),
        ..PromptInput::default()
    }
}

fn git() -> GitInfo {
    GitInfo {
        staged: 2,
        complete: true,
        ..GitInfo::head_only(Head::Branch("main".into()))
    }
}

fn blocks(shape: PromptBlocks, format: &str, right: &str) -> PromptConfig {
    PromptConfig {
        layout: PromptLayout::SingleLine,
        blocks: shape,
        format: format.into(),
        right_format: right.into(),
        ..PromptConfig::default()
    }
}

/// A theme's roles, whose block text is its background.
fn roles() -> Roles {
    Roles {
        block_text: "#111111".parse().unwrap(),
        ..Roles::default()
    }
}

/// Runs of one style merged, as `(text, style)`.
fn runs(line: &[StyledText]) -> Vec<(String, String)> {
    let mut merged: Vec<(String, String)> = Vec::new();
    for piece in line {
        let style = piece.style.to_string();
        match merged.last_mut() {
            Some((text, last)) if *last == style => text.push_str(&piece.text),
            _ => merged.push((piece.text.clone(), style)),
        }
    }
    merged
}

fn first_line(config: &PromptConfig, roles: &Roles, input: &PromptInput) -> Vec<(String, String)> {
    let laid = lay_out(input, config, roles, Some(&git()), &NoPlugins);
    runs(&laid.lines[0])
}

fn run(text: impl Into<String>, style: &str) -> (String, String) {
    (text.into(), style.to_owned())
}

#[test]
fn segments_side_by_side_become_blocks_joined_by_arrows() {
    let config = blocks(PromptBlocks::Powerline, "$directory$git $character", "");
    let line = first_line(&config, &roles(), &input(80));
    assert_eq!(
        line,
        [
            run(" ", "#111111 on cyan"),
            run("~/Coding/perilune", "bold #111111 on cyan"),
            run(" ", "#111111 on cyan"),
            run(ARROW, "cyan on magenta"),
            run(" main +2 ", "#111111 on magenta"),
            run(ARROW, "magenta"),
            run(" ", "plain"),
            run("❯", "bold green"),
        ]
    );
}

#[test]
fn block_roles_set_the_colors_and_text_on_them() {
    let mut roles = roles();
    roles.git_block = "white on #ffeb3b".parse().unwrap();
    let config = blocks(PromptBlocks::Powerline, "$directory$git", "");
    let line = first_line(&config, &roles, &input(80));
    assert_eq!(line[3], run(ARROW, "cyan on #ffeb3b"));
    assert_eq!(line[4], run(" main +2 ", "white on #ffeb3b"));
    assert_eq!(line[5], run(ARROW, "#ffeb3b"));
}

#[test]
fn written_text_ends_a_chain_but_spaces_and_hidden_segments_do_not() {
    let config = blocks(
        PromptBlocks::Powerline,
        "$directory $trust$git > $jobs$status",
        "",
    );
    let text: String = first_line(&config, &roles(), &input(80))
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    assert_eq!(
        text,
        format!(" ~/Coding/perilune {ARROW} main +2 {ARROW} > ❯")
    );
}

#[test]
fn a_failed_status_block_takes_the_error_color() {
    let failed = PromptInput {
        status: 1,
        pipestatus: vec![1],
        ..input(80)
    };
    let config = PromptConfig {
        status: StatusSegment::default(),
        ..blocks(PromptBlocks::Powerline, "$status", "")
    };
    let line = first_line(&config, &roles(), &failed);
    assert!(
        line.iter().any(|(_, style)| style == "bold #111111 on red"),
        "{line:?}"
    );
    assert!(line.contains(&run(ARROW, "red")), "{line:?}");
}

#[test]
fn the_right_side_points_back_toward_the_left() {
    let config = blocks(PromptBlocks::Powerline, "$directory", "$duration$time");
    let timed = PromptInput {
        duration_ms: Some(3_200),
        ..input(80)
    };
    let laid = lay_out(&timed, &config, &roles(), None, &NoPlugins);
    assert_eq!(
        runs(&laid.right),
        [
            run(ARROW_BACK, "yellow"),
            run(" 3.2s ", "#111111 on yellow"),
            run(ARROW_BACK, "blue on yellow"),
            run(" 14:05 ", "#111111 on blue"),
        ]
    );
}

#[test]
fn round_and_slant_shapes_change_only_the_edges() {
    let edges = |shape, side_format: (&str, &str)| -> String {
        let config = blocks(shape, side_format.0, side_format.1);
        let laid = lay_out(&input(80), &config, &roles(), Some(&git()), &NoPlugins);
        laid.lines[0]
            .iter()
            .chain(&laid.right)
            .flat_map(|piece| piece.text.chars())
            .filter(|c| ('\u{e000}'..='\u{f8ff}').contains(c))
            .collect()
    };
    let left = ("$directory$git", "");
    let right = ("", "$git$time");
    assert_eq!(
        edges(PromptBlocks::Round, left),
        format!("{ROUND_START}{ROUND_END}{ROUND_END}")
    );
    assert_eq!(edges(PromptBlocks::Slant, left), format!("{SLANT}{SLANT}"));
    assert_eq!(
        edges(PromptBlocks::Round, right),
        format!("{ROUND_START}{ROUND_START}{ROUND_END}")
    );
    assert_eq!(
        edges(PromptBlocks::Slant, right),
        format!("{SLANT_BACK}{SLANT_BACK}")
    );
}

#[test]
fn without_color_blocks_are_left_out() {
    let config = blocks(PromptBlocks::Powerline, "$directory$git", "");
    let plain = PromptConfig {
        blocks: PromptBlocks::Off,
        ..config.clone()
    };
    let draw = |config: &PromptConfig| {
        render(
            &input(80),
            config,
            &roles(),
            Some(&git()),
            &NoPlugins,
            ColorMode::None,
        )
    };
    assert_eq!(draw(&config), draw(&plain));
}

#[test]
fn a_long_line_still_fits_its_columns() {
    let deep = PromptInput {
        cwd: PathBuf::from("/Users/me/a/very/deep/tree/of/folders/here"),
        ..input(34)
    };
    let config = blocks(PromptBlocks::Powerline, "$directory$git", "");
    let laid = lay_out(&deep, &config, &roles(), Some(&git()), &NoPlugins);
    let width: usize = laid.lines[0].iter().map(StyledText::width).sum();
    assert!(width <= 32, "{width}: {:?}", runs(&laid.lines[0]));
    assert!(
        runs(&laid.lines[0])
            .iter()
            .any(|(text, _)| text.contains(ARROW))
    );
}

#[test]
fn blocks_that_do_not_fit_drop_whole_and_the_line_keeps_its_end() {
    let config = blocks(PromptBlocks::Powerline, "$user$directory$git", "");
    let laid = lay_out(&input(24), &config, &roles(), Some(&git()), &NoPlugins);
    let line = runs(&laid.lines[0]);
    let width: usize = laid.lines[0].iter().map(StyledText::width).sum();
    assert!(width <= 24, "{width}: {line:?}");
    assert!(
        !line.iter().any(|(text, _)| text.contains("main")),
        "{line:?}"
    );
    assert!(
        line.iter().any(|(text, _)| text.contains("perilune")),
        "{line:?}"
    );
    assert!(
        line.contains(&run(ARROW, "cyan")),
        "the end edge stays: {line:?}"
    );
}

#[test]
fn spaces_written_with_a_background_stay_between_blocks() {
    let config = blocks(PromptBlocks::Powerline, "$directory[ ](on red)$git", "");
    let line = first_line(&config, &roles(), &input(80));
    assert!(line.contains(&run(" ", "on red")), "{line:?}");
}

#[test]
fn the_first_of_several_spaces_after_a_chain_is_the_one_kept() {
    let config = blocks(PromptBlocks::Powerline, "$directory [ ](underline)>", "");
    let line = first_line(&config, &roles(), &input(80));
    assert!(line.contains(&run(" > ", "plain")), "{line:?}");
}

#[test]
fn block_text_brings_its_emphasis_too() {
    let roles = Roles {
        block_text: "italic #111111".parse().unwrap(),
        ..Roles::default()
    };
    let config = blocks(PromptBlocks::Powerline, "$git", "");
    let line = first_line(&config, &roles, &input(80));
    assert!(
        line.contains(&run(" main +2 ", "italic #111111 on magenta")),
        "{line:?}"
    );
}
