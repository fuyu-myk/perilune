//! A character followed by the emoji presentation selector asks to be drawn in colour, as
//! an emoji, where the grid's font may draw it as text: Menlo has a black ❤. Such cells
//! are drawn from a colour emoji font when one draws all of them.

use iced::advanced::graphics::text::cosmic_text::fontdb;

/// Follows a character that should be drawn as an emoji.
const EMOJI_PRESENTATION: char = '\u{FE0F}';

/// Colour emoji fonts, as macOS, Linux and Windows install them.
const FAMILIES: [&str; 3] = ["Apple Color Emoji", "Noto Color Emoji", "Segoe UI Emoji"];

/// Whether a cell's `text` asks to be drawn as an emoji.
pub(crate) fn asks_for_emoji(text: &str) -> bool {
    text.contains(EMOJI_PRESENTATION)
}

/// The installed colour emoji font, if any.
pub(crate) fn family(db: &fontdb::Database) -> Option<String> {
    choose(
        db.faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str())),
    )
}

fn choose<'a>(installed: impl Iterator<Item = &'a str>) -> Option<String> {
    let installed: Vec<&str> = installed.collect();
    FAMILIES
        .into_iter()
        .find(|family| installed.contains(family))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_colour_emoji_font_installed_is_chosen() {
        let installed = ["Menlo", "Noto Color Emoji", "Apple Color Emoji"];
        assert_eq!(
            choose(installed.into_iter()).as_deref(),
            Some("Apple Color Emoji")
        );
        assert_eq!(choose(["Menlo", "Webdings"].into_iter()), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_emoji_presentation_is_drawn_in_colour_in_either_width() {
        use crate::font::{FontSpec, Rasterizer};

        let spec = FontSpec {
            family: "Menlo".into(),
            size: 13.0,
            line_height: 1.2,
            ligatures: false,
        };
        let mut rasterizer = Rasterizer::default();
        rasterizer.configure(&spec, 2.0);
        let text = rasterizer.rasterize("\u{2764}", false, false, false);
        assert!(
            !text.expect("Menlo draws it").color,
            "a heart alone is text"
        );
        for wide in [false, true] {
            let emoji = rasterizer
                .rasterize("\u{2764}\u{FE0F}", false, false, wide)
                .expect("an emoji font draws it");
            assert!(emoji.color, "wide: {wide}");
        }
    }

    #[test]
    fn only_the_emoji_presentation_selector_asks_for_an_emoji() {
        assert!(asks_for_emoji("\u{2764}\u{FE0F}"));
        assert!(asks_for_emoji("1\u{FE0F}\u{20E3}"));
        assert!(!asks_for_emoji("\u{2764}"));
        assert!(!asks_for_emoji("\u{2764}\u{FE0E}"));
    }
}
