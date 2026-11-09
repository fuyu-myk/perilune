//! A conversation drawn for the detail pane: each item a block of lines that shows a few
//! lines until it is expanded. Everything from the transcript is untrusted, so escapes and
//! hidden characters are stripped before it is drawn.

use std::collections::HashSet;

use perilune_client::claude::{Item, ToolCall};
use perilune_safety::text::strip;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};

use super::wrap::{wrap, wrap_fit};

const PROMPT_LINES: usize = 6;
const REPLY_LINES: usize = 10;
/// A command's output is shown by its end, where results and errors are.
const OUTPUT_TAIL: usize = 4;
const DIFF_LINES: usize = 8;
const LIST_LINES: usize = 6;
const INDENT: &str = "  ";
const ACCENT: Color = Color::Cyan;

/// One item's lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// The item's index in the transcript, counting items dropped from the front.
    pub item: usize,
    pub lines: Vec<Line<'static>>,
    /// Expanding it would show more.
    pub expandable: bool,
}

pub struct Look<'a> {
    pub width: usize,
    pub expanded: &'a HashSet<usize>,
    pub pulse: bool,
    /// What a subagent started by a call is doing, by the call's id.
    pub subagent_of: &'a dyn Fn(&ToolCall) -> Option<String>,
    /// The agent's folder, so paths in it are shown relative to it.
    pub cwd: Option<&'a str>,
}

pub fn blocks(items: &[Item], first: usize, look: &Look) -> Vec<Block> {
    items
        .iter()
        .enumerate()
        .map(|(offset, item)| {
            let index = first + offset;
            let open = look.expanded.contains(&index);
            let (mut lines, expandable) = block(item, open, look);
            lines.push(Line::default());
            Block {
                item: index,
                lines,
                expandable,
            }
        })
        .collect()
}

fn block(item: &Item, open: bool, look: &Look) -> (Vec<Line<'static>>, bool) {
    let width = look.width;
    match item {
        Item::Prompt(text) => {
            let style = Style::new().bold();
            let (lines, more) = head(
                &clean(text),
                width.saturating_sub(2),
                limit(open, PROMPT_LINES),
            );
            let lines = lines
                .into_iter()
                .enumerate()
                .map(|(index, line)| {
                    let mark = if index == 0 { "› " } else { INDENT };
                    Line::from(vec![
                        Span::styled(mark, style.fg(ACCENT)),
                        Span::styled(line, style),
                    ])
                })
                .collect();
            with_hint(lines, more, open)
        }
        Item::Reply(text) => {
            let (lines, more) = head(&clean(text), width, limit(open, REPLY_LINES));
            with_hint(lines.into_iter().map(Line::from).collect(), more, open)
        }
        Item::Thinking(text) => {
            let style = Style::new().dim().italic();
            let text = clean(text);
            if !open {
                let first = text.lines().next().unwrap_or_default();
                let summary = format!("∴ {first}");
                let (lines, _) = head(&summary, width, 1);
                let line = lines.into_iter().next().unwrap_or_default();
                return (vec![Line::styled(line, style)], true);
            }
            let mut lines = vec![Line::styled("∴ Thinking", style)];
            lines.extend(
                wrap(&text, width)
                    .into_iter()
                    .map(|line| Line::styled(line, style)),
            );
            (lines, true)
        }
        Item::Tool(call) => tool(call, open, look),
        Item::Note(text) => {
            let (lines, more) = head(&format!("· {}", clean(text)), width, limit(open, 2));
            let style = Style::new().dim().italic();
            with_hint(
                lines
                    .into_iter()
                    .map(|line| Line::styled(line, style))
                    .collect(),
                more,
                open,
            )
        }
    }
}

fn limit(open: bool, lines: usize) -> usize {
    if open { usize::MAX } else { lines }
}

/// The hint that more is hidden, as the block's last line.
fn with_hint(
    mut lines: Vec<Line<'static>>,
    hidden: usize,
    open: bool,
) -> (Vec<Line<'static>>, bool) {
    if hidden > 0 {
        lines.push(Line::from(format!("{INDENT}⋯ {hidden} more {}", noun(hidden))).dim());
    }
    (lines, hidden > 0 || open)
}

fn noun(count: usize) -> &'static str {
    if count == 1 { "line" } else { "lines" }
}

fn tool(call: &ToolCall, open: bool, look: &Look) -> (Vec<Line<'static>>, bool) {
    let width = look.width;
    let body = width.saturating_sub(INDENT.len());
    let mut lines = vec![header(call, look)];
    let output = call.output.as_ref().map(|output| clean(&output.text));
    let failed = call.output.as_ref().is_some_and(|output| output.failed);
    let output_style = if failed {
        Style::new().fg(Color::Red)
    } else {
        Style::new().dim()
    };
    let indented =
        |text: String, style: Style| Line::from(vec![Span::raw(INDENT), Span::styled(text, style)]);
    let mut hidden = 0;
    if let Some(about) = (look.subagent_of)(call) {
        lines.push(indented(format!("→ {about}"), Style::new().fg(ACCENT)));
    }
    let input = clean(&call.input);
    match call.name.as_str() {
        "Bash" => {
            if open && !input.is_empty() {
                lines.extend(
                    wrap(&input, body)
                        .into_iter()
                        .map(|line| indented(line, Style::new().fg(ACCENT))),
                );
            }
            if let Some(output) = &output {
                let (shown, earlier) = tail(output, body, limit(open, OUTPUT_TAIL));
                if earlier > 0 {
                    lines.push(indented(
                        format!("⋯ {earlier} earlier {}", noun(earlier)),
                        Style::new().dim(),
                    ));
                }
                lines.extend(shown.into_iter().map(|line| indented(line, output_style)));
                hidden = earlier;
            }
        }
        "Edit" | "MultiEdit" | "Write" => {
            let shown = limit(open, DIFF_LINES);
            for line in call.diff.iter().take(shown) {
                let line = clean(line);
                let style = match line.chars().next() {
                    Some('+') => Style::new().fg(Color::Green),
                    Some('-') => Style::new().fg(Color::Red),
                    Some('@') => Style::new().fg(Color::Blue),
                    _ => Style::new().dim(),
                };
                lines.extend(
                    wrap(&line, body)
                        .into_iter()
                        .map(|piece| indented(piece, style)),
                );
            }
            hidden = call.diff.len().saturating_sub(shown);
            if failed && let Some(output) = &output {
                lines.extend(
                    wrap(output, body)
                        .into_iter()
                        .map(|line| indented(line, output_style)),
                );
            }
        }
        "Read" | "Grep" | "Glob" | "WebFetch" | "WebSearch" | "NotebookRead" if !failed => {
            let count = output.as_deref().map_or(0, |output| output.lines().count());
            if open && let Some(output) = &output {
                lines.extend(
                    wrap(output, body)
                        .into_iter()
                        .map(|line| indented(line, output_style)),
                );
            }
            hidden = if open { 0 } else { count };
        }
        "TodoWrite" => {
            let (shown, more) = head(&input, body, limit(open, LIST_LINES));
            lines.extend(shown.into_iter().map(|line| indented(line, Style::new())));
            hidden = more;
        }
        _ => {
            if open && !input.is_empty() {
                lines.extend(
                    wrap(&input, body)
                        .into_iter()
                        .map(|line| indented(line, Style::new().fg(ACCENT))),
                );
            }
            if let Some(output) = &output {
                let (shown, more) = head(output, body, limit(open, 2));
                lines.extend(shown.into_iter().map(|line| indented(line, output_style)));
                hidden = more + if open { 0 } else { input.lines().count() };
            } else if !open && !input.is_empty() {
                hidden = input.lines().count();
            }
        }
    }
    if hidden > 0 && !matches!(call.name.as_str(), "Bash") {
        lines.push(indented(
            format!("⋯ {hidden} more {}", noun(hidden)),
            Style::new().dim(),
        ));
    }
    (lines, hidden > 0 || open)
}

/// The call's first line: a dot for how it went, its name, and what it acted on.
fn header(call: &ToolCall, look: &Look) -> Line<'static> {
    let dot = match &call.output {
        None if look.pulse => Style::new().fg(Color::Green).bold(),
        None => Style::new().fg(Color::Green).dim(),
        Some(output) if output.failed => Style::new().fg(Color::Red),
        Some(_) => Style::new().fg(Color::DarkGray),
    };
    let mut spans = vec![
        Span::styled("● ", dot),
        Span::styled(
            display_name(&call.name),
            Style::new().add_modifier(Modifier::BOLD),
        ),
    ];
    let summary = relative(&clean(&call.summary), look.cwd);
    let changes = changes(call);
    let taken: usize = spans.iter().chain(&changes).map(Span::width).sum();
    let room = look.width.saturating_sub(taken + 2);
    if !summary.is_empty() {
        let summary = wrap_fit(&summary.replace('\n', " "), room, 1).concat();
        spans.push(Span::raw(format!(" {summary}")));
    }
    if !changes.is_empty() {
        spans.push(Span::raw(" "));
        spans.extend(changes);
    }
    Line::from(spans)
}

/// `+3 −1` for an edit.
fn changes(call: &ToolCall) -> Vec<Span<'static>> {
    if call.diff.is_empty() {
        return Vec::new();
    }
    let count = |mark: char| {
        call.diff
            .iter()
            .filter(|line| line.starts_with(mark) && !line.starts_with("@@"))
            .count()
    };
    vec![
        Span::styled(format!("+{}", count('+')), Style::new().fg(Color::Green)),
        Span::raw(" "),
        Span::styled(format!("−{}", count('-')), Style::new().fg(Color::Red)),
    ]
}

/// A path inside `cwd` without it, and one under the home folder with a tilde.
fn relative(text: &str, cwd: Option<&str>) -> String {
    if let Some(inside) = cwd
        .filter(|cwd| !cwd.is_empty())
        .and_then(|cwd| text.strip_prefix(cwd.trim_end_matches('/')))
        .and_then(|rest| rest.strip_prefix('/'))
    {
        return inside.to_owned();
    }
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && text.starts_with(&format!("{home}/")) => {
            format!("~{}", &text[home.len()..])
        }
        _ => text.to_owned(),
    }
}

/// `mcp__server__tool` as `server · tool`.
fn display_name(name: &str) -> String {
    match name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
    {
        Some((server, tool)) => strip(&format!("{server} · {tool}")),
        None => strip(name),
    }
}

/// Text with escapes and hidden characters removed from each line.
pub fn clean(text: &str) -> String {
    text.split('\n')
        .map(|line| strip(&line.replace('\t', "    ")))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

/// The first `max` wrapped lines of `text`, and how many more there are. Only as much
/// of the text is wrapped as is needed to know.
fn head(text: &str, width: usize, max: usize) -> (Vec<String>, usize) {
    let mut lines = Vec::new();
    let mut rest = text.split('\n');
    for source in rest.by_ref() {
        lines.extend(wrap(source, width));
        if lines.len() > max {
            break;
        }
    }
    if lines.len() <= max {
        return (lines, 0);
    }
    let more = lines.len() - max + rest.map(|line| wrap(line, width).len()).sum::<usize>();
    lines.truncate(max);
    (lines, more)
}

/// The last `max` wrapped lines of `text`, and how many come before them. Only the end of
/// the text is wrapped; earlier lines are counted as they stand.
fn tail(text: &str, width: usize, max: usize) -> (Vec<String>, usize) {
    let sources: Vec<&str> = text.split('\n').collect();
    let mut chunks: Vec<Vec<String>> = Vec::new();
    let mut count = 0;
    for source in sources.iter().rev() {
        let wrapped = wrap(source, width);
        count += wrapped.len();
        chunks.push(wrapped);
        if count >= max {
            break;
        }
    }
    let used = chunks.len();
    let mut lines: Vec<String> = chunks.into_iter().rev().flatten().collect();
    let cut = lines.len().saturating_sub(max);
    let earlier = sources.len() - used + cut;
    (lines.split_off(cut), earlier)
}

#[cfg(test)]
mod tests;
