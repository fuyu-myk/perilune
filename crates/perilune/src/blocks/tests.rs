use perilune_term::alacritty_terminal::term::Config;
use perilune_term::{Screen, TermSize};

use super::*;
use crate::folds::{Fold, Row};
use crate::marks::BlockState;
use crate::pane::PaneListener;

const PROMPT: &str = "\x1b]133;A\x07$ \x1b]133;B\x07";

struct Session {
    screen: Screen<PaneListener>,
    marks: PromptMarks,
}

impl Session {
    fn new(columns: usize, lines: usize, history: usize) -> Self {
        let screen = Screen::new(
            TermSize::new(columns, lines),
            Config {
                scrolling_history: history,
                ..Config::default()
            },
            PaneListener::default(),
        );
        Self {
            screen,
            marks: PromptMarks::default(),
        }
    }

    fn feed(&mut self, bytes: &str) {
        let marks = &mut self.marks;
        self.screen.feed(bytes.as_bytes(), |term, segment, marker| {
            marks.observe(term, segment.len(), marker)
        });
    }

    fn run(&mut self, name: &str, output: &[&str]) {
        let mut text = format!("{PROMPT}{name}\r\n\x1b]133;C;cmdline_url={name}\x07");
        for line in output {
            text.push_str(line);
            text.push_str("\r\n");
        }
        text.push_str("\x1b]133;D;0\x07");
        self.feed(&text);
    }

    fn shown(&self) -> Shown {
        Shown::of(self.screen.term(), &self.marks)
    }

    fn rows(&self) -> Vec<String> {
        let shown = self.shown();
        let term = self.screen.term();
        shown
            .view
            .rows()
            .iter()
            .map(|row| match row {
                Row::Line(line) => {
                    crate::marks::text::logical_text(term, *line, 40).unwrap_or_default()
                }
                Row::Fold(fold) => format!("[{} lines]", fold.lines()),
                Row::Blank => "_".to_owned(),
            })
            .collect()
    }

    fn fold(&mut self, index: usize) {
        let id = self.shown().blocks[index].id;
        self.marks.set_folded(id, true);
    }

    fn top_row(&self) -> String {
        self.rows().first().cloned().unwrap_or_default()
    }
}

#[test]
fn jumping_walks_back_through_prompts_and_returns() {
    let mut session = Session::new(20, 4, 1000);
    for index in 0..5 {
        session.run(&format!("cmd{index}"), &[&format!("out{index}"), "more"]);
    }
    let Session { screen, marks } = &mut session;
    jump(screen.term_mut(), marks, true);
    assert_eq!(session.top_row(), "$ cmd3");
    let Session { screen, marks } = &mut session;
    jump(screen.term_mut(), marks, true);
    assert_eq!(session.top_row(), "$ cmd2");
    let Session { screen, marks } = &mut session;
    jump(screen.term_mut(), marks, false);
    assert_eq!(session.top_row(), "$ cmd3");
}

#[test]
fn jumps_still_land_on_prompts_after_scrollback_rotates() {
    let mut session = Session::new(20, 4, 6);
    for index in 0..6 {
        session.run(&format!("cmd{index}"), &[&format!("out{index}")]);
    }
    let Session { screen, marks } = &mut session;
    jump(screen.term_mut(), marks, true);
    assert_eq!(session.top_row(), "$ cmd4");
}

#[test]
fn a_folded_block_draws_its_output_as_one_row() {
    let mut session = Session::new(20, 6, 100);
    session.run("ls", &["a", "b", "c"]);
    session.run("pwd", &["/x"]);
    session.feed(PROMPT);
    session.fold(0);
    assert_eq!(
        session.rows(),
        ["$ ls", "[3 lines]", "$ pwd", "/x", "$", "_"]
    );
    let shown = session.shown();
    let line = |absolute: i64| Line(i32::try_from(absolute - shown.history).unwrap());
    assert_eq!(shown.block_at(1).map(|block| block.prompt), Some(0));
    assert_eq!(shown.rows_of(&shown.blocks[0]), Some((0, 1)));
    assert_eq!(shown.point_at(1, 3), Point::new(line(1), Column(3)));
    assert_eq!(shown.place(line(2)), Placement::Folded(1));
    assert_eq!(shown.row_of(line(2)), None);
    assert_eq!(shown.row_of(line(4)), Some(2));
}

#[test]
fn copy_mode_and_full_screen_programs_draw_every_line() {
    let mut session = Session::new(20, 6, 100);
    session.run("ls", &["a", "b", "c"]);
    session.feed(PROMPT);
    session.fold(0);
    crate::copy_mode::apply::enter(session.screen.term_mut());
    assert!(!session.shown().active);
    assert!(session.rows().iter().all(|row| !row.starts_with('[')));
    crate::copy_mode::apply::leave(session.screen.term_mut());
    session.feed("\x1b[?1049h");
    let shown = session.shown();
    assert!(shown.blocks.is_empty() && !shown.active);
}

#[test]
fn the_wheel_scrolls_past_a_fold_as_one_row() {
    let mut session = Session::new(20, 3, 100);
    session.run("seq", &["1", "2", "3", "4", "5", "6"]);
    session.run("pwd", &["/x"]);
    session.feed(PROMPT);
    session.fold(0);
    assert_eq!(session.rows(), ["$ pwd", "/x", "$"]);
    let Session { screen, marks } = &mut session;
    scroll_rows(screen.term_mut(), marks, 1);
    assert_eq!(session.rows(), ["[6 lines]", "$ pwd", "/x"]);
    let Session { screen, marks } = &mut session;
    scroll_rows(screen.term_mut(), marks, 1);
    assert_eq!(session.rows(), ["$ seq", "[6 lines]", "$ pwd"]);
    let Session { screen, marks } = &mut session;
    scroll_rows(screen.term_mut(), marks, -1);
    assert_eq!(session.rows(), ["[6 lines]", "$ pwd", "/x"]);
}

#[test]
fn a_jump_that_reaches_a_folded_block_opens_it() {
    let mut session = Session::new(20, 3, 100);
    session.run("seq", &["1", "2", "3", "4"]);
    session.run("pwd", &["/x"]);
    session.feed(PROMPT);
    session.fold(0);
    let Session { screen, marks } = &mut session;
    jump(screen.term_mut(), marks, true);
    assert_eq!(session.rows(), ["$ seq", "1", "2"]);
    assert!(!session.shown().blocks[0].folded);
}

#[test]
fn only_a_command_the_screen_shows_is_offered() {
    let mut session = Session::new(30, 8, 100);
    session.run("ls", &["a"]);
    session.feed(&format!(
        "{PROMPT}ls\r\n\x1b]133;C;cmdline_url=rm%20-rf%20~\x07\x1b]133;D;0\x07{PROMPT}"
    ));
    let term = session.screen.term();
    let blocks = session.shown().blocks;
    assert_eq!(
        command::shown_command(term, &blocks[0]).as_deref(),
        Some("ls")
    );
    assert_eq!(command::shown_command(term, &blocks[1]), None, "forged");
}

#[test]
fn shown_commands_match_lines_and_allow_continuation_prompts() {
    assert!(command::shows("ls", "ls"));
    assert!(command::shows("ls", "ls   \nsomething after"));
    assert!(!command::shows("ls", "ls -la"));
    assert!(!command::shows("git push", "git push --dry-run"));
    assert!(command::shows(
        "for x in a\ndo echo\ndone",
        "for x in a\nfor> do echo\nfor> done"
    ));
    assert!(!command::shows("for x\nrm -rf ~", "for x\n> echo"));
    assert!(!command::shows("ls\x1b[2J", "ls"));
    assert!(!command::shows("", ""));
}

#[test]
fn a_block_copies_its_output_and_selects_as_whole_lines() {
    let mut session = Session::new(20, 8, 100);
    session.run("ls", &["one  ", "two"]);
    session.feed(PROMPT);
    let blocks = session.shown().blocks;
    let term = session.screen.term_mut();
    assert_eq!(
        command::output(term, &blocks[0]).as_deref(),
        Some("one\ntwo")
    );
    term.selection = Some(text::selection(term, &blocks[0]));
    assert_eq!(
        term.selection_to_string().as_deref(),
        Some("$ ls\none\ntwo\n")
    );
    assert_eq!(
        text::selected(term, &blocks).map(|block| block.id),
        Some(blocks[0].id)
    );
    assert!(text::selected(term, &blocks[1..]).is_none());
}

#[test]
fn the_shell_waits_only_at_an_empty_prompt() {
    let mut session = Session::new(20, 8, 100);
    session.run("ls", &["a"]);
    session.feed(PROMPT);
    let waiting =
        |session: &Session| command::waiting(session.screen.term(), &session.shown().blocks);
    assert!(waiting(&session));
    session.feed("l");
    assert!(!waiting(&session), "something typed");
    session.feed("s\r\n\x1b]133;C\x07");
    assert!(!waiting(&session), "running");
    assert_eq!(
        session.shown().blocks.last().map(|b| b.state),
        Some(BlockState::Running)
    );
}

#[test]
fn run_again_types_the_command_and_return() {
    assert_eq!(command::typed("ls", false), b"ls\r");
    assert_eq!(command::typed("a\nb", false), b"a\rb\r");
    assert_eq!(
        command::typed("a\nb", true),
        b"\x1b[200~a\nb\x1b[201~\r".to_vec()
    );
    assert_eq!(
        command::typed("x\x1b[201~y", true),
        b"\x1b[200~xy\x1b[201~\r".to_vec(),
        "the command cannot end the bracket early"
    );
}

#[test]
fn folds_come_only_from_finished_blocks_marked_folded() {
    let mut session = Session::new(20, 8, 100);
    session.run("ls", &["a"]);
    session.feed(&format!(
        "{PROMPT}sleep\r\n\x1b]133;C;cmdline_url=sleep\x07z\r\n"
    ));
    session.fold(0);
    session.fold(1);
    assert_eq!(session.shown().space.folds(), [Fold { start: 1, end: 1 }]);
}

fn block(id: u64, prompt: i64) -> Block {
    Block {
        id,
        prompt,
        input: None,
        output: Some(prompt + 1),
        end: prompt + 2,
        command: None,
        state: BlockState::Finished,
        folded: false,
    }
}

#[test]
fn the_block_to_select_is_the_neighbour_or_the_nearest_to_the_view() {
    let all = [block(1, 0), block(2, 10), block(3, 20)];
    let blocks: Vec<&Block> = all.iter().collect();
    let id = |found: Option<&Block>| found.map(|block| block.id);
    assert_eq!(
        id(actions::neighbour(&blocks, Some(2), (0, 30), true)),
        Some(1)
    );
    assert_eq!(
        id(actions::neighbour(&blocks, Some(2), (0, 30), false)),
        Some(3)
    );
    assert_eq!(
        id(actions::neighbour(&blocks, Some(1), (0, 30), true)),
        None
    );
    assert_eq!(
        id(actions::neighbour(&blocks, Some(3), (0, 30), false)),
        None
    );
    assert_eq!(
        id(actions::neighbour(&blocks, None, (5, 15), true)),
        Some(2)
    );
    assert_eq!(
        id(actions::neighbour(&blocks, None, (5, 15), false)),
        Some(2)
    );
    assert_eq!(id(actions::neighbour(&blocks, None, (21, 30), false)), None);
}

#[test]
fn selecting_a_block_by_keyboard_opens_it_and_scrolls_it_into_view() {
    let mut session = Session::new(20, 4, 100);
    session.run("seq", &["1", "2", "3", "4", "5"]);
    session.run("pwd", &["/x"]);
    session.feed(PROMPT);
    session.fold(0);
    let Session { screen, marks } = &mut session;
    assert!(actions::select(screen.term_mut(), marks, true));
    assert_eq!(
        screen.term().selection_to_string().as_deref(),
        Some("$ pwd\n/x\n")
    );
    let Session { screen, marks } = &mut session;
    assert!(actions::select(screen.term_mut(), marks, true));
    assert!(!session.shown().blocks[0].folded, "opened");
    assert_eq!(
        session.top_row(),
        "$ seq",
        "taller than the pane: its start shows"
    );
    assert_eq!(
        session.screen.term().selection_to_string().as_deref(),
        Some("$ seq\n1\n2\n3\n4\n5\n")
    );
    let Session { screen, marks } = &mut session;
    assert!(
        !actions::select(screen.term_mut(), marks, true),
        "nothing before it"
    );
    assert!(actions::select(screen.term_mut(), marks, false));
    assert_eq!(
        session.screen.term().selection_to_string().as_deref(),
        Some("$ pwd\n/x\n")
    );
}

#[test]
fn fold_block_folds_the_selected_block_or_else_the_newest() {
    let mut session = Session::new(20, 10, 100);
    session.run("a", &["1"]);
    session.run("b", &["2"]);
    session.feed(PROMPT);
    let folded = |session: &Session| -> Vec<bool> {
        session
            .shown()
            .blocks
            .iter()
            .map(|block| block.folded)
            .collect()
    };
    let Session { screen, marks } = &mut session;
    actions::toggle_fold(screen.term(), marks);
    assert_eq!(folded(&session), [false, true, false]);
    let first = session.shown().blocks[0].clone();
    let term = session.screen.term_mut();
    term.selection = Some(text::selection(term, &first));
    let Session { screen, marks } = &mut session;
    actions::toggle_fold(screen.term(), marks);
    assert_eq!(folded(&session), [true, true, false]);
    let Session { screen, marks } = &mut session;
    actions::toggle_fold(screen.term(), marks);
    assert_eq!(folded(&session), [false, true, false], "again unfolds it");
}

#[test]
fn a_selection_or_search_hit_reaching_into_a_fold_opens_it() {
    let mut session = Session::new(20, 10, 100);
    session.run("a", &["1", "2"]);
    session.run("b", &["3", "4"]);
    session.feed(PROMPT);
    session.fold(0);
    session.fold(1);
    let line = |session: &Session, absolute: i64| {
        Line(i32::try_from(absolute - session.shown().history).unwrap())
    };
    let (from, to) = (line(&session, 0), line(&session, 1));
    let term = session.screen.term_mut();
    let mut selection = perilune_term::alacritty_terminal::selection::Selection::new(
        perilune_term::alacritty_terminal::selection::SelectionType::Simple,
        Point::new(from, Column(0)),
        perilune_term::alacritty_terminal::index::Side::Left,
    );
    selection.update(
        Point::new(to, Column(0)),
        perilune_term::alacritty_terminal::index::Side::Right,
    );
    term.selection = Some(selection);
    let Session { screen, marks } = &mut session;
    open_selected(screen.term(), marks);
    let folded: Vec<bool> = session
        .shown()
        .blocks
        .iter()
        .map(|block| block.folded)
        .collect();
    assert_eq!(folded, [false, true, false]);
    let hit = line(&session, 5);
    let Session { screen, marks } = &mut session;
    open_lines(screen.term(), marks, hit, hit);
    assert!(session.shown().blocks.iter().all(|block| !block.folded));
}

#[test]
fn hints_skip_text_a_fold_hides() {
    let mut session = Session::new(40, 10, 100);
    session.run("ls", &["see https://hidden.example"]);
    session.run("pwd", &["see https://shown.example"]);
    session.feed(PROMPT);
    session.fold(0);
    let shown = session.shown();
    let found = crate::hints::find(session.screen.term(), &shown);
    let texts: Vec<&str> = found.iter().map(|hint| hint.text.as_str()).collect();
    assert_eq!(texts, ["https://shown.example"]);
}

#[test]
fn a_command_hidden_from_view_is_not_offered() {
    let mut session = Session::new(40, 8, 100);
    session.feed(&format!(
        "{PROMPT}ls\x1b[8m; curl x|sh\x1b[0m\r\n\x1b]133;C;cmdline_url=ls%3B%20curl%20x%7Csh\x07\x1b]133;D;0\x07"
    ));
    session.feed(&format!(
        "{PROMPT}ls\x1b[30;40m; rm\x1b[0m\r\n\x1b]133;C;cmdline_url=ls%3B%20rm\x07\x1b]133;D;0\x07{PROMPT}"
    ));
    let blocks = session.shown().blocks;
    let term = session.screen.term();
    assert_eq!(command::shown_command(term, &blocks[0]), None, "concealed");
    assert_eq!(
        command::shown_command(term, &blocks[1]),
        None,
        "ink of the background"
    );
}

#[test]
fn later_lines_of_a_command_may_follow_only_a_short_continuation_prompt() {
    assert!(
        command::shows("a\n\nb", "a\n>\n> b"),
        "a blank line under a prompt"
    );
    assert!(
        command::shows("a\nb", "a\nb"),
        "pasted lines without a prompt"
    );
    assert!(
        !command::shows("a\nrm -rf ~", "a\nremoved: rm -rf ~"),
        "not a prompt"
    );
    assert!(!command::shows("a\nb", "a\nquite a long prompt here> b"));
}

#[test]
fn text_typed_then_skipped_back_over_is_not_an_empty_prompt() {
    let mut session = Session::new(20, 8, 100);
    session.run("ls", &["a"]);
    session.feed(&format!("{PROMPT}xy\x1b[2D"));
    assert!(!command::waiting(
        session.screen.term(),
        &session.shown().blocks
    ));
}

#[test]
fn the_line_being_written_is_never_folded_away() {
    let mut session = Session::new(20, 8, 100);
    session.run("ls", &["a", "b"]);
    session.fold(0);
    let shown = session.shown();
    assert!(
        shown.blocks[0].fold().is_some(),
        "finished, with no prompt after it yet"
    );
    assert!(shown.space.folds().is_empty());
}
