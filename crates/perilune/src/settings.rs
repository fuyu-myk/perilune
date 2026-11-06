//! The settings screen. It edits `config.toml` in place, keeping comments and
//! formatting, and the config watcher applies each change everywhere.

use std::fs;
use std::path::Path;

use iced::widget::{
    Column, button, column, container, opaque, pick_list, row, slider, text, text_input, toggler,
};
use iced::{Element, Fill, Task, window};
use perilune_config::{BUILTIN_THEMES, Config, Paths};
use toml_edit::{DocumentMut, Item, Value as TomlValue, table};

use crate::app::{App, Message};
use crate::chrome::card_style;
use crate::overlay::{Overlay, OverlayMessage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    ThemeMode,
    ThemeDark,
    ThemeLight,
    FontFamily,
    FontSize,
    LineHeight,
    Padding,
    Opacity,
    CursorShape,
    CursorBlink,
    TabBar,
    Close,
    OptionAsAlt,
    CopyOnSelect,
    PromptLayout,
    PromptTransient,
    GitCounts,
    HostVisibility,
    SafetyEnabled,
    SafetyTrash,
    PasteMultiline,
    Osc52,
    HistoryEnabled,
    HistorySecrets,
    Notifications,
}

impl Field {
    fn path(self) -> &'static [&'static str] {
        match self {
            Field::ThemeMode => &["theme", "mode"],
            Field::ThemeDark => &["theme", "dark"],
            Field::ThemeLight => &["theme", "light"],
            Field::FontFamily => &["app", "font_family"],
            Field::FontSize => &["app", "font_size"],
            Field::LineHeight => &["app", "line_height"],
            Field::Padding => &["app", "padding"],
            Field::Opacity => &["app", "opacity"],
            Field::CursorShape => &["app", "cursor", "shape"],
            Field::CursorBlink => &["app", "cursor", "blink"],
            Field::TabBar => &["app", "tab_bar"],
            Field::Close => &["app", "close"],
            Field::OptionAsAlt => &["app", "option_as_alt"],
            Field::CopyOnSelect => &["app", "copy_on_select"],
            Field::PromptLayout => &["prompt", "layout"],
            Field::PromptTransient => &["prompt", "transient"],
            Field::GitCounts => &["prompt", "git", "show_counts"],
            Field::HostVisibility => &["prompt", "host", "show"],
            Field::SafetyEnabled => &["safety", "enabled"],
            Field::SafetyTrash => &["safety", "trash"],
            Field::PasteMultiline => &["paste", "confirm_multiline"],
            Field::Osc52 => &["clipboard", "osc52"],
            Field::HistoryEnabled => &["history", "enabled"],
            Field::HistorySecrets => &["history", "filter_secrets"],
            Field::Notifications => &["app", "notifications", "enabled"],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Text(String),
    Number(f64),
}

impl Value {
    fn toml(&self, integer: bool) -> TomlValue {
        match self {
            Value::Bool(flag) => (*flag).into(),
            Value::Text(text) => text.as_str().into(),
            Value::Number(number) if integer => (number.round() as i64).into(),
            Value::Number(number) => ((number * 100.0).round() / 100.0).into(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsMessage {
    Preview(Field, Value),
    Set(Field, Value),
    Commit(Field),
    Close,
}

pub struct SettingsState {
    draft: Config,
    pending: Option<(Field, Value)>,
    error: Option<String>,
}

impl SettingsState {
    pub fn from_config(config: &Config) -> Self {
        Self {
            draft: config.clone(),
            pending: None,
            error: None,
        }
    }
}

fn current(config: &Config, field: Field) -> Value {
    let enum_text = |value: &dyn erased::Named| Value::Text(value.name());
    match field {
        Field::ThemeMode => enum_text(&config.theme.mode),
        Field::ThemeDark => Value::Text(config.theme.dark.clone()),
        Field::ThemeLight => Value::Text(config.theme.light.clone()),
        Field::FontFamily => Value::Text(config.app.font_family.clone()),
        Field::FontSize => Value::Number(f64::from(config.app.font_size)),
        Field::LineHeight => Value::Number(f64::from(config.app.line_height)),
        Field::Padding => Value::Number(f64::from(config.app.padding)),
        Field::Opacity => Value::Number(f64::from(config.app.opacity)),
        Field::CursorShape => enum_text(&config.app.cursor.shape),
        Field::CursorBlink => Value::Bool(config.app.cursor.blink),
        Field::TabBar => enum_text(&config.app.tab_bar),
        Field::Close => enum_text(&config.app.close),
        Field::OptionAsAlt => enum_text(&config.app.option_as_alt),
        Field::CopyOnSelect => Value::Bool(config.app.copy_on_select),
        Field::PromptLayout => enum_text(&config.prompt.layout),
        Field::PromptTransient => Value::Bool(config.prompt.transient),
        Field::GitCounts => Value::Bool(config.prompt.git.show_counts),
        Field::HostVisibility => enum_text(&config.prompt.host.show),
        Field::SafetyEnabled => Value::Bool(config.safety.enabled),
        Field::SafetyTrash => Value::Bool(config.safety.trash),
        Field::PasteMultiline => Value::Bool(config.paste.confirm_multiline),
        Field::Osc52 => enum_text(&config.clipboard.osc52),
        Field::HistoryEnabled => Value::Bool(config.history.enabled),
        Field::HistorySecrets => Value::Bool(config.history.filter_secrets),
        Field::Notifications => Value::Bool(config.app.notifications.enabled),
    }
}

mod erased {
    pub trait Named {
        fn name(&self) -> String;
    }

    impl<T: serde::Serialize> Named for T {
        fn name(&self) -> String {
            serde_json::to_value(self)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        }
    }
}

const INTEGER_FIELDS: &[Field] = &[Field::Padding];

/// Applies one edit to the file, but only when the result is a valid config.
fn write_setting(paths: &Paths, field: Field, value: &Value) -> Result<Config, String> {
    let original = match fs::read_to_string(&paths.config_file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.to_string()),
    };
    let mut document: DocumentMut = original
        .parse()
        .map_err(|err: toml_edit::TomlError| err.to_string())?;
    let (key, tables) = field.path().split_last().expect("every field has a path");
    let mut cursor = document.as_table_mut();
    for name in tables {
        let entry = cursor.entry(name).or_insert_with(table);
        cursor = entry
            .as_table_mut()
            .ok_or_else(|| format!("[{name}] is not a table in config.toml"))?;
    }
    cursor.insert(
        key,
        Item::Value(value.toml(INTEGER_FIELDS.contains(&field))),
    );
    let updated = document.to_string();
    let config = Config::parse(&updated, &paths.config_file).map_err(|err| err.to_string())?;
    write_atomically(&paths.config_file, &updated).map_err(|err| err.to_string())?;
    Ok(config)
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

impl App {
    pub fn on_settings(&mut self, window: window::Id, message: SettingsMessage) -> Task<Message> {
        let paths = self.paths.clone();
        let Some(Overlay::Settings(state)) = self.overlays.get_mut(&window) else {
            return Task::none();
        };
        let commit = match message {
            SettingsMessage::Close => {
                self.overlays.remove(&window);
                return Task::none();
            }
            SettingsMessage::Preview(field, value) => {
                state.pending = Some((field, value));
                None
            }
            SettingsMessage::Set(field, value) => Some((field, value)),
            SettingsMessage::Commit(field) => state
                .pending
                .take()
                .filter(|(pending, _)| *pending == field),
        };
        let Some((field, value)) = commit else {
            return Task::none();
        };
        match write_setting(&paths, field, &value) {
            Ok(config) => {
                state.draft = config.clone();
                state.error = None;
                state.pending = None;
                self.apply_config(config);
            }
            Err(err) => state.error = Some(err),
        }
        Task::none()
    }
}

pub fn view<'a>(
    app: &'a App,
    window: window::Id,
    state: &'a SettingsState,
) -> Element<'a, Message> {
    let send =
        move |message: SettingsMessage| Message::Overlay(window, OverlayMessage::Settings(message));
    let value_of = |field: Field| match &state.pending {
        Some((pending, value)) if *pending == field => value.clone(),
        _ => current(&state.draft, field),
    };
    let choice =
        move |label: &'a str, field: Field, options: &'a [&'a str]| -> Element<'a, Message> {
            let selected = match value_of(field) {
                Value::Text(text) => options.iter().find(|option| **option == text).copied(),
                _ => None,
            };
            setting_row(
                label,
                pick_list(options, selected, move |picked: &str| {
                    send(SettingsMessage::Set(field, Value::Text(picked.to_owned())))
                })
                .text_size(13)
                .into(),
            )
        };
    let switch = move |label: &'a str, field: Field| -> Element<'a, Message> {
        let on = matches!(value_of(field), Value::Bool(true));
        setting_row(
            label,
            toggler(on)
                .on_toggle(move |flag| send(SettingsMessage::Set(field, Value::Bool(flag))))
                .into(),
        )
    };
    let number = move |label: &'a str,
                       field: Field,
                       range: std::ops::RangeInclusive<f64>,
                       step: f64|
          -> Element<'a, Message> {
        let current = match value_of(field) {
            Value::Number(number) => number,
            _ => *range.start(),
        };
        let control = row![
            slider(range, current, move |value| send(SettingsMessage::Preview(
                field,
                Value::Number(value)
            )))
            .step(step)
            .on_release(send(SettingsMessage::Commit(field)))
            .width(180),
            text(
                format!("{current:.2}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            )
            .size(12)
            .width(44),
        ]
        .spacing(8)
        .align_y(iced::Center);
        setting_row(label, control.into())
    };

    let family = match value_of(Field::FontFamily) {
        Value::Text(text) => text,
        _ => String::new(),
    };
    let font_input = text_input("Menlo", &family)
        .on_input(move |text| {
            send(SettingsMessage::Preview(
                Field::FontFamily,
                Value::Text(text),
            ))
        })
        .on_submit(send(SettingsMessage::Commit(Field::FontFamily)))
        .size(13)
        .width(180);

    let sections: Vec<(&str, Vec<Element<'a, Message>>)> = vec![
        (
            "Appearance",
            vec![
                choice(
                    "Theme follows",
                    Field::ThemeMode,
                    &["system", "dark", "light"],
                ),
                choice("Dark theme", Field::ThemeDark, BUILTIN_THEMES),
                choice("Light theme", Field::ThemeLight, BUILTIN_THEMES),
                setting_row("Font family (Enter to apply)", font_input.into()),
                number("Font size", Field::FontSize, 8.0..=32.0, 0.5),
                number("Line height", Field::LineHeight, 0.9..=2.0, 0.05),
                number("Padding", Field::Padding, 0.0..=32.0, 1.0),
                number("Opacity", Field::Opacity, 0.3..=1.0, 0.05),
                choice(
                    "Cursor",
                    Field::CursorShape,
                    &["block", "beam", "underline"],
                ),
                switch("Blinking cursor", Field::CursorBlink),
                choice("Tab bar", Field::TabBar, &["top", "bottom", "auto"]),
            ],
        ),
        (
            "Behavior",
            vec![
                choice("Closing a pane", Field::Close, &["detach", "end"]),
                choice(
                    "Option key acts as Alt",
                    Field::OptionAsAlt,
                    &["none", "left", "right", "both"],
                ),
                switch("Copy on select", Field::CopyOnSelect),
                switch("Notify when long commands finish", Field::Notifications),
            ],
        ),
        (
            "Prompt",
            vec![
                choice("Layout", Field::PromptLayout, &["two-line", "single-line"]),
                switch("Collapse old prompts", Field::PromptTransient),
                switch("Git change counts (trusted repositories)", Field::GitCounts),
                choice(
                    "Show user and host",
                    Field::HostVisibility,
                    &["ssh", "always", "never"],
                ),
            ],
        ),
        (
            "Safety",
            vec![
                switch("Preview destructive commands", Field::SafetyEnabled),
                switch("Offer the trash for rm", Field::SafetyTrash),
                switch("Confirm multi-line pastes", Field::PasteMultiline),
                choice(
                    "Programs writing the clipboard",
                    Field::Osc52,
                    &["ask", "allow", "deny"],
                ),
                switch("Save history", Field::HistoryEnabled),
                switch("Keep secrets out of history", Field::HistorySecrets),
            ],
        ),
    ];

    let mut body = Column::new().spacing(18);
    for (title, rows) in sections {
        let mut section = Column::new().spacing(6).push(text(title).size(15));
        for row in rows {
            section = section.push(row);
        }
        body = body.push(section);
    }
    let header = row![
        text("Settings").size(18).width(Fill),
        text(app.paths.config_file.display().to_string())
            .size(11)
            .style(text::secondary),
        button(text("Done").size(13)).on_press(send(SettingsMessage::Close)),
    ]
    .spacing(12)
    .align_y(iced::Center);
    let mut card = column![header].spacing(12).width(560);
    if let Some(error) = &state.error {
        card = card.push(text(error).size(12).style(text::danger));
    }
    card = card.push(crate::chrome::quiet_scroll(body).height(480));
    opaque(container(card).padding(18).style(card_style(app)))
}

fn setting_row<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).size(13).width(Fill), control]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(contents: Option<&str>) -> (tempfile::TempDir, Paths) {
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
    fn invalid_values_are_never_written() {
        let (_dir, paths) = sandbox(None);
        assert!(write_setting(&paths, Field::ThemeMode, &Value::Text("purple".into())).is_err());
        assert!(!paths.config_file.exists());
        let config = write_setting(&paths, Field::Padding, &Value::Number(12.0)).unwrap();
        assert_eq!(config.app.padding, 12);
    }

    #[test]
    fn current_values_use_config_names() {
        assert_eq!(
            current(&Config::default(), Field::PromptLayout),
            Value::Text("two-line".into())
        );
        assert_eq!(
            current(&Config::default(), Field::Close),
            Value::Text("detach".into())
        );
    }
}
