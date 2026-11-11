use accesskit::{Node, NodeId};
use perilune_term::TermSize;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::VoidListener;
use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

use super::*;
use crate::ids;

const PANE: u64 = 3;
const GRID: Grid = Grid {
    x: 10.0,
    y: 20.0,
    cell_width: 8.0,
    cell_height: 16.0,
};

fn term(columns: usize, lines: usize, output: &str) -> Term<VoidListener> {
    let mut term = Term::new(
        Config::default(),
        &TermSize::new(columns, lines),
        VoidListener,
    );
    let mut parser: Processor<StdSyncHandler> = Processor::new();
    parser.advance(&mut term, output.as_bytes());
    term
}

fn every_line(term: &Term<VoidListener>) -> Vec<Drawn> {
    use perilune_term::alacritty_terminal::grid::Dimensions;
    (0..term.screen_lines())
        .map(|line| Drawn::Line(Line(line as i32)))
        .collect()
}

fn read(output: &str, columns: usize, caret: Option<Caret>) -> Runs {
    let term = term(columns, 4, output);
    runs(&term, &every_line(&term), PANE, GRID, caret, None)
}

fn values(runs: &Runs) -> Vec<&str> {
    runs.nodes
        .iter()
        .map(|(_, node)| node.value().unwrap_or("(none)"))
        .collect()
}

fn node(runs: &Runs, id: NodeId) -> &Node {
    &runs
        .nodes
        .iter()
        .find(|(each, _)| *each == id)
        .expect("the run is there")
        .1
}

#[test]
fn each_row_is_a_run_ending_its_line_and_blank_rows_are_left_out() {
    let runs = read("ab\r\n\r\n  cd  ", 10, None);
    assert_eq!(values(&runs), ["ab\n", "  cd\n"], "trailing blanks go");
    let ids: Vec<NodeId> = runs.ids().collect();
    assert_eq!(ids, [ids::run(PANE, 0, 0), ids::run(PANE, 2, 0)]);
    let cd = node(&runs, ids::run(PANE, 2, 0));
    assert_eq!(cd.role(), Role::TextRun);
    assert_eq!(cd.character_lengths(), &[1, 1, 1, 1, 1]);
    assert_eq!(
        cd.character_positions(),
        Some(&[0.0, 8.0, 16.0, 24.0, 32.0][..])
    );
    assert_eq!(cd.character_widths(), Some(&[8.0, 8.0, 8.0, 8.0, 0.0][..]));
    assert_eq!(
        cd.bounds(),
        Some(Rect {
            x0: 10.0,
            y0: 52.0,
            x1: 42.0,
            y1: 68.0
        })
    );
}

#[test]
fn a_wide_character_is_one_character_two_cells_wide() {
    let runs = read("日本x", 10, None);
    let run = node(&runs, ids::run(PANE, 0, 0));
    assert_eq!(run.value(), Some("日本x\n"));
    assert_eq!(run.character_lengths(), &[3, 3, 1, 1]);
    assert_eq!(
        run.character_positions(),
        Some(&[0.0, 16.0, 32.0, 40.0][..])
    );
    assert_eq!(run.character_widths(), Some(&[16.0, 16.0, 8.0, 0.0][..]));
}

#[test]
fn combining_marks_stay_with_their_character() {
    let runs = read("e\u{301}x\u{308}\u{323}!", 10, None);
    let run = node(&runs, ids::run(PANE, 0, 0));
    assert_eq!(run.value(), Some("e\u{301}x\u{308}\u{323}!\n"));
    assert_eq!(run.character_lengths(), &[3, 5, 1, 1]);
}

#[test]
fn hidden_cells_and_invisible_characters_never_reach_a_reader() {
    let runs = read("\x1b[8mpin\x1b[0m ok a\u{200b}b\u{202e}c", 20, None);
    assert_eq!(values(&runs), ["    ok abc\n"]);
}

#[test]
fn a_soft_wrapped_row_runs_on_into_the_next_without_a_line_break() {
    let runs = read("abcde fgh", 5, None);
    assert_eq!(values(&runs), ["abcde", " fgh\n"]);
}

#[test]
fn a_wrapped_row_running_on_into_a_blank_one_still_ends_its_line() {
    let runs = read("abcdefgh\x1b[2;1H\x1b[K\x1b[4;1Hz", 5, None);
    assert_eq!(values(&runs), ["abcde", "\n", "z\n"]);
}

#[test]
fn a_fold_reads_as_the_summary_it_draws() {
    let term = term(20, 3, "top\r\n\r\nend");
    let rows = [Drawn::Line(Line(0)), Drawn::Fold(3), Drawn::Line(Line(2))];
    let runs = runs(&term, &rows, PANE, GRID, None, None);
    assert_eq!(values(&runs), ["top\n", "… 3 lines\n", "end\n"]);
    let one = runs_of_fold(1);
    assert_eq!(values(&one), ["… 1 line\n"]);
}

fn runs_of_fold(lines: i64) -> Runs {
    let term = term(20, 1, "");
    runs(&term, &[Drawn::Fold(lines)], PANE, GRID, None, None)
}

#[test]
fn a_row_longer_than_a_run_holds_is_linked_runs_on_one_line() {
    let long = "x".repeat(300);
    let runs = read(&long, 300, None);
    let first = node(&runs, ids::run(PANE, 0, 0));
    let second = node(&runs, ids::run(PANE, 0, 1));
    assert_eq!(first.character_lengths().len(), RUN_CHARACTERS);
    assert_eq!(second.value().map(str::len), Some(300 - RUN_CHARACTERS + 1));
    assert_eq!(first.next_on_line(), Some(ids::run(PANE, 0, 1)));
    assert_eq!(second.previous_on_line(), Some(ids::run(PANE, 0, 0)));
    assert_eq!(first.previous_on_line(), None);
    assert_eq!(second.next_on_line(), None);
    assert_eq!(
        second.bounds().map(|bounds| bounds.x0),
        Some(GRID.x + 255.0 * 8.0)
    );
    assert_eq!(second.word_starts(), &[] as &[u8], "the word goes on");
}

#[test]
fn the_caret_row_is_padded_out_to_the_caret() {
    let runs = read("ab", 10, Some(Caret { row: 0, column: 5 }));
    assert_eq!(values(&runs), ["ab   \n"]);
    assert_eq!(
        runs.caret,
        Some(TextPosition {
            node: ids::run(PANE, 0, 0),
            character_index: 5
        }),
        "on the line break, as at the end of any line"
    );
    let blank = read("ab", 10, Some(Caret { row: 1, column: 0 }));
    assert_eq!(values(&blank), ["ab\n", "\n"], "a blank caret row is kept");
    assert_eq!(
        blank.caret.map(|caret| (caret.node, caret.character_index)),
        Some((ids::run(PANE, 1, 0), 0))
    );
}

#[test]
fn the_caret_on_either_half_of_a_wide_character_is_on_that_character() {
    for column in [1, 2] {
        let runs = read("a日b", 10, Some(Caret { row: 0, column }));
        assert_eq!(runs.caret.map(|caret| caret.character_index), Some(1));
    }
    let past = read("a日b", 10, Some(Caret { row: 0, column: 3 }));
    assert_eq!(past.caret.map(|caret| caret.character_index), Some(2));
}

#[test]
fn the_caret_past_a_long_row_lands_in_its_last_run() {
    let long = "x".repeat(300);
    let runs = read(
        &long,
        300,
        Some(Caret {
            row: 0,
            column: 299,
        }),
    );
    assert_eq!(
        runs.caret,
        Some(TextPosition {
            node: ids::run(PANE, 0, 1),
            character_index: 299 - RUN_CHARACTERS
        })
    );
}

#[test]
fn words_start_after_spaces_and_where_punctuation_follows_a_word() {
    let runs = read("ls -la src/lib.rs", 30, None);
    let run = node(&runs, ids::run(PANE, 0, 0));
    assert_eq!(run.word_starts(), &[0, 3, 7, 10, 14]);
    let wrapped = read("abc de", 4, None);
    assert_eq!(values(&wrapped), ["abc ", "de\n"]);
    assert_eq!(
        node(&wrapped, ids::run(PANE, 1, 0)).word_starts(),
        &[0],
        "a word after a space at the end of the row above"
    );
    let split = read("abcdef", 4, None);
    assert_eq!(
        node(&split, ids::run(PANE, 1, 0)).word_starts(),
        &[] as &[u8],
        "a word cut by the edge goes on"
    );
}

#[test]
fn a_character_with_too_many_marks_keeps_as_many_as_fit() {
    let marked = format!("a{}", "\u{301}".repeat(200));
    let runs = read(&marked, 10, None);
    let run = node(&runs, ids::run(PANE, 0, 0));
    assert_eq!(run.character_lengths(), &[255, 1]);
}

#[test]
fn the_terminal_reads_its_runs_with_the_caret_collapsed() {
    let runs = read("ab", 10, Some(Caret { row: 0, column: 1 }));
    let bounds = Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 50.0,
    };
    let node = terminal("zsh", bounds, &runs);
    assert_eq!(node.role(), Role::MultilineTextInput);
    assert!(node.is_read_only());
    assert_eq!(node.label(), Some("zsh"));
    assert_eq!(node.children(), &[ids::run(PANE, 0, 0)]);
    let caret = runs.caret.expect("a caret");
    let selection = node.text_selection().expect("a caret");
    assert_eq!((selection.anchor, selection.focus), (caret, caret));
    let none = terminal("zsh", bounds, &read("ab", 10, None));
    assert!(none.text_selection().is_none());
}

#[test]
fn a_selection_reads_from_its_first_cell_to_past_its_last() {
    let term = term(20, 4, "ab cd\r\nefgh");
    let rows = every_line(&term);
    let selected = Some((Caret { row: 0, column: 3 }, Caret { row: 1, column: 2 }));
    let runs = runs(&term, &rows, PANE, GRID, None, selected);
    let (start, end) = runs.selection.expect("both ends shown");
    assert_eq!(
        (start.node, start.character_index),
        (ids::run(PANE, 0, 0), 3)
    );
    assert_eq!((end.node, end.character_index), (ids::run(PANE, 1, 0), 2));
    let node = terminal("zsh", Rect::default(), &runs);
    let selection = node.text_selection().expect("the selection");
    assert_eq!((selection.anchor, selection.focus), (start, end));
}
