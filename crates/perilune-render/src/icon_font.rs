//! Private-use characters mean something different in every font: the branch icon
//! prompts use is an Arabic ligature in one system font and a bar in Webdings. When the
//! grid's font has none, they are drawn from an installed Nerd Font, made for such icons.

use iced::advanced::graphics::text::cosmic_text::fontdb;

/// Whether `ch` lies in a Private Use Area, where Nerd Fonts keep their icons.
pub fn private_use(ch: char) -> bool {
    matches!(
        ch,
        '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}'
    )
}

/// The installed Nerd Font to draw icons from, if any.
pub(crate) fn family(db: &fontdb::Database) -> Option<String> {
    choose(
        db.faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str())),
    )
}

/// Mono variants first, since their icons keep to one cell; proportional ones last.
fn choose<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    names
        .filter(|name| name.contains("Nerd Font"))
        .min_by_key(|name| {
            let rank = if name.ends_with("Nerd Font Mono") {
                0
            } else if name.contains("Propo") {
                2
            } else {
                1
            };
            (rank, *name)
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mono_nerd_font_is_preferred() {
        let installed = [
            "Menlo",
            "Webdings",
            "Hack Nerd Font Propo",
            "CaskaydiaCove Nerd Font",
            "CaskaydiaCove Nerd Font Mono",
        ];
        assert_eq!(
            choose(installed.into_iter()).as_deref(),
            Some("CaskaydiaCove Nerd Font Mono")
        );
        assert_eq!(
            choose(["Hack Nerd Font Propo", "Hack Nerd Font"].into_iter()).as_deref(),
            Some("Hack Nerd Font")
        );
        assert_eq!(choose(["Menlo", "Webdings"].into_iter()), None);
    }

    #[test]
    fn icons_live_in_the_private_use_areas() {
        assert!(private_use('\u{e0a0}') && private_use('\u{f07c}') && private_use('\u{f0001}'));
        assert!(!private_use('a') && !private_use('─') && !private_use('中'));
    }
}
