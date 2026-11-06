use perilune_config::{PromptConfig, PromptLayout, Roles, Style};
use unicode_width::UnicodeWidthChar;

use crate::color::{ColorMode, StyledText, paint};
use crate::format::{Format, FormatItem, SegmentKind};
use crate::git::GitInfo;
use crate::input::PromptInput;
use crate::segments::{self, Context, SegmentProvider, directory_depth};

/// What fish prints: `left` for `fish_prompt`, `right` for `fish_right_prompt`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenderedPrompt {
    pub left: String,
    pub right: String,
}

/// A prompt laid out but not yet painted: the lines fish prints on the left, the last
/// one ending at the prompt character, and what goes on the right.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyledPrompt {
    pub lines: Vec<Vec<StyledText>>,
    pub right: Vec<StyledText>,
}

/// Lays out the prompt. Pure: everything it shows comes from its arguments.
///
/// When the info line is too wide, right segments go first (from the outer edge inward),
/// then the directory keeps fewer components, and as a last resort the line is cut short.
pub fn render(
    input: &PromptInput,
    config: &PromptConfig,
    roles: &Roles,
    git: Option<&GitInfo>,
    plugins: &dyn SegmentProvider,
    colors: ColorMode,
) -> RenderedPrompt {
    let styled = lay_out(input, config, roles, git, plugins);
    let lines: Vec<String> = styled
        .lines
        .iter()
        .map(|line| paint(line, colors))
        .collect();
    RenderedPrompt {
        left: format!("{} ", lines.join("\n")),
        right: paint(&styled.right, colors),
    }
}

/// The prompt as styled text, for showing it somewhere other than a terminal.
pub fn lay_out(
    input: &PromptInput,
    config: &PromptConfig,
    roles: &Roles,
    git: Option<&GitInfo>,
    plugins: &dyn SegmentProvider,
) -> StyledPrompt {
    let ctx = Context {
        input,
        config,
        roles,
        git,
        plugins,
        directory_keep: None,
    };
    let character = prompt_character(input, config, roles);
    if input.final_rendering && config.transient {
        let transient = Format::parse_lenient(&config.transient_format);
        let items = resolve(&transient, &ctx);
        return StyledPrompt {
            lines: vec![join(&items, character.style)],
            right: Vec::new(),
        };
    }
    let (left_format, right_format) = (
        Format::parse_lenient(&config.format),
        Format::parse_lenient(&config.right_format),
    );
    let left = resolve(&left_format, &ctx);
    let right = resolve(&right_format, &ctx);
    let columns = usize::from(input.columns);
    match config.layout {
        PromptLayout::TwoLine => {
            let info = info_line(&ctx, left, &right, columns);
            let lines = if info.is_empty() {
                vec![vec![character]]
            } else {
                vec![info, vec![character]]
            };
            StyledPrompt {
                lines,
                right: Vec::new(),
            }
        }
        PromptLayout::SingleLine => {
            let reserved = character.width() + 2;
            let mut line = fit_left(&ctx, left, columns.saturating_sub(reserved));
            if !line.is_empty() {
                line.push(StyledText::plain(" "));
            }
            line.push(character);
            StyledPrompt {
                lines: vec![line],
                right: join(&right, Style::plain()),
            }
        }
    }
}

fn prompt_character(input: &PromptInput, config: &PromptConfig, roles: &Roles) -> StyledText {
    if input.failed() {
        StyledText::new(&config.error_character, roles.prompt_error)
    } else {
        StyledText::new(&config.character, roles.prompt_success)
    }
}

enum Resolved<'a> {
    Literal(&'a str),
    Segment {
        kind: Option<SegmentKind>,
        pieces: Vec<StyledText>,
    },
}

impl Resolved<'_> {
    fn is_shown_segment(&self) -> bool {
        matches!(self, Resolved::Segment { pieces, .. } if !pieces.is_empty())
    }
}

fn resolve<'a>(format: &'a Format, ctx: &Context<'_>) -> Vec<Resolved<'a>> {
    format
        .items()
        .iter()
        .map(|item| match item {
            FormatItem::Literal(text) => Resolved::Literal(text),
            FormatItem::Segment(kind) => Resolved::Segment {
                kind: Some(*kind),
                pieces: segments::render(*kind, ctx),
            },
            FormatItem::Plugin { plugin, name } => Resolved::Segment {
                kind: None,
                pieces: segments::plugin(ctx.plugins, plugin, name),
            },
        })
        .collect()
}

/// Joins adjacent shown segments with one space; literals sit as written, but never
/// double a space or leave one at either end.
fn join<'r, 'a: 'r>(
    items: impl IntoIterator<Item = &'r Resolved<'a>>,
    literal_style: Style,
) -> Vec<StyledText> {
    let mut line: Vec<StyledText> = Vec::new();
    let mut after_segment = false;
    for item in items {
        match item {
            Resolved::Segment { pieces, .. } if pieces.is_empty() => {}
            Resolved::Segment { pieces, .. } => {
                if after_segment {
                    line.push(StyledText::plain(" "));
                }
                line.extend(pieces.iter().cloned());
                after_segment = true;
            }
            Resolved::Literal(text) => {
                let at_space = line
                    .last()
                    .and_then(|piece| piece.text.chars().last())
                    .is_none_or(char::is_whitespace);
                let text = if at_space { text.trim_start() } else { text };
                if !text.is_empty() {
                    line.push(StyledText::new(text, literal_style));
                }
                after_segment = false;
            }
        }
    }
    trim_end(line)
}

fn trim_end(mut line: Vec<StyledText>) -> Vec<StyledText> {
    while let Some(last) = line.last_mut() {
        let kept = last.text.trim_end().len();
        if kept > 0 {
            last.text.truncate(kept);
            break;
        }
        line.pop();
    }
    line
}

fn width(line: &[StyledText]) -> usize {
    line.iter().map(StyledText::width).sum()
}

fn info_line(
    ctx: &Context<'_>,
    left: Vec<Resolved<'_>>,
    right: &[Resolved<'_>],
    columns: usize,
) -> Vec<StyledText> {
    let left_line = join(&left, Style::plain());
    if columns == 0 {
        return beside(left_line, join(right, Style::plain()), 1);
    }
    let shown: Vec<usize> = right
        .iter()
        .enumerate()
        .filter(|(_, item)| item.is_shown_segment())
        .map(|(index, _)| index)
        .collect();
    for dropped in 0..=shown.len() {
        let hidden = &shown[shown.len() - dropped..];
        let kept = right
            .iter()
            .enumerate()
            .filter(|(index, _)| !hidden.contains(index))
            .map(|(_, item)| item);
        let right_line = join(kept, Style::plain());
        let (left_width, right_width) = (width(&left_line), width(&right_line));
        if right_line.is_empty() && left_width <= columns {
            return left_line;
        }
        if left_width + 1 + right_width <= columns {
            return beside(left_line, right_line, columns - left_width - right_width);
        }
    }
    fit_left(ctx, left, columns)
}

fn beside(mut left: Vec<StyledText>, right: Vec<StyledText>, gap: usize) -> Vec<StyledText> {
    if !right.is_empty() {
        left.push(StyledText::plain(" ".repeat(gap)));
        left.extend(right);
    }
    left
}

/// Shortens the directory one component at a time, then cuts the line, to fit `max` cells.
fn fit_left(ctx: &Context<'_>, mut items: Vec<Resolved<'_>>, max: usize) -> Vec<StyledText> {
    let line = join(&items, Style::plain());
    if ctx.input.columns == 0 || width(&line) <= max {
        return line;
    }
    let config = &ctx.config.directory;
    let depth = directory_depth(ctx.input, config);
    let start = match config.truncate {
        0 => depth,
        keep => keep.min(depth),
    };
    for keep in (1..start).rev() {
        let shorter = Context {
            directory_keep: Some(keep),
            ..*ctx
        };
        for item in &mut items {
            if let Resolved::Segment {
                kind: Some(SegmentKind::Directory),
                pieces,
            } = item
            {
                *pieces = segments::render(SegmentKind::Directory, &shorter);
            }
        }
        let line = join(&items, Style::plain());
        if width(&line) <= max {
            return line;
        }
    }
    clip(join(&items, Style::plain()), max)
}

fn clip(line: Vec<StyledText>, max: usize) -> Vec<StyledText> {
    if width(&line) <= max {
        return line;
    }
    if max == 0 {
        return Vec::new();
    }
    let budget = max - 1;
    let mut used = 0;
    let mut out = Vec::new();
    for piece in line {
        let mut text = String::new();
        for c in piece.text.chars() {
            let cells = c.width().unwrap_or(0);
            if used + cells > budget {
                text.push('…');
                out.push(StyledText::new(text, piece.style));
                return out;
            }
            used += cells;
            text.push(c);
        }
        out.push(StyledText::new(text, piece.style));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(text: &str) -> Resolved<'_> {
        Resolved::Literal(text)
    }

    fn segment(text: &str) -> Resolved<'static> {
        let pieces = if text.is_empty() {
            Vec::new()
        } else {
            vec![StyledText::plain(text)]
        };
        Resolved::Segment { kind: None, pieces }
    }

    fn joined(items: &[Resolved<'_>]) -> String {
        join(items, Style::plain())
            .into_iter()
            .map(|piece| piece.text)
            .collect()
    }

    #[test]
    fn adjacent_segments_get_one_space_and_empty_ones_vanish() {
        assert_eq!(joined(&[segment("a"), segment(""), segment("b")]), "a b");
        assert_eq!(joined(&[segment(""), segment("a"), segment("")]), "a");
        assert_eq!(joined(&[segment(""), segment("")]), "");
    }

    #[test]
    fn literals_never_double_spaces() {
        let items = [
            segment("a"),
            literal(" "),
            segment(""),
            literal(" "),
            segment("c"),
        ];
        assert_eq!(joined(&items), "a c");
        let items = [segment(""), literal(" on "), segment("main")];
        assert_eq!(joined(&items), "on main");
        let items = [segment("dir"), literal(" on "), segment("")];
        assert_eq!(joined(&items), "dir on");
        assert_eq!(joined(&[segment("a"), literal("|"), segment("b")]), "a|b");
    }

    #[test]
    fn clipping_respects_wide_characters() {
        let line = vec![StyledText::plain("ab中文cd")];
        let clipped = clip(line, 5);
        assert_eq!(clipped, vec![StyledText::plain("ab中…")]);
        assert_eq!(width(&clipped), 5);
        assert!(clip(vec![StyledText::plain("abc")], 0).is_empty());
    }
}
