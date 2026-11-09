//! One line of a Codex session file read as the items it adds, or the tool result it
//! carries. Prompts come from the events, which hold what was typed; replies, reasoning
//! and tool calls from the model's own items, which every version writes.

use serde_json::Value;

use crate::chat::{
    Item, Output, Record, ToolCall, cap, clip, first_line, non_empty, str_of, text_of,
};

const MAX_DIFF_LINES: usize = 2000;
/// Lines that can come before an output's `Output:` line, saying how the command went.
const HEADER: [&str; 7] = [
    "Chunk ID:",
    "Wall time:",
    "Process exited with code ",
    "Process running with session ID ",
    "Original token count:",
    "Exit code: ",
    "Total output lines:",
];

pub(crate) fn parse(line: &[u8]) -> Vec<Record> {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    let payload = value.get("payload").unwrap_or(&Value::Null);
    let items = match str_of(&value, "type") {
        "response_item" => return response(payload),
        "event_msg" => event(payload),
        "compacted" => vec![Item::Note("The conversation was compacted.".into())],
        _ => Vec::new(),
    };
    if items.is_empty() {
        Vec::new()
    } else {
        vec![Record::Items(items)]
    }
}

fn response(payload: &Value) -> Vec<Record> {
    let item = match str_of(payload, "type") {
        "message" if str_of(payload, "role") == "assistant" => {
            let text = payload.get("content").map(text_of).unwrap_or_default();
            non_empty(&text).map(Item::Reply)
        }
        "reasoning" => {
            let summary: Vec<&str> = payload
                .get("summary")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|part| str_of(part, "text"))
                .collect();
            non_empty(&summary.join("\n\n")).map(Item::Thinking)
        }
        "function_call" => {
            let args = serde_json::from_str(str_of(payload, "arguments")).unwrap_or(Value::Null);
            Some(Item::Tool(function_call(payload, &args)))
        }
        "custom_tool_call" => Some(Item::Tool(custom_call(payload))),
        "local_shell_call" => {
            let command = payload.pointer("/action/command").unwrap_or(&Value::Null);
            let mut call = blank(id_of(payload), "shell");
            shell(&mut call, &command_of(command));
            Some(Item::Tool(call))
        }
        "function_call_output" | "custom_tool_call_output" => {
            let said = payload.get("output").map(text_of).unwrap_or_default();
            return vec![Record::Result {
                id: str_of(payload, "call_id").to_owned(),
                output: output_of(&said),
                diff: Vec::new(),
                agent: None,
            }];
        }
        _ => None,
    };
    item.map(|item| vec![Record::Items(vec![item])])
        .unwrap_or_default()
}

fn event(payload: &Value) -> Vec<Item> {
    let item = match str_of(payload, "type") {
        "user_message" => non_empty(str_of(payload, "message")).map(Item::Prompt),
        "item_completed" => payload
            .get("item")
            .filter(|item| str_of(item, "type") == "UserMessage")
            .and_then(|item| non_empty(&typed(item)).map(Item::Prompt)),
        "turn_aborted" => Some(Item::Note(match str_of(payload, "reason") {
            "interrupted" | "" => "Interrupted.".into(),
            reason => format!("The turn ended: {reason}."),
        })),
        "thread_rolled_back" => {
            let turns = payload
                .get("num_turns")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            Some(Item::Note(format!("Rolled back the last {turns} turns.")))
        }
        _ => None,
    };
    item.into_iter().collect()
}

/// What a person typed: the text parts of a user message, with images noted.
fn typed(item: &Value) -> String {
    item.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| match str_of(part, "type") {
            "text" => Some(str_of(part, "text").to_owned()),
            "image" | "local_image" => Some("[an image]".to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn id_of(payload: &Value) -> &str {
    [str_of(payload, "call_id"), str_of(payload, "id")]
        .into_iter()
        .find(|id| !id.is_empty())
        .unwrap_or_default()
}

fn blank(id: &str, name: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        summary: String::new(),
        input: String::new(),
        diff: Vec::new(),
        output: None,
        agent: None,
    }
}

fn function_call(payload: &Value, args: &Value) -> ToolCall {
    let name = str_of(payload, "name");
    let mut call = blank(id_of(payload), name);
    match name {
        "exec_command" => shell(&mut call, str_of(args, "cmd")),
        "shell_command" => shell(&mut call, str_of(args, "command")),
        "shell" => shell(
            &mut call,
            &command_of(args.get("command").unwrap_or(&Value::Null)),
        ),
        "write_stdin" => {
            let chars = str_of(args, "chars");
            call.summary = if chars.is_empty() {
                format!(
                    "waits on session {}",
                    args.get("session_id").unwrap_or(&Value::Null)
                )
            } else {
                clip(chars)
            };
        }
        "apply_patch" => patch(&mut call, str_of(args, "input")),
        "update_plan" => plan(&mut call, args),
        _ => {
            call.summary = clip(&args.to_string());
            call.input = cap(&serde_json::to_string_pretty(args).unwrap_or_default());
        }
    }
    call
}

fn custom_call(payload: &Value) -> ToolCall {
    let name = str_of(payload, "name");
    let input = str_of(payload, "input");
    let mut call = blank(id_of(payload), name);
    if name == "apply_patch" {
        patch(&mut call, input);
    } else {
        call.summary = first_line(input);
        call.input = cap(input);
    }
    call
}

fn shell(call: &mut ToolCall, command: &str) {
    call.summary = first_line(command);
    if command.trim().contains('\n') {
        call.input = cap(command);
    }
}

/// A command given as words: the script of `bash -lc <script>`, else the words joined.
fn command_of(command: &Value) -> String {
    let words: Vec<&str> = command
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    match words.as_slice() {
        [_, flag, script] if matches!(*flag, "-lc" | "-c") => (*script).to_owned(),
        _ => words.join(" "),
    }
}

/// An `apply_patch` edit: the files it touches, and its hunks under a line naming each.
fn patch(call: &mut ToolCall, text: &str) {
    let mut files = Vec::new();
    for line in text.lines() {
        let file = ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
            .into_iter()
            .find_map(|marker| line.strip_prefix(marker));
        let room = call.diff.len() < MAX_DIFF_LINES;
        if let Some(file) = file {
            files.push(file.trim().to_owned());
            if room {
                call.diff.push(format!("@@ {}", file.trim()));
            }
        } else if room && line.starts_with(['@', '+', '-', ' ']) && !line.starts_with("***") {
            call.diff.push(line.to_owned());
        }
    }
    call.summary = match files.as_slice() {
        [] => "a patch".into(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    };
}

fn plan(call: &mut ToolCall, args: &Value) {
    let steps: Vec<&Value> = args
        .get("plan")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let done = steps
        .iter()
        .filter(|step| str_of(step, "status") == "completed")
        .count();
    call.summary = format!("{done} of {} done", steps.len());
    call.input = steps
        .iter()
        .map(|step| {
            let mark = match str_of(step, "status") {
                "completed" => "☑",
                "in_progress" => "▶",
                _ => "☐",
            };
            format!("{mark} {}", str_of(step, "step"))
        })
        .collect::<Vec<_>>()
        .join("\n");
}

/// A tool's output without the header saying how its command went, failed when the
/// command exited non-zero. Older versions wrote it as JSON with the exit code beside.
fn output_of(said: &str) -> Output {
    if let Ok(value) = serde_json::from_str::<Value>(said)
        && let Some(text) = value.get("output").and_then(Value::as_str)
    {
        let exit = value.pointer("/metadata/exit_code").and_then(Value::as_i64);
        return Output {
            text: cap(text.trim()),
            failed: exit.is_some_and(|code| code != 0),
        };
    }
    let (head, body) = said
        .split_once("Output:\n")
        .filter(|(head, _)| {
            !head.trim().is_empty()
                && head
                    .lines()
                    .all(|line| HEADER.iter().any(|label| line.starts_with(label)))
        })
        .unwrap_or(("", said));
    let exit = head.lines().find_map(|line| {
        ["Process exited with code ", "Exit code: "]
            .into_iter()
            .find_map(|label| line.strip_prefix(label))
            .and_then(|code| code.trim().parse::<i64>().ok())
    });
    Output {
        text: cap(body.trim()),
        failed: exit.is_some_and(|code| code != 0),
    }
}

#[cfg(test)]
mod tests;
