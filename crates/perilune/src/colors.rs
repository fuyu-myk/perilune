//! The active theme resolved into the colors the grid and chrome need.

use perilune_config::{ColorRef, Rgb, Theme, Variant};
use perilune_render::Srgb;
use perilune_term::alacritty_terminal::term::TermMode;
use perilune_term::alacritty_terminal::term::color::Colors;
use perilune_term::alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as VteRgb};
use perilune_term::color_scheme;

const DIM_FACTOR: f32 = 0.66;

#[derive(Debug, Clone, PartialEq)]
pub struct RenderPalette {
    pub variant: Variant,
    pub foreground: Srgb,
    pub background: Srgb,
    pub cursor: Srgb,
    pub cursor_text: Srgb,
    pub selection_background: Srgb,
    pub selection_foreground: Option<Srgb>,
    pub indexed: [Srgb; 256],
}

fn srgb(rgb: Rgb) -> Srgb {
    [rgb.0, rgb.1, rgb.2]
}

impl RenderPalette {
    pub fn from_theme(theme: &Theme) -> Self {
        let palette = &theme.palette;
        let ansi = palette.ansi();
        let indexed = std::array::from_fn(|index| match index {
            0..16 => srgb(ansi[index]),
            16..232 => {
                let cube = index - 16;
                let level = |value: usize| {
                    if value == 0 {
                        0
                    } else {
                        (55 + value * 40) as u8
                    }
                };
                [level(cube / 36), level((cube / 6) % 6), level(cube % 6)]
            }
            _ => {
                let gray = (8 + (index - 232) * 10) as u8;
                [gray, gray, gray]
            }
        });
        Self {
            variant: theme.variant,
            foreground: srgb(palette.foreground),
            background: srgb(palette.background),
            cursor: srgb(palette.cursor),
            cursor_text: srgb(palette.cursor_text),
            selection_background: srgb(palette.selection_background),
            selection_foreground: palette.selection_foreground.map(srgb),
            indexed,
        }
    }

    /// A colour from config: a theme slot, so it follows the theme, or a fixed one.
    pub fn color(&self, color: ColorRef) -> Srgb {
        match color {
            ColorRef::Ansi(ansi) => self.indexed[usize::from(ansi.0 & 15)],
            ColorRef::Rgb(rgb) => srgb(rgb),
        }
    }

    /// Resolves a cell color, honouring colors a program changed with OSC 4, 10 or 11.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> Srgb {
        match color {
            Color::Spec(rgb) => [rgb.r, rgb.g, rgb.b],
            Color::Indexed(index) => overrides[usize::from(index)]
                .map(|rgb| [rgb.r, rgb.g, rgb.b])
                .unwrap_or(self.indexed[usize::from(index)]),
            Color::Named(named) => overrides[named]
                .map(|rgb| [rgb.r, rgb.g, rgb.b])
                .unwrap_or_else(|| self.named(named)),
        }
    }

    pub fn named(&self, named: NamedColor) -> Srgb {
        let raw = named as usize;
        match named {
            NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.cursor,
            NamedColor::DimForeground => dim(self.foreground),
            _ if raw < 16 => self.indexed[raw],
            _ => {
                let base = raw - NamedColor::DimBlack as usize;
                dim(self.indexed[base.min(7)])
            }
        }
    }

    /// The color answered to an OSC 4, 10, 11 or 12 query: the parser asks for 0 to 255
    /// by palette index and for the foreground, background and cursor by `NamedColor`.
    pub fn query(&self, index: usize, overrides: &Colors) -> Srgb {
        let named = match index {
            0..=255 => return self.resolve(Color::Indexed(index as u8), overrides),
            _ if index == NamedColor::Background as usize => NamedColor::Background,
            _ if index == NamedColor::Cursor as usize => NamedColor::Cursor,
            _ => NamedColor::Foreground,
        };
        self.resolve(Color::Named(named), overrides)
    }

    /// Whether the background, the program's own if it set one, is dark.
    pub fn is_dark(&self, overrides: &Colors) -> bool {
        let [r, g, b] = self.query(NamedColor::Background as usize, overrides);
        color_scheme::is_dark(VteRgb { r, g, b })
    }
}

/// The notice for a program that set mode 2031 when a new palette turns its colours from
/// dark to light or back.
pub fn color_scheme_notice(
    mode: TermMode,
    overrides: &Colors,
    before: &RenderPalette,
    after: &RenderPalette,
) -> Option<String> {
    let now = after.is_dark(overrides);
    (mode.contains(TermMode::COLOR_SCHEME_UPDATES) && now != before.is_dark(overrides))
        .then(|| color_scheme::report(now))
}

/// What tells a program that set mode 2031 whether the colours are light or dark, for a
/// window that attaches, as they may have turned while none was.
pub fn color_scheme_on_attach(
    mode: TermMode,
    overrides: &Colors,
    palette: &RenderPalette,
) -> Option<String> {
    mode.contains(TermMode::COLOR_SCHEME_UPDATES)
        .then(|| color_scheme::report(palette.is_dark(overrides)))
}

impl crate::app::App {
    /// Tells programs that set mode 2031 the new palette turned their colours from dark to
    /// light or back. Sent once the panes answer from it, as Neovim then asks for the
    /// background again.
    pub(crate) fn tell_color_scheme(&self, before: &RenderPalette) {
        for pane in self.panes.values() {
            let notice = {
                let screen = pane.screen();
                let term = screen.term();
                color_scheme_notice(*term.mode(), term.colors(), before, &self.palette)
            };
            if let Some(notice) = notice {
                pane.send(notice.as_bytes());
            }
        }
    }
}

pub fn dim(color: Srgb) -> Srgb {
    color.map(|channel| (f32::from(channel) * DIM_FACTOR) as u8)
}

pub fn to_iced(color: Srgb) -> iced::Color {
    iced::Color::from_rgb8(color[0], color[1], color[2])
}

pub fn mix(a: Srgb, b: Srgb, amount: f32) -> Srgb {
    let blended = Rgb(a[0], a[1], a[2]).mix(Rgb(b[0], b[1], b[2]), amount);
    [blended.0, blended.1, blended.2]
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener};
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;

    #[test]
    fn the_256_color_cube_and_grays_match_xterm() {
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        assert_eq!(palette.indexed[16], [0, 0, 0]);
        assert_eq!(palette.indexed[196], [255, 0, 0]);
        assert_eq!(palette.indexed[231], [255, 255, 255]);
        assert_eq!(palette.indexed[232], [8, 8, 8]);
        assert_eq!(palette.indexed[255], [238, 238, 238]);
    }

    #[test]
    fn program_overrides_win_over_the_theme() {
        let palette = RenderPalette::from_theme(&Theme::default_dark());
        let mut overrides = Colors::default();
        overrides[NamedColor::Background] =
            Some(perilune_term::alacritty_terminal::vte::ansi::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(
            palette.resolve(Color::Named(NamedColor::Background), &overrides),
            [1, 2, 3]
        );
        assert_eq!(
            palette.query(NamedColor::Background as usize, &overrides),
            [1, 2, 3]
        );
        assert_eq!(
            palette.resolve(Color::Named(NamedColor::Foreground), &overrides),
            palette.foreground
        );
    }

    /// Collects the colour queries a program sent.
    #[derive(Clone, Default)]
    struct Asked(Arc<Mutex<Vec<TermEvent>>>);

    impl EventListener for Asked {
        fn send_event(&self, event: TermEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    /// Asks through the real parser, so the indices it gives each query are the ones tried.
    fn answers(palette: &RenderPalette, queries: &[u8]) -> Vec<String> {
        let asked = Asked::default();
        let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), asked.clone());
        screen.feed(queries, |_, _, _| {});
        let events = std::mem::take(&mut *asked.0.lock().unwrap());
        events
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::ColorRequest(index, format) => {
                    let [r, g, b] = palette.query(index, screen.term().colors());
                    Some(format(VteRgb { r, g, b }))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn colour_queries_answer_the_colour_asked_for() {
        let palette = RenderPalette::from_theme(&Theme::default_light());
        let hex = |[r, g, b]: Srgb| format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}");
        assert_eq!(
            answers(
                &palette,
                b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;11;?\x07"
            ),
            [
                format!("\x1b]10;{}\x07", hex(palette.foreground)),
                format!("\x1b]11;{}\x07", hex(palette.background)),
                format!("\x1b]12;{}\x07", hex(palette.cursor)),
                format!("\x1b]4;11;{}\x07", hex(palette.indexed[11])),
            ]
        );
    }

    #[test]
    fn light_or_dark_is_answered_from_the_theme() {
        let light = RenderPalette::from_theme(&Theme::default_light());
        let dark = RenderPalette::from_theme(&Theme::default_dark());
        assert_eq!(answers(&light, b"\x1b[?996n"), ["\x1b[?997;2n"]);
        assert_eq!(answers(&dark, b"\x1b[?996n"), ["\x1b[?997;1n"]);
    }

    #[test]
    fn programs_that_asked_hear_when_the_theme_turns_light_or_dark() {
        let dark = RenderPalette::from_theme(&Theme::default_dark());
        let light = RenderPalette::from_theme(&Theme::default_light());
        let theirs = Colors::default();
        let asked = TermMode::COLOR_SCHEME_UPDATES;
        assert_eq!(
            color_scheme_notice(asked, &theirs, &dark, &light).as_deref(),
            Some("\x1b[?997;2n")
        );
        assert_eq!(
            color_scheme_notice(asked, &theirs, &light, &dark).as_deref(),
            Some("\x1b[?997;1n")
        );
        assert_eq!(
            color_scheme_notice(asked, &theirs, &dark, &dark),
            None,
            "no change"
        );
        assert_eq!(
            color_scheme_notice(TermMode::empty(), &theirs, &dark, &light),
            None,
            "not asked"
        );
        let mut own = Colors::default();
        own[NamedColor::Background] = Some(VteRgb { r: 0, g: 0, b: 0 });
        assert_eq!(
            color_scheme_notice(asked, &own, &dark, &light),
            None,
            "a background the program set stays dark"
        );
    }

    #[test]
    fn a_window_that_attaches_tells_programs_that_asked_light_or_dark() {
        let light = RenderPalette::from_theme(&Theme::default_light());
        let theirs = Colors::default();
        assert_eq!(
            color_scheme_on_attach(TermMode::COLOR_SCHEME_UPDATES, &theirs, &light).as_deref(),
            Some("\x1b[?997;2n")
        );
        assert_eq!(
            color_scheme_on_attach(TermMode::empty(), &theirs, &light),
            None
        );
    }
}
