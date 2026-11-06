use std::path::PathBuf;
use std::time::Duration;

use perilune_safety::text::strip;

use crate::bindings::perilune::plugin::types as wit;

const MAX_SEGMENT_PIECES: usize = 32;
const MAX_SEGMENT_BYTES: usize = 1024;
const MAX_STYLE_BYTES: usize = 64;
const MAX_OUTPUT_BYTES: usize = 1 << 20;
pub(crate) const MAX_LOG_BYTES: usize = 1024;

/// A run of prompt text from a plugin, already stripped of escapes and hidden characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Styled {
    pub text: String,
    /// A theme role such as `accent`, or a style string such as `bold cyan`.
    pub style: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentRequest {
    pub cwd: PathBuf,
    pub status: Option<i32>,
    pub duration: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookKind {
    Preexec,
    Postexec,
    Chdir,
    Prompt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEvent {
    pub kind: HookKind,
    pub cwd: PathBuf,
    pub command: Option<String>,
    pub status: Option<i32>,
    pub duration: Option<Duration>,
}

/// A message a plugin logged, already made safe to display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLog {
    pub plugin: String,
    pub message: String,
}

pub(crate) fn millis(duration: Option<Duration>) -> Option<u64> {
    duration.map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}

pub(crate) fn path_text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

impl From<wit::HookKind> for HookKind {
    fn from(kind: wit::HookKind) -> Self {
        match kind {
            wit::HookKind::Preexec => HookKind::Preexec,
            wit::HookKind::Postexec => HookKind::Postexec,
            wit::HookKind::Chdir => HookKind::Chdir,
            wit::HookKind::Prompt => HookKind::Prompt,
        }
    }
}

impl From<HookKind> for wit::HookKind {
    fn from(kind: HookKind) -> Self {
        match kind {
            HookKind::Preexec => wit::HookKind::Preexec,
            HookKind::Postexec => wit::HookKind::Postexec,
            HookKind::Chdir => wit::HookKind::Chdir,
            HookKind::Prompt => wit::HookKind::Prompt,
        }
    }
}

impl From<&SegmentRequest> for wit::SegmentRequest {
    fn from(request: &SegmentRequest) -> Self {
        Self {
            cwd: path_text(&request.cwd),
            status: request.status,
            duration_ms: millis(request.duration),
        }
    }
}

impl From<&HookEvent> for wit::HookEvent {
    fn from(event: &HookEvent) -> Self {
        Self {
            kind: event.kind.into(),
            cwd: path_text(&event.cwd),
            command: event.command.clone(),
            status: event.status,
            duration_ms: millis(event.duration),
        }
    }
}

/// Strips and bounds a plugin's segment so it cannot inject escapes or flood the prompt.
pub(crate) fn clean_segment(pieces: Vec<wit::Styled>) -> Vec<Styled> {
    let mut budget = MAX_SEGMENT_BYTES;
    let mut cleaned = Vec::new();
    for piece in pieces.into_iter().take(MAX_SEGMENT_PIECES) {
        let text = truncate(strip(&piece.text), budget);
        budget -= text.len();
        let style = piece
            .style
            .map(|style| truncate(strip(&style), MAX_STYLE_BYTES))
            .filter(|style| !style.trim().is_empty());
        cleaned.push(Styled { text, style });
        if budget == 0 {
            break;
        }
    }
    cleaned
}

pub(crate) fn clean_output(output: wit::CommandOutput) -> CommandOutput {
    CommandOutput {
        stdout: truncate(strip_keeping_lines(&output.stdout), MAX_OUTPUT_BYTES),
        stderr: truncate(strip_keeping_lines(&output.stderr), MAX_OUTPUT_BYTES),
        status: output.status,
    }
}

/// Like `strip`, but keeps newlines and tabs so multi-line output keeps its shape.
pub(crate) fn strip_keeping_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| line.split('\t').map(strip).collect::<Vec<_>>().join("\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Cuts `text` to at most `max` bytes, on a character boundary.
pub(crate) fn truncate(mut text: String, max: usize) -> String {
    if text.len() > max {
        let cut = (0..=max)
            .rev()
            .find(|&index| text.is_char_boundary(index))
            .unwrap_or(0);
        text.truncate(cut);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str, style: Option<&str>) -> wit::Styled {
        wit::Styled {
            text: text.into(),
            style: style.map(Into::into),
        }
    }

    #[test]
    fn segments_lose_escapes_and_stay_small() {
        let cleaned = clean_segment(vec![
            piece("main\x1b]0;pwned\x07!", Some("bold\x1b[31m cyan")),
            piece("x", Some("  ")),
        ]);
        assert_eq!(cleaned[0].text, "main!");
        assert_eq!(cleaned[0].style.as_deref(), Some("bold cyan"));
        assert_eq!(cleaned[1].style, None);
        let flood = clean_segment(vec![piece(&"y".repeat(5000), None); 100]);
        assert_eq!(flood.len(), 1);
        assert_eq!(flood[0].text.len(), MAX_SEGMENT_BYTES);
    }

    #[test]
    fn output_keeps_lines_but_not_escapes() {
        assert_eq!(
            strip_keeping_lines("a\tb\r\n\x1b[2Jc\u{202e}\n"),
            "a\tb\nc\n"
        );
    }

    #[test]
    fn truncation_respects_characters() {
        assert_eq!(truncate("héllo".into(), 2), "h");
        assert_eq!(truncate("abc".into(), 10), "abc");
    }
}
