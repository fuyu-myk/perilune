//! `peri theme import`: turns an iTerm2 `.itermcolors` file or a kitty theme into a
//! Perilune theme in the themes directory, light or dark by its background.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use perilune_config::{Paths, Rgb, Theme, ensure_private_dir};

/// Theme files of other terminals are small; anything larger is not one.
const MAX_FILE: u64 = 1 << 20;
const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

#[derive(Debug, clap::Subcommand)]
pub enum ThemeCommand {
    /// Import an iTerm2 `.itermcolors` file or a kitty theme.
    Import {
        file: PathBuf,
        /// The theme's name in config.toml; the file's name by default.
        #[arg(long)]
        name: Option<String>,
        /// Replace a theme of the same name.
        #[arg(long)]
        force: bool,
    },
}

/// The colours a theme file gives, by Perilune's names.
#[derive(Debug, Default, PartialEq)]
struct Colors {
    named: HashMap<&'static str, Rgb>,
}

pub fn run(paths: &Paths, command: ThemeCommand) -> Result<ExitCode> {
    let ThemeCommand::Import { file, name, force } = command;
    let size = std::fs::metadata(&file)
        .with_context(|| format!("reading {}", file.display()))?
        .len();
    if size > MAX_FILE {
        bail!("{} is too large to be a theme", file.display());
    }
    let text =
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
    let colors = if text.contains("<plist") {
        iterm(&text)
    } else {
        kitty(&text)?
    };
    let display = name.clone().unwrap_or_else(|| stem(&file));
    let id = theme_id(&display);
    if id.is_empty() {
        bail!("give the theme a name with --name");
    }
    let toml = theme_toml(&display, &colors)?;
    let dir = paths.themes_dir();
    ensure_private_dir(&dir).with_context(|| format!("preparing {}", dir.display()))?;
    let target = dir.join(format!("{id}.toml"));
    if target.exists() && !force {
        bail!("a theme named {id} exists; add --force to replace it");
    }
    std::fs::write(&target, toml).with_context(|| format!("writing {}", target.display()))?;
    let theme = Theme::resolve(&id, &dir).map_err(|err| anyhow::anyhow!("{err}"))?;
    let slot = match theme.variant {
        perilune_config::Variant::Dark => "dark",
        perilune_config::Variant::Light => "light",
    };
    println!(
        "Imported {} as {id}. Use it with:\n\n[theme]\n{slot} = \"{id}\"",
        theme.name
    );
    Ok(ExitCode::SUCCESS)
}

fn stem(file: &Path) -> String {
    file.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A theme id from a name: lowercase letters, digits and dashes.
fn theme_id(name: &str) -> String {
    let mut id = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_owned()
}

/// iTerm2 keeps each colour as a dictionary of components from 0 to 1 under a key such
/// as `Ansi 4 Color`. Colour spaces are read as sRGB, which is what most themes use.
fn iterm(text: &str) -> Colors {
    let mut colors = Colors::default();
    let mut rest = text;
    while let Some(at) = rest.find("<key>") {
        rest = &rest[at + "<key>".len()..];
        let Some(end) = rest.find("</key>") else {
            break;
        };
        let key = rest[..end].trim().to_owned();
        rest = rest[end + "</key>".len()..].trim_start();
        let Some(body) = rest.strip_prefix("<dict>") else {
            continue;
        };
        let Some(close) = body.find("</dict>") else {
            break;
        };
        if let (Some(name), Some(rgb)) = (iterm_name(&key), components(&body[..close])) {
            colors.named.insert(name, rgb);
        }
        rest = &body[close..];
    }
    colors
}

fn iterm_name(key: &str) -> Option<&'static str> {
    if let Some(index) = key
        .strip_prefix("Ansi ")
        .and_then(|rest| rest.strip_suffix(" Color"))
        .and_then(|index| index.parse::<usize>().ok())
    {
        return ANSI_NAMES.get(index).copied();
    }
    Some(match key {
        "Foreground Color" => "foreground",
        "Background Color" => "background",
        "Cursor Color" => "cursor",
        "Cursor Text Color" => "cursor_text",
        "Selection Color" => "selection_background",
        "Selected Text Color" => "selection_foreground",
        _ => return None,
    })
}

/// The red, green and blue components of an iTerm2 colour dictionary.
fn components(dict: &str) -> Option<Rgb> {
    let part = |name: &str| -> Option<u8> {
        let after = &dict[dict.find(&format!("<key>{name} Component</key>"))?..];
        let value = &after[after.find("<real>")? + "<real>".len()..];
        let value: f64 = value[..value.find("</real>")?].trim().parse().ok()?;
        Some((value.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    Some(Rgb(part("Red")?, part("Green")?, part("Blue")?))
}

/// kitty themes are `name value` lines: `background #1a1b26`, `color4 #7aa2f7`.
fn kitty(text: &str) -> Result<Colors> {
    let mut colors = Colors::default();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let (Some(key), Some(value)) = (words.next(), words.next()) else {
            continue;
        };
        let name = match key {
            "foreground" => "foreground",
            "background" => "background",
            "cursor" => "cursor",
            "cursor_text_color" => "cursor_text",
            "selection_background" => "selection_background",
            "selection_foreground" => "selection_foreground",
            other => match other
                .strip_prefix("color")
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| ANSI_NAMES.get(index))
            {
                Some(name) => name,
                None => continue,
            },
        };
        // kitty also takes colour names and `none`; only hex colours carry over.
        if let Ok(rgb) = value.parse::<Rgb>() {
            colors.named.insert(name, rgb);
        }
    }
    if colors.named.is_empty() {
        bail!("this is neither an iTerm2 .itermcolors file nor a kitty theme");
    }
    Ok(colors)
}

/// Light or dark by how bright the background looks.
fn is_light(background: Rgb) -> bool {
    let Rgb(r, g, b) = background;
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b) > 128.0
}

/// The theme file, in the shape of the built-in ones. The cursor and selection fall back
/// to the text and background colours when the file leaves them out.
fn theme_toml(name: &str, colors: &Colors) -> Result<String> {
    let get = |key: &str| colors.named.get(key).copied();
    let mut missing: Vec<&str> = ["foreground", "background"]
        .into_iter()
        .chain(ANSI_NAMES)
        .filter(|key| get(key).is_none())
        .collect();
    if !missing.is_empty() {
        missing.truncate(4);
        bail!("the theme leaves out {}", missing.join(", "));
    }
    let (Some(foreground), Some(background)) = (get("foreground"), get("background")) else {
        bail!("the theme has no text or background colour");
    };
    let variant = if is_light(background) {
        "light"
    } else {
        "dark"
    };
    let name = name
        .replace(['"', '\\'], "")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let mut out = format!("name = \"{name}\"\nvariant = \"{variant}\"\n\n[palette]\n");
    let mut line = |key: &str, rgb: Rgb| writeln!(out, "{key} = \"{rgb}\"");
    line("foreground", foreground)?;
    line("background", background)?;
    line("cursor", get("cursor").unwrap_or(foreground))?;
    line("cursor_text", get("cursor_text").unwrap_or(background))?;
    let selection = get("selection_background")
        .or_else(|| get("bright_black"))
        .unwrap_or(foreground);
    line("selection_background", selection)?;
    if let Some(rgb) = get("selection_foreground") {
        line("selection_foreground", rgb)?;
    }
    for key in ANSI_NAMES {
        if let Some(rgb) = get(key) {
            line(key, rgb)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
