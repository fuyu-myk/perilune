//! One transcript line read as the items it adds, or the tool result it carries.

use serde_json::Value;

use crate::chat::{
    Item, Output, Record, ToolCall, cap, clip, first_line, non_empty, str_of, text_of,
};

const MAX_DIFF_LINES: usize = 2000;
/// Record kinds that carry nothing to show; skipped before parsing, since some are large.
const SHOWN_KINDS: [&str; 4] = ["user", "assistant", "system", "attachment"];

pub(crate) fn parse(line: &[u8], sidechain: bool) -> Vec<Record> {
    if skippable(line) {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    if !sidechain && value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return Vec::new();
    }
    match value.get("type").and_then(Value::as_str) {
        Some("assistant") => vec![Record::Items(assistant(&value))],
        Some("user") => user(&value),
        Some("system") => items(system(&value)),
        Some("attachment") => items(attachment(&value)),
        _ => Vec::new(),
    }
}

fn items(items: Vec<Item>) -> Vec<Record> {
    if items.is_empty() {
        Vec::new()
    } else {
        vec![Record::Items(items)]
    }
}

/// Lines that start by naming a kind with nothing to show, and attachments other than
/// queued prompts, which are mostly hook results.
fn skippable(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(br#"{"type":""#) else {
        return false;
    };
    let kind = rest.split(|byte| *byte == b'"').next().unwrap_or_default();
    if kind == b"attachment" {
        return !contains(line, b"queued_command");
    }
    !SHOWN_KINDS.iter().any(|shown| shown.as_bytes() == kind)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn content(value: &Value) -> Option<&Value> {
    value.get("message")?.get("content")
}

fn assistant(value: &Value) -> Vec<Item> {
    let Some(Value::Array(blocks)) = content(value) else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block.get("type").and_then(Value::as_str)? {
            "text" => non_empty(str_of(block, "text")).map(Item::Reply),
            "thinking" => non_empty(str_of(block, "thinking")).map(Item::Thinking),
            "tool_use" => Some(Item::Tool(call(block))),
            _ => None,
        })
        .collect()
}

fn user(value: &Value) -> Vec<Record> {
    if value.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return Vec::new();
    }
    if value.get("isCompactSummary").and_then(Value::as_bool) == Some(true) {
        return items(vec![Item::Note("The conversation was compacted.".into())]);
    }
    let extra = value.get("toolUseResult").unwrap_or(&Value::Null);
    match content(value) {
        Some(Value::String(text)) => items(said(text).into_iter().collect()),
        Some(Value::Array(blocks)) => {
            let results = blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
                .count();
            // The extra account belongs to the one result when there is only one.
            let (diff, agent) = if results == 1 {
                added(extra)
            } else {
                (Vec::new(), None)
            };
            let mut records = Vec::new();
            let mut typed = Vec::new();
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_result") => records.push(Record::Result {
                        id: str_of(block, "tool_use_id").to_owned(),
                        output: Output {
                            text: cap(&block.get("content").map(text_of).unwrap_or_default()),
                            failed: block.get("is_error").and_then(Value::as_bool) == Some(true),
                        },
                        diff: diff.clone(),
                        agent: agent.clone(),
                    }),
                    Some("text") => typed.extend(said(str_of(block, "text"))),
                    Some("image") => typed.push(Item::Prompt("[an image]".into())),
                    _ => {}
                }
            }
            if !typed.is_empty() {
                records.push(Record::Items(typed));
            }
            records
        }
        _ => Vec::new(),
    }
}

fn system(value: &Value) -> Vec<Item> {
    match value.get("subtype").and_then(Value::as_str) {
        Some("compact_boundary") => vec![Item::Note("The conversation was compacted.".into())],
        Some("api_error") => vec![Item::Note(
            non_empty(str_of(value, "content")).unwrap_or_else(|| "An API error.".into()),
        )],
        _ => Vec::new(),
    }
}

/// Prompts typed while the agent was busy, delivered as it went on.
fn attachment(value: &Value) -> Vec<Item> {
    let Some(attachment) = value.get("attachment") else {
        return Vec::new();
    };
    if attachment.get("type").and_then(Value::as_str) != Some("queued_command") {
        return Vec::new();
    }
    let text = attachment.get("prompt").map(text_of).unwrap_or_default();
    said(&text).into_iter().collect()
}

/// A person's message, or what the harness put in their place: an interruption, a slash
/// command and its output, a background task's notice.
fn said(text: &str) -> Option<Item> {
    let text = text.trim();
    if text.is_empty() || text.starts_with("<system-reminder>") {
        return None;
    }
    if text.starts_with("[Request interrupted by user") {
        return Some(Item::Note("Interrupted.".into()));
    }
    if let Some(name) = tag(text, "command-name") {
        let args = tag(text, "command-args").unwrap_or_default();
        let command = format!("{name} {args}");
        return Some(Item::Prompt(command.trim().to_owned()));
    }
    for stream in ["local-command-stdout", "local-command-stderr"] {
        if let Some(output) = tag(text, stream) {
            return non_empty(&output).map(Item::Note);
        }
    }
    if text.starts_with("<task-notification>") {
        let summary = tag(text, "summary")
            .or_else(|| tag(text, "status"))
            .unwrap_or_else(|| "finished".into());
        return Some(Item::Note(format!("Background task: {summary}")));
    }
    if text.starts_with("<agent-message") {
        return Some(Item::Note("A message from another agent.".into()));
    }
    Some(Item::Prompt(cap(text)))
}

/// The text between `<name>` and `</name>`.
fn tag(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim().to_owned())
}

fn call(block: &Value) -> ToolCall {
    let name = str_of(block, "name").to_owned();
    let input = block.get("input").unwrap_or(&Value::Null);
    let field = |key: &str| str_of(input, key);
    let mut call = ToolCall {
        id: str_of(block, "id").to_owned(),
        name: name.clone(),
        summary: String::new(),
        input: String::new(),
        diff: Vec::new(),
        output: None,
        agent: None,
    };
    match name.as_str() {
        "Bash" => {
            let command = field("command");
            call.summary = first_line(command);
            if command.trim().contains('\n') {
                call.input = cap(command);
            }
        }
        "Edit" => {
            call.summary = field("file_path").to_owned();
            call.diff = replaced(field("old_string"), field("new_string"));
        }
        "MultiEdit" => {
            call.summary = field("file_path").to_owned();
            call.diff = input
                .get("edits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .flat_map(|edit| replaced(str_of(edit, "old_string"), str_of(edit, "new_string")))
                .take(MAX_DIFF_LINES)
                .collect();
        }
        "Write" => {
            call.summary = field("file_path").to_owned();
            call.diff = field("content")
                .lines()
                .take(MAX_DIFF_LINES)
                .map(|line| format!("+{line}"))
                .collect();
        }
        "Read" | "NotebookEdit" | "NotebookRead" => {
            call.summary = [field("file_path"), field("notebook_path")].concat();
        }
        "Grep" | "Glob" => {
            let place = [field("path"), field("glob")].join(" ");
            call.summary = format!("{} {}", field("pattern"), place.trim())
                .trim()
                .to_owned();
        }
        "WebFetch" => call.summary = field("url").to_owned(),
        "WebSearch" => call.summary = field("query").to_owned(),
        "Agent" | "Task" => {
            let kind = field("subagent_type");
            let description = field("description");
            call.summary = if kind.is_empty() {
                description.to_owned()
            } else {
                format!("{kind}: {description}")
            };
            call.input = cap(field("prompt"));
        }
        "TodoWrite" => todos(input, &mut call),
        _ => {
            call.summary = clip(&input.to_string());
            call.input = cap(&serde_json::to_string_pretty(input).unwrap_or_default());
        }
    }
    call
}

fn todos(input: &Value, call: &mut ToolCall) {
    let todos: Vec<&Value> = input
        .get("todos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let done = todos
        .iter()
        .filter(|todo| str_of(todo, "status") == "completed")
        .count();
    call.summary = format!("{done} of {} done", todos.len());
    call.input = todos
        .iter()
        .map(|todo| {
            let mark = match str_of(todo, "status") {
                "completed" => "☑",
                "in_progress" => "▶",
                _ => "☐",
            };
            format!("{mark} {}", str_of(todo, "content"))
        })
        .collect::<Vec<_>>()
        .join("\n");
}

/// What the harness adds once a call returns: the patch an edit made, empty when there is
/// none, and the subagent a call started.
fn added(extra: &Value) -> (Vec<String>, Option<String>) {
    let mut diff = Vec::new();
    if let Some(Value::Array(hunks)) = extra.get("structuredPatch") {
        diff = hunks
            .iter()
            .flat_map(|hunk| {
                let number = |key: &str| hunk.get(key).and_then(Value::as_u64).unwrap_or(0);
                let header = format!(
                    "@@ -{},{} +{},{} @@",
                    number("oldStart"),
                    number("oldLines"),
                    number("newStart"),
                    number("newLines")
                );
                let lines = hunk
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned);
                std::iter::once(header).chain(lines)
            })
            .take(MAX_DIFF_LINES)
            .collect();
    }
    let agent = extra
        .get("agentId")
        .and_then(Value::as_str)
        .filter(|id| crate::chat::is_plain_id(id))
        .map(str::to_owned);
    (diff, agent)
}

fn replaced(old: &str, new: &str) -> Vec<String> {
    old.lines()
        .map(|line| format!("-{line}"))
        .chain(new.lines().map(|line| format!("+{line}")))
        .take(MAX_DIFF_LINES)
        .collect()
}
