use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    pub fn luminance(self) -> f32 {
        let channel = |value: u8| f32::from(value) / 255.0;
        0.2126 * channel(self.0) + 0.7152 * channel(self.1) + 0.0722 * channel(self.2)
    }

    pub fn mix(self, other: Rgb, amount: f32) -> Rgb {
        let blend =
            |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
        Rgb(
            blend(self.0, other.0),
            blend(self.1, other.1),
            blend(self.2, other.2),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a color; use #rrggbb or a palette name such as blue or bright-black")]
pub struct InvalidColor(pub String);

impl FromStr for Rgb {
    type Err = InvalidColor;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidColor(text.to_owned());
        let hex = text.strip_prefix('#').ok_or_else(invalid)?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| invalid());
        Ok(Rgb(channel(0)?, channel(2)?, channel(4)?))
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// One of the sixteen ANSI palette slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnsiColor(pub u8);

const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];

impl AnsiColor {
    pub fn name(self) -> &'static str {
        ANSI_NAMES[usize::from(self.0 & 15)]
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let normalized = name.replace('_', "-");
        ANSI_NAMES
            .iter()
            .position(|candidate| *candidate == normalized)
            .map(|index| Self(index as u8))
    }
}

/// A color in a style: a palette slot, so it follows the terminal theme, or a fixed RGB value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorRef {
    Ansi(AnsiColor),
    Rgb(Rgb),
}

impl FromStr for ColorRef {
    type Err = InvalidColor;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.starts_with('#') {
            return text.parse().map(ColorRef::Rgb);
        }
        AnsiColor::from_name(text)
            .map(ColorRef::Ansi)
            .ok_or_else(|| InvalidColor(text.to_owned()))
    }
}

impl fmt::Display for ColorRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ColorRef::Ansi(color) => f.write_str(color.name()),
            ColorRef::Rgb(rgb) => rgb.fmt(f),
        }
    }
}

/// Text styling written as space-separated words, for example `"bold cyan"`, `"#ff8800 italic"`
/// or `"white on #e91e63"`, where the color after `on` fills the cells behind the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Style {
    pub color: Option<ColorRef>,
    pub background: Option<ColorRef>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Style {
    pub const fn plain() -> Self {
        Self {
            color: None,
            background: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
        }
    }

    pub const fn ansi(index: u8) -> Self {
        Self {
            color: Some(ColorRef::Ansi(AnsiColor(index))),
            ..Self::plain()
        }
    }

    pub const fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a style; combine one color with bold, dim, italic or underline, and `on` a color for the background"
)]
pub struct InvalidStyle(pub String);

impl FromStr for Style {
    type Err = InvalidStyle;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidStyle(text.to_owned());
        let mut style = Style::plain();
        let mut words = text.split_whitespace();
        while let Some(word) = words.next() {
            match word {
                "bold" => style.bold = true,
                "dim" => style.dim = true,
                "italic" => style.italic = true,
                "underline" => style.underline = true,
                "plain" | "none" => {}
                "on" if style.background.is_none() => {
                    let color = words.next().ok_or_else(invalid)?;
                    style.background = Some(color.parse().map_err(|_| invalid())?);
                }
                color if style.color.is_none() => {
                    style.color = Some(color.parse().map_err(|_| invalid())?);
                }
                _ => return Err(invalid()),
            }
        }
        Ok(style)
    }
}

impl fmt::Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut words = Vec::new();
        for (on, word) in [
            (self.bold, "bold"),
            (self.dim, "dim"),
            (self.italic, "italic"),
            (self.underline, "underline"),
        ] {
            if on {
                words.push(word.to_owned());
            }
        }
        if let Some(color) = self.color {
            words.push(color.to_string());
        }
        if let Some(background) = self.background {
            words.push(format!("on {background}"));
        }
        if words.is_empty() {
            return f.write_str("plain");
        }
        f.write_str(&words.join(" "))
    }
}

macro_rules! string_serde {
    ($type:ty, $name:literal, $description:literal) => {
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $type {
            fn schema_name() -> Cow<'static, str> {
                $name.into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({ "type": "string", "description": $description })
            }
        }
    };
}

string_serde!(Rgb, "Rgb", "A color as #rrggbb");
string_serde!(
    ColorRef,
    "Color",
    "A palette name such as blue or bright-black, or #rrggbb"
);
string_serde!(
    Style,
    "Style",
    "A color plus any of bold, dim, italic, underline, and `on` a color for the background"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_parse_words_in_any_order() {
        let style: Style = "bold bright-blue".parse().unwrap();
        assert_eq!(style, Style::ansi(12).bold());
        let style: Style = "#ff8800 italic".parse().unwrap();
        assert_eq!(style.color, Some(ColorRef::Rgb(Rgb(0xff, 0x88, 0))));
        assert!(style.italic);
    }

    #[test]
    fn bad_styles_are_rejected() {
        assert!("bold blink".parse::<Style>().is_err());
        assert!("red blue".parse::<Style>().is_err());
        assert!("#12345".parse::<Style>().is_err());
    }

    #[test]
    fn styles_round_trip_through_text() {
        for text in [
            "bold cyan",
            "dim italic #102030",
            "plain",
            "underline bright_white",
        ] {
            let style: Style = text.parse().unwrap();
            assert_eq!(style.to_string().parse::<Style>().unwrap(), style);
        }
    }

    #[test]
    fn a_background_follows_on() {
        let style: Style = "bold white on #e91e63".parse().unwrap();
        assert_eq!(style.color, Some(ColorRef::Ansi(AnsiColor(7))));
        assert_eq!(style.background, Some(ColorRef::Rgb(Rgb(0xe9, 0x1e, 0x63))));
        assert!(style.bold);
        let style: Style = "on blue".parse().unwrap();
        assert_eq!(
            (style.color, style.background),
            (None, Some(ColorRef::Ansi(AnsiColor(4))))
        );
        for text in ["bold white on #e91e63", "on blue", "dim on bright-black"] {
            let style: Style = text.parse().unwrap();
            assert_eq!(style.to_string().parse::<Style>().unwrap(), style, "{text}");
        }
        for bad in [
            "on",
            "white on",
            "on bold",
            "on red on blue",
            "on red blue green",
        ] {
            assert!(bad.parse::<Style>().is_err(), "{bad}");
        }
    }

    #[test]
    fn colors_mix_and_measure() {
        assert_eq!(
            Rgb(0, 0, 0).mix(Rgb(255, 255, 255), 0.5),
            Rgb(128, 128, 128)
        );
        assert!(Rgb(255, 255, 255).luminance() > Rgb(20, 20, 30).luminance());
    }
}
