use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use perilune_config::{PromptConfig, PromptLayout, Roles, StatusSegment, Style};
use perilune_prompt::{
    ColorMode, GitInfo, Head, NoPlugins, PromptInput, RenderedPrompt, SegmentProvider, StyledText,
    render, visible_width,
};

fn input(columns: u16) -> PromptInput {
    PromptInput {
        cwd: PathBuf::from("/Users/me/Coding/perilune"),
        home: Some(PathBuf::from("/Users/me")),
        pipestatus: vec![0],
        duration_ms: Some(3_200),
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
        modified: 1,
        complete: true,
        ..GitInfo::head_only(Head::Branch("main".into()))
    }
}

fn draw(input: &PromptInput, config: &PromptConfig, colors: ColorMode) -> RenderedPrompt {
    render(
        input,
        config,
        &Roles::default(),
        Some(&git()),
        &NoPlugins,
        colors,
    )
}

fn info_line(prompt: &RenderedPrompt) -> &str {
    prompt.left.split_once('\n').expect("two lines").0
}

#[test]
fn the_default_look_is_two_lines_aligned_to_the_edge() {
    let prompt = draw(&input(50), &PromptConfig::default(), ColorMode::None);
    assert_eq!(
        prompt.left,
        format!(
            "~/Coding/perilune main +2 !1{}3.2s 14:05\n❯ ",
            " ".repeat(12)
        )
    );
    assert_eq!(prompt.right, "");
}

#[test]
fn padding_counts_cells_not_bytes_or_escapes() {
    let wide = PromptInput {
        cwd: PathBuf::from("/Users/me/中文/项目"),
        ..input(40)
    };
    let prompt = draw(&wide, &PromptConfig::default(), ColorMode::TrueColor);
    let line = info_line(&prompt);
    assert!(line.contains("\x1b[1;36m~/中文/项目\x1b[0m"), "{line:?}");
    assert_eq!(visible_width(line), 40);
    assert!(line.ends_with("\x1b[90m14:05\x1b[0m"), "{line:?}");
}

#[test]
fn overflow_drops_right_segments_from_the_edge_inward() {
    let config = PromptConfig::default();
    let tight = draw(&input(34), &config, ColorMode::None);
    assert_eq!(info_line(&tight), "~/Coding/perilune main +2 !1  3.2s");
    let tighter = draw(&input(30), &config, ColorMode::None);
    assert_eq!(info_line(&tighter), "~/Coding/perilune main +2 !1");
}

#[test]
fn then_the_directory_shortens_and_finally_the_line_is_cut() {
    let config = PromptConfig::default();
    let short = draw(&input(21), &config, ColorMode::None);
    assert_eq!(info_line(&short), "…/perilune main +2 !1");
    let cut = draw(&input(15), &config, ColorMode::Ansi16);
    let line = info_line(&cut);
    assert_eq!(visible_width(line), 15);
    assert!(perilune_safety::text::strip(line).ends_with('…'));
    assert_eq!(cut.left.matches('\n').count(), 1, "never wraps");
}

#[test]
fn single_line_puts_the_right_segments_in_the_right_prompt() {
    let config = PromptConfig {
        layout: PromptLayout::SingleLine,
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert_eq!(prompt.left, "~/Coding/perilune main +2 !1 ❯ ");
    assert_eq!(prompt.right, "3.2s 14:05");
}

#[test]
fn failures_switch_the_character_and_show_the_status() {
    let config = PromptConfig {
        error_character: "✗".into(),
        right_format: String::new(),
        ..PromptConfig::default()
    };
    let failed = PromptInput {
        status: 130,
        pipestatus: vec![130],
        ..input(80)
    };
    let prompt = draw(&failed, &config, ColorMode::Ansi16);
    assert!(
        prompt.left.ends_with("\n\x1b[1;31m✗\x1b[0m "),
        "{:?}",
        prompt.left
    );
    assert!(prompt.left.contains("\x1b[1;31m✘ SIGINT\x1b[0m"));
    let ok = draw(&input(80), &config, ColorMode::Ansi16);
    assert!(ok.left.ends_with("\n\x1b[1;32m❯\x1b[0m "));
}

#[test]
fn transient_prompts_collapse_to_the_transient_format() {
    let config = PromptConfig::default();
    let finished = PromptInput {
        final_rendering: true,
        ..input(80)
    };
    assert_eq!(
        draw(&finished, &config, ColorMode::None),
        RenderedPrompt {
            left: "❯ ".into(),
            right: String::new()
        }
    );
    let failed = PromptInput {
        status: 1,
        ..finished.clone()
    };
    assert_eq!(
        draw(&failed, &config, ColorMode::Ansi16).left,
        "\x1b[1;31m❯\x1b[0m "
    );
    let with_time = PromptConfig {
        transient_format: "$time ❯".into(),
        ..PromptConfig::default()
    };
    assert_eq!(
        draw(&finished, &with_time, ColorMode::None).left,
        "14:05 ❯ "
    );
    let disabled = PromptConfig {
        transient: false,
        ..PromptConfig::default()
    };
    assert!(
        draw(&finished, &disabled, ColorMode::None)
            .left
            .contains('\n')
    );
}

#[test]
fn no_color_emits_no_escapes() {
    let mode = ColorMode::detect(|key| (key == "NO_COLOR").then(|| OsString::from("1")));
    assert_eq!(mode, ColorMode::None);
    let failed = PromptInput {
        status: 1,
        trust_warning: true,
        is_ssh: true,
        ..input(80)
    };
    let prompt = draw(&failed, &PromptConfig::default(), mode);
    assert!(!prompt.left.contains('\x1b'), "{:?}", prompt.left);
    assert!(
        prompt
            .left
            .starts_with("me@box ~/Coding/perilune main +2 !1 ⚑ untrusted ✘ 1")
    );
}

#[test]
fn missing_segments_leave_no_double_spaces() {
    let config = PromptConfig {
        format: "$host $directory $git $trust $status".into(),
        right_format: "$jobs $duration $time".into(),
        ..PromptConfig::default()
    };
    let quiet = PromptInput {
        duration_ms: None,
        ..input(0)
    };
    let prompt = render(
        &quiet,
        &config,
        &Roles::default(),
        None,
        &NoPlugins,
        ColorMode::None,
    );
    assert_eq!(prompt.left, "~/Coding/perilune 14:05\n❯ ");
}

#[test]
fn plugin_segments_come_from_the_provider() {
    struct Version;
    impl SegmentProvider for Version {
        fn segment(&self, plugin: &str, name: &str) -> Option<Vec<StyledText>> {
            (plugin == "node" && name == "version")
                .then(|| vec![StyledText::new("v22\x1b[5n", Style::ansi(2))])
        }
    }
    let config = PromptConfig {
        format: "$directory via $node.version$node.missing".into(),
        right_format: String::new(),
        ..PromptConfig::default()
    };
    let prompt = render(
        &input(80),
        &config,
        &Roles::default(),
        None,
        &Version,
        ColorMode::None,
    );
    assert_eq!(prompt.left, "~/Coding/perilune via v22\n❯ ");
}

#[test]
fn unknown_segments_show_up_as_text() {
    let config = PromptConfig {
        format: "$directory $gti".into(),
        right_format: String::new(),
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert_eq!(prompt.left, "~/Coding/perilune $gti\n❯ ");
}

#[test]
fn rendering_is_fast() {
    let config = PromptConfig::default();
    let input = PromptInput {
        cwd: PathBuf::from("/Users/me/a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p"),
        ..input(30)
    };
    let started = Instant::now();
    for _ in 0..100 {
        draw(&input, &config, ColorMode::TrueColor);
    }
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "{:?}",
        started.elapsed()
    );
}

fn framed() -> PromptConfig {
    PromptConfig {
        format: "[╭ ](red)$user @ $directory\n╰─ ᓚ₍⑅^•⩊•^₎ $status $character".into(),
        right_format: "$time".into(),
        status: StatusSegment {
            success_symbol: "✓".into(),
            ..StatusSegment::default()
        },
        ..PromptConfig::default()
    }
}

#[test]
fn a_framed_prompt_places_its_own_character() {
    let prompt = draw(&input(40), &framed(), ColorMode::None);
    assert_eq!(
        prompt.left,
        format!(
            "╭ me @ ~/Coding/perilune{}14:05\n╰─ ᓚ₍⑅^•⩊•^₎ ✓ ❯ ",
            " ".repeat(11)
        )
    );
    assert_eq!(prompt.right, "");
    let failed = PromptInput {
        status: 1,
        pipestatus: vec![1],
        ..input(40)
    };
    let prompt = draw(&failed, &framed(), ColorMode::None);
    assert!(
        prompt.left.ends_with("\n╰─ ᓚ₍⑅^•⩊•^₎ ✘ 1 ❯ "),
        "{:?}",
        prompt.left
    );
}

#[test]
fn styled_text_is_painted_in_its_own_style() {
    let prompt = draw(&input(40), &framed(), ColorMode::Ansi16);
    assert!(
        prompt.left.starts_with("\x1b[31m╭ \x1b[0m"),
        "{:?}",
        prompt.left
    );
}

#[test]
fn a_one_line_format_with_its_character_keeps_the_right_prompt_apart() {
    let config = PromptConfig {
        format: "$directory $character".into(),
        right_format: "$time".into(),
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert_eq!(prompt.left, "~/Coding/perilune ❯ ");
    assert_eq!(prompt.right, "14:05");
}

#[test]
fn single_line_layouts_end_the_last_line_with_the_character() {
    let config = PromptConfig {
        layout: PromptLayout::SingleLine,
        format: "$user\n$directory".into(),
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert_eq!(prompt.left, "me\n~/Coding/perilune ❯ ");
    assert_eq!(prompt.right, "3.2s 14:05");
}

#[test]
fn a_blank_first_line_is_a_steady_spacer() {
    let config = PromptConfig {
        format: "\n$directory\n$character".into(),
        right_format: "$duration".into(),
        ..PromptConfig::default()
    };
    let slow = draw(&input(40), &config, ColorMode::None);
    assert_eq!(
        slow.left,
        format!("\n~/Coding/perilune{}3.2s\n❯ ", " ".repeat(19))
    );
    let fast = PromptInput {
        duration_ms: None,
        ..input(40)
    };
    let fast = draw(&fast, &config, ColorMode::None);
    assert_eq!(fast.left, "\n~/Coding/perilune\n❯ ");
}

#[test]
fn a_trailing_newline_adds_no_line() {
    let two_line = PromptConfig {
        format: "$directory\n".into(),
        right_format: String::new(),
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &two_line, ColorMode::None);
    assert_eq!(prompt.left, "~/Coding/perilune\n❯ ");
    let single_line = PromptConfig {
        layout: PromptLayout::SingleLine,
        ..two_line
    };
    let prompt = draw(&input(80), &single_line, ColorMode::None);
    assert_eq!(prompt.left, "~/Coding/perilune ❯ ");
}

#[test]
fn indentation_at_the_start_of_a_line_is_kept() {
    let config = PromptConfig {
        format: "$directory\n  [│](red) $character".into(),
        right_format: String::new(),
        ..PromptConfig::default()
    };
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert!(prompt.left.ends_with("\n  │ ❯ "), "{:?}", prompt.left);
    let hidden_first = PromptConfig {
        format: "$jobs on $directory".into(),
        ..config
    };
    let prompt = draw(&input(80), &hidden_first, ColorMode::None);
    assert!(prompt.left.starts_with("on ~/"), "{:?}", prompt.left);
}

#[test]
fn a_design_comes_before_both_characters_in_its_own_style() {
    let config = PromptConfig {
        format: "$directory\n$character".into(),
        right_format: String::new(),
        character_prefix: "ᓚ₍⑅^•⩊•^₎ ".into(),
        character: "✓ ❯".into(),
        error_character: "✗ ❯".into(),
        ..PromptConfig::default()
    };
    let ok = draw(&input(80), &config, ColorMode::None);
    assert!(ok.left.ends_with("\nᓚ₍⑅^•⩊•^₎ ✓ ❯ "), "{:?}", ok.left);
    let failed = PromptInput {
        status: 1,
        pipestatus: vec![1],
        ..input(80)
    };
    let painted = draw(&failed, &config, ColorMode::Ansi16);
    assert!(
        painted
            .left
            .ends_with("\n\x1b[35mᓚ₍⑅^•⩊•^₎ \x1b[0m\x1b[1;31m✗ ❯\x1b[0m "),
        "{:?}",
        painted.left
    );
    let own_line = PromptConfig {
        format: "$directory".into(),
        ..config
    };
    let prompt = draw(&input(80), &own_line, ColorMode::None);
    assert!(
        prompt.left.ends_with("\nᓚ₍⑅^•⩊•^₎ ✓ ❯ "),
        "{:?}",
        prompt.left
    );
}

#[test]
fn the_status_can_sit_between_the_design_and_the_character() {
    let config = PromptConfig {
        format: "$directory\n[╰─ ](bright-black)$character".into(),
        right_format: String::new(),
        character_prefix: "ᓚ₍⑅^•⩊•^₎ ".into(),
        character_status: true,
        status: StatusSegment {
            symbol: "✗".into(),
            success_symbol: "✓".into(),
            ..StatusSegment::default()
        },
        ..PromptConfig::default()
    };
    let line = |status: i32, pipestatus: &[i32], colors: ColorMode| {
        let input = PromptInput {
            status,
            pipestatus: pipestatus.to_vec(),
            ..input(80)
        };
        let left = draw(&input, &config, colors).left;
        left.rsplit_once('\n').expect("two lines").1.to_owned()
    };
    assert_eq!(line(0, &[0], ColorMode::None), "╰─ ᓚ₍⑅^•⩊•^₎ ✓ ❯ ");
    assert_eq!(line(1, &[1], ColorMode::None), "╰─ ᓚ₍⑅^•⩊•^₎ ✗ 1 ❯ ");
    assert_eq!(
        line(1, &[0, 1], ColorMode::None),
        "╰─ ᓚ₍⑅^•⩊•^₎ [ ✓ | ✗ 1 ] => ✗ 1 ❯ "
    );
    let design = "\x1b[35mᓚ₍⑅^•⩊•^₎ \x1b[0m";
    assert!(line(0, &[0], ColorMode::Ansi16).contains(design));
    assert!(line(1, &[1], ColorMode::Ansi16).contains(design));
    assert!(line(1, &[1], ColorMode::Ansi16).ends_with("\x1b[1;31m❯\x1b[0m "));
    let apart = PromptConfig {
        character_status: false,
        ..config.clone()
    };
    let input = input(80);
    let prompt = draw(&input, &apart, ColorMode::None);
    assert!(
        prompt.left.ends_with("\n╰─ ᓚ₍⑅^•⩊•^₎ ❯ "),
        "{:?}",
        prompt.left
    );
}

#[test]
fn a_directory_symbol_comes_before_the_path() {
    let mut config = PromptConfig::default();
    config.directory.symbol = "\u{f07c} ".into();
    let prompt = draw(&input(80), &config, ColorMode::None);
    assert!(
        info_line(&prompt).starts_with("\u{f07c} ~/Coding/perilune main"),
        "{prompt:?}"
    );
}
