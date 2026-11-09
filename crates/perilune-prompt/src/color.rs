use std::ffi::OsString;

use perilune_config::{AnsiColor, ColorRef, Rgb, Style};
use unicode_width::UnicodeWidthStr;

/// How much color the terminal understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    None,
    Ansi16,
    Ansi256,
    TrueColor,
}

impl ColorMode {
    /// Reads `NO_COLOR`, `COLORTERM` and `TERM` through `lookup`.
    pub fn detect(lookup: impl Fn(&str) -> Option<OsString>) -> Self {
        let value = |key: &str| {
            lookup(key)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string_lossy().to_ascii_lowercase())
        };
        if value("NO_COLOR").is_some() {
            return ColorMode::None;
        }
        if value("COLORTERM").is_some_and(|term| term == "truecolor" || term == "24bit") {
            return ColorMode::TrueColor;
        }
        if value("TERM").is_some_and(|term| term.contains("256color")) {
            return ColorMode::Ansi256;
        }
        ColorMode::Ansi16
    }
}

/// A run of text drawn in one style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledText {
    pub text: String,
    pub style: Style,
}

impl StyledText {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self::new(text, Style::plain())
    }

    /// Display width in terminal cells.
    pub fn width(&self) -> usize {
        self.text.width()
    }
}

const RESET: &str = "\x1b[0m";

/// Encodes styled runs as text with SGR sequences, resetting after every styled run.
pub fn paint(pieces: &[StyledText], mode: ColorMode) -> String {
    pieces
        .iter()
        .map(|piece| match sgr(piece.style, mode) {
            Some(start) => format!("{start}{}{RESET}", piece.text),
            None => piece.text.clone(),
        })
        .collect()
}

/// Width in terminal cells of text that may contain escape sequences.
pub fn visible_width(text: &str) -> usize {
    perilune_safety::text::strip(text).width()
}

fn sgr(style: Style, mode: ColorMode) -> Option<String> {
    if mode == ColorMode::None {
        return None;
    }
    let attributes = [
        (style.bold, "1"),
        (style.dim, "2"),
        (style.italic, "3"),
        (style.underline, "4"),
    ];
    let codes: Vec<String> = attributes
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, code)| code.to_owned())
        .chain(
            style
                .color
                .map(|color| color_code(color, mode, Layer::Text)),
        )
        .chain(
            style
                .background
                .map(|color| color_code(color, mode, Layer::Background)),
        )
        .collect();
    (!codes.is_empty()).then(|| format!("\x1b[{}m", codes.join(";")))
}

/// Where a color goes: the text, or the cells behind it.
#[derive(Clone, Copy)]
enum Layer {
    Text,
    Background,
}

fn color_code(color: ColorRef, mode: ColorMode, layer: Layer) -> String {
    let (extended, offset) = match layer {
        Layer::Text => (38, 0),
        Layer::Background => (48, 10),
    };
    match (color, mode) {
        (ColorRef::Ansi(AnsiColor(index)), _) => palette_code(index & 15, offset),
        (ColorRef::Rgb(Rgb(r, g, b)), ColorMode::TrueColor) => format!("{extended};2;{r};{g};{b}"),
        (ColorRef::Rgb(rgb), ColorMode::Ansi256) => format!("{extended};5;{}", nearest_256(rgb)),
        (ColorRef::Rgb(rgb), ColorMode::Ansi16 | ColorMode::None) => {
            palette_code(nearest_16(rgb), offset)
        }
    }
}

/// 30-37 and 90-97 for text, ten more for backgrounds, so the terminal's own palette
/// decides the actual color.
fn palette_code(index: u8, offset: u8) -> String {
    if index < 8 {
        (30 + offset + index).to_string()
    } else {
        (90 + offset + index - 8).to_string()
    }
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    let channel = |x: u8, y: u8| u32::from(x.abs_diff(y)).pow(2);
    channel(a.0, b.0) + channel(a.1, b.1) + channel(a.2, b.2)
}

const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

fn nearest_256(rgb: Rgb) -> u8 {
    let level = |value: u8| {
        (0u8..6)
            .min_by_key(|&index| CUBE_LEVELS[usize::from(index)].abs_diff(value))
            .expect("the cube has six levels")
    };
    let (r, g, b) = (level(rgb.0), level(rgb.1), level(rgb.2));
    let cube = Rgb(
        CUBE_LEVELS[usize::from(r)],
        CUBE_LEVELS[usize::from(g)],
        CUBE_LEVELS[usize::from(b)],
    );
    let average = (u16::from(rgb.0) + u16::from(rgb.1) + u16::from(rgb.2)) / 3;
    let gray_index = u8::try_from(average.saturating_sub(3) / 10)
        .unwrap_or(23)
        .min(23);
    let gray_value = 8 + 10 * gray_index;
    let gray = Rgb(gray_value, gray_value, gray_value);
    if distance(rgb, gray) < distance(rgb, cube) {
        232 + gray_index
    } else {
        16 + 36 * r + 6 * g + b
    }
}

/// xterm's default palette, used only to pick the closest slot for an RGB color.
const REFERENCE_16: [Rgb; 16] = [
    Rgb(0, 0, 0),
    Rgb(205, 0, 0),
    Rgb(0, 205, 0),
    Rgb(205, 205, 0),
    Rgb(0, 0, 238),
    Rgb(205, 0, 205),
    Rgb(0, 205, 205),
    Rgb(229, 229, 229),
    Rgb(127, 127, 127),
    Rgb(255, 0, 0),
    Rgb(0, 255, 0),
    Rgb(255, 255, 0),
    Rgb(92, 92, 255),
    Rgb(255, 0, 255),
    Rgb(0, 255, 255),
    Rgb(255, 255, 255),
];

fn nearest_16(rgb: Rgb) -> u8 {
    (0u8..16)
        .min_by_key(|&index| distance(rgb, REFERENCE_16[usize::from(index)]))
        .expect("the palette has sixteen slots")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn detection_follows_the_environment() {
        let truecolor = [("COLORTERM", "truecolor"), ("TERM", "xterm-256color")];
        assert_eq!(ColorMode::detect(env(&truecolor)), ColorMode::TrueColor);
        assert_eq!(
            ColorMode::detect(env(&[("COLORTERM", "24bit")])),
            ColorMode::TrueColor
        );
        assert_eq!(
            ColorMode::detect(env(&[("TERM", "xterm-256color")])),
            ColorMode::Ansi256
        );
        assert_eq!(
            ColorMode::detect(env(&[("TERM", "xterm")])),
            ColorMode::Ansi16
        );
        let no_color = [("NO_COLOR", "1"), ("COLORTERM", "truecolor")];
        assert_eq!(ColorMode::detect(env(&no_color)), ColorMode::None);
        assert_eq!(
            ColorMode::detect(env(&[("NO_COLOR", "")])),
            ColorMode::Ansi16
        );
    }

    #[test]
    fn palette_colors_follow_the_terminal_theme_in_every_mode() {
        let red = [StyledText::new("x", Style::ansi(1))];
        let bright_blue = [StyledText::new("x", Style::ansi(12).bold())];
        for mode in [ColorMode::Ansi16, ColorMode::Ansi256, ColorMode::TrueColor] {
            assert_eq!(paint(&red, mode), "\x1b[31mx\x1b[0m");
            assert_eq!(paint(&bright_blue, mode), "\x1b[1;94mx\x1b[0m");
        }
    }

    #[test]
    fn rgb_colors_degrade_to_what_the_terminal_supports() {
        let orange: Style = "#ff8700 italic underline".parse().unwrap();
        let text = [StyledText::new("x", orange)];
        assert_eq!(
            paint(&text, ColorMode::TrueColor),
            "\x1b[3;4;38;2;255;135;0mx\x1b[0m"
        );
        assert_eq!(
            paint(&text, ColorMode::Ansi256),
            "\x1b[3;4;38;5;208mx\x1b[0m"
        );
        assert_eq!(paint(&text, ColorMode::Ansi16), "\x1b[3;4;33mx\x1b[0m");
    }

    #[test]
    fn grays_map_onto_the_gray_ramp() {
        assert_eq!(nearest_256(Rgb(128, 128, 128)), 244);
        assert_eq!(nearest_256(Rgb(0, 0, 0)), 16);
        assert_eq!(nearest_256(Rgb(255, 255, 255)), 231);
        assert_eq!(nearest_16(Rgb(10, 10, 12)), 0);
    }

    #[test]
    fn no_color_and_plain_text_emit_no_escapes() {
        let styled = [
            StyledText::new("a", Style::ansi(2).bold()),
            StyledText::plain("b"),
        ];
        assert_eq!(paint(&styled, ColorMode::None), "ab");
        assert_eq!(paint(&[StyledText::plain("b")], ColorMode::TrueColor), "b");
    }

    #[test]
    fn backgrounds_degrade_like_colors() {
        let block: Style = "black on #e91e63".parse().unwrap();
        let styled = [StyledText::new("x", block)];
        assert_eq!(
            paint(&styled, ColorMode::TrueColor),
            "\x1b[30;48;2;233;30;99mx\x1b[0m"
        );
        assert_eq!(
            paint(&styled, ColorMode::Ansi256),
            "\x1b[30;48;5;161mx\x1b[0m"
        );
        assert_eq!(paint(&styled, ColorMode::Ansi16), "\x1b[30;101mx\x1b[0m");
        let palette: Style = "on bright-blue".parse().unwrap();
        assert_eq!(
            paint(&[StyledText::new("x", palette)], ColorMode::Ansi16),
            "\x1b[104mx\x1b[0m"
        );
        assert_eq!(paint(&styled, ColorMode::None), "x");
    }

    #[test]
    fn dim_is_supported() {
        let dim = Style {
            dim: true,
            ..Style::plain()
        };
        assert_eq!(
            paint(&[StyledText::new("x", dim)], ColorMode::Ansi16),
            "\x1b[2mx\x1b[0m"
        );
    }

    #[test]
    fn visible_width_ignores_escapes_and_counts_wide_cells() {
        assert_eq!(visible_width("\x1b[1;31m中文\x1b[0m ok"), 7);
    }
}
