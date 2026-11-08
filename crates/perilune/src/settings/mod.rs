//! The settings window, one page per topic. Every edit goes into `config.toml` in place,
//! keeping comments and formatting, and the config watcher applies it everywhere.

mod controls;
mod fetch;
mod fetch_labels;
mod pages;
mod prompt;
mod prompt_format;
mod themes;

use std::fs;
use std::path::Path;

use iced::widget::{Column, button, column, container, row, text};
use iced::{Background, Border, Element, Fill, Length, Size, Task, window};
use perilune_config::{Config, Paths};
use toml_edit::{DocumentMut, Item, Table, Value as TomlValue};

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

pub use controls::Controls;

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
    Glass,
    GlassTransparency,
    CursorShape,
    CursorBlink,
    TabBar,
    Close,
    OptionAsAlt,
    CopyOnSelect,
    TabSuggestion,
    PromptLayout,
    PromptBlocks,
    PromptTransient,
    PromptFormat,
    PromptRightFormat,
    PromptCharacter,
    PromptErrorCharacter,
    PromptCharacterPrefix,
    CharacterStatus,
    StatusSymbol,
    StatusSuccessSymbol,
    HomeSymbol,
    DirectorySymbol,
    GitSymbol,
    DirectoryTruncate,
    TimeFormat,
    DurationMin,
    PromptColor(&'static str),
    GitCounts,
    HostVisibility,
    SafetyEnabled,
    SafetyTrash,
    PasteMultiline,
    Osc52,
    HistoryEnabled,
    HistorySecrets,
    Notifications,
    SubagentMinutes,
    FetchOnNewSession,
    FetchArt,
    FetchArtColors,
    FetchKeyColor,
    FetchColor(&'static str),
    FetchFields,
    FetchGap,
}

impl Field {
    fn path(self) -> Vec<&'static str> {
        match self {
            Field::ThemeMode => vec!["theme", "mode"],
            Field::ThemeDark => vec!["theme", "dark"],
            Field::ThemeLight => vec!["theme", "light"],
            Field::FontFamily => vec!["app", "font_family"],
            Field::FontSize => vec!["app", "font_size"],
            Field::LineHeight => vec!["app", "line_height"],
            Field::Padding => vec!["app", "padding"],
            Field::Opacity => vec!["app", "opacity"],
            Field::Glass => vec!["app", "glass"],
            Field::GlassTransparency => vec!["app", "glass_transparency"],
            Field::CursorShape => vec!["app", "cursor", "shape"],
            Field::CursorBlink => vec!["app", "cursor", "blink"],
            Field::TabBar => vec!["app", "tab_bar"],
            Field::Close => vec!["app", "close"],
            Field::OptionAsAlt => vec!["app", "option_as_alt"],
            Field::CopyOnSelect => vec!["app", "copy_on_select"],
            Field::TabSuggestion => vec!["keys", "tab_accepts_suggestion"],
            Field::PromptLayout => vec!["prompt", "layout"],
            Field::PromptBlocks => vec!["prompt", "blocks"],
            Field::PromptTransient => vec!["prompt", "transient"],
            Field::PromptFormat => vec!["prompt", "format"],
            Field::PromptRightFormat => vec!["prompt", "right_format"],
            Field::PromptCharacter => vec!["prompt", "character"],
            Field::PromptErrorCharacter => vec!["prompt", "error_character"],
            Field::PromptCharacterPrefix => vec!["prompt", "character_prefix"],
            Field::CharacterStatus => vec!["prompt", "character_status"],
            Field::StatusSymbol => vec!["prompt", "status", "symbol"],
            Field::StatusSuccessSymbol => vec!["prompt", "status", "success_symbol"],
            Field::HomeSymbol => vec!["prompt", "directory", "home_symbol"],
            Field::DirectorySymbol => vec!["prompt", "directory", "symbol"],
            Field::GitSymbol => vec!["prompt", "git", "symbol"],
            Field::DirectoryTruncate => vec!["prompt", "directory", "truncate"],
            Field::TimeFormat => vec!["prompt", "time", "format"],
            Field::DurationMin => vec!["prompt", "duration", "min"],
            Field::PromptColor(role) => vec!["prompt", "colors", role],
            Field::GitCounts => vec!["prompt", "git", "show_counts"],
            Field::HostVisibility => vec!["prompt", "host", "show"],
            Field::SafetyEnabled => vec!["safety", "enabled"],
            Field::SafetyTrash => vec!["safety", "trash"],
            Field::PasteMultiline => vec!["paste", "confirm_multiline"],
            Field::Osc52 => vec!["clipboard", "osc52"],
            Field::HistoryEnabled => vec!["history", "enabled"],
            Field::HistorySecrets => vec!["history", "filter_secrets"],
            Field::Notifications => vec!["app", "notifications", "enabled"],
            Field::SubagentMinutes => vec!["agents", "subagent_minutes"],
            Field::FetchOnNewSession => vec!["fetch", "on_new_session"],
            Field::FetchArt => vec!["fetch", "art"],
            Field::FetchArtColors => vec!["fetch", "art_colors"],
            Field::FetchKeyColor => vec!["fetch", "key_color"],
            Field::FetchColor(part) => vec!["fetch", "colors", part],
            Field::FetchFields => vec!["fetch", "fields"],
            Field::FetchGap => vec!["fetch", "gap"],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Text(String),
    Number(f64),
    List(Vec<String>),
    /// Takes the key out of config.toml, so the default applies again.
    Remove,
}

impl Value {
    fn toml(&self, integer: bool) -> Option<TomlValue> {
        Some(match self {
            Value::Bool(flag) => (*flag).into(),
            Value::Text(text) => text.as_str().into(),
            Value::Number(number) if integer => (number.round() as i64).into(),
            Value::Number(number) => ((number * 100.0).round() / 100.0).into(),
            Value::List(items) => TomlValue::Array(items.iter().map(String::as_str).collect()),
            Value::Remove => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Appearance,
    Window,
    Prompt,
    Fetch,
    Shell,
    Safety,
}

impl Page {
    const ALL: [Page; 6] = [
        Page::Appearance,
        Page::Window,
        Page::Prompt,
        Page::Fetch,
        Page::Shell,
        Page::Safety,
    ];

    fn title(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Window => "Window",
            Page::Prompt => "Prompt",
            Page::Fetch => "Fetch",
            Page::Shell => "Shell",
            Page::Safety => "Safety",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsMessage {
    Preview(Field, Value),
    Set(Field, Value),
    /// Several edits written together, such as moving a prompt segment between sides.
    SetAll(Vec<(Field, Value)>),
    Commit(Field),
    Page(Page),
    ShowFailure(bool),
    Fetch(fetch::FetchMessage),
    Format(prompt_format::FormatMessage),
    Close,
}

pub struct SettingsWindow {
    pub id: window::Id,
    pub state: SettingsState,
    pub focused: bool,
}

pub struct SettingsState {
    draft: Config,
    pending: Option<(Field, Value)>,
    error: Option<String>,
    page: Page,
    /// The prompt preview shows the state after a failed command.
    show_failure: bool,
    prompt_input: perilune_prompt::PromptInput,
    fetch: fetch::FetchPage,
    format: prompt_format::FormatEditor,
    /// Every theme to choose from: the built-in ones and those in the themes directory.
    themes: Vec<String>,
}

impl SettingsState {
    /// Takes the config as it now is on disk, keeping any edit in progress.
    pub fn refresh(&mut self, config: &Config) {
        self.draft = config.clone();
        self.format.refresh(&config.prompt.format);
    }

    pub fn from_config(config: &Config) -> Self {
        Self {
            draft: config.clone(),
            pending: None,
            error: None,
            page: Page::Appearance,
            show_failure: false,
            prompt_input: prompt::sample_input(),
            fetch: fetch::FetchPage::new(&config.fetch),
            format: prompt_format::FormatEditor::new(&config.prompt.format),
            themes: perilune_config::BUILTIN_THEMES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        }
    }

    /// Offers the user's own themes too, from `themes_dir`.
    pub fn with_themes(mut self, themes_dir: &std::path::Path) -> Self {
        self.themes = themes::names(themes_dir);
        self
    }

    pub fn themes(&self) -> &[String] {
        &self.themes
    }
}

fn current(config: &Config, field: Field) -> Value {
    let enum_text = |value: &dyn erased::Named| Value::Text(value.name());
    let prompt = &config.prompt;
    match field {
        Field::ThemeMode => enum_text(&config.theme.mode),
        Field::ThemeDark => Value::Text(config.theme.dark.clone()),
        Field::ThemeLight => Value::Text(config.theme.light.clone()),
        Field::FontFamily => Value::Text(config.app.font_family.clone()),
        Field::FontSize => Value::Number(f64::from(config.app.font_size)),
        Field::LineHeight => Value::Number(f64::from(config.app.line_height)),
        Field::Padding => Value::Number(f64::from(config.app.padding)),
        Field::Opacity => Value::Number(f64::from(config.app.opacity)),
        Field::Glass => Value::Bool(config.app.glass),
        Field::GlassTransparency => Value::Number(f64::from(config.app.glass_transparency)),
        Field::CursorShape => enum_text(&config.app.cursor.shape),
        Field::CursorBlink => Value::Bool(config.app.cursor.blink),
        Field::TabBar => enum_text(&config.app.tab_bar),
        Field::Close => enum_text(&config.app.close),
        Field::OptionAsAlt => enum_text(&config.app.option_as_alt),
        Field::CopyOnSelect => Value::Bool(config.app.copy_on_select),
        Field::TabSuggestion => Value::Bool(config.keys.tab_accepts_suggestion),
        Field::PromptLayout => enum_text(&prompt.layout),
        Field::PromptBlocks => enum_text(&prompt.blocks),
        Field::PromptTransient => Value::Bool(prompt.transient),
        Field::PromptFormat => Value::Text(prompt.format.clone()),
        Field::PromptRightFormat => Value::Text(prompt.right_format.clone()),
        Field::PromptCharacter => Value::Text(prompt.character.clone()),
        Field::PromptErrorCharacter => Value::Text(prompt.error_character.clone()),
        Field::PromptCharacterPrefix => Value::Text(prompt.character_prefix.clone()),
        Field::CharacterStatus => Value::Bool(prompt.character_status),
        Field::StatusSymbol => Value::Text(prompt.status.symbol.clone()),
        Field::StatusSuccessSymbol => Value::Text(prompt.status.success_symbol.clone()),
        Field::HomeSymbol => Value::Text(prompt.directory.home_symbol.clone()),
        Field::DirectorySymbol => Value::Text(prompt.directory.symbol.clone()),
        Field::GitSymbol => Value::Text(prompt.git.symbol.clone()),
        Field::DirectoryTruncate => Value::Number(prompt.directory.truncate as f64),
        Field::TimeFormat => Value::Text(prompt.time.format.clone()),
        Field::DurationMin => Value::Number(prompt.duration.min.0 as f64 / 1000.0),
        Field::PromptColor(role) => prompt
            .colors
            .get(role)
            .map_or(Value::Remove, |style| Value::Text(style.to_string())),
        Field::GitCounts => Value::Bool(prompt.git.show_counts),
        Field::HostVisibility => enum_text(&prompt.host.show),
        Field::SafetyEnabled => Value::Bool(config.safety.enabled),
        Field::SafetyTrash => Value::Bool(config.safety.trash),
        Field::PasteMultiline => Value::Bool(config.paste.confirm_multiline),
        Field::Osc52 => enum_text(&config.clipboard.osc52),
        Field::HistoryEnabled => Value::Bool(config.history.enabled),
        Field::HistorySecrets => Value::Bool(config.history.filter_secrets),
        Field::Notifications => Value::Bool(config.app.notifications.enabled),
        Field::SubagentMinutes => Value::Number(f64::from(config.agents.subagent_minutes)),
        Field::FetchOnNewSession => Value::Bool(config.fetch.on_new_session),
        Field::FetchArt => Value::Text(config.fetch.art.clone()),
        Field::FetchArtColors => Value::List(config.fetch.art_colors.clone()),
        Field::FetchKeyColor => Value::Text(config.fetch.key_color.clone()),
        Field::FetchColor(part) => {
            Value::Text(config.fetch.colors.get(part).unwrap_or_default().to_owned())
        }
        Field::FetchFields => Value::List(
            config
                .fetch
                .fields
                .iter()
                .map(erased::Named::name)
                .collect(),
        ),
        Field::FetchGap => Value::Number(f64::from(config.fetch.gap)),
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

const INTEGER_FIELDS: &[Field] = &[
    Field::Padding,
    Field::DirectoryTruncate,
    Field::FetchGap,
    Field::SubagentMinutes,
];
/// A solid background would hide the glass entirely, so turning glass on lowers it.
const GLASS_OPACITY: f64 = 0.75;
const SIDEBAR_WIDTH: f32 = 180.0;

/// The config with a slider's value in place, for the fields a window can show while the
/// slider is still being dragged.
fn previewed(config: &Config, field: Field, value: &Value) -> Option<Config> {
    let Value::Number(number) = *value else {
        return None;
    };
    let mut config = config.clone();
    match field {
        Field::Opacity => config.app.opacity = number as f32,
        Field::GlassTransparency => config.app.glass_transparency = number as f32,
        _ => return None,
    }
    Some(config)
}

/// Applies one edit to the file, but only when the result is a valid config.
#[cfg(test)]
fn write_setting(paths: &Paths, field: Field, value: &Value) -> Result<Config, String> {
    write_all(paths, &[(field, value.clone())])
}

/// Applies every edit to one copy of the file and writes it only if the result is a valid
/// config, so a set of edits lands whole or not at all. Turning glass on also lowers a
/// solid background, which would otherwise hide it.
fn write_all(paths: &Paths, edits: &[(Field, Value)]) -> Result<Config, String> {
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
    let parse = |document: &DocumentMut| {
        Config::parse(&document.to_string(), &paths.config_file).map_err(|err| err.to_string())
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
fn stored_form(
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

impl App {
    /// Opens the settings window, or brings it forward when it is already open.
    pub fn open_settings(&mut self) -> Task<Message> {
        if let Some(settings) = &self.settings {
            return window::gain_focus(settings.id);
        }
        let (id, opened) = window::open(window::Settings {
            size: Size::new(820.0, 720.0),
            min_size: Some(Size::new(640.0, 420.0)),
            exit_on_close_request: false,
            ..window::Settings::default()
        });
        self.settings = Some(SettingsWindow {
            id,
            state: SettingsState::from_config(&self.config).with_themes(&self.paths.themes_dir()),
            focused: true,
        });
        opened.discard()
    }

    pub fn close_settings(&mut self) -> Task<Message> {
        self.settings
            .take()
            .map_or_else(Task::none, |settings| window::close(settings.id))
    }

    pub fn is_settings_window(&self, window: window::Id) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.id == window)
    }

    pub fn on_settings(&mut self, message: SettingsMessage) -> Task<Message> {
        let paths = self.paths.clone();
        let message = match message {
            SettingsMessage::Close => return self.close_settings(),
            SettingsMessage::Fetch(message) => return self.on_fetch_page(message),
            SettingsMessage::Format(message) => return self.on_format_editor(message),
            message => message,
        };
        let Some(SettingsWindow { state, .. }) = self.settings.as_mut() else {
            return Task::none();
        };
        let edits = match message {
            SettingsMessage::Close | SettingsMessage::Fetch(_) | SettingsMessage::Format(_) => {
                Vec::new()
            }
            SettingsMessage::Page(page) => {
                state.page = page;
                if page == Page::Fetch && state.fetch.start_reading() {
                    return fetch::gather(paths.cache_dir.join("fetch"));
                }
                Vec::new()
            }
            SettingsMessage::ShowFailure(failed) => {
                state.show_failure = failed;
                Vec::new()
            }
            SettingsMessage::Preview(field, value) => {
                let live = previewed(&self.config, field, &value);
                state.pending = Some((field, value));
                return live.map_or_else(Task::none, |config| {
                    let backdrops = self.restyle_backdrops(&config);
                    self.config = config;
                    backdrops
                });
            }
            SettingsMessage::Set(field, value) => vec![(field, value)],
            SettingsMessage::SetAll(edits) => edits,
            SettingsMessage::Commit(field) => state
                .pending
                .take()
                .filter(|(pending, _)| *pending == field)
                .into_iter()
                .collect(),
        };
        if edits.is_empty() {
            return Task::none();
        }
        let edits: Vec<(Field, Value)> = edits
            .into_iter()
            .map(|(field, value)| (field, stored_form(state, &self.theme.roles, field, value)))
            .collect();
        match write_all(&paths, &edits) {
            Ok(config) => {
                state.draft = config.clone();
                state.error = None;
                state.pending = None;
                self.apply_config(config)
            }
            Err(err) => {
                state.error = Some(err);
                Task::none()
            }
        }
    }
}

pub fn window_view<'a>(app: &'a App, state: &'a SettingsState) -> Element<'a, Message> {
    let controls = Controls::new(app, state);
    let sections = match state.page {
        Page::Appearance => pages::appearance(&controls),
        Page::Window => pages::window(&controls),
        Page::Prompt => prompt::page(app, state, &controls),
        Page::Fetch => fetch::page(app, state, &controls),
        Page::Shell => pages::shell(&controls),
        Page::Safety => pages::safety(&controls),
    };
    let mut body = Column::new().spacing(18).padding([0, 4]);
    for section in sections {
        body = body.push(section);
    }
    let mut content = column![text(state.page.title()).size(22)].spacing(14);
    if let Some(error) = &state.error {
        content = content.push(text(error).size(12).style(text::danger));
    }
    content = content.push(crate::chrome::quiet_scroll(body).height(Fill));
    let background = to_iced(app.palette.background);
    row![
        sidebar(app, state),
        container(content)
            .padding([22, 26])
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(background)),
                ..container::Style::default()
            })
    ]
    .into()
}

fn sidebar<'a>(app: &'a App, state: &SettingsState) -> Element<'a, Message> {
    let palette = &app.palette;
    let surface = to_iced(mix(palette.background, palette.foreground, 0.05));
    let selected = to_iced(palette.indexed[4]).scale_alpha(0.18);
    let hovered = to_iced(mix(palette.background, palette.foreground, 0.1));
    let foreground = to_iced(palette.foreground);
    let muted = to_iced(mix(palette.foreground, palette.background, 0.4));
    let mut pages = Column::new().spacing(2);
    for page in Page::ALL {
        let active = page == state.page;
        pages = pages.push(
            button(text(page.title()).size(13))
                .width(Fill)
                .padding([7, 12])
                .on_press(Message::Settings(SettingsMessage::Page(page)))
                .style(move |_, status| button::Style {
                    background: match (active, status) {
                        (true, _) => Some(Background::Color(selected)),
                        (false, button::Status::Hovered) => Some(Background::Color(hovered)),
                        _ => None,
                    },
                    text_color: foreground,
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
        );
    }
    let path = app.paths.config_file.display().to_string();
    container(
        column![
            text("Settings").size(13).color(muted),
            pages,
            iced::widget::Space::new().height(Fill),
            text(path).size(10).color(muted),
        ]
        .spacing(12),
    )
    .width(Length::Fixed(SIDEBAR_WIDTH))
    .height(Fill)
    .padding([22, 12])
    .style(move |_| container::Style {
        background: Some(Background::Color(surface)),
        ..container::Style::default()
    })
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

    #[test]
    fn controls_values_are_stored_in_config_form() {
        let state = SettingsState::from_config(&Config::default());
        let roles = perilune_config::Roles::default();
        assert_eq!(
            stored_form(&state, &roles, Field::DurationMin, Value::Number(3.0)),
            Value::Text("3000ms".into())
        );
        assert_eq!(
            stored_form(
                &state,
                &roles,
                Field::PromptColor("path"),
                Value::Text("#89b4fa".into())
            ),
            Value::Text("bold #89b4fa".into()),
            "the theme makes the directory bold, and a typed colour keeps that"
        );
        let (_dir, paths) = sandbox(None);
        let duration = stored_form(&state, &roles, Field::DurationMin, Value::Number(3.0));
        let config = write_setting(&paths, Field::DurationMin, &duration).unwrap();
        assert_eq!(config.prompt.duration.min.0, 3000);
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
    fn only_the_window_look_previews_while_dragging() {
        let config = Config::default();
        let clearer = previewed(&config, Field::GlassTransparency, &Value::Number(0.4)).unwrap();
        assert_eq!(clearer.app.glass_transparency, 0.4);
        let thinner = previewed(&config, Field::Opacity, &Value::Number(0.5)).unwrap();
        assert_eq!(thinner.app.opacity, 0.5);
        assert!(previewed(&config, Field::FontSize, &Value::Number(20.0)).is_none());
        assert!(previewed(&config, Field::Opacity, &Value::Text("half".into())).is_none());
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
    fn a_multi_line_format_is_stored_as_a_readable_block() {
        let (_dir, paths) = sandbox(None);
        let format = "[╭ ](bright-black)$user\n╰─ $status $character";
        let value = Value::Text(format.into());
        let config = write_setting(&paths, Field::PromptFormat, &value).unwrap();
        assert_eq!(config.prompt.format, format);
        let text = fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("'''\n[╭ ](bright-black)$user\n╰─"), "{text}");
    }

    #[test]
    fn current_values_use_config_names() {
        assert_eq!(
            current(&Config::default(), Field::PromptLayout),
            Value::Text("two-line".into())
        );
        assert_eq!(
            current(&Config::default(), Field::PromptBlocks),
            Value::Text("off".into())
        );
        assert_eq!(
            current(&Config::default(), Field::Close),
            Value::Text("detach".into())
        );
    }
}
