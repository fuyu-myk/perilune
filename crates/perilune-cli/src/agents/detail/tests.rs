use perilune_client::chat::{Format, ToolCall};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

fn prompts(count: usize) -> Detail {
    let mut detail = Detail::new(
        Some((PathBuf::from("unused"), Format::Claude { sidechain: false })),
        false,
    );
    let lines: String = (0..count)
        .map(|n| format!(r#"{{"type":"user","message":{{"content":"prompt {n}"}}}}"#) + "\n")
        .collect();
    if let Some(transcript) = detail.transcript.as_mut() {
        transcript.feed(lines.as_bytes());
    }
    detail
}

fn header() -> Header {
    Header {
        dot: Span::raw("●"),
        title: "claude · parser".into(),
        time: "active".into(),
        about: "~/work".into(),
        actions: vec![Action::Interrupt],
        tabs: vec![Tab::Chat],
        back: false,
    }
}

fn none(_: &ToolCall) -> Option<String> {
    None
}

/// The pane drawn `height` rows tall; returns the text of each row and the hits.
fn drawn(detail: &mut Detail, height: u16) -> (Vec<String>, Hits) {
    let header = header();
    let look = DetailLook {
        header: &header,
        focused: true,
        pulse: true,
        subagent_of: &none,
        empty: "nothing",
        cwd: None,
    };
    let mut terminal = Terminal::new(TestBackend::new(40, height)).expect("a test terminal");
    let mut hits = Hits::default();
    terminal
        .draw(|frame| draw(frame, frame.area(), detail, &look, &mut hits))
        .expect("drawing into memory");
    let buffer = terminal.backend().buffer();
    let rows = (0..height)
        .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    (rows, hits)
}

#[test]
fn the_end_stays_in_view_while_following() {
    let mut detail = prompts(20);
    let (rows, hits) = drawn(&mut detail, 10);
    assert!(
        rows[9].contains("prompt 19") || rows[8].contains("prompt 19"),
        "{rows:#?}"
    );
    assert!(hits.blocks.iter().all(|(_, item)| *item >= 17));
}

#[test]
fn scrolling_up_stops_following_and_the_bottom_resumes_it() {
    let mut detail = prompts(20);
    drawn(&mut detail, 10);
    detail.scroll_by(-5);
    assert!(!detail.follow);
    let (rows, _) = drawn(&mut detail, 10);
    assert!(
        !rows.iter().any(|row| row.contains("prompt 19")),
        "{rows:#?}"
    );
    detail.scroll_by(100);
    assert!(detail.follow);
}

#[test]
fn moving_the_cursor_brings_its_item_into_view() {
    let mut detail = prompts(20);
    drawn(&mut detail, 10);
    detail.go_top();
    let (rows, _) = drawn(&mut detail, 10);
    assert!(
        rows.iter().any(|row| row.contains("▎› prompt 0")),
        "{rows:#?}"
    );
    detail.move_cursor(5);
    let (rows, _) = drawn(&mut detail, 10);
    assert!(
        rows.iter().any(|row| row.contains("▎› prompt 5")),
        "{rows:#?}"
    );
    detail.move_cursor(100);
    assert!(detail.follow, "the last item follows the end again");
    assert_eq!(detail.cursor, None, "and the cursor with it");
}

#[test]
fn toggling_expands_and_folds_an_item() {
    let mut detail = prompts(3);
    detail.toggle(1);
    assert!(detail.expanded.contains(&1));
    assert_eq!(detail.cursor, Some(1));
    detail.toggle(1);
    assert!(!detail.expanded.contains(&1));
}

#[test]
fn clicks_on_the_chat_find_their_item_and_buttons_their_action() {
    let mut detail = prompts(2);
    let (_, hits) = drawn(&mut detail, 12);
    let items: Vec<usize> = hits.blocks.iter().map(|(_, item)| *item).collect();
    assert!(items.contains(&0) && items.contains(&1), "{items:?}");
    assert_eq!(hits.actions.len(), 1);
    assert_eq!(hits.actions[0].1, Action::Interrupt);
}

#[test]
fn a_transcript_read_again_from_the_start_forgets_old_positions() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("s.jsonl");
    let prompt =
        |text: &str| format!(r#"{{"type":"user","message":{{"content":"{text}"}}}}"#) + "\n";
    std::fs::write(&path, prompt("one") + &prompt("two")).expect("a transcript");
    let mut detail = Detail::new(
        Some((path.clone(), Format::Claude { sidechain: false })),
        false,
    );
    let refresh = |detail: &mut Detail| {
        detail
            .transcript
            .as_mut()
            .map(|transcript| transcript.refresh().expect("a read"))
    };
    refresh(&mut detail);
    drawn(&mut detail, 10);
    detail.toggle(1);
    std::fs::write(&path, prompt("new")).expect("a replaced transcript");
    refresh(&mut detail);
    let (rows, _) = drawn(&mut detail, 10);
    assert!(detail.expanded.is_empty());
    assert!(detail.follow);
    assert!(rows.iter().any(|row| row.contains("› new")), "{rows:#?}");
}

#[test]
fn without_a_conversation_the_chat_says_so() {
    let mut detail = Detail::new(None, false);
    let (rows, _) = drawn(&mut detail, 8);
    assert!(rows.iter().any(|row| row.contains("nothing")), "{rows:#?}");
}
