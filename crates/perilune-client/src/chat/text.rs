//! Text taken from a transcript, kept short enough to hold and to show on one line.

use serde_json::Value;

/// Text kept from any one field, so a huge output cannot fill memory.
const MAX_TEXT: usize = 64 << 10;
const SUMMARY_CHARS: usize = 200;
const CUT: &str = "\n… (cut short)";
const MAX_ID_LEN: usize = 64;

/// A value's text: a string, or the text blocks of a content list joined by newlines.
pub(crate) fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(crate) fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| cap(text))
}

pub(crate) fn first_line(text: &str) -> String {
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{} …", clip(first))
    } else {
        clip(first)
    }
}

/// At most `SUMMARY_CHARS` characters on one line.
pub(crate) fn clip(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .take(SUMMARY_CHARS + 1)
        .collect();
    if line.chars().count() > SUMMARY_CHARS {
        line.chars().take(SUMMARY_CHARS - 1).chain(['…']).collect()
    } else {
        line
    }
}

/// At most `MAX_TEXT` bytes, cut at a character boundary.
pub(crate) fn cap(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_owned();
    }
    let end = (0..=MAX_TEXT)
        .rev()
        .find(|index| text.is_char_boundary(*index))
        .unwrap_or(0);
    format!("{}{CUT}", &text[..end])
}

/// Session and agent ids name files and go into resume commands, so only plain ones are
/// accepted: letters, digits, dashes and underscores, starting with a letter or digit so
/// that one can never read as an option.
pub(crate) fn is_plain_id(id: &str) -> bool {
    id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}
