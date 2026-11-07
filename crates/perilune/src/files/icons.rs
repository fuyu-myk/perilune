//! Icons for files and folders, from Catppuccin's VS Code theme (MIT, assets/icons): which
//! icon a name gets, and each icon recoloured from Catppuccin's palette to the theme's.

use std::collections::HashMap;

use iced::widget::svg::Handle;

use perilune_render::Srgb;

use crate::colors::{RenderPalette, mix};

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

const ASSOCIATIONS: &str = include_str!("../../assets/icons/associations.txt");
const FILE: &str = "_file";
const FOLDER: &str = "_folder";

/// Which icon each file or folder name gets.
pub struct Associations {
    names: HashMap<&'static str, &'static str>,
    extensions: HashMap<&'static str, &'static str>,
    folders: HashMap<&'static str, &'static str>,
}

impl Associations {
    pub fn load() -> Self {
        let mut map = Self {
            names: HashMap::new(),
            extensions: HashMap::new(),
            folders: HashMap::new(),
        };
        for line in ASSOCIATIONS.lines().filter(|line| !line.starts_with('#')) {
            let mut parts = line.split('\t');
            let (Some(kind), Some(key), Some(icon)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let table = match kind {
                "name" => &mut map.names,
                "ext" => &mut map.extensions,
                "folder" => &mut map.folders,
                _ => continue,
            };
            table.insert(key, icon);
        }
        map
    }

    /// The exact name first, then the longest extension, as VS Code matches them.
    pub fn file(&self, name: &str) -> &'static str {
        let lower = name.to_lowercase();
        if let Some(icon) = self.names.get(lower.as_str()) {
            return icon;
        }
        lower
            .match_indices('.')
            .find_map(|(at, _)| self.extensions.get(&lower[at + 1..]).copied())
            .unwrap_or(FILE)
    }

    pub fn folder(&self, name: &str) -> &'static str {
        self.folders
            .get(name.to_lowercase().as_str())
            .copied()
            .unwrap_or(FOLDER)
    }
}

/// The sidebar's own glyphs, drawn as strokes in a muted colour.
const INTERFACE: [(&str, &str); 4] = [
    ("ui_chevron_right", "M6 4l4 4-4 4"),
    ("ui_chevron_down", "M4 6l4 4 4-4"),
    ("ui_collapse", "M2.5 2.5h11v11h-11zM5.5 8h5"),
    ("ui_refresh", "M13 8a5 5 0 1 1-1.5-3.6M13 2.5v3h-3"),
];

/// Every icon drawn in the theme's colours, rebuilt when the theme changes.
pub struct Icons {
    handles: HashMap<&'static str, Handle>,
}

impl Icons {
    pub fn new(palette: &RenderPalette) -> Self {
        let colors = catppuccin_to(palette);
        let muted = mix(palette.foreground, palette.background, 0.35);
        let mut handles: HashMap<&'static str, Handle> = ICONS
            .iter()
            .map(|(name, svg)| (*name, Handle::from_memory(recolor(svg, &colors))))
            .collect();
        for (name, path) in INTERFACE {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="none" stroke="#{:02x}{:02x}{:02x}" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" d="{path}"/></svg>"##,
                muted[0], muted[1], muted[2]
            );
            handles.insert(name, Handle::from_memory(svg.into_bytes()));
        }
        Self { handles }
    }

    pub fn get(&self, name: &str) -> Option<Handle> {
        self.handles.get(name).cloned()
    }

    /// A folder's icon, open or closed.
    pub fn folder(&self, base: &str, open: bool) -> Option<Handle> {
        if open {
            self.get(&format!("{base}_open"))
        } else {
            self.get(base)
        }
    }
}

/// Catppuccin's colour names, and the theme colour each becomes.
fn catppuccin_to(palette: &RenderPalette) -> Vec<(&'static str, Srgb)> {
    let ansi = |index: usize| palette.indexed[index];
    let (fg, bg) = (palette.foreground, palette.background);
    vec![
        ("red", ansi(1)),
        ("maroon", ansi(9)),
        ("peach", mix(ansi(1), ansi(3), 0.5)),
        ("yellow", ansi(3)),
        ("green", ansi(2)),
        ("teal", ansi(6)),
        ("sky", ansi(14)),
        ("sapphire", mix(ansi(6), ansi(4), 0.5)),
        ("blue", ansi(4)),
        ("lavender", ansi(12)),
        ("mauve", ansi(5)),
        ("pink", ansi(13)),
        ("flamingo", mix(ansi(9), fg, 0.4)),
        ("rosewater", mix(ansi(9), fg, 0.6)),
        ("text", fg),
        ("overlay1", mix(fg, bg, 0.45)),
    ]
}

fn recolor(svg: &[u8], colors: &[(&str, Srgb)]) -> Vec<u8> {
    let mut text = String::from_utf8_lossy(svg).into_owned();
    for (name, rgb) in colors {
        let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
        text = text.replace(&format!("var(--vscode-ctp-{name})"), &hex);
    }
    text.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_beat_extensions_and_longer_extensions_beat_shorter() {
        let map = Associations::load();
        assert_eq!(map.file("Cargo.toml"), "cargo");
        assert_eq!(map.file("main.rs"), "rust");
        assert_eq!(map.file("README.md"), "readme");
        assert_ne!(map.file("types.d.ts"), map.file("types.ts"));
        assert_eq!(map.file("no-extension-here"), FILE);
        assert_eq!(map.folder("src"), "folder_src");
        assert_eq!(map.folder("Unknown"), FOLDER);
    }

    #[test]
    fn every_association_and_its_open_folder_has_an_icon() {
        let known: std::collections::HashSet<&str> = ICONS.iter().map(|(name, _)| *name).collect();
        let map = Associations::load();
        for icon in map.names.values().chain(map.extensions.values()) {
            assert!(known.contains(icon), "{icon}");
        }
        for icon in map.folders.values() {
            assert!(known.contains(icon), "{icon}");
            assert!(
                known.contains(format!("{icon}_open").as_str()),
                "{icon}_open"
            );
        }
        for icon in [FILE, FOLDER, "_folder_open"] {
            assert!(known.contains(icon), "{icon}");
        }
    }

    #[test]
    fn catppuccin_colours_become_the_themes() {
        let palette = RenderPalette::from_theme(&perilune_config::Theme::default_dark());
        let colors = catppuccin_to(&palette);
        let svg = br#"<path stroke="var(--vscode-ctp-peach)" fill="var(--vscode-ctp-text)"/>"#;
        let out = String::from_utf8(recolor(svg, &colors)).expect("utf-8");
        assert!(!out.contains("var("), "{out}");
        let fg = palette.foreground;
        assert!(
            out.contains(&format!("#{:02x}{:02x}{:02x}", fg[0], fg[1], fg[2])),
            "{out}"
        );
    }
}
