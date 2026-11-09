use super::*;

fn parsed(line: &str) -> Vec<Item> {
    parse(line.as_bytes())
        .into_iter()
        .flat_map(|record| match record {
            Record::Items(items) => items,
            Record::Result { .. } => panic!("a result: {line}"),
        })
        .collect()
}

fn result(line: &str) -> (String, Output, Vec<String>) {
    match parse(line.as_bytes()).pop() {
        Some(Record::Result {
            id, output, diff, ..
        }) => (id, output, diff),
        _ => panic!("no result: {line}"),
    }
}

fn call(line: &str) -> ToolCall {
    match parsed(line).pop() {
        Some(Item::Tool(call)) => call,
        other => panic!("not a call: {other:?}"),
    }
}

fn output(text: &str, failed: bool) -> Output {
    Output {
        text: text.into(),
        failed,
    }
}

#[test]
fn prompts_come_from_either_history_modes_events() {
    let legacy = r#"{"timestamp":"2026-08-02T10:15:04.552Z","type":"event_msg","payload":{"type":"user_message","message":"Run the tests","local_images":[],"text_elements":[]}}"#;
    let paginated = r#"{"timestamp":"2026-11-09T06:03:14.922Z","ordinal":5,"type":"event_msg","payload":{"type":"item_completed","thread_id":"t","turn_id":"u","item":{"type":"UserMessage","id":"m","content":[{"type":"text","text":"Run the tests","text_elements":[]},{"type":"local_image","path":"/tmp/a.png"}]}}}"#;
    assert_eq!(parsed(legacy), vec![Item::Prompt("Run the tests".into())]);
    assert_eq!(
        parsed(paginated),
        vec![Item::Prompt("Run the tests\n[an image]".into())]
    );
}

#[test]
fn the_user_messages_sent_to_the_model_are_left_to_the_events() {
    let sent = r#"{"timestamp":"t","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}"#;
    let developer = r#"{"timestamp":"t","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}"#;
    let duplicate = r#"{"timestamp":"t","type":"event_msg","payload":{"type":"agent_message","message":"Done.","phase":"final_answer"}}"#;
    for line in [sent, developer, duplicate] {
        assert!(parsed(line).is_empty(), "{line}");
    }
}

#[test]
fn replies_and_reasoning_summaries_read_as_they_were_written() {
    let reply = r#"{"timestamp":"t","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"All 12 tests pass."}],"phase":"final_answer"}}"#;
    let reasoning = r#"{"timestamp":"t","type":"response_item","payload":{"type":"reasoning","summary":[{"type":"summary_text","text":"**Running the tests**"},{"type":"summary_text","text":"Then fix."}],"content":null,"encrypted_content":"gAAAA"}}"#;
    let hidden = r#"{"timestamp":"t","type":"response_item","payload":{"type":"reasoning","summary":[],"content":null,"encrypted_content":"gAAAA"}}"#;
    assert_eq!(
        parsed(reply),
        vec![Item::Reply("All 12 tests pass.".into())]
    );
    assert_eq!(
        parsed(reasoning),
        vec![Item::Thinking("**Running the tests**\n\nThen fix.".into())]
    );
    assert!(
        parsed(hidden).is_empty(),
        "encrypted reasoning shows nothing"
    );
}

#[test]
fn shell_calls_show_their_command_whichever_tool_ran_it() {
    let exec = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"cargo test\\necho done\",\"workdir\":\"/w\"}","call_id":"call_1"}}"#;
    let shell = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"ls -la\"]}","call_id":"call_2"}}"#;
    let local = r#"{"timestamp":"t","type":"response_item","payload":{"type":"local_shell_call","call_id":"call_3","status":"completed","action":{"type":"exec","command":["git","status"]}}}"#;
    let exec = call(exec);
    assert_eq!(
        (exec.id.as_str(), exec.name.as_str()),
        ("call_1", "exec_command")
    );
    assert_eq!(exec.summary, "cargo test …");
    assert_eq!(exec.input, "cargo test\necho done");
    assert_eq!(exec.output, None, "still running");
    assert_eq!(call(shell).summary, "ls -la");
    assert_eq!(call(local).summary, "git status");
}

#[test]
fn an_output_is_matched_to_its_call_with_the_exit_code_its_header_gives() {
    let current = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"call_1","output":"Chunk ID: 4f1c9a\nWall time: 1.3180 seconds\nProcess exited with code 101\nOriginal token count: 9\nOutput:\nerror: 1 failed\n"}}"#;
    let freeform = r#"{"timestamp":"t","type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"call_2","output":"Exit code: 0\nWall time: 0.2 seconds\nOutput:\nSuccess. Updated the following files:\nM src/lib.rs\n"}}"#;
    let json = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"call_3","output":"{\"output\":\"denied\",\"metadata\":{\"exit_code\":1,\"duration_seconds\":0.1}}"}}"#;
    let running = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"call_4","output":"Wall time: 10.0 seconds\nProcess running with session ID 7\nOutput:\nCompiling…\n"}}"#;
    let plain = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"call_5","output":[{"type":"input_text","text":"Output:\nnot a header"}]}}"#;
    assert_eq!(
        result(current),
        ("call_1".into(), output("error: 1 failed", true), Vec::new())
    );
    assert_eq!(
        result(freeform).1,
        output("Success. Updated the following files:\nM src/lib.rs", false)
    );
    assert_eq!(result(json).1, output("denied", true));
    assert_eq!(result(running).1, output("Compiling…", false));
    assert_eq!(result(plain).1, output("Output:\nnot a header", false));
}

#[test]
fn a_patch_names_its_files_and_shows_its_hunks() {
    let patch = r#"{"timestamp":"t","type":"response_item","payload":{"type":"custom_tool_call","call_id":"call_9","name":"apply_patch","input":"*** Begin Patch\n*** Update File: src/lib.rs\n@@ fn main\n-a\n+b\n*** Add File: src/new.rs\n+pub fn new() {}\n*** End Patch"}}"#;
    let call = call(patch);
    assert_eq!(call.name, "apply_patch");
    assert_eq!(call.summary, "src/lib.rs and 1 more");
    assert_eq!(
        call.diff,
        vec![
            "@@ src/lib.rs",
            "@@ fn main",
            "-a",
            "+b",
            "@@ src/new.rs",
            "+pub fn new() {}"
        ]
    );
}

#[test]
fn a_plan_reads_as_its_steps() {
    let plan = r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"update_plan","arguments":"{\"plan\":[{\"step\":\"Read\",\"status\":\"completed\"},{\"step\":\"Fix\",\"status\":\"in_progress\"},{\"step\":\"Test\",\"status\":\"pending\"}]}","call_id":"call_p"}}"#;
    let call = call(plan);
    assert_eq!(call.summary, "1 of 3 done");
    assert_eq!(call.input, "☑ Read\n▶ Fix\n☐ Test");
}

#[test]
fn interruptions_rollbacks_and_compaction_are_noted() {
    let aborted = r#"{"timestamp":"t","type":"event_msg","payload":{"type":"turn_aborted","turn_id":"u","reason":"interrupted"}}"#;
    let replaced = r#"{"timestamp":"t","type":"event_msg","payload":{"type":"turn_aborted","turn_id":"u","reason":"replaced"}}"#;
    let rolled = r#"{"timestamp":"t","type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":2}}"#;
    let compacted = r#"{"timestamp":"t","type":"compacted","payload":{"message":"summary"}}"#;
    assert_eq!(parsed(aborted), vec![Item::Note("Interrupted.".into())]);
    assert_eq!(
        parsed(replaced),
        vec![Item::Note("The turn ended: replaced.".into())]
    );
    assert_eq!(
        parsed(rolled),
        vec![Item::Note("Rolled back the last 2 turns.".into())]
    );
    assert_eq!(
        parsed(compacted),
        vec![Item::Note("The conversation was compacted.".into())]
    );
}

#[test]
fn metadata_and_broken_lines_add_nothing() {
    for line in [
        r#"{"timestamp":"t","ordinal":0,"type":"session_meta","payload":{"id":"x","cwd":"/w"}}"#,
        r#"{"timestamp":"t","type":"turn_context","payload":{"cwd":"/w","model":"m"}}"#,
        r#"{"timestamp":"t","type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        "{not json",
        r#"{"type":"message","role":"user"}"#,
    ] {
        assert!(parse(line.as_bytes()).is_empty(), "{line}");
    }
}
