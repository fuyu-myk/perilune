use std::io::Write;

use super::*;

const PROMPT: &str =
    r#"{"parentUuid":null,"type":"user","message":{"role":"user","content":"Fix the parser"}}"#;
const REPLY: &str = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Look first."},{"type":"text","text":"Running the tests."}]}}"#;
const BASH: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test\necho done","description":"Run tests"}}]}}"#;
const BASH_RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"error: 1 failed","is_error":true}]},"toolUseResult":{"stdout":"","stderr":"error: 1 failed"}}"#;
const EDIT: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"/w/src/lib.rs","old_string":"a","new_string":"b"}}]}}"#;
const EDIT_RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"ok"}]}]},"toolUseResult":{"structuredPatch":[{"oldStart":3,"oldLines":1,"newStart":3,"newLines":2,"lines":[" x","-a","+b","+c"]}]}}"#;
const AGENT: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Agent","input":{"description":"Review it","subagent_type":"rust-reviewer","prompt":"Review the diff"}}]}}"#;
const AGENT_RESULT: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","content":"launched"}]},"toolUseResult":{"agentId":"a9f","status":"async_launched"}}"#;

fn lines(lines: &[&str]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn fed(text: &str) -> Transcript {
    let mut transcript =
        Transcript::new(PathBuf::from("unused"), Format::Claude { sidechain: false });
    transcript.feed(text.as_bytes());
    transcript
}

fn call(item: &Item) -> &ToolCall {
    match item {
        Item::Tool(call) => call,
        other => panic!("not a tool call: {other:?}"),
    }
}

#[test]
fn prompts_replies_and_thinking_are_read_in_order() {
    let transcript = fed(&lines(&[PROMPT, REPLY]));
    assert_eq!(
        transcript.items(),
        [
            Item::Prompt("Fix the parser".into()),
            Item::Thinking("Look first.".into()),
            Item::Reply("Running the tests.".into()),
        ]
    );
}

#[test]
fn commands_get_their_output_once_it_comes() {
    let mut transcript = fed(&lines(&[BASH]));
    let running = call(&transcript.items()[0]);
    assert_eq!(running.summary, "cargo test …");
    assert_eq!(running.input, "cargo test\necho done");
    assert_eq!(running.output, None);
    transcript.feed(lines(&[BASH_RESULT]).as_bytes());
    assert_eq!(
        call(&transcript.items()[0]).output,
        Some(Output {
            text: "error: 1 failed".into(),
            failed: true,
        })
    );
}

#[test]
fn edits_show_the_patch_the_harness_made() {
    let mut transcript = fed(&lines(&[EDIT]));
    assert_eq!(call(&transcript.items()[0]).diff, ["-a", "+b"]);
    transcript.feed(lines(&[EDIT_RESULT]).as_bytes());
    let edit = call(&transcript.items()[0]);
    assert_eq!(edit.summary, "/w/src/lib.rs");
    assert_eq!(edit.diff, ["@@ -3,1 +3,2 @@", " x", "-a", "+b", "+c"]);
    assert_eq!(
        edit.output.as_ref().map(|out| out.text.as_str()),
        Some("ok")
    );
}

#[test]
fn agent_calls_name_the_subagent_they_started() {
    let transcript = fed(&lines(&[AGENT, AGENT_RESULT]));
    let agent = call(&transcript.items()[0]);
    assert_eq!(agent.summary, "rust-reviewer: Review it");
    assert_eq!(agent.input, "Review the diff");
    assert_eq!(agent.agent.as_deref(), Some("a9f"));
}

#[test]
fn harness_messages_become_notes_and_commands() {
    let text = lines(&[
        r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        r#"{"type":"user","message":{"content":"<command-name>/model</command-name>\n<command-args>opus</command-args>"}}"#,
        r#"{"type":"user","isMeta":true,"message":{"content":"Caveat: hidden"}}"#,
        r#"{"type":"user","message":{"content":"<system-reminder>hidden</system-reminder>"}}"#,
        r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"also check docs","commandMode":"prompt"}}"#,
        r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted"}"#,
    ]);
    assert_eq!(
        fed(&text).items(),
        [
            Item::Note("Interrupted.".into()),
            Item::Prompt("/model opus".into()),
            Item::Prompt("also check docs".into()),
            Item::Note("The conversation was compacted.".into()),
        ]
    );
}

#[test]
fn side_chains_and_bookkeeping_are_left_out() {
    let text = lines(&[
        r#"{"type":"user","isSidechain":true,"message":{"content":"a subagent's prompt"}}"#,
        r#"{"type":"api-request-blob","message":{"content":"Fix the parser"}}"#,
        r#"{"type":"attachment","attachment":{"type":"hook_success","content":"x"}}"#,
        "not json",
        PROMPT,
    ]);
    assert_eq!(fed(&text).items(), [Item::Prompt("Fix the parser".into())]);
    let mut own = Transcript::new(PathBuf::from("unused"), Format::Claude { sidechain: true });
    own.feed(
        lines(&[r#"{"type":"user","isSidechain":true,"message":{"content":"do it"}}"#]).as_bytes(),
    );
    assert_eq!(own.items(), [Item::Prompt("do it".into())]);
}

#[test]
fn a_line_split_across_reads_waits_for_its_end() {
    let text = lines(&[PROMPT]);
    let (first, second) = text.split_at(30);
    let mut transcript = fed(first);
    assert!(transcript.items().is_empty());
    transcript.feed(second.as_bytes());
    assert_eq!(transcript.items().len(), 1);
}

#[test]
fn the_file_is_followed_and_read_again_when_replaced() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("s.jsonl");
    std::fs::write(&path, lines(&[PROMPT])).expect("a transcript");
    let mut transcript = Transcript::new(path.clone(), Format::Claude { sidechain: false });
    assert!(transcript.refresh().expect("a read"));
    assert!(!transcript.refresh().expect("a read"), "nothing new");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("the transcript");
    file.write_all(lines(&[REPLY]).as_bytes())
        .expect("an append");
    assert!(transcript.refresh().expect("a read"));
    assert_eq!(transcript.items().len(), 3);
    let generation = transcript.generation;
    std::fs::write(&path, lines(&[BASH])).expect("a shorter transcript");
    assert!(transcript.refresh().expect("a read"));
    assert_eq!(transcript.generation, generation + 1);
    assert_eq!(transcript.items().len(), 1);
    assert!(matches!(transcript.items()[0], Item::Tool(_)));
}

#[test]
fn long_transcripts_are_read_from_near_their_end() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("s.jsonl");
    let filler = lines(&[r#"{"type":"last-prompt","lastPrompt":"x"}"#]);
    let mut text = filler.repeat(usize::try_from(TAIL_BYTES).expect("small") / filler.len() + 10);
    text.push_str(&lines(&[PROMPT]));
    std::fs::write(&path, text).expect("a transcript");
    let mut transcript = Transcript::new(path, Format::Claude { sidechain: false });
    assert!(transcript.refresh().expect("a read"));
    assert!(transcript.cut);
    assert_eq!(transcript.items(), [Item::Prompt("Fix the parser".into())]);
}

#[test]
fn old_items_are_dropped_past_the_limit_and_results_still_land() {
    let mut text = lines(&[BASH]);
    text.push_str(&lines(&[PROMPT]).repeat(MAX_ITEMS));
    let mut transcript = fed(&text);
    assert_eq!(transcript.items().len(), MAX_ITEMS);
    assert_eq!(transcript.dropped(), 1);
    transcript.feed(lines(&[BASH_RESULT]).as_bytes());
    assert!(
        transcript
            .items()
            .iter()
            .all(|item| matches!(item, Item::Prompt(_)))
    );
}

#[test]
fn a_gemini_chat_is_followed_through_edits_to_earlier_messages() {
    let prompt = r#"{"id":"u1","type":"user","content":[{"text":"Count the files"}]}"#;
    let reply = r#"{"id":"g1","type":"gemini","content":"Counting."}"#;
    let mut transcript = Transcript::new(PathBuf::from("unused"), Format::Gemini);
    let first = lines(&[prompt, reply]);
    let (head, rest) = first.split_at(first.len() - 5);
    transcript.feed(head.as_bytes());
    assert_eq!(transcript.items(), [Item::Prompt("Count the files".into())]);
    transcript.feed(rest.as_bytes());
    assert_eq!(transcript.items().len(), 2, "the reply arrived whole");
    let (version, generation) = (transcript.version, transcript.generation);
    transcript.feed(lines(&[r#"{"$set":{"lastUpdated":"2026-11-09T14:05:40Z"}}"#]).as_bytes());
    assert_eq!(transcript.version, version, "metadata changes nothing");
    transcript.feed(lines(&[r#"{"id":"g1","type":"gemini","content":"Counted: 42."}"#]).as_bytes());
    assert_eq!(transcript.items()[1], Item::Reply("Counted: 42.".into()));
    assert_eq!(
        transcript.generation, generation,
        "an edit in place keeps indexes"
    );
    transcript.feed(lines(&[r#"{"$rewindTo":"g1"}"#]).as_bytes());
    assert_eq!(transcript.items(), [Item::Prompt("Count the files".into())]);
    assert_eq!(
        transcript.generation,
        generation + 1,
        "a rewind moves items"
    );
}

#[test]
fn a_codex_call_gets_its_output_when_it_arrives() {
    let call = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"cargo test\"}","call_id":"call_1"}}"#;
    let output = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"call_1","output":"Wall time: 1.0 seconds\nProcess exited with code 0\nOutput:\nok\n"}}"#;
    let mut transcript = Transcript::new(PathBuf::from("unused"), Format::Codex);
    transcript.feed(lines(&[call]).as_bytes());
    let Some(Item::Tool(running)) = transcript.items().last() else {
        panic!("no call");
    };
    assert_eq!(running.output, None);
    transcript.feed(lines(&[output]).as_bytes());
    let Some(Item::Tool(done)) = transcript.items().last() else {
        panic!("no call");
    };
    assert_eq!(
        done.output,
        Some(Output {
            text: "ok".into(),
            failed: false
        })
    );
}

#[test]
fn calls_without_ids_never_take_another_calls_result() {
    let call = |command: &str| {
        format!(
            r#"{{"timestamp":"t","type":"response_item","payload":{{"type":"function_call","name":"exec_command","arguments":"{{\"cmd\":\"{command}\"}}","call_id":""}}}}"#
        )
    };
    let output = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"","output":"stray"}}"#;
    let mut transcript = Transcript::new(PathBuf::from("unused"), Format::Codex);
    transcript.feed(lines(&[&call("first"), &call("second"), output]).as_bytes());
    let outputs: Vec<_> = transcript
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Tool(call) => Some(call.output.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(outputs, [None, None]);
}
