//! The summary laid out as styled lines that a terminal or a GUI preview can draw.

use std::fmt::Write as _;

use perilune_config::{ColorRef, FetchColors, FetchConfig, FetchField, Rgb, Theme};
use perilune_safety::text::strip;
use unicode_width::UnicodeWidthStr;

use crate::art::{Art, check};
use crate::system::SystemInfo;

const DOT: &str = "●";

/// A run of text in one style; `None` keeps the terminal's own foreground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub color: Option<Rgb>,
    pub bold: bool,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self::colored(text, None)
    }

    pub fn colored(text: impl Into<String>, color: Option<Rgb>) -> Self {
        Self {
            text: text.into(),
            color,
            bold: false,
        }
    }

    fn key(text: impl Into<String>, color: Option<Rgb>) -> Self {
        Self {
            bold: true,
            ..Self::colored(text, color)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    pub spans: Vec<Span>,
}

impl Line {
    /// Width in terminal cells.
    pub fn width(&self) -> usize {
        self.spans.iter().map(|span| span.text.width()).sum()
    }

    /// The text without any styling.
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

/// Art on the left, each row in its own color, then `gap` spaces and the configured
/// fields. Fields `info` lacks are skipped, hidden characters in values are removed, and
/// art that fails [`check`] falls back to the built-in moon.
pub fn render(config: &FetchConfig, info: &SystemInfo, theme: &Theme) -> Vec<Line> {
    let art = art(config);
    let colors = Colors::new(config, theme);
    let rows: Vec<Line> = config
        .fields
        .iter()
        .filter_map(|field| row(*field, info, &colors))
        .collect();
    let height = art.lines.len().max(rows.len());
    let gap = usize::from(config.gap);
    let mut rows = rows.into_iter();
    (0..height)
        .map(|index| {
            let mut spans = Vec::new();
            let art_line = art.lines.get(index).map_or("", String::as_str);
            if !art_line.is_empty() {
                spans.push(Span::colored(art_line, colors.art(index)));
            }
            if let Some(row) = rows.next().filter(|row| !row.spans.is_empty()) {
                let pad = art.width.saturating_sub(art_line.width()) + gap;
                spans.push(Span::plain(" ".repeat(pad)));
                spans.extend(row.spans);
            }
            Line { spans }
        })
        .collect()
}

/// The lines with 24-bit color and bold as SGR sequences, each line ending in a newline.
pub fn to_ansi(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        for span in &line.spans {
            let mut params = Vec::new();
            if span.bold {
                params.push("1".to_owned());
            }
            if let Some(Rgb(r, g, b)) = span.color {
                params.push(format!("38;2;{r};{g};{b}"));
            }
            if params.is_empty() {
                out.push_str(&span.text);
            } else {
                // Writing to a String cannot fail.
                write!(out, "\x1b[{}m{}\x1b[0m", params.join(";"), span.text).ok();
            }
        }
        out.push('\n');
    }
    out
}

fn art(config: &FetchConfig) -> Art {
    if config.art.trim().is_empty() {
        return Art::moon();
    }
    check(&config.art).unwrap_or_else(|_| Art::moon())
}

struct Colors {
    key: Option<Rgb>,
    /// Parts given a color of their own in `[fetch.colors]`.
    parts: Vec<(&'static str, Rgb)>,
    accent: Option<Rgb>,
    art: Vec<Option<Rgb>>,
    ansi: [Rgb; 16],
}

impl Colors {
    /// Colors that do not parse fall back to the accent; validation reports them.
    fn new(config: &FetchConfig, theme: &Theme) -> Self {
        let ansi = theme.palette.ansi();
        let resolve = |color: ColorRef| match color {
            ColorRef::Rgb(rgb) => rgb,
            ColorRef::Ansi(slot) => ansi[usize::from(slot.0 & 15)],
        };
        let parse = |text: &str| text.parse::<ColorRef>().ok().map(resolve);
        let accent = theme.roles.accent.color.map(resolve);
        Self {
            key: parse(&config.key_color).or(accent),
            parts: FetchColors::PARTS
                .iter()
                .filter_map(|part| Some((*part, parse(config.colors.get(part)?)?)))
                .collect(),
            accent,
            art: config
                .art_colors
                .iter()
                .map(|color| parse(color).or(accent))
                .collect(),
            ansi,
        }
    }

    fn own(&self, part: &str) -> Option<Rgb> {
        self.parts
            .iter()
            .find(|(name, _)| *name == part)
            .map(|(_, rgb)| *rgb)
    }

    /// A label's own color, else the key color.
    fn label(&self, part: &str) -> Option<Rgb> {
        self.own(part).or(self.key)
    }

    fn art(&self, row: usize) -> Option<Rgb> {
        self.art
            .get(row)
            .or(self.art.last())
            .copied()
            .unwrap_or(self.accent)
    }

    fn level(&self, level: Level) -> Option<Rgb> {
        Some(match level {
            Level::Good => self.ansi[2],
            Level::Fair => self.ansi[3],
            Level::Poor => self.ansi[1],
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Good,
    Fair,
    Poor,
}

fn memory_level(percent: u8) -> Level {
    match percent {
        0..50 => Level::Good,
        50..80 => Level::Fair,
        _ => Level::Poor,
    }
}

fn battery_level(percent: u8) -> Level {
    match percent {
        50.. => Level::Good,
        20.. => Level::Fair,
        _ => Level::Poor,
    }
}

fn row(field: FetchField, info: &SystemInfo, colors: &Colors) -> Option<Line> {
    let keyed = |key: &str, part: &str, value: &Option<String>| {
        let value = strip(value.as_deref()?);
        (!value.is_empty()).then(|| Line {
            spans: vec![
                Span::key(key, colors.label(part)),
                Span::plain(" "),
                Span::plain(value),
            ],
        })
    };
    match field {
        FetchField::Title => {
            let title = info.title.as_ref()?;
            Some(Line {
                spans: vec![
                    Span::key(strip(&title.user), colors.label("user")),
                    Span::colored("@", colors.own("at")),
                    Span::key(strip(&title.host), colors.label("hostname")),
                ],
            })
        }
        FetchField::Separator => {
            let title = info.title.as_ref()?;
            let width = strip(&title.user).width() + 1 + strip(&title.host).width();
            Some(Line {
                spans: vec![Span::colored("-".repeat(width), colors.own("separator"))],
            })
        }
        FetchField::Os => keyed("OS", "os", &info.os),
        FetchField::Host => keyed("Host", "host", &info.host),
        FetchField::Kernel => keyed("Kernel", "kernel", &info.kernel),
        FetchField::Uptime => keyed("Uptime", "uptime", &info.uptime),
        FetchField::Packages => keyed("Packages", "packages", &info.packages),
        FetchField::Terminal => keyed("Terminal", "terminal", &info.terminal),
        FetchField::Cpu => keyed("CPU", "cpu", &info.cpu),
        FetchField::Gpu => keyed("GPU", "gpu", &info.gpu),
        FetchField::Memory => {
            let memory = info.memory?;
            let percent = memory.percent();
            Some(Line {
                spans: vec![
                    Span::key("Memory", colors.label("memory")),
                    Span::plain(format!(
                        " {:.2} GiB / {:.2} GiB (",
                        memory.used_gib(),
                        memory.total_gib()
                    )),
                    Span::colored(format!("{percent}%"), colors.level(memory_level(percent))),
                    Span::plain(")"),
                ],
            })
        }
        FetchField::Battery => {
            let battery = info.battery.as_ref()?;
            let percent = battery.percent;
            Some(Line {
                spans: vec![
                    Span::key("Battery", colors.label("battery")),
                    Span::plain(" "),
                    Span::colored(format!("{percent}%"), colors.level(battery_level(percent))),
                    Span::plain(format!(" [{}]", strip(&battery.state))),
                ],
            })
        }
        FetchField::Blank => Some(Line::default()),
        FetchField::Colors => {
            let mut spans = Vec::new();
            for (index, color) in colors.ansi[..8].iter().enumerate() {
                if index > 0 {
                    spans.push(Span::plain(" "));
                }
                spans.push(Span::colored(DOT, Some(*color)));
            }
            Some(Line { spans })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{Battery, Memory, Title};

    const GIB: u64 = 1024 * 1024 * 1024;

    fn info() -> SystemInfo {
        SystemInfo {
            title: Some(Title {
                user: "fuyu".into(),
                host: "moon".into(),
            }),
            os: Some("macOS Tahoe 26.6.2 (25G83) arm64".into()),
            host: Some("MacBook Pro (14-inch, Nov 2023)".into()),
            kernel: Some("Darwin 25.6.0".into()),
            uptime: Some("4 days, 5 hours, 11 mins".into()),
            packages: Some("136 (brew), 4 (brew-cask)".into()),
            terminal: Some("Perilune 0.1.0".into()),
            cpu: Some("Apple M3 Pro (12) @ 4.06 GHz".into()),
            gpu: Some("Apple M3 Pro (18) [Integrated]".into()),
            memory: Some(Memory {
                used_bytes: 9 * GIB,
                total_bytes: 18 * GIB,
            }),
            battery: Some(Battery {
                percent: 100,
                state: "AC Connected".into(),
            }),
        }
    }

    fn theme() -> Theme {
        Theme::default_dark()
    }

    fn config(art: &str, fields: &[FetchField]) -> FetchConfig {
        FetchConfig {
            art: art.into(),
            fields: fields.to_vec(),
            gap: 2,
            ..FetchConfig::default()
        }
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::text).collect()
    }

    fn span<'a>(line: &'a Line, text: &str) -> &'a Span {
        line.spans
            .iter()
            .find(|span| span.text == text)
            .unwrap_or_else(|| panic!("no span {text:?} in {line:?}"))
    }

    #[test]
    fn the_default_fields_read_like_fastfetch() {
        let lines = render(
            &config("x", &FetchConfig::default().fields),
            &info(),
            &theme(),
        );
        assert_eq!(
            texts(&lines),
            [
                "x  fuyu@moon",
                "   ---------",
                "   OS macOS Tahoe 26.6.2 (25G83) arm64",
                "   Host MacBook Pro (14-inch, Nov 2023)",
                "   Kernel Darwin 25.6.0",
                "   Uptime 4 days, 5 hours, 11 mins",
                "   Packages 136 (brew), 4 (brew-cask)",
                "   Terminal Perilune 0.1.0",
                "   CPU Apple M3 Pro (12) @ 4.06 GHz",
                "   GPU Apple M3 Pro (18) [Integrated]",
                "   Memory 9.00 GiB / 18.00 GiB (50%)",
                "   Battery 100% [AC Connected]",
                "",
                "   ● ● ● ● ● ● ● ●",
            ]
        );
    }

    #[test]
    fn the_default_config_puts_the_summary_beside_the_moon() {
        let moon = Art::moon();
        let lines = render(&FetchConfig::default(), &info(), &theme());
        assert_eq!(lines.len(), 14);
        let column = moon.width + 4;
        for (index, line) in lines.iter().enumerate() {
            let text = line.text();
            let art = moon.lines.get(index).map_or("", String::as_str);
            assert!(text.starts_with(art), "{text:?}");
            if index == 12 {
                assert_eq!(text, art, "the blank row adds nothing");
                continue;
            }
            let padding = column - art.width();
            let rest = &text[art.len()..];
            assert!(
                rest.starts_with(&" ".repeat(padding)) && !rest[padding..].starts_with(' '),
                "row {index} starts its info at cell {column}: {text:?}"
            );
        }
        assert!(lines[0].text().ends_with("fuyu@moon"));
        assert!(lines[13].text().ends_with('●'));
    }

    #[test]
    fn art_taller_than_the_info_keeps_its_rows_unpadded() {
        let lines = render(
            &config("/\\\n||\n||\n\\/", &[FetchField::Os, FetchField::Kernel]),
            &info(),
            &theme(),
        );
        assert_eq!(
            texts(&lines),
            [
                "/\\  OS macOS Tahoe 26.6.2 (25G83) arm64",
                "||  Kernel Darwin 25.6.0",
                "||",
                "\\/",
            ]
        );
    }

    #[test]
    fn info_taller_than_the_art_is_padded_to_the_art_width() {
        let lines = render(
            &config(
                "abc\nd",
                &[
                    FetchField::Title,
                    FetchField::Separator,
                    FetchField::Kernel,
                    FetchField::Blank,
                    FetchField::Uptime,
                ],
            ),
            &info(),
            &theme(),
        );
        assert_eq!(
            texts(&lines),
            [
                "abc  fuyu@moon",
                "d    ---------",
                "     Kernel Darwin 25.6.0",
                "",
                "     Uptime 4 days, 5 hours, 11 mins",
            ]
        );
    }

    #[test]
    fn wide_art_is_padded_by_cells() {
        let lines = render(
            &config("月月\n⣿", &[FetchField::Kernel, FetchField::Uptime]),
            &info(),
            &theme(),
        );
        assert_eq!(
            texts(&lines),
            [
                "月月  Kernel Darwin 25.6.0",
                "⣿     Uptime 4 days, 5 hours, 11 mins"
            ]
        );
        assert_eq!(lines[0].width(), 4 + 2 + 20);
    }

    #[test]
    fn missing_fields_are_skipped() {
        let sparse = SystemInfo {
            kernel: Some("Linux 6.11".into()),
            ..SystemInfo::default()
        };
        let lines = render(
            &config("x", &FetchConfig::default().fields),
            &sparse,
            &theme(),
        );
        assert_eq!(
            texts(&lines),
            ["x  Kernel Linux 6.11", "", "   ● ● ● ● ● ● ● ●"]
        );
    }

    #[test]
    fn keys_use_the_key_color_and_values_stay_plain() {
        let theme = theme();
        let mut fetch = config("x", &[FetchField::Title, FetchField::Os]);
        fetch.key_color = "#ff8800".into();
        let lines = render(&fetch, &info(), &theme);
        let orange = Some(Rgb(0xff, 0x88, 0));
        assert_eq!(span(&lines[0], "fuyu").color, orange);
        assert!(span(&lines[0], "fuyu").bold);
        assert_eq!(span(&lines[0], "@").color, None);
        assert_eq!(span(&lines[0], "moon").color, orange);
        assert_eq!(span(&lines[1], "OS").color, orange);
        assert_eq!(
            span(&lines[1], "macOS Tahoe 26.6.2 (25G83) arm64").color,
            None
        );

        fetch.key_color = String::new();
        let accent = match theme.roles.accent.color {
            Some(ColorRef::Ansi(slot)) => theme.palette.ansi()[usize::from(slot.0)],
            Some(ColorRef::Rgb(rgb)) => rgb,
            None => unreachable!("built-in themes have an accent color"),
        };
        let lines = render(&fetch, &info(), &theme);
        assert_eq!(span(&lines[1], "OS").color, Some(accent));
    }

    #[test]
    fn each_part_takes_its_own_color_over_the_key_color() {
        let theme = theme();
        let mut fetch = config(
            "x",
            &[
                FetchField::Title,
                FetchField::Separator,
                FetchField::Os,
                FetchField::Cpu,
            ],
        );
        fetch.key_color = "#ff8800".into();
        fetch.colors.hostname = "#cba6f7".into();
        fetch.colors.at = "#010203".into();
        fetch.colors.separator = "red".into();
        fetch.colors.os = "#89b4fa".into();
        let lines = render(&fetch, &info(), &theme);
        let orange = Some(Rgb(0xff, 0x88, 0));
        assert_eq!(span(&lines[0], "fuyu").color, orange);
        assert_eq!(span(&lines[0], "@").color, Some(Rgb(1, 2, 3)));
        assert_eq!(span(&lines[0], "moon").color, Some(Rgb(0xcb, 0xa6, 0xf7)));
        assert!(span(&lines[0], "moon").bold);
        assert_eq!(span(&lines[1], "---------").color, Some(theme.palette.red));
        assert_eq!(span(&lines[2], "OS").color, Some(Rgb(0x89, 0xb4, 0xfa)));
        assert_eq!(span(&lines[3], "CPU").color, orange);
    }

    #[test]
    fn art_rows_take_their_colors_in_order_and_reuse_the_last() {
        let theme = theme();
        let mut fetch = config("a\nb\nc", &[]);
        fetch.art_colors = vec!["#010203".into(), "red".into()];
        let lines = render(&fetch, &info(), &theme);
        let colors: Vec<_> = lines.iter().map(|line| line.spans[0].color).collect();
        let red = theme.palette.red;
        assert_eq!(colors, [Some(Rgb(1, 2, 3)), Some(red), Some(red)]);

        fetch.art_colors.clear();
        let accent = Colors::new(&fetch, &theme).accent;
        let lines = render(&fetch, &info(), &theme);
        assert!(lines.iter().all(|line| line.spans[0].color == accent));
    }

    #[test]
    fn memory_percent_turns_yellow_at_half_and_red_at_four_fifths() {
        assert_eq!(memory_level(0), Level::Good);
        assert_eq!(memory_level(49), Level::Good);
        assert_eq!(memory_level(50), Level::Fair);
        assert_eq!(memory_level(79), Level::Fair);
        assert_eq!(memory_level(80), Level::Poor);
        assert_eq!(memory_level(100), Level::Poor);

        let theme = theme();
        let mut info = info();
        info.memory = Some(Memory {
            used_bytes: 15 * GIB,
            total_bytes: 18 * GIB,
        });
        let lines = render(&config("x", &[FetchField::Memory]), &info, &theme);
        assert_eq!(lines[0].text(), "x  Memory 15.00 GiB / 18.00 GiB (83%)");
        assert_eq!(span(&lines[0], "83%").color, Some(theme.palette.red));
    }

    #[test]
    fn battery_percent_turns_yellow_below_half_and_red_below_a_fifth() {
        assert_eq!(battery_level(100), Level::Good);
        assert_eq!(battery_level(50), Level::Good);
        assert_eq!(battery_level(49), Level::Fair);
        assert_eq!(battery_level(20), Level::Fair);
        assert_eq!(battery_level(19), Level::Poor);

        let theme = theme();
        let mut info = info();
        info.battery = Some(Battery {
            percent: 35,
            state: "Discharging".into(),
        });
        let lines = render(&config("x", &[FetchField::Battery]), &info, &theme);
        assert_eq!(lines[0].text(), "x  Battery 35% [Discharging]");
        assert_eq!(span(&lines[0], "35%").color, Some(theme.palette.yellow));
    }

    #[test]
    fn the_color_row_shows_the_first_eight_palette_slots() {
        let theme = theme();
        let lines = render(&config("x", &[FetchField::Colors]), &info(), &theme);
        let dots: Vec<_> = lines[0]
            .spans
            .iter()
            .filter(|span| span.text == DOT)
            .map(|span| span.color)
            .collect();
        let expected: Vec<_> = theme.palette.ansi()[..8]
            .iter()
            .copied()
            .map(Some)
            .collect();
        assert_eq!(dots, expected);
    }

    #[test]
    fn hidden_characters_in_values_are_removed() {
        let mut info = info();
        info.terminal = Some("Evil\x1b]0;pwned\x07\u{202e}Term".into());
        let lines = render(&config("x", &[FetchField::Terminal]), &info, &theme());
        assert_eq!(lines[0].text(), "x  Terminal EvilTerm");
    }

    #[test]
    fn empty_or_invalid_art_draws_the_moon() {
        let moon = Art::moon();
        for art in ["", "  \n ", "bad\u{202e}"] {
            let lines = render(&config(art, &[]), &info(), &theme());
            assert_eq!(texts(&lines), moon.lines, "{art:?}");
        }
    }

    #[test]
    fn ansi_output_uses_truecolor_and_resets_each_span() {
        let lines = vec![
            Line {
                spans: vec![Span::key("OS", Some(Rgb(1, 2, 3))), Span::plain(" macOS")],
            },
            Line::default(),
            Line {
                spans: vec![Span::colored("●", Some(Rgb(255, 0, 0)))],
            },
        ];
        assert_eq!(
            to_ansi(&lines),
            "\x1b[1;38;2;1;2;3mOS\x1b[0m macOS\n\n\x1b[38;2;255;0;0m●\x1b[0m\n"
        );
    }
}
