//! Writes settings into config.toml in place and validates the result.

use std::fs;
use std::path::Path;

use perilune_config::{Config, Paths};
use toml_edit::{DocumentMut, Item, Table, Value as TomlValue};

use super::{Field, GLASS_OPACITY, INTEGER_FIELDS, SettingsState, Value, prompt};

/// Applies one edit to the file, but only when the result is a valid config.
#[cfg(test)]
pub(super) fn write_setting(paths: &Paths, field: Field, value: &Value) -> Result<Config, String> {
    write_all(paths, &[(field, value.clone())])
}

/// Applies every edit to one copy of the file and writes it only if the result is a valid
/// config, apart from what this version could not read before, so a set of edits lands whole
/// or not at all. Turning glass on also lowers a
/// solid background, which would otherwise hide it.
pub(super) fn write_all(paths: &Paths, edits: &[(Field, Value)]) -> Result<Config, String> {
    let original = match fs::read_to_string(&paths.config_file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.to_string()),
    };
    let mut document: DocumentMut = original
        .parse()
        .map_err(|err: toml_edit::TomlError| err.to_string())?;
    for (field, value) in edits {
        apply_edit(&mut document, *field, value)?;
    }
    // Settings this version can't read, such as ones a newer Perilune wrote, stay as they
    // are; the edits only have to add none.
    let unreadable = Config::parse_reporting(&original, &paths.config_file)
        .map(|loaded| loaded.skipped)
        .unwrap_or_default();
    let parse = |document: &DocumentMut| {
        let loaded = Config::parse_reporting(&document.to_string(), &paths.config_file)
            .map_err(|err| err.to_string())?;
        match loaded
            .skipped
            .iter()
            .find(|skipped| !unreadable.iter().any(|was| was.key == skipped.key))
        {
            Some(added) => Err(added.error.to_string()),
            None => Ok(loaded.config),
        }
    };
    let mut config = parse(&document)?;
    let glass_turned_on = edits.iter().any(|(field, _)| *field == Field::Glass);
    if glass_turned_on && config.app.glass && config.app.opacity >= 1.0 {
        apply_edit(&mut document, Field::Opacity, &Value::Number(GLASS_OPACITY))?;
        config = parse(&document)?;
    }
    write_atomically(&paths.config_file, &document.to_string()).map_err(|err| err.to_string())?;
    Ok(config)
}

fn apply_edit(document: &mut DocumentMut, field: Field, value: &Value) -> Result<(), String> {
    let path = field.path();
    let (key, tables) = path.split_last().expect("every field has a path");
    let mut cursor = document.as_table_mut();
    let stored = match value {
        Value::Text(text) if matches!(field, Field::FetchArt | Field::PromptFormat) => {
            literal_block(text)
        }
        value => value.toml(INTEGER_FIELDS.contains(&field)),
    };
    let Some(stored) = stored else {
        remove_entry(cursor, tables, key);
        return Ok(());
    };
    for name in tables {
        // Implicit, so a table holding only other tables gets no header of its own.
        let entry = cursor.entry(name).or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        });
        cursor = entry
            .as_table_mut()
            .ok_or_else(|| format!("[{name}] is not a table in config.toml"))?;
    }
    cursor.insert(key, Item::Value(stored));
    Ok(())
}

/// Removes `key` from the table at `tables`, then any of those tables it left empty.
/// Returns whether the key was there.
fn remove_entry(table: &mut Table, tables: &[&str], key: &str) -> bool {
    let Some((name, rest)) = tables.split_first() else {
        return table.remove(key).is_some();
    };
    let Some(inner) = table.get_mut(name).and_then(Item::as_table_mut) else {
        return false;
    };
    let removed = remove_entry(inner, rest, key);
    if removed && inner.is_empty() {
        table.remove(name);
    }
    removed
}

/// Multi-line text as a `'''` block, so pasted art reads the same in config.toml.
fn literal_block(text: &str) -> Option<TomlValue> {
    let plain = || Some(TomlValue::from(text));
    if !text.contains('\n') || text.contains("'''") {
        return plain();
    }
    format!("value = '''\n{text}'''\n")
        .parse::<DocumentMut>()
        .ok()
        .and_then(|document| document.get("value")?.as_value().cloned())
        .filter(|value| value.as_str() == Some(text))
        .or_else(plain)
}

/// Replaces the file a symlinked config points at, keeping its permissions.
fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let permissions = fs::metadata(&target).map(|meta| meta.permissions()).ok();
    let tmp = target.with_extension("toml.tmp");
    fs::write(&tmp, contents)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(&tmp, permissions)?;
    }
    fs::rename(tmp, target)
}

/// Converts what a control produced into what config.toml holds: durations as text with
/// a unit, and a typed colour as a style keeping the role's bold or dim.
pub(super) fn stored_form(
    state: &SettingsState,
    roles: &perilune_config::Roles,
    field: Field,
    value: Value,
) -> Value {
    match (field, value) {
        (Field::DurationMin, Value::Number(seconds)) => {
            Value::Text(format!("{}ms", (seconds * 1000.0).round() as u64))
        }
        (Field::PromptColor(role), Value::Text(typed)) => {
            match typed.parse::<perilune_config::ColorRef>() {
                Ok(color) => {
                    let base = state
                        .draft
                        .prompt
                        .colors
                        .get(role)
                        .unwrap_or_else(|| prompt::theme_role(roles, role));
                    Value::Text(prompt::colored(base, role, color).to_string())
                }
                Err(_) => Value::Text(typed),
            }
        }
        (_, value) => value,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use perilune_prompt::Toolchain;

    use super::*;
    use crate::settings::current;

    pub(in crate::settings) fn sandbox(contents: Option<&str>) -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.clone())).unwrap();
        if let Some(contents) = contents {
            fs::create_dir_all(paths.config_file.parent().unwrap()).unwrap();
            fs::write(&paths.config_file, contents).unwrap();
        }
        (dir, paths)
    }

    #[test]
    fn edits_keep_comments_and_create_tables() {
        let (_dir, paths) = sandbox(Some("# my settings\n[app]\nfont_size = 13 # cozy\n"));
        write_setting(&paths, Field::FontSize, &Value::Number(15.5)).unwrap();
        let config =
            write_setting(&paths, Field::CursorShape, &Value::Text("beam".into())).unwrap();
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("# my settings"));
        assert!(text.contains("font_size = 15.5"));
        assert!(text.contains("[app.cursor]") || text.contains("cursor"));
        assert_eq!(config.app.font_size, 15.5);
    }

    #[test]
    fn edits_follow_a_symlinked_config_and_keep_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, paths) = sandbox(None);
        let dotfiles = dir.path().join("dotfiles");
        fs::create_dir_all(&dotfiles).unwrap();
        let real = dotfiles.join("perilune.toml");
        fs::write(&real, "[app]\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        fs::create_dir_all(paths.config_file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &paths.config_file).unwrap();

        write_setting(&paths, Field::Padding, &Value::Number(6.0)).unwrap();

        assert!(
            fs::symlink_metadata(&paths.config_file)
                .unwrap()
                .is_symlink()
        );
        assert!(fs::read_to_string(&real).unwrap().contains("padding = 6"));
        let mode = fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    #[test]
    fn edits_save_beside_settings_this_version_cannot_read() {
        let (_dir, paths) = sandbox(Some("[app]\nchecks_later = true\n"));
        let config = write_setting(&paths, Field::TabSuggestion, &Value::Bool(false)).unwrap();
        assert!(!config.keys.tab_accepts_suggestion);
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("checks_later = true"), "{text}");
        let err = write_setting(&paths, Field::FontSize, &Value::Number(200.0)).unwrap_err();
        assert!(err.contains("app.font_size must be between"), "{err}");
    }

    #[test]
    fn removing_a_setting_brings_back_the_default() {
        let (_dir, paths) = sandbox(Some("[prompt.colors]\npath = \"bold red\"\n"));
        let config = write_setting(&paths, Field::PromptColor("path"), &Value::Remove).unwrap();
        assert_eq!(config.prompt.colors.path, None);
        assert!(
            !fs::read_to_string(&paths.config_file)
                .unwrap()
                .contains("path =")
        );
    }

    const BRAILLE_ART: &str = "⣤⣤⣄⣀⠀⠀⠀⠀⠀⠀⢀⣠⣾⡿⣿⣇\n⣿⢏⣹⣳⣯⣗⣤⡀⠀⠀⣠⣾⣿⡿⠃⠒\n⠀⠀⠀⠀⠀⠋⠀⠀⠀⠀⠀⠀⠀⠀⣿⠀";

    #[test]
    fn pasted_art_is_stored_as_a_readable_block_and_reads_back_exactly() {
        assert!(perilune_fetch::art::check(BRAILLE_ART).is_ok());
        let (_dir, paths) = sandbox(None);
        let art = Value::Text(BRAILLE_ART.into());
        let config = write_setting(&paths, Field::FetchArt, &art).unwrap();
        assert_eq!(config.fetch.art, BRAILLE_ART);
        let written = fs::read_to_string(&paths.config_file).unwrap();
        assert!(written.contains("art = '''\n⣤⣤⣄⣀"), "{written}");
    }

    #[test]
    fn colour_and_row_lists_are_written_as_arrays() {
        let (_dir, paths) = sandbox(None);
        let colours = Value::List(vec!["#f5e0dc".into(), "bright-blue".into()]);
        write_setting(&paths, Field::FetchArtColors, &colours).unwrap();
        let fields = Value::List(vec!["title".into(), "memory".into()]);
        let config = write_setting(&paths, Field::FetchFields, &fields).unwrap();
        assert_eq!(config.fetch.art_colors, ["#f5e0dc", "bright-blue"]);
        assert_eq!(
            config.fetch.fields,
            [
                perilune_config::FetchField::Title,
                perilune_config::FetchField::Memory
            ]
        );
        assert!(
            write_setting(
                &paths,
                Field::FetchArtColors,
                &Value::List(vec!["nope".into()])
            )
            .is_err()
        );
    }

    #[test]
    fn removing_a_missing_key_leaves_the_file_alone() {
        let (_dir, paths) = sandbox(Some("[app]\npadding = 4\n"));
        write_setting(&paths, Field::FetchKeyColor, &Value::Remove).unwrap();
        assert_eq!(
            fs::read_to_string(&paths.config_file).unwrap(),
            "[app]\npadding = 4\n"
        );
    }

    #[test]
    fn a_set_of_edits_lands_whole_or_not_at_all() {
        let (_dir, paths) = sandbox(Some("[prompt]\nformat = \"$directory\"\n"));
        let edits = [
            (Field::PromptFormat, Value::Text("$git".into())),
            (Field::ThemeMode, Value::Text("purple".into())),
        ];
        assert!(write_all(&paths, &edits).is_err());
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(
            text.contains("$directory"),
            "the first edit was not written alone: {text}"
        );
    }

    #[test]
    fn invalid_values_are_never_written() {
        let (_dir, paths) = sandbox(None);
        assert!(write_setting(&paths, Field::ThemeMode, &Value::Text("purple".into())).is_err());
        assert!(!paths.config_file.exists());
        let config = write_setting(&paths, Field::Padding, &Value::Number(12.0)).unwrap();
        assert_eq!(config.app.padding, 12);
    }

    #[test]
    fn glass_transparency_is_saved_rounded() {
        let (_dir, paths) = sandbox(Some("[app]\nglass = true\nopacity = 0.6\n"));
        let config = write_setting(
            &paths,
            Field::GlassTransparency,
            &Value::Number(0.350_000_000_000_000_03),
        )
        .unwrap();
        assert_eq!(config.app.glass_transparency, 0.35);
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("glass_transparency = 0.35"), "{text}");
    }

    #[test]
    fn a_fetch_part_colour_is_saved_and_removed_cleanly() {
        let (_dir, paths) = sandbox(None);
        let hostname = Field::FetchColor("hostname");
        let config = write_setting(&paths, hostname, &Value::Text("#cba6f7".into())).unwrap();
        assert_eq!(config.fetch.colors.get("hostname"), Some("#cba6f7"));
        assert_eq!(current(&config, hostname), Value::Text("#cba6f7".into()));
        let config = write_setting(&paths, Field::FetchOnNewSession, &Value::Bool(true)).unwrap();
        assert!(config.fetch.on_new_session);
        write_setting(&paths, Field::FetchOnNewSession, &Value::Remove).unwrap();
        let config = write_setting(&paths, hostname, &Value::Remove).unwrap();
        assert_eq!(current(&config, hostname), Value::Text(String::new()));
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(!text.contains("colors"), "{text}");
    }

    #[test]
    fn a_toolchain_symbol_is_saved_under_its_own_table() {
        let (_dir, paths) = sandbox(None);
        let rust = Field::ToolchainSymbol(Toolchain::Rust);
        let config = write_setting(&paths, rust, &Value::Text("🦀 ".into())).unwrap();
        assert_eq!(config.prompt.rust.symbol, "🦀 ");
        assert_eq!(current(&config, rust), Value::Text("🦀 ".into()));
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("[prompt.rust]"), "{text}");
        let config = write_setting(&paths, rust, &Value::Remove).unwrap();
        assert_eq!(
            config.prompt.rust.symbol,
            Config::default().prompt.rust.symbol
        );
    }

    #[test]
    fn a_multi_line_format_is_stored_as_a_readable_block() {
        let (_dir, paths) = sandbox(None);
        let format = "[╭ ](bright-black)$user\n╰─ $status $character";
        let value = Value::Text(format.into());
        let config = write_setting(&paths, Field::PromptFormat, &value).unwrap();
        assert_eq!(config.prompt.format, format);
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("'''\n[╭ ](bright-black)$user\n╰─"), "{text}");
    }
}
