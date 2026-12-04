//! The settings window, one page per topic. Every edit goes into `config.toml` in place,
//! keeping comments and formatting, and the config watcher applies it everywhere.

mod controls;
mod fetch;
mod fetch_labels;
mod pages;
mod prompt;
mod prompt_format;
mod prompt_preview;
mod themes;
mod write;

use iced::widget::{Column, button, column, container, row, text};
use iced::{Background, Border, Element, Fill, Length, Size, Task, window};
use perilune_config::Config;
use perilune_prompt::Toolchain;
use toml_edit::Value as TomlValue;

use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

pub use controls::Controls;
#[cfg(test)]
use write::write_setting;
use write::{stored_form, write_all};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    ThemeMode,
    ThemeDark,
    ThemeLight,
    FontFamily,
    FontSize,
    LineHeight,
    Ligatures,
    Padding,
    Opacity,
    Glass,
    GlassTransparency,
    CursorShape,
    CursorBlink,
    TabBar,
    StartIn,
    Close,
    OptionAsAlt,
    CopyOnSelect,
    SecureKeyboardEntry,
    CheckForUpdates,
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
    ToolchainSymbol(Toolchain),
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
    Osc52Read,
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
    QuickTerminal,
    QuickTerminalHotkey,
    QuickTerminalHeight,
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
            Field::Ligatures => vec!["app", "ligatures"],
            Field::Padding => vec!["app", "padding"],
            Field::Opacity => vec!["app", "opacity"],
            Field::Glass => vec!["app", "glass"],
            Field::GlassTransparency => vec!["app", "glass_transparency"],
            Field::CursorShape => vec!["app", "cursor", "shape"],
            Field::CursorBlink => vec!["app", "cursor", "blink"],
            Field::TabBar => vec!["app", "tab_bar"],
            Field::StartIn => vec!["session", "start_in"],
            Field::Close => vec!["app", "close"],
            Field::OptionAsAlt => vec!["app", "option_as_alt"],
            Field::CopyOnSelect => vec!["app", "copy_on_select"],
            Field::SecureKeyboardEntry => vec!["app", "secure_keyboard_entry"],
            Field::CheckForUpdates => vec!["app", "check_for_updates"],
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
            Field::ToolchainSymbol(tool) => vec!["prompt", tool.name(), "symbol"],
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
            Field::Osc52Read => vec!["clipboard", "osc52_read"],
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
            Field::QuickTerminal => vec!["quick_terminal", "enabled"],
            Field::QuickTerminalHotkey => vec!["quick_terminal", "hotkey"],
            Field::QuickTerminalHeight => vec!["quick_terminal", "height"],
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
    /// Check for updates now, from the Updates section.
    CheckNow,
    /// Install the newer version a check found, from the Updates section.
    InstallUpdate,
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
        Field::Ligatures => Value::Bool(config.app.ligatures),
        Field::Padding => Value::Number(f64::from(config.app.padding)),
        Field::Opacity => Value::Number(f64::from(config.app.opacity)),
        Field::Glass => Value::Bool(config.app.glass),
        Field::GlassTransparency => Value::Number(f64::from(config.app.glass_transparency)),
        Field::CursorShape => enum_text(&config.app.cursor.shape),
        Field::CursorBlink => Value::Bool(config.app.cursor.blink),
        Field::TabBar => enum_text(&config.app.tab_bar),
        Field::StartIn => enum_text(&config.session.start_in),
        Field::Close => enum_text(&config.app.close),
        Field::OptionAsAlt => enum_text(&config.app.option_as_alt),
        Field::CopyOnSelect => Value::Bool(config.app.copy_on_select),
        Field::SecureKeyboardEntry => Value::Bool(config.app.secure_keyboard_entry),
        Field::CheckForUpdates => Value::Bool(config.app.check_for_updates),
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
        Field::ToolchainSymbol(tool) => Value::Text(tool.settings(prompt).symbol.clone()),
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
        Field::Osc52Read => enum_text(&config.clipboard.osc52_read),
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
        Field::QuickTerminal => Value::Bool(config.quick_terminal.enabled),
        Field::QuickTerminalHotkey => Value::Text(config.quick_terminal.hotkey.to_string()),
        Field::QuickTerminalHeight => Value::Number(f64::from(config.quick_terminal.height)),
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
/// The scrollable that holds a page's sections.
pub const PAGE_ID: &str = "perilune-settings-page";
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

impl App {
    /// Opens the settings window, or brings it forward when it is already open.
    pub fn open_settings(&mut self) -> Task<Message> {
        if let Some(settings) = &self.settings {
            return window::gain_focus(settings.id);
        }
        let (id, opened) = window::open(crate::identity::apply(window::Settings {
            size: Size::new(820.0, 720.0),
            min_size: Some(Size::new(640.0, 420.0)),
            exit_on_close_request: false,
            ..window::Settings::default()
        }));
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
            SettingsMessage::CheckNow => return self.check_for_updates(true),
            SettingsMessage::InstallUpdate => return self.install_update(self.front_window()),
            SettingsMessage::Fetch(message) => return self.on_fetch_page(message),
            SettingsMessage::Format(message) => return self.on_format_editor(message),
            message => message,
        };
        let Some(SettingsWindow { state, .. }) = self.settings.as_mut() else {
            return Task::none();
        };
        let edits = match message {
            SettingsMessage::Close
            | SettingsMessage::CheckNow
            | SettingsMessage::InstallUpdate
            | SettingsMessage::Fetch(_)
            | SettingsMessage::Format(_) => Vec::new(),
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
        Page::Shell => pages::shell(&controls, &app.updates),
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
    content = content.push(crate::chrome::quiet_scroll(body).id(PAGE_ID).height(Fill));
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
            text(path)
                .size(10)
                .color(muted)
                .wrapping(text::Wrapping::WordOrGlyph),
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
    use super::write::tests::sandbox;
    use super::*;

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
    fn the_quick_terminal_is_set_from_the_window_page() {
        let (_dir, paths) = sandbox(None);
        let on = write_setting(&paths, Field::QuickTerminal, &Value::Bool(true)).unwrap();
        assert_eq!(current(&on, Field::QuickTerminal), Value::Bool(true));
        let typed = Value::Text("cmd-shift-space".into());
        let config = write_setting(&paths, Field::QuickTerminalHotkey, &typed).unwrap();
        assert_eq!(current(&config, Field::QuickTerminalHotkey), typed);
        let taller = write_setting(&paths, Field::QuickTerminalHeight, &Value::Number(0.55));
        assert_eq!(taller.unwrap().quick_terminal.height, 0.55);
        let bare = Value::Text("t".into());
        let err = write_setting(&paths, Field::QuickTerminalHotkey, &bare).unwrap_err();
        assert!(err.contains("ctrl, alt or cmd"), "{err}");
        let text = std::fs::read_to_string(&paths.config_file).unwrap();
        assert!(text.contains("[quick_terminal]"), "{text}");
        assert!(
            text.contains("hotkey = \"cmd-shift-space\""),
            "the rejected shortcut left the file alone: {text}"
        );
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
        assert_eq!(
            current(&Config::default(), Field::QuickTerminalHotkey),
            Value::Text("ctrl-`".into())
        );
    }
}
