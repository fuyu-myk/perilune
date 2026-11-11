//! A screen reader's view of a pane: the runs go through AccessKit's own consumer, the
//! code platform adapters read trees with, and are read back by line, word and character.

use accesskit::{Node, Rect, Role};
use accesskit_consumer::{TextPosition as Position, Tree};
use perilune_a11y::diff::TreeCache;
use perilune_a11y::ids;
use perilune_a11y::text::{self, Caret, Drawn, Grid};
use perilune_term::TermSize;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::VoidListener;
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

const PANE: u64 = 1;
const GRID: Grid = Grid {
    x: 0.0,
    y: 28.0,
    cell_width: 8.0,
    cell_height: 16.0,
};

fn tree(output: &str, columns: usize, caret: Option<Caret>) -> Tree {
    let mut term = Term::new(Config::default(), &TermSize::new(columns, 6), VoidListener);
    let mut parser: Processor<StdSyncHandler> = Processor::new();
    parser.advance(&mut term, output.as_bytes());
    let rows: Vec<Drawn> = (0..term.screen_lines())
        .map(|line| Drawn::Line(Line(line as i32)))
        .collect();
    let runs = text::runs(&term, &rows, PANE, GRID, caret, None);
    let bounds = Rect {
        x0: 0.0,
        y0: 28.0,
        x1: 400.0,
        y1: 92.0,
    };
    let terminal = text::terminal("zsh", bounds, &runs);
    let mut window = Node::new(Role::Window);
    window.set_children([ids::terminal(PANE)]);
    let mut nodes = vec![(ids::WINDOW, window), (ids::terminal(PANE), terminal)];
    nodes.extend(runs.nodes);
    let update = TreeCache::default().update(ids::WINDOW, ids::terminal(PANE), nodes);
    Tree::new(update, true)
}

/// The text from `from` up to wherever `step` takes it, each step in turn to the end.
fn pieces<'a>(from: Position<'a>, step: impl Fn(&Position<'a>) -> Position<'a>) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut at = from;
    while !at.is_document_end() {
        let next = step(&at);
        let mut range = at.to_degenerate_range();
        range.set_end(next);
        pieces.push(range.text());
        at = next;
    }
    pieces
}

#[test]
fn focus_lands_on_the_terminal_which_reads_as_text() {
    let tree = tree("ab\r\ncd", 10, None);
    let terminal = tree.state().focus().expect("something has focus");
    assert_eq!(terminal.role(), Role::MultilineTextInput);
    assert!(terminal.is_read_only());
    assert_eq!(
        terminal.value(),
        None,
        "focus reads its name, not all its text"
    );
    assert_eq!(terminal.label().as_deref(), Some("zsh"));
    assert!(terminal.supports_text_ranges());
    assert_eq!(terminal.document_range().text(), "ab\ncd\n");
}

#[test]
fn lines_step_a_row_at_a_time_and_a_wrapped_row_stays_one_paragraph() {
    let tree = tree(
        "$ echo hi\r\nhi there\r\n$ ",
        6,
        Some(Caret { row: 4, column: 2 }),
    );
    let terminal = tree.state().focus().expect("the terminal");
    let lines = pieces(terminal.document_start(), |at| at.forward_to_line_end());
    assert_eq!(lines, ["$ echo", " hi\n", "hi the", "re\n", "$ \n"]);
    let paragraphs = pieces(terminal.document_start(), |at| {
        at.forward_to_paragraph_end()
    });
    assert_eq!(paragraphs, ["$ echo hi\n", "hi there\n", "$ \n"]);
}

#[test]
fn words_step_after_spaces_and_where_punctuation_follows_a_word() {
    let tree = tree("ls -la src/lib.rs", 30, None);
    let terminal = tree.state().focus().expect("the terminal");
    let words = pieces(terminal.document_start(), |at| at.forward_to_word_start());
    assert_eq!(words, ["ls ", "-la ", "src", "/lib", ".rs\n"]);
}

#[test]
fn characters_step_whole_wide_and_accented_characters() {
    let tree = tree("日e\u{301}x", 10, None);
    let terminal = tree.state().focus().expect("the terminal");
    let characters = pieces(terminal.document_start(), |at| {
        at.forward_to_character_end()
    });
    assert_eq!(characters, ["日", "e\u{301}", "x", "\n"]);
}

#[test]
fn a_long_row_reads_as_one_line_across_its_runs() {
    let long = "word ".repeat(80);
    let tree = tree(&long, 400, None);
    let terminal = tree.state().focus().expect("the terminal");
    let lines = pieces(terminal.document_start(), |at| at.forward_to_line_end());
    assert_eq!(lines, [format!("{}\n", long.trim_end())]);
    let words = pieces(terminal.document_start(), |at| at.forward_to_word_start());
    assert_eq!(words.len(), 80, "no word starts where a run does");
}

#[test]
fn the_caret_sits_at_the_cursor_on_its_line() {
    let tree = tree(
        "$ ls\r\nfile\r\n$ ab",
        20,
        Some(Caret { row: 2, column: 3 }),
    );
    let terminal = tree.state().focus().expect("the terminal");
    let caret = terminal.text_selection_focus().expect("a caret");
    assert_eq!(caret.to_line_index(), 2);
    let mut range = caret.to_degenerate_range();
    range.set_end(caret.forward_to_character_end());
    assert_eq!(range.text(), "b");
    let selection = terminal.text_selection().expect("a selection");
    assert!(selection.is_degenerate(), "a caret selects nothing");
}
