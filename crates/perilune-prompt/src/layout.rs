use perilune_config::{PromptBlocks, PromptConfig, PromptLayout, Roles, Style};
use unicode_width::UnicodeWidthChar;

use crate::blocks::{Blocks, Side};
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
    // Blocks are made of color; without it only their edges would show.
    let uncolored;
    let config = if colors == ColorMode::None && config.blocks != PromptBlocks::Off {
        uncolored = PromptConfig {
            blocks: PromptBlocks::Off,
            ..config.clone()
        };
        &uncolored
    } else {
        config
    };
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
    let character = segments::character(input, config, roles);
    let character_style = character
        .last()
        .map_or_else(Style::plain, |piece| piece.style);
    if input.final_rendering && config.transient {
        let transient = Format::parse_lenient(&config.transient_format);
        let lines = split_lines(resolve(&transient, &ctx))
            .iter()
            .map(|line| join(line, character_style, blocks(&ctx, Side::Left)))
            .filter(|line| !line.is_empty())
            .collect();
        return StyledPrompt {
            lines,
            right: Vec::new(),
        };
    }
    let (left_format, right_format) = (
        Format::parse_lenient(&config.format),
        Format::parse_lenient(&config.right_format),
    );
    let right = resolve(&right_format, &ctx);
    let columns = usize::from(input.columns);
    let placed = left_format
        .items()
        .contains(&FormatItem::Segment(SegmentKind::Character));
    let single_line = config.layout == PromptLayout::SingleLine;
    let mut format_lines = split_lines(resolve(&left_format, &ctx));
    // A newline ending the format, as a TOML block often has, adds no line.
    while format_lines.len() > 1 && format_lines.last().is_some_and(Vec::is_empty) {
        format_lines.pop();
    }
    // The right segments join the first line with anything on it, unless that line
    // ends at the character, where they would sit beside the typing.
    let anchor = format_lines
        .iter()
        .position(|items| !items.is_empty())
        .unwrap_or(0);
    let separate = single_line || format_lines[anchor].iter().any(Resolved::is_character);
    let spacers = format_lines.len() > 1;
    let last = format_lines.len() - 1;
    let mut lines: Vec<Vec<StyledText>> = Vec::new();
    for (index, items) in format_lines.into_iter().enumerate() {
        // A line written empty is kept as a spacer; one whose segments are all hidden goes.
        let spacer = spacers && items.is_empty();
        let ends_with_character = single_line && !placed && index == last;
        let reserved = if ends_with_character {
            width(&character) + 2
        } else if items.iter().any(Resolved::is_character) {
            2
        } else {
            0
        };
        let mut line = if index == anchor && !separate {
            info_line(&ctx, items, &right, columns)
        } else {
            fit_left(&ctx, items, columns.saturating_sub(reserved))
        };
        if ends_with_character {
            if !line.is_empty() {
                line.push(StyledText::plain(" "));
            }
            line.extend(character.iter().cloned());
        }
        if spacer || !line.is_empty() {
            lines.push(line);
        }
    }
    if !single_line && !placed {
        lines.push(character);
    }
    StyledPrompt {
        lines,
        right: if separate {
            join(&right, Style::plain(), blocks(&ctx, Side::Right))
        } else {
            Vec::new()
        },
    }
}

/// Breaks the items into lines at each newline written in the format's text.
fn split_lines(items: Vec<Resolved<'_>>) -> Vec<Vec<Resolved<'_>>> {
    let mut lines = vec![Vec::new()];
    for item in items {
        let Resolved::Literal { text, style } = item else {
            lines.last_mut().expect("there is always a line").push(item);
            continue;
        };
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty() {
                let line = lines.last_mut().expect("there is always a line");
                line.push(Resolved::Literal { text: part, style });
            }
        }
    }
    lines
}

enum Resolved<'a> {
    Literal {
        text: &'a str,
        style: Option<Style>,
    },
    Segment {
        kind: Option<SegmentKind>,
        pieces: Vec<StyledText>,
    },
}

impl Resolved<'_> {
    fn is_shown_segment(&self) -> bool {
        matches!(self, Resolved::Segment { pieces, .. } if !pieces.is_empty())
    }

    fn is_character(&self) -> bool {
        matches!(
            self,
            Resolved::Segment {
                kind: Some(SegmentKind::Character),
                ..
            }
        )
    }
}

fn resolve<'a>(format: &'a Format, ctx: &Context<'_>) -> Vec<Resolved<'a>> {
    format
        .items()
        .iter()
        .map(|item| match item {
            FormatItem::Literal(text) => Resolved::Literal { text, style: None },
            FormatItem::Styled { text, style } => Resolved::Literal {
                text,
                style: Some(*style),
            },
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

fn blocks<'a>(ctx: &Context<'a>, side: Side) -> Blocks<'a> {
    Blocks {
        shape: ctx.config.blocks,
        side,
        roles: ctx.roles,
    }
}

/// A line once blocks are drawn: text as written, and what segments show.
enum Part<'r> {
    Literal {
        text: &'r str,
        style: Option<Style>,
    },
    Shown(Vec<StyledText>),
    /// A segment with nothing to show, which still means the line has begun.
    Hidden,
}

/// Chains shown segments that sit side by side into blocks, when they are on. Spaces
/// between blocks give way to their edges; any other text ends a chain, as does the
/// prompt character, which is never a block.
fn parts<'r, 'a: 'r>(
    items: impl IntoIterator<Item = &'r Resolved<'a>>,
    blocks: Blocks<'_>,
) -> Vec<Part<'r>> {
    let mut parts = Vec::new();
    let mut chain: Vec<(Option<SegmentKind>, &'r [StyledText])> = Vec::new();
    // Plain spaces after a block, dropped if another block follows.
    let mut held: Vec<Part<'r>> = Vec::new();
    let end_chain = |parts: &mut Vec<Part<'r>>, chain: &mut Vec<_>| {
        if !chain.is_empty() {
            parts.push(Part::Shown(blocks.chain(chain)));
            chain.clear();
        }
    };
    for item in items {
        match item {
            Resolved::Segment { pieces, .. } if pieces.is_empty() => {
                if chain.is_empty() {
                    parts.push(Part::Hidden);
                }
            }
            Resolved::Segment { kind, pieces }
                if blocks.on() && *kind != Some(SegmentKind::Character) =>
            {
                held.clear();
                chain.push((*kind, pieces));
            }
            Resolved::Literal { text, style }
                if !chain.is_empty()
                    && text.trim().is_empty()
                    && style.is_none_or(|style| style.background.is_none()) =>
            {
                held.push(Part::Literal {
                    text,
                    style: *style,
                });
            }
            Resolved::Literal { text, style } => {
                end_chain(&mut parts, &mut chain);
                parts.append(&mut held);
                parts.push(Part::Literal {
                    text,
                    style: *style,
                });
            }
            Resolved::Segment { pieces, .. } => {
                end_chain(&mut parts, &mut chain);
                parts.append(&mut held);
                parts.push(Part::Shown(pieces.clone()));
            }
        }
    }
    end_chain(&mut parts, &mut chain);
    parts.append(&mut held);
    parts
}

/// Joins adjacent shown segments with one space; literals sit as written, but never
/// double a space or leave one at either end.
fn join<'r, 'a: 'r>(
    items: impl IntoIterator<Item = &'r Resolved<'a>>,
    literal_style: Style,
    blocks: Blocks<'_>,
) -> Vec<StyledText> {
    let mut line: Vec<StyledText> = Vec::new();
    let mut after_segment = false;
    // Text that opens a line keeps its leading spaces, so lines can be indented.
    let mut opening = true;
    for part in parts(items, blocks) {
        match part {
            Part::Hidden => {}
            Part::Shown(pieces) => {
                if after_segment {
                    line.push(StyledText::plain(" "));
                }
                line.extend(pieces);
                after_segment = true;
            }
            Part::Literal { text, style } => {
                let at_space = line.last().is_none_or(|piece| {
                    piece.style.background.is_none()
                        && piece.text.chars().last().is_none_or(char::is_whitespace)
                });
                let text = if at_space && !opening {
                    text.trim_start()
                } else {
                    text
                };
                if !text.is_empty() {
                    line.push(StyledText::new(text, style.unwrap_or(literal_style)));
                }
                after_segment = false;
            }
        }
        opening = false;
    }
    trim_end(line)
}

/// Drops trailing spaces, except those on a background, which show.
fn trim_end(mut line: Vec<StyledText>) -> Vec<StyledText> {
    while let Some(last) = line.last_mut() {
        if last.style.background.is_some() {
            break;
        }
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
    let left_line = join(&left, Style::plain(), blocks(ctx, Side::Left));
    if columns == 0 {
        return beside(
            left_line,
            join(right, Style::plain(), blocks(ctx, Side::Right)),
            1,
        );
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
        let right_line = join(kept, Style::plain(), blocks(ctx, Side::Right));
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

/// Shortens the directory one component at a time, then leaves out whole blocks from the
/// end, then cuts the line, to fit `max` cells.
fn fit_left(ctx: &Context<'_>, mut items: Vec<Resolved<'_>>, max: usize) -> Vec<StyledText> {
    let line = join(&items, Style::plain(), blocks(ctx, Side::Left));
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
        let line = join(&items, Style::plain(), blocks(ctx, Side::Left));
        if width(&line) <= max {
            return line;
        }
    }
    if blocks(ctx, Side::Left).on()
        && let Some(line) = without_last_blocks(ctx, &items, max)
    {
        return line;
    }
    clip(join(&items, Style::plain(), blocks(ctx, Side::Left)), max)
}

/// The line with the fewest blocks left out from the end that fits, keeping at least one
/// and the prompt character. A cut block would lose its end edge.
fn without_last_blocks(
    ctx: &Context<'_>,
    items: &[Resolved<'_>],
    max: usize,
) -> Option<Vec<StyledText>> {
    let shown: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.is_shown_segment() && !item.is_character())
        .map(|(index, _)| index)
        .collect();
    (1..shown.len()).find_map(|dropped| {
        let hidden = &shown[shown.len() - dropped..];
        let kept = items
            .iter()
            .enumerate()
            .filter(|(index, _)| !hidden.contains(index))
            .map(|(_, item)| item);
        let line = join(kept, Style::plain(), blocks(ctx, Side::Left));
        (width(&line) <= max).then_some(line)
    })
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
        Resolved::Literal { text, style: None }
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
        let off = Blocks {
            shape: PromptBlocks::Off,
            side: Side::Left,
            roles: &Roles::default(),
        };
        join(items, Style::plain(), off)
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
