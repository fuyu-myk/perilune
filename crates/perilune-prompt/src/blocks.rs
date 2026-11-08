//! Segments drawn as colored blocks: each padded on its own background, and the edge
//! where one block meets the next drawn in one block's color on the other's.

use perilune_config::{AnsiColor, ColorRef, PromptBlocks, Roles, Style};

use crate::color::StyledText;
use crate::format::SegmentKind;
use crate::toolchain::Toolchain;

/// For segments whose own runs carry no color.
const FALLBACK: ColorRef = ColorRef::Ansi(AnsiColor(4));

/// Which way edges point: away from the left of the line, or toward its right end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

/// The glyphs a shape draws around a chain of blocks.
struct Edges {
    start: Option<char>,
    between: char,
    end: Option<char>,
    /// Whether an edge between two blocks is drawn in the later block's color.
    later: bool,
}

fn edges(shape: PromptBlocks, side: Side) -> Option<Edges> {
    const ARROW: char = '\u{e0b0}';
    const ARROW_BACK: char = '\u{e0b2}';
    const ROUND_END: char = '\u{e0b4}';
    const ROUND_START: char = '\u{e0b6}';
    const SLANT_BACK: char = '\u{e0ba}';
    const SLANT: char = '\u{e0bc}';
    let edges = |start, between, end, later| Edges {
        start,
        between,
        end,
        later,
    };
    Some(match (shape, side) {
        (PromptBlocks::Off, _) => return None,
        (PromptBlocks::Powerline, Side::Left) => edges(None, ARROW, Some(ARROW), false),
        (PromptBlocks::Round, Side::Left) => {
            edges(Some(ROUND_START), ROUND_END, Some(ROUND_END), false)
        }
        (PromptBlocks::Slant, Side::Left) => edges(None, SLANT, Some(SLANT), false),
        (PromptBlocks::Powerline, Side::Right) => edges(Some(ARROW_BACK), ARROW_BACK, None, true),
        (PromptBlocks::Round, Side::Right) => {
            edges(Some(ROUND_START), ROUND_START, Some(ROUND_END), true)
        }
        (PromptBlocks::Slant, Side::Right) => edges(Some(SLANT_BACK), SLANT_BACK, None, true),
    })
}

/// Segments drawn as blocks with this shape on this side, or `None` when blocks are off.
#[derive(Clone, Copy)]
pub(crate) struct Blocks<'a> {
    pub shape: PromptBlocks,
    pub side: Side,
    pub roles: &'a Roles,
}

impl Blocks<'_> {
    pub fn on(&self) -> bool {
        self.shape != PromptBlocks::Off
    }

    /// The shown segments of one chain as blocks, with their edges.
    pub fn chain(&self, segments: &[(Option<SegmentKind>, &[StyledText])]) -> Vec<StyledText> {
        let Some(edges) = edges(self.shape, self.side) else {
            return segments
                .iter()
                .flat_map(|(_, pieces)| pieces.iter().cloned())
                .collect();
        };
        let painted: Vec<(Style, ColorRef)> = segments
            .iter()
            .map(|(kind, pieces)| self.colors(*kind, pieces))
            .collect();
        let edge = |glyph: char, color: ColorRef, behind: Option<ColorRef>| {
            let style = Style {
                color: Some(color),
                background: behind,
                ..Style::plain()
            };
            StyledText::new(glyph.to_string(), style)
        };
        let mut out = Vec::new();
        for (index, ((_, pieces), (text, background))) in segments.iter().zip(&painted).enumerate()
        {
            match index.checked_sub(1).map(|before| painted[before].1) {
                None => out.extend(edges.start.map(|glyph| edge(glyph, *background, None))),
                Some(earlier) if edges.later => {
                    out.push(edge(edges.between, *background, Some(earlier)));
                }
                Some(earlier) => out.push(edge(edges.between, earlier, Some(*background))),
            }
            out.push(StyledText::new(" ", *text));
            out.extend(
                pieces
                    .iter()
                    .map(|piece| StyledText::new(piece.text.clone(), on_block(piece.style, *text))),
            );
            out.push(StyledText::new(" ", *text));
        }
        if let (Some(glyph), Some((_, last))) = (edges.end, painted.last()) {
            out.push(edge(glyph, *last, None));
        }
        out
    }

    /// The text style and background of a segment's block.
    fn colors(&self, kind: Option<SegmentKind>, pieces: &[StyledText]) -> (Style, ColorRef) {
        let role = block_role(kind, self.roles);
        let background = role
            .background
            .or_else(|| pieces.iter().find_map(|piece| piece.style.color))
            .unwrap_or(FALLBACK);
        let shared = self.roles.block_text;
        let text = Style {
            color: role.color.or(shared.color),
            background: Some(background),
            ..on_block(shared, role)
        };
        (text, background)
    }
}

fn block_role(kind: Option<SegmentKind>, roles: &Roles) -> Style {
    match kind {
        Some(SegmentKind::Host | SegmentKind::User | SegmentKind::Hostname) => roles.host_block,
        Some(SegmentKind::Directory) => roles.directory_block,
        Some(SegmentKind::Git) => roles.git_block,
        Some(SegmentKind::Trust) => roles.trust_block,
        Some(SegmentKind::Status) => roles.status_block,
        Some(SegmentKind::Duration) => roles.duration_block,
        Some(SegmentKind::Time) => roles.time_block,
        Some(SegmentKind::Jobs) => roles.jobs_block,
        Some(SegmentKind::Toolchain(tool)) => match tool {
            Toolchain::Dotnet => roles.dotnet_block,
            Toolchain::Node => roles.node_block,
            Toolchain::Rust => roles.rust_block,
            Toolchain::Python => roles.python_block,
            Toolchain::Go => roles.go_block,
            Toolchain::Java => roles.java_block,
            Toolchain::Ruby => roles.ruby_block,
            Toolchain::Php => roles.php_block,
            Toolchain::Deno => roles.deno_block,
            Toolchain::Bun => roles.bun_block,
        },
        Some(SegmentKind::Character) | None => roles.plugin_block,
    }
}

/// A run's own emphasis in the block's colors.
fn on_block(run: Style, block: Style) -> Style {
    Style {
        bold: run.bold || block.bold,
        dim: run.dim || block.dim,
        italic: run.italic || block.italic,
        underline: run.underline || block.underline,
        ..block
    }
}
