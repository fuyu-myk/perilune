//! A Gemini CLI chat file replayed line by line. Lines are messages, sent again whole as
//! they gain tool calls, and edits to what came before: `$set` (a full `messages`
//! snapshot in older versions), `$rewindTo` and `$patch`. The items are rebuilt from the
//! messages left.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::chat::{Item, Output, ToolCall, cap, clip, first_line, non_empty, str_of};

const MAX_DIFF_LINES: usize = 2000;
/// Prompts Gemini CLI writes itself at the start of a chat or around hooks.
const INJECTED: [&str; 2] = ["<session_context>", "<hook_context>"];

/// What a line did to the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Unchanged,
    /// Messages were added or changed in place.
    Updated,
    /// Messages were removed or reordered, so items moved.
    Restructured,
}

#[derive(Debug, Default)]
pub(crate) struct Chat {
    order: Vec<String>,
    messages: HashMap<String, Value>,
}

impl Chat {
    pub(crate) fn apply(&mut self, line: &[u8]) -> Change {
        let Ok(Value::Object(record)) = serde_json::from_slice::<Value>(line) else {
            return Change::Unchanged;
        };
        if let Some(set) = record.get("$set") {
            return match set.get("messages") {
                Some(Value::Array(messages)) => self.replace(messages),
                _ => Change::Unchanged,
            };
        }
        if let Some(target) = record.get("$rewindTo") {
            self.rewind(target.as_str().unwrap_or_default());
            return Change::Restructured;
        }
        if let Some(Value::Object(patch)) = record.get("$patch") {
            return self.patch(patch);
        }
        match record.get("id").and_then(Value::as_str) {
            Some(id) if record.contains_key("type") => {
                self.upsert(id.to_owned(), Value::Object(record));
                Change::Updated
            }
            _ => Change::Unchanged,
        }
    }

    pub(crate) fn items(&self) -> Vec<Item> {
        self.order
            .iter()
            .filter_map(|id| self.messages.get(id))
            .flat_map(message_items)
            .collect()
    }

    /// Adds a message, or replaces one already there without moving it.
    fn upsert(&mut self, id: String, message: Value) {
        if !self.messages.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.messages.insert(id, message);
    }

    fn replace(&mut self, messages: &[Value]) -> Change {
        self.order.clear();
        self.messages.clear();
        for message in messages {
            if let Some(id) = message.get("id").and_then(Value::as_str) {
                self.upsert(id.to_owned(), message.clone());
            }
        }
        Change::Restructured
    }

    /// Drops message `id` and everything after it; an unknown id clears the chat.
    fn rewind(&mut self, id: &str) {
        let keep = self.order.iter().position(|kept| kept == id).unwrap_or(0);
        for gone in self.order.drain(keep..) {
            self.messages.remove(&gone);
        }
    }

    fn patch(&mut self, patch: &Map<String, Value>) -> Change {
        self.update(patch);
        for update in patch
            .get("updates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Value::Object(update) = update {
                self.update(update);
            }
        }
        let mut change = Change::Updated;
        if let Some(Value::Array(gone)) = patch.get("removeIds") {
            for id in gone.iter().filter_map(Value::as_str) {
                self.messages.remove(id);
                self.order.retain(|kept| kept != id);
            }
            change = Change::Restructured;
        }
        if let Some(Value::Array(listed)) = patch.get("orderIds") {
            let listed: Vec<String> = listed
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| self.messages.contains_key(*id))
                .map(str::to_owned)
                .collect();
            self.order.retain(|id| !listed.contains(id));
            self.order.extend(listed);
            change = Change::Restructured;
        }
        change
    }

    /// One message's new content, and results for its tool calls.
    fn update(&mut self, update: &Map<String, Value>) {
        let Some(message) = update
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.messages.get_mut(id))
        else {
            return;
        };
        if let Some(content) = update.get("content") {
            message["content"] = content.clone();
        }
        let results = update.get("toolCalls").and_then(Value::as_array);
        let Some(Value::Array(calls)) = message.get_mut("toolCalls") else {
            return;
        };
        for result in results.into_iter().flatten() {
            let id = str_of(result, "id");
            let same =
                |call: &&mut Value| call.is_object() && !id.is_empty() && str_of(call, "id") == id;
            if let Some(call) = calls.iter_mut().find(same) {
                call["result"] = result.get("result").cloned().unwrap_or(Value::Null);
            }
        }
    }
}

fn message_items(message: &Value) -> Vec<Item> {
    match str_of(message, "type") {
        "user" => prompt(message).into_iter().collect(),
        "gemini" => reply(message),
        "info" | "error" => note(message, "").into_iter().collect(),
        "warning" => note(message, "Warning: ").into_iter().collect(),
        _ => Vec::new(),
    }
}

fn prompt(message: &Value) -> Option<Item> {
    let content = message.get("content").unwrap_or(&Value::Null);
    let only_responses = content.as_array().is_some_and(|parts| {
        !parts.is_empty()
            && parts
                .iter()
                .all(|part| part.get("functionResponse").is_some())
    });
    if only_responses {
        return None;
    }
    let typed = message.get("displayContent").unwrap_or(content);
    let text = text_of_parts(typed);
    let text = text.trim();
    if INJECTED.iter().any(|tag| text.starts_with(tag)) {
        return None;
    }
    non_empty(text).map(Item::Prompt)
}

fn reply(message: &Value) -> Vec<Item> {
    let thinking: Vec<String> = message
        .get("thoughts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|thought| {
            [str_of(thought, "subject"), str_of(thought, "description")]
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|thought| !thought.is_empty())
        .collect();
    let mut items: Vec<Item> = non_empty(&thinking.join("\n\n"))
        .map(Item::Thinking)
        .into_iter()
        .collect();
    let content = message.get("content").unwrap_or(&Value::Null);
    items.extend(non_empty(&text_of_parts(content)).map(Item::Reply));
    items.extend(
        message
            .get("toolCalls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|call| Item::Tool(tool_call(call))),
    );
    items
}

fn note(message: &Value, prefix: &str) -> Option<Item> {
    let text = text_of_parts(message.get("content").unwrap_or(&Value::Null));
    non_empty(&text).map(|text| Item::Note(format!("{prefix}{text}")))
}

/// The text of content written as a string or as parts, leaving out thoughts.
fn text_of_parts(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn tool_call(record: &Value) -> ToolCall {
    let name = str_of(record, "name");
    let args = record.get("args").unwrap_or(&Value::Null);
    let shown = str_of(record, "displayName");
    let mut call = ToolCall {
        id: str_of(record, "id").to_owned(),
        name: if shown.is_empty() { name } else { shown }.to_owned(),
        summary: String::new(),
        input: String::new(),
        diff: diff_of(record.get("resultDisplay")),
        output: output_of(record),
        agent: None,
    };
    if name == "run_shell_command" {
        let command = str_of(args, "command");
        call.summary = first_line(command);
        if command.trim().contains('\n') {
            call.input = cap(command);
        }
    } else {
        let description = str_of(record, "description");
        call.summary = if description.trim().is_empty() {
            clip(&args.to_string())
        } else {
            first_line(description)
        };
        call.input = cap(&serde_json::to_string_pretty(args).unwrap_or_default());
    }
    call
}

/// A call's output: its response's output or error, without the wrapper the shell puts
/// around it. On disk, every call has finished.
fn output_of(record: &Value) -> Option<Output> {
    let status = record.get("status").and_then(Value::as_str)?;
    let id = str_of(record, "id");
    let responses: Vec<&Value> = record
        .get("result")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| part.get("functionResponse"))
        .collect();
    let response = responses
        .iter()
        .find(|response| str_of(response, "id") == id)
        .or(responses.first())
        .and_then(|response| response.get("response"));
    let said = response
        .map(|response| [str_of(response, "output"), str_of(response, "error")].concat())
        .unwrap_or_default();
    let (text, exit) = unwrapped(&said);
    let failed = status != "success" || exit.is_some_and(|code| code != 0);
    let text = match text.trim() {
        "" if status == "cancelled" => "Cancelled.".to_owned(),
        text => cap(text),
    };
    Some(Output { text, failed })
}

/// The shell's report without its `<untrusted_context>` wrapper, `Output:` label and
/// process group line, and the exit code it gives.
fn unwrapped(said: &str) -> (String, Option<i64>) {
    let inner = said
        .trim()
        .strip_prefix("<untrusted_context>")
        .and_then(|rest| rest.strip_suffix("</untrusted_context>"))
        .unwrap_or(said);
    let mut exit = None;
    let lines: Vec<&str> = inner
        .trim()
        .lines()
        .filter(|line| {
            if let Some(code) = line.strip_prefix("Exit Code: ") {
                exit = code.trim().parse().ok();
            }
            !line.starts_with("Process Group PGID:")
        })
        .collect();
    let text = lines.join("\n");
    let text = text.strip_prefix("Output: ").unwrap_or(&text).to_owned();
    (text, exit)
}

/// The hunks of an edit's diff, from the first `@@` on.
fn diff_of(display: Option<&Value>) -> Vec<String> {
    let diff = display
        .and_then(|display| display.get("fileDiff"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    diff.lines()
        .skip_while(|line| !line.starts_with("@@"))
        .take(MAX_DIFF_LINES)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
