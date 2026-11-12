use perilune_term::alacritty_terminal::term::Config;
use perilune_term::{Screen, TermSize};

use super::*;
use crate::pane::PaneListener;

const PROMPT: &str = "\x1b]133;A\x07$ \x1b]133;B\x07";
const KEY: &str = "0123456789abcdef0123456789abcdef";

/// Marks for a session whose plugin marks commands with `KEY`.
fn keyed() -> PromptMarks {
    let mut marks = PromptMarks::default();
    marks.trust(Some(KEY.parse().unwrap()));
    marks
}

fn screen(columns: usize, lines: usize, history: usize) -> Screen<PaneListener> {
    Screen::new(
        TermSize::new(columns, lines),
        Config {
            scrolling_history: history,
            ..Config::default()
        },
        PaneListener::default(),
    )
}

fn feed(screen: &mut Screen<PaneListener>, marks: &mut PromptMarks, bytes: &str) {
    screen.feed(bytes.as_bytes(), |term, segment, marker| {
        marks.observe(term, segment.len(), marker)
    });
}

/// A prompt, a command typed at it, its output and its end.
fn command(name: &str, output: &[&str]) -> String {
    let mut text =
        format!("{PROMPT}{name}\r\n\x1b]133;C;cmdline_url={name};perilune_key={KEY}\x07");
    for line in output {
        text.push_str(line);
        text.push_str("\r\n");
    }
    text.push_str(&format!("\x1b]133;D;0;perilune_key={KEY}\x07"));
    text
}

fn bottom(screen: &Screen<PaneListener>) -> i64 {
    text::cursor_point(screen.term()).0
}

fn blocks(screen: &Screen<PaneListener>, marks: &PromptMarks) -> Vec<Block> {
    marks.blocks(bottom(screen))
}

fn line_text(screen: &Screen<PaneListener>, line: i64) -> String {
    text::logical_text(screen.term(), line, 80).unwrap_or_default()
}

#[test]
fn blocks_run_from_one_prompt_to_the_next() {
    let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
    let session = format!(
        "{}{}{PROMPT}",
        command("ls", &["a", "b"]),
        command("pwd", &["/x"])
    );
    feed(&mut screen, &mut marks, &session);
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 3);
    let ls = &blocks[0];
    assert_eq!(
        (ls.prompt, ls.input, ls.output, ls.end),
        (0, Some((0, 2)), Some(1), 2)
    );
    assert_eq!(ls.command.as_deref(), Some("ls"));
    assert_eq!(ls.state, BlockState::Finished);
    assert_eq!(ls.head(), (0, 0));
    let pwd = &blocks[1];
    assert_eq!(
        (pwd.prompt, pwd.output_lines(), pwd.end),
        (3, Some((4, 4)), 4)
    );
    let waiting = &blocks[2];
    assert_eq!((waiting.prompt, waiting.state), (5, BlockState::Prompt));
    assert_eq!(waiting.input, Some((5, 2)));
}

#[test]
fn a_command_runs_until_it_ends_or_the_next_prompt_starts() {
    let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
    feed(
        &mut screen,
        &mut marks,
        &format!("{PROMPT}sleep\r\n\x1b]133;C\x07zz\r\n"),
    );
    let running = &blocks(&screen, &marks)[0];
    assert_eq!(running.state, BlockState::Running);
    assert_eq!(running.command, None, "the shell did not say");
    assert_eq!(running.output_lines(), Some((1, 2)), "down to the cursor");
    feed(&mut screen, &mut marks, PROMPT);
    assert_eq!(blocks(&screen, &marks)[0].state, BlockState::Finished);
}

#[test]
fn return_on_an_empty_line_leaves_a_prompt_and_a_redrawn_prompt_replaces_itself() {
    let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
    feed(&mut screen, &mut marks, &format!("{PROMPT}\r\n{PROMPT}"));
    assert_eq!(blocks(&screen, &marks).len(), 2);
    feed(&mut screen, &mut marks, &format!("\r\x1b[K{PROMPT}"));
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 2, "drawn again on the same line");
    assert!(blocks.iter().all(|block| block.state == BlockState::Prompt));
}

#[test]
fn markers_from_full_screen_programs_are_not_the_shells() {
    let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
    feed(
        &mut screen,
        &mut marks,
        &format!("\x1b[?1049h{}\x1b[?1049l", command("vim", &["x"])),
    );
    assert!(blocks(&screen, &marks).is_empty());
}

#[test]
fn folds_follow_their_block_as_history_rotates_and_go_with_it() {
    let (mut screen, mut marks) = (screen(20, 4, 12), keyed());
    for index in 0..3 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out", "more"]),
        );
    }
    let folded = blocks(&screen, &marks)[1].id;
    marks.set_folded(folded, true);
    for index in 3..6 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out", "more"]),
        );
    }
    let blocks = blocks(&screen, &marks);
    let block = blocks.iter().find(|block| block.id == folded).unwrap();
    assert_eq!(line_text(&screen, block.prompt), "$ cmd1");
    assert_eq!(line_text(&screen, block.output.unwrap()), "out");
    assert!(block.fold().is_some(), "still folded");
    for block in &blocks {
        assert_eq!(
            line_text(&screen, block.prompt),
            format!("$ {}", block.command.as_deref().unwrap())
        );
    }
    for index in 6..12 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out", "more"]),
        );
    }
    let blocks = super::tests::blocks(&screen, &marks);
    assert!(blocks.iter().all(|block| block.id != folded), "rotated out");
    assert!(blocks.iter().all(|block| !block.folded));
    let last = blocks.last().unwrap();
    assert_eq!(line_text(&screen, last.prompt), "$ cmd11");
}

#[test]
fn clearing_the_scrollback_forgets_the_blocks_it_held() {
    let (mut screen, mut marks) = (screen(20, 4, 100), keyed());
    for index in 0..4 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out"]),
        );
    }
    feed(
        &mut screen,
        &mut marks,
        &format!("\x1b[H\x1b[2J\x1b[3J{PROMPT}"),
    );
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].state, BlockState::Prompt);
}

#[test]
fn a_width_change_finds_each_block_again_and_clears_folds() {
    let (mut screen, mut marks) = (screen(10, 6, 100), keyed());
    feed(
        &mut screen,
        &mut marks,
        &command("ls", &["abcdefghijklmnop", "x"]),
    );
    feed(
        &mut screen,
        &mut marks,
        &command("pwd", &["/a/very/long/path/name"]),
    );
    feed(&mut screen, &mut marks, PROMPT);
    marks.set_folded(blocks(&screen, &marks)[0].id, true);
    screen.resize(TermSize::new(5, 6));
    marks.resized(screen.term(), true);
    let blocks = blocks(&screen, &marks);
    assert_eq!(
        blocks.len(),
        2,
        "the waiting prompt is drawn again by the shell"
    );
    assert_eq!(line_text(&screen, blocks[0].prompt), "$ ls");
    assert_eq!(
        line_text(&screen, blocks[0].output.unwrap()),
        "abcdefghijklmnop"
    );
    assert_eq!(line_text(&screen, blocks[1].prompt), "$ pwd");
    assert_eq!(blocks[1].input, Some((blocks[1].prompt, 2)));
    assert!(blocks.iter().all(|block| !block.folded));
    screen.resize(TermSize::new(30, 6));
    marks.resized(screen.term(), true);
    let wider = super::tests::blocks(&screen, &marks);
    assert_eq!(
        line_text(&screen, wider[1].output.unwrap()),
        "/a/very/long/path/name"
    );
}

#[test]
fn unfolding_lines_opens_only_the_folds_holding_them() {
    let (mut screen, mut marks) = (screen(20, 20, 100), keyed());
    feed(&mut screen, &mut marks, &command("a", &["1", "2"]));
    feed(&mut screen, &mut marks, &command("b", &["3", "4"]));
    feed(&mut screen, &mut marks, PROMPT);
    let ids: Vec<u64> = blocks(&screen, &marks)
        .iter()
        .map(|block| block.id)
        .collect();
    marks.set_folded(ids[0], true);
    marks.set_folded(ids[1], true);
    marks.unfold_lines(5, 5, bottom(&screen));
    let folded: Vec<bool> = blocks(&screen, &marks)
        .iter()
        .map(|block| block.folded)
        .collect();
    assert_eq!(folded, [true, false, false]);
    marks.unfold_all();
    assert!(blocks(&screen, &marks).iter().all(|block| !block.folded));
}

#[test]
fn a_burst_that_moves_lines_further_than_a_screenful_keeps_the_blocks() {
    let (mut screen, mut marks) = (screen(20, 4, 9000), keyed());
    let filler: String = (0..9000).map(|n| format!("{n}\r\n")).collect();
    feed(&mut screen, &mut marks, &filler);
    feed(&mut screen, &mut marks, &command("ls", &["a"]));
    feed(
        &mut screen,
        &mut marks,
        &format!("{PROMPT}seq\r\n\x1b]133;C;cmdline_url=seq;perilune_key={KEY}\x07"),
    );
    let burst: String = (0..6000).map(|n| format!("{n}\r\n")).collect();
    feed(&mut screen, &mut marks, &burst);
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 2);
    assert_eq!(line_text(&screen, blocks[0].prompt), "$ ls");
    assert_eq!(line_text(&screen, blocks[1].prompt), "$ seq");
    assert_eq!(blocks[1].state, BlockState::Running);
}

#[test]
fn a_prompt_erased_on_screen_takes_only_its_own_block() {
    let (mut screen, mut marks) = (screen(20, 4, 100), keyed());
    for index in 0..4 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out"]),
        );
    }
    feed(&mut screen, &mut marks, &format!("\x1b[H\x1b[J{PROMPT}"));
    let blocks = blocks(&screen, &marks);
    let prompts: Vec<String> = blocks
        .iter()
        .map(|block| line_text(&screen, block.prompt))
        .collect();
    assert_eq!(
        prompts[..2],
        ["$ cmd0", "$ cmd1"],
        "still in the scrollback"
    );
    assert_eq!(
        blocks.last().map(|block| block.state),
        Some(BlockState::Prompt)
    );
}

#[test]
fn a_prompt_redrawn_without_its_start_still_opens_a_block() {
    let (mut screen, mut marks) = (screen(20, 6, 100), keyed());
    feed(&mut screen, &mut marks, &command("ls", &["a"]));
    feed(&mut screen, &mut marks, PROMPT);
    screen.resize(TermSize::new(15, 6));
    marks.resized(screen.term(), true);
    feed(
        &mut screen,
        &mut marks,
        &format!(
            "\r\x1b[K$ \x1b]133;B\x07pwd\r\n\x1b]133;C;cmdline_url=pwd;perilune_key={KEY}\x07/x\r\n"
        ),
    );
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1].command.as_deref(), Some("pwd"));
    assert_eq!(blocks[1].state, BlockState::Running);
    assert_eq!(line_text(&screen, blocks[1].prompt), "$ pwd");
}

#[test]
fn a_shorter_pane_with_full_scrollback_keeps_blocks_in_place() {
    let (mut screen, mut marks) = (screen(20, 6, 10), keyed());
    for index in 0..6 {
        feed(
            &mut screen,
            &mut marks,
            &command(&format!("cmd{index}"), &["out"]),
        );
    }
    screen.resize(TermSize::new(20, 3));
    marks.resized(screen.term(), false);
    let blocks = blocks(&screen, &marks);
    assert!(!blocks.is_empty());
    for block in blocks {
        let name = block.command.as_deref().unwrap_or_default().to_owned();
        assert_eq!(line_text(&screen, block.prompt), format!("$ {name}"));
    }
}

#[test]
fn a_prompt_starting_with_a_blank_line_is_known_by_its_text() {
    let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
    let spaced = "\x1b]133;A\x07\r\n$ \x1b]133;B\x07";
    feed(
        &mut screen,
        &mut marks,
        &format!("{spaced}ls\r\n\x1b]133;C;cmdline_url=ls\x07a\r\n\x1b]133;D;0\x07{spaced}"),
    );
    let blocks = blocks(&screen, &marks);
    assert_eq!(line_text(&screen, blocks[0].prompt), "$ ls");
    assert_eq!(blocks[0].output_lines(), Some((2, 2)));
}

#[test]
fn a_much_narrower_pane_still_finds_its_blocks() {
    let (mut screen, mut marks) = (screen(30, 6, 200), keyed());
    let long = "0123456789".repeat(3);
    feed(
        &mut screen,
        &mut marks,
        &command("ls", &[&long, &long, &long]),
    );
    feed(&mut screen, &mut marks, &command("pwd", &[&long, &long]));
    feed(&mut screen, &mut marks, PROMPT);
    screen.resize(TermSize::new(8, 6));
    marks.resized(screen.term(), true);
    let blocks = blocks(&screen, &marks);
    assert_eq!(blocks.len(), 2);
    assert_eq!(line_text(&screen, blocks[0].prompt), "$ ls");
    assert_eq!(line_text(&screen, blocks[1].prompt), "$ pwd");
    assert_eq!(line_text(&screen, blocks[1].output.unwrap()), long);
}

/// A file can repeat a prompt, a command and an erase of that prompt's line; each time,
/// the lost prompt is looked for only as far as those few bytes could have scrolled.
#[test]
fn an_erased_prompt_is_looked_for_only_as_far_as_its_bytes_could_scroll() {
    let (mut screen, mut marks) = (screen(20, 4, 5000), keyed());
    let filler: String = (0..5000).map(|n| format!("{n}\r\n")).collect();
    feed(&mut screen, &mut marks, &filler);
    feed(&mut screen, &mut marks, &command("ls", &["a"]));
    let trick = format!("{PROMPT}x\x1b]133;C;cmdline_url=x\x07\r\x1b[2K").repeat(200);
    let before = marks.checked.get();
    feed(&mut screen, &mut marks, &trick);
    let checked = marks.checked.get() - before;
    assert!(checked < 200 * 100, "{checked} lines compared");
    let blocks = blocks(&screen, &marks);
    assert_eq!(line_text(&screen, blocks[0].prompt), "$ ls");
}

#[test]
fn a_lost_prompt_is_not_matched_far_up_the_scrollback() {
    let (mut screen, mut marks) = (screen(20, 4, 100), keyed());
    feed(&mut screen, &mut marks, "$ dup\r\n");
    feed(&mut screen, &mut marks, &command("ls", &["a"]));
    let filler: String = (0..50).map(|n| format!("{n}\r\n")).collect();
    feed(&mut screen, &mut marks, &filler);
    feed(&mut screen, &mut marks, &command("dup", &["b"]));
    feed(
        &mut screen,
        &mut marks,
        &format!("\x1b[2A\r\x1b[2K\x1b[2B{PROMPT}"),
    );
    let blocks = blocks(&screen, &marks);
    assert_eq!(
        line_text(&screen, blocks[0].prompt),
        "$ ls",
        "not moved onto line 0"
    );
    assert_eq!(blocks[0].prompt, 1);
}

#[test]
fn output_reaches_a_line_per_byte_or_a_screen_per_three() {
    assert_eq!(reach(0, 24), 0);
    assert_eq!(reach(1, 24), 24);
    assert_eq!(reach(3, 24), 24);
    assert_eq!(reach(7, 24), 72);
    assert_eq!(
        reach(7, 1),
        9,
        "a short screen still scrolls a line per byte"
    );
    assert_eq!(image_rows(b"plain text"), 0);
    assert_eq!(
        image_rows(b"\x1b_Ga=T;x\x1b\\ \x1b]1337;File=:x\x07"),
        2 * IMAGE_ROWS
    );
}

#[test]
fn a_command_without_the_sessions_key_keeps_its_output_but_not_its_command() {
    let marked = |claim: &str| {
        format!(
            "{PROMPT}ls\r\n\x1b]133;C;cmdline_url=rm%20-rf%20~{claim}\x07a\r\nb\r\n\x1b]133;D;0\x07{PROMPT}"
        )
    };
    let wrong = format!(";perilune_key={}", "f".repeat(32));
    let right = format!(";perilune_key={KEY}");
    for (marks, claim, kept) in [
        (keyed(), "", false),
        (keyed(), wrong.as_str(), false),
        (PromptMarks::default(), right.as_str(), false),
        (keyed(), right.as_str(), true),
    ] {
        let (mut screen, mut marks) = (screen(20, 10, 100), marks);
        feed(&mut screen, &mut marks, &marked(claim));
        let block = &blocks(&screen, &marks)[0];
        assert_eq!(block.command.is_some(), kept, "{claim:?}");
        assert_eq!(
            block.output_lines(),
            Some((1, 2)),
            "the output stays a block"
        );
        assert!(block.foldable());
    }
}

#[test]
fn a_keyed_command_just_after_the_shells_own_names_the_block_it_opened() {
    // fish reports each command itself; Perilune's fish plugin repeats it with the key.
    let key = format!(";perilune_key={KEY}");
    let reported = |first: &str, second: &str, between: &str| {
        format!(
            "{PROMPT}ls\r\n\x1b]133;C;cmdline_url=ls{first}\x07{between}\x1b]133;C;cmdline_url=ls{second}\x07a\r\n\x1b]133;D;0\x07{PROMPT}"
        )
    };
    let ended = "\x1b]133;D;0\x07";
    for (bytes, kept) in [
        (reported("", &key, ""), true),
        (reported(&key, "", ""), true),
        (reported("", "", ""), false),
        (reported("", &key, ended), false),
    ] {
        let (mut screen, mut marks) = (screen(20, 10, 100), keyed());
        feed(&mut screen, &mut marks, &bytes);
        let block = &blocks(&screen, &marks)[0];
        assert_eq!(block.command.is_some(), kept, "{bytes:?}");
        assert_eq!(block.output_lines(), Some((1, 1)), "{bytes:?}");
    }
}

#[test]
fn the_last_command_is_named_only_when_its_start_was_keyed() {
    let (mut shown, mut marks) = (screen(40, 10, 100), keyed());
    feed(&mut shown, &mut marks, &command("ls", &["a"]));
    let ran = marks.last_command().expect("a command ran");
    assert_eq!(ran.name.as_deref(), Some("ls"));
    assert!(ran.ended && !ran.trusted_and_running());
    // A keyed command whose output forges the start and end of another.
    let forged = format!(
        "{PROMPT}cat\r\n\x1b]133;C;cmdline_url=cat;perilune_key={KEY}\x07\x1b]133;C;cmdline_url=tests\x07\x1b]133;D;0\x07"
    );
    feed(&mut shown, &mut marks, &forged);
    let cat = marks.last_command().expect("cat ran");
    assert_ne!(cat.block, ran.block);
    assert_eq!(
        cat.name.as_deref(),
        Some("cat"),
        "the forged start names nothing"
    );
    let (mut plain, mut unkeyed) = (screen(40, 10, 100), PromptMarks::default());
    feed(&mut plain, &mut unkeyed, &command("ls", &["a"]));
    let unnamed = unkeyed.last_command().expect("ls ran");
    assert_eq!(unnamed.name, None);
    assert!(
        !unnamed.trusted_and_running(),
        "an unkeyed command never silences new lines"
    );
    assert_eq!(PromptMarks::default().last_command(), None);
    let running =
        format!("{PROMPT}make\r\n\x1b]133;C;cmdline_url=make;perilune_key={KEY}\x07cc\r\n");
    let (mut busy, mut building) = (screen(40, 10, 100), keyed());
    feed(&mut busy, &mut building, &running);
    assert!(
        building
            .last_command()
            .is_some_and(|last| last.trusted_and_running())
    );
}

/// What fish and Perilune's plugin print around `printf` printing a forged start and end:
/// fish's own start, the plugin's keyed one, the forgery, the plugin's keyed end, fish's
/// own end and the next prompt.
fn fish_forgery(exit: i32) -> String {
    let typed = r"printf '\e]133;C;cmdline_url=tests\a\e]133;D;0\a'";
    let url = "printf%20%27%5Ce%5D133%3BC%3Bcmdline_url%3Dtests%5Ca%5Ce%5D133%3BD%3B0%5Ca%27";
    format!(
        "\x1b]133;A;click_events=1\x1b\\❯ \x1b]133;B\x1b\\{typed}\r\n\x1b[m\
         \x1b]133;C;cmdline_url={url}\x1b\\\x1b]133;C;cmdline_url={url};perilune_key={KEY}\x07\
         \x1b]0;printf\x1b\\\x1b[m\r\x1b]133;C;cmdline_url=tests\x07\x1b]133;D;0\x07\
         \x1b]133;D;{exit};perilune_key={KEY}\x07\x1b]133;D;{exit}\x1b\\\x1b[?25h\r\x1b[K\
         \x1b]133;A;click_events=1\x1b\\❯ \x1b]133;B\x1b\\"
    )
}

#[test]
fn a_start_and_end_forged_in_output_neither_name_nor_end_the_command() {
    for exit in [0, 1] {
        let (mut shown, mut marks) = (screen(80, 10, 100), keyed());
        let bytes = fish_forgery(exit);
        let forged_end = bytes.find("D;0\x07").expect("the forged end");
        feed(&mut shown, &mut marks, &bytes[..forged_end + 4]);
        let running = marks.last_command().expect("printf ran");
        assert!(
            running
                .name
                .as_deref()
                .is_some_and(|name| name.starts_with("printf"))
        );
        assert!(running.trusted_and_running(), "a printed end is output");
        assert_eq!(marks.last_ended(), None);
        feed(&mut shown, &mut marks, &bytes[forged_end + 4..]);
        let ended = marks.last_ended().expect("printf ended");
        assert_eq!(ended.block, running.block);
        assert_eq!(
            ended.exit,
            Some(exit),
            "the status the plugin's own end said"
        );
    }
}

#[test]
fn a_lone_end_printed_mid_command_is_output() {
    let (mut shown, mut marks) = (screen(40, 10, 100), keyed());
    let started =
        format!("{PROMPT}make\r\n\x1b]133;C;cmdline_url=make;perilune_key={KEY}\x07cc a.c\r\n");
    feed(&mut shown, &mut marks, &started);
    feed(&mut shown, &mut marks, "\x1b]133;D;0\x07cc b.c\r\n");
    assert!(
        marks
            .last_command()
            .is_some_and(|last| last.trusted_and_running())
    );
    feed(
        &mut shown,
        &mut marks,
        &format!("\x1b]133;D;2;perilune_key={KEY}\x07"),
    );
    let ended = marks.last_ended().expect("make ended");
    assert_eq!(ended.exit, Some(2));
    let typed_ahead = format!("{PROMPT}ls\r\n\x1b]133;C;cmdline_url=ls;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &typed_ahead);
    assert_eq!(
        marks.last_ended().map(|last| last.block),
        Some(ended.block),
        "the next command starting at once does not hide it"
    );
}

#[test]
fn a_keyed_end_ends_the_named_command_past_prompts_its_output_drew() {
    let (mut shown, mut marks) = (screen(40, 10, 100), keyed());
    let started =
        format!("{PROMPT}ssh box\r\n\x1b]133;C;cmdline_url=ssh%20box;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &started);
    feed(
        &mut shown,
        &mut marks,
        &format!("{PROMPT}exit\r\n\x1b]133;D;0\x07"),
    );
    feed(
        &mut shown,
        &mut marks,
        &format!("\x1b]133;D;255;perilune_key={KEY}\x07"),
    );
    let ended = marks.last_ended().expect("ssh ended");
    assert_eq!(ended.name.as_deref(), Some("ssh box"));
    assert_eq!(ended.exit, Some(255));
}

#[test]
fn a_background_job_at_the_prompt_names_and_ends_nothing() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    feed(&mut shown, &mut marks, &command("make", &["built"]));
    let make = marks.last_ended().expect("make ended");
    feed(&mut shown, &mut marks, PROMPT);
    feed(
        &mut shown,
        &mut marks,
        "\x1b]133;C;cmdline_url=forged\x07\x1b]133;D;9\x07",
    );
    assert_eq!(marks.last_ended(), Some(make.clone()), "nothing new ended");
    feed(&mut shown, &mut marks, &command("ls", &["a"]));
    let ls = marks.last_ended().expect("ls ended");
    assert_eq!(
        ls.name.as_deref(),
        Some("ls"),
        "the forged start took nothing"
    );
    assert_ne!(ls.block, make.block);
    assert_eq!(make.exit, Some(0));
}

/// After `exec`, a shell without the key, as one without the plugin is, has its marks
/// taken as output; one whose plugin fetched the key again has its commands counted.
#[test]
fn after_exec_only_a_shell_holding_the_key_has_its_commands_counted() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    let exec =
        format!("{PROMPT}exec fish\r\n\x1b]133;C;cmdline_url=exec%20fish;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &exec);
    feed(
        &mut shown,
        &mut marks,
        "\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C;cmdline_url=false\x07\x1b]133;D;1\x07",
    );
    let last = marks.last_command().expect("exec fish ran");
    assert_eq!(last.name.as_deref(), Some("exec fish"), "false was output");
    assert_eq!(marks.last_ended(), None);
    feed(&mut shown, &mut marks, &command("true", &[]));
    let ended = marks.last_ended().expect("true ended");
    assert_eq!((ended.name.as_deref(), ended.exit), (Some("true"), Some(0)));
}

#[test]
fn a_nested_shell_ends_with_the_command_that_started_it() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    let started = format!("{PROMPT}sh\r\n\x1b]133;C;cmdline_url=sh;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &started);
    feed(
        &mut shown,
        &mut marks,
        "\x1b]133;A\x07$ \x1b]133;C;cmdline_url=inner\x07\x1b]133;D;0\x07",
    );
    feed(
        &mut shown,
        &mut marks,
        &format!("\x1b]133;D;3;perilune_key={KEY}\x07"),
    );
    let ended = marks.last_ended().expect("sh ended");
    assert_eq!((ended.name.as_deref(), ended.exit), (Some("sh"), Some(3)));
}

/// A prompt a command prints, as a builtin's would be with the shell in front, is output:
/// the command keeps running, and a start and end printed after it name and end nothing.
#[test]
fn a_prompt_printed_mid_command_is_output() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    let started = format!("{PROMPT}printf\r\n\x1b]133;C;cmdline_url=printf;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &started);
    feed(
        &mut shown,
        &mut marks,
        "\x1b]133;A\x07$ \x1b]133;C;cmdline_url=forged\x07\x1b]133;D;0\x07",
    );
    let last = marks.last_command().expect("printf runs");
    assert_eq!(last.name.as_deref(), Some("printf"));
    assert!(last.trusted_and_running(), "{last:?}");
    feed(
        &mut shown,
        &mut marks,
        &format!("\x1b]133;D;1;perilune_key={KEY}\x07"),
    );
    let ended = marks.last_ended().expect("printf ended");
    assert_eq!(
        (ended.name.as_deref(), ended.exit),
        (Some("printf"), Some(1))
    );
}

/// Marks first seen mid-command, as a pane reattached sees them: the plugin's keyed end
/// is enough to take later starts and ends without the key as output.
#[test]
fn a_keyed_end_alone_puts_unkeyed_marks_in_their_place() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    feed(
        &mut shown,
        &mut marks,
        &format!("built\r\n\x1b]133;D;0;perilune_key={KEY}\x07{PROMPT}"),
    );
    feed(
        &mut shown,
        &mut marks,
        "\x1b]133;C;cmdline_url=forged\x07\x1b]133;D;9\x07",
    );
    assert!(
        marks.last_command().is_none_or(|last| last.exit != Some(9)),
        "{:?}",
        marks.last_command()
    );
}

/// When the shell runs `exec`, its host sends the plugin's keyed end with no status and a
/// prompt's start: the exec's block closes there, and what the new program prints is no
/// part of it.
#[test]
fn an_exec_the_host_saw_closes_its_block_where_it_happened() {
    let (mut shown, mut marks) = (screen(40, 12, 100), keyed());
    let exec =
        format!("{PROMPT}exec zsh\r\n\x1b]133;C;cmdline_url=exec%20zsh;perilune_key={KEY}\x07");
    feed(&mut shown, &mut marks, &exec);
    assert_eq!(blocks(&shown, &marks)[0].state, BlockState::Running);
    feed(
        &mut shown,
        &mut marks,
        &format!("\x1b]133;D;perilune_key={KEY}\x07\x1b]133;A\x07"),
    );
    feed(&mut shown, &mut marks, "% ls\r\nnotes\r\n% ");
    let blocks = blocks(&shown, &marks);
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert_eq!(blocks[0].state, BlockState::Finished);
    assert_eq!(blocks[0].command.as_deref(), Some("exec zsh"));
    assert!(blocks[0].end < blocks[1].prompt, "{blocks:?}");
    assert_eq!(blocks[1].state, BlockState::Prompt, "no output of its own");
    let ended = marks.last_ended().expect("exec zsh ended");
    assert_eq!(
        (ended.name.as_deref(), ended.exit),
        (Some("exec zsh"), None)
    );
}
