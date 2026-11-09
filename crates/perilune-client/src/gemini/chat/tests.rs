use super::*;

const META: &str = r#"{"sessionId":"3f2b9c1e-7a4d-4e8b-9c2a-5d6e7f8a9b0c","projectHash":"26bc","startTime":"2026-11-09T14:05:11.204Z","lastUpdated":"2026-11-09T14:05:11.204Z","kind":"main"}"#;
const CONTEXT: &str = r#"{"id":"d04923d38bb0f6017037e74183378ef4","timestamp":"2026-11-09T14:05:11.230Z","type":"user","content":[{"text":"<session_context>\nThis is the Gemini CLI.\n</session_context>"}]}"#;
const SET: &str = r#"{"$set":{"lastUpdated":"2026-11-09T14:05:40.119Z"}}"#;
const PROMPT: &str = r#"{"id":"u1","timestamp":"2026-11-09T14:05:40.118Z","type":"user","content":[{"text":"How many TypeScript files are in src?"}]}"#;
const REPLY: &str = r#"{"id":"g1","timestamp":"2026-11-09T14:05:44.902Z","type":"gemini","content":"I'll count them with a shell command.","thoughts":[{"subject":"Counting source files","description":"A find piped to wc -l is quickest.","timestamp":"2026-11-09T14:05:44.900Z"}],"tokens":null,"model":"gemini-3-pro-preview"}"#;
const REPLY_WITH_CALL: &str = r#"{"id":"g1","timestamp":"2026-11-09T14:05:44.902Z","type":"gemini","content":"I'll count them with a shell command.","thoughts":[{"subject":"Counting source files","description":"A find piped to wc -l is quickest.","timestamp":"2026-11-09T14:05:44.900Z"}],"model":"gemini-3-pro-preview","toolCalls":[{"id":"run_shell_command__1","name":"run_shell_command","args":{"command":"find src -name '*.ts' | wc -l","description":"Count TypeScript files"},"result":[{"functionResponse":{"id":"run_shell_command__1","name":"run_shell_command","response":{"output":"<untrusted_context>\nOutput: 42\nProcess Group PGID: 51234\n</untrusted_context>"}}}],"status":"success","timestamp":"2026-11-09T14:05:47.310Z","description":"find src -name '*.ts' | wc -l","displayName":"Shell"}]}"#;
const RESPONSES: &str = r#"{"id":"u2","timestamp":"2026-11-09T14:05:47.322Z","type":"user","content":[{"functionResponse":{"id":"run_shell_command__1","name":"run_shell_command","response":{"output":"42"}}}]}"#;
const ANSWER: &str = r#"{"id":"g2","timestamp":"2026-11-09T14:05:50.011Z","type":"gemini","content":"There are 42 TypeScript files under `src`.","thoughts":[],"model":"gemini-3-pro-preview"}"#;
const ERROR: &str = r#"{"id":"e1","timestamp":"2026-11-09T14:06:31.777Z","type":"error","content":"[API Error: Quota exceeded for this model.]"}"#;

fn replayed(lines: &[&str]) -> Chat {
    let mut chat = Chat::default();
    for line in lines {
        chat.apply(line.as_bytes());
    }
    chat
}

fn shell(output: &str, failed: bool) -> Item {
    Item::Tool(ToolCall {
        id: "run_shell_command__1".into(),
        name: "Shell".into(),
        summary: "find src -name '*.ts' | wc -l".into(),
        input: String::new(),
        diff: Vec::new(),
        output: Some(Output {
            text: output.into(),
            failed,
        }),
        agent: None,
    })
}

#[test]
fn a_conversation_reads_as_prompts_thinking_replies_and_calls() {
    let chat = replayed(&[
        META,
        CONTEXT,
        SET,
        PROMPT,
        SET,
        REPLY,
        SET,
        REPLY_WITH_CALL,
        RESPONSES,
        ANSWER,
        ERROR,
        r#"{"$set":{"summary":"Count TypeScript files"}}"#,
    ]);
    assert_eq!(
        chat.items(),
        vec![
            Item::Prompt("How many TypeScript files are in src?".into()),
            Item::Thinking("Counting source files\nA find piped to wc -l is quickest.".into()),
            Item::Reply("I'll count them with a shell command.".into()),
            shell("42", false),
            Item::Reply("There are 42 TypeScript files under `src`.".into()),
            Item::Note("[API Error: Quota exceeded for this model.]".into()),
        ]
    );
}

#[test]
fn a_message_sent_again_keeps_its_place() {
    let mut chat = replayed(&[PROMPT, REPLY, ANSWER]);
    assert_eq!(
        chat.apply(REPLY_WITH_CALL.as_bytes()),
        Change::Restructured,
        "its new call moves the items after it"
    );
    let items = chat.items();
    assert_eq!(items[3], shell("42", false), "{items:#?}");
    assert_eq!(
        items[4],
        Item::Reply("There are 42 TypeScript files under `src`.".into())
    );
}

#[test]
fn rewinding_drops_the_message_and_everything_after_it() {
    let mut chat = replayed(&[PROMPT, REPLY, ANSWER]);
    assert_eq!(chat.apply(br#"{"$rewindTo":"g1"}"#), Change::Restructured);
    assert_eq!(
        chat.items(),
        vec![Item::Prompt("How many TypeScript files are in src?".into())]
    );
    assert_eq!(
        chat.apply(br#"{"$rewindTo":"unknown"}"#),
        Change::Restructured
    );
    assert!(chat.items().is_empty(), "an unknown id clears the chat");
}

#[test]
fn patches_change_removes_and_reorders_messages() {
    let mut chat = replayed(&[PROMPT, REPLY, ANSWER]);
    let patch = br#"{"$patch":{"updates":[{"id":"g2","content":"Forty-two."}],"removeIds":["g1"],"orderIds":["u1"]}}"#;
    assert_eq!(chat.apply(patch), Change::Restructured);
    assert_eq!(
        chat.items(),
        vec![
            Item::Reply("Forty-two.".into()),
            Item::Prompt("How many TypeScript files are in src?".into()),
        ]
    );
}

#[test]
fn a_patched_result_reaches_its_call() {
    let mut chat = replayed(&[REPLY_WITH_CALL]);
    let patch = br#"{"$patch":{"id":"g1","toolCalls":[{"id":"run_shell_command__1","result":[{"functionResponse":{"id":"run_shell_command__1","response":{"output":"[masked]"}}}]}]}}"#;
    assert_eq!(chat.apply(patch), Change::Updated);
    assert_eq!(chat.items().last(), Some(&shell("[masked]", false)));
}

#[test]
fn a_full_snapshot_replaces_the_messages() {
    let mut chat = replayed(&[PROMPT, REPLY]);
    let snapshot = format!(r#"{{"$set":{{"messages":[{ANSWER}]}}}}"#);
    assert_eq!(chat.apply(snapshot.as_bytes()), Change::Restructured);
    assert_eq!(
        chat.items(),
        vec![Item::Reply(
            "There are 42 TypeScript files under `src`.".into()
        )]
    );
}

#[test]
fn metadata_and_broken_lines_change_nothing() {
    let mut chat = Chat::default();
    for line in [META, SET, "{not json", "[]", r#"{"id":7}"#] {
        assert_eq!(chat.apply(line.as_bytes()), Change::Unchanged, "{line}");
    }
    assert!(chat.items().is_empty());
}

#[test]
fn failed_commands_and_errors_show_as_failures() {
    let call = |status: &str, response: &str| {
        format!(
            r#"{{"id":"g1","type":"gemini","content":"","toolCalls":[{{"id":"c1","name":"run_shell_command","args":{{"command":"make\nmake test"}},"result":[{{"functionResponse":{{"id":"c1","response":{response}}}}}],"status":"{status}","displayName":"Shell"}}]}}"#
        )
    };
    let tool = |line: &str| match replayed(&[line]).items().pop() {
        Some(Item::Tool(call)) => call,
        other => panic!("not a call: {other:?}"),
    };
    let exited = tool(&call(
        "success",
        r#"{"output":"<untrusted_context>\nOutput: no rule\nExit Code: 2\nProcess Group PGID: 9\n</untrusted_context>"}"#,
    ));
    assert_eq!(exited.summary, "make …");
    assert_eq!(exited.input, "make\nmake test");
    assert_eq!(
        exited.output,
        Some(Output {
            text: "no rule\nExit Code: 2".into(),
            failed: true
        })
    );
    let errored = tool(&call("error", r#"{"error":"Command was denied."}"#));
    assert_eq!(
        errored.output,
        Some(Output {
            text: "Command was denied.".into(),
            failed: true
        })
    );
    let cancelled = tool(&call("cancelled", "{}"));
    assert_eq!(
        cancelled.output,
        Some(Output {
            text: "Cancelled.".into(),
            failed: true
        })
    );
}

#[test]
fn an_edit_shows_its_diff_and_other_tools_their_description() {
    let edit = r#"{"id":"g1","type":"gemini","content":"","toolCalls":[{"id":"c1","name":"replace","args":{"file_path":"/w/src/lib.rs","old_string":"a","new_string":"b"},"result":[{"functionResponse":{"id":"c1","response":{"output":"Edited."}}}],"status":"success","resultDisplay":{"fileDiff":"Index: lib.rs\n===\n--- lib.rs\tCurrent\n+++ lib.rs\tProposed\n@@ -1,1 +1,1 @@\n-a\n+b\n","fileName":"lib.rs"},"description":"src/lib.rs: a => b","displayName":"Edit"}]}"#;
    let Some(Item::Tool(call)) = replayed(&[edit]).items().pop() else {
        panic!("no call");
    };
    assert_eq!(call.name, "Edit");
    assert_eq!(call.summary, "src/lib.rs: a => b");
    assert_eq!(call.diff, vec!["@@ -1,1 +1,1 @@", "-a", "+b"]);
}

#[test]
fn typed_text_wins_over_the_expanded_prompt_and_tool_responses_are_skipped() {
    let typed = r#"{"id":"u1","type":"user","content":[{"text":"Explain @src/lib.rs\n--- lib.rs ---\nfn main() {}"}],"displayContent":"Explain @src/lib.rs"}"#;
    assert_eq!(
        replayed(&[typed, RESPONSES]).items(),
        vec![Item::Prompt("Explain @src/lib.rs".into())]
    );
}

#[test]
fn the_last_message_growing_moves_nothing() {
    let mut chat = replayed(&[PROMPT, REPLY]);
    assert_eq!(chat.apply(REPLY_WITH_CALL.as_bytes()), Change::Updated);
    let same_size = REPLY_WITH_CALL.replace("I'll count them", "I will count them");
    assert_eq!(chat.apply(same_size.as_bytes()), Change::Updated);
}

#[test]
fn an_id_listed_twice_in_a_new_order_shows_once() {
    let mut chat = replayed(&[PROMPT, ANSWER]);
    chat.apply(br#"{"$patch":{"orderIds":["u1","u1"]}}"#);
    assert_eq!(chat.items().len(), 2);
}

#[test]
fn only_the_latest_messages_are_kept() {
    let mut chat = Chat::default();
    for index in 0..=MAX_MESSAGES {
        let line = format!(r#"{{"id":"m{index}","type":"info","content":"note {index}"}}"#);
        chat.apply(line.as_bytes());
    }
    let items = chat.items();
    assert_eq!(items.len(), MAX_MESSAGES);
    assert_eq!(items[0], Item::Note("note 1".into()), "the first went");
}
