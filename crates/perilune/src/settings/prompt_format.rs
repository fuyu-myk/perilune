//! Writing the prompt format by hand: an editor whose text the preview follows as it is
//! typed, and complete looks to start from.

use iced::widget::{Row, button, column, text, text_editor};
use iced::{Element, Font, Length, Task};
use perilune_config::{PromptBlocks, PromptConfig};
use perilune_prompt::Format;

use super::erased::Named;
use super::{Field, SettingsMessage, SettingsState, Value};
use crate::app::{App, Message};
use crate::colors::{mix, to_iced};

/// A complete look: the formats, and the prompt character and marks that go with it.
struct Preset {
    name: &'static str,
    blocks: PromptBlocks,
    format: &'static str,
    right_format: &'static str,
    character_prefix: &'static str,
    character_status: bool,
    character: &'static str,
    error_character: &'static str,
    success_symbol: &'static str,
    error_symbol: &'static str,
}

const PRESETS: &[Preset] = &[
    Preset {
        name: "Classic",
        blocks: PromptBlocks::Off,
        format: "$host$directory$git$trust$status",
        right_format: "$duration$time",
        character_prefix: "",
        character_status: false,
        character: "❯",
        error_character: "❯",
        success_symbol: "",
        error_symbol: "✘",
    },
    Preset {
        name: "Framed",
        blocks: PromptBlocks::Off,
        format: "[╭ ](bright-black)$user[ @ ](bright-black)$directory $git$trust\n[╰─ ](bright-black)$character",
        right_format: "$duration$time",
        character_prefix: "ᓚ₍⑅^•⩊•^₎ ",
        character_status: true,
        character: "❯",
        error_character: "❯",
        success_symbol: "✓",
        error_symbol: "✗",
    },
    Preset {
        name: "Minimal",
        blocks: PromptBlocks::Off,
        format: "$directory $character",
        right_format: "$git$status",
        character_prefix: "",
        character_status: false,
        character: "❯",
        error_character: "❯",
        success_symbol: "",
        error_symbol: "✘",
    },
    Preset {
        name: "Powerline",
        blocks: PromptBlocks::Powerline,
        format: "$host$directory$git$trust$status",
        right_format: "$duration$time",
        character_prefix: "",
        character_status: false,
        character: "❯",
        error_character: "❯",
        success_symbol: "",
        error_symbol: "✘",
    },
];

impl Preset {
    /// Values equal to the defaults are removed rather than written out.
    fn edits(&self) -> Vec<(Field, Value)> {
        let defaults = PromptConfig::default();
        let value = |text: &str, default: &str| {
            if text == default {
                Value::Remove
            } else {
                Value::Text(text.to_owned())
            }
        };
        let status_inside = if self.character_status == defaults.character_status {
            Value::Remove
        } else {
            Value::Bool(self.character_status)
        };
        let blocks = if self.blocks == defaults.blocks {
            Value::Remove
        } else {
            Value::Text(self.blocks.name())
        };
        vec![
            (Field::PromptBlocks, blocks),
            (Field::PromptFormat, value(self.format, &defaults.format)),
            (
                Field::PromptRightFormat,
                value(self.right_format, &defaults.right_format),
            ),
            (
                Field::PromptCharacterPrefix,
                value(self.character_prefix, &defaults.character_prefix),
            ),
            (Field::CharacterStatus, status_inside),
            (
                Field::PromptCharacter,
                value(self.character, &defaults.character),
            ),
            (
                Field::PromptErrorCharacter,
                value(self.error_character, &defaults.error_character),
            ),
            (
                Field::StatusSuccessSymbol,
                value(self.success_symbol, &defaults.status.success_symbol),
            ),
            (
                Field::StatusSymbol,
                value(self.error_symbol, &defaults.status.symbol),
            ),
        ]
    }
}

pub struct FormatEditor {
    content: text_editor::Content,
    /// The format in config.toml when the editor last matched it.
    saved: String,
}

impl FormatEditor {
    pub fn new(format: &str) -> Self {
        Self {
            content: text_editor::Content::with_text(format),
            saved: format.to_owned(),
        }
    }

    #[cfg(test)]
    pub fn typing(saved: &str, typed: &str) -> Self {
        Self {
            content: text_editor::Content::with_text(typed),
            saved: saved.to_owned(),
        }
    }

    /// Follows config.toml while nothing unsaved is typed here.
    pub fn refresh(&mut self, format: &str) {
        if !self.unsaved() && format != self.saved {
            *self = Self::new(format);
        } else {
            format.clone_into(&mut self.saved);
        }
    }

    /// Whether the text differs from config.toml, a closing newline aside.
    pub fn unsaved(&self) -> bool {
        self.typed() != self.saved.trim_end_matches('\n')
    }

    fn typed(&self) -> String {
        self.content.text().trim_end_matches('\n').to_owned()
    }

    /// The typed format, if it parses, for the preview to show.
    pub fn preview(&self) -> Option<String> {
        let typed = self.typed();
        Format::parse(&typed).is_ok().then_some(typed)
    }
}

#[derive(Debug, Clone)]
pub enum FormatMessage {
    Edited(text_editor::Action),
    Save,
    Preset(usize),
}

fn send(message: FormatMessage) -> Message {
    Message::Settings(SettingsMessage::Format(message))
}

impl App {
    pub fn on_format_editor(&mut self, message: FormatMessage) -> Task<Message> {
        let Some(settings) = self.settings.as_mut() else {
            return Task::none();
        };
        let editor = &mut settings.state.format;
        match message {
            FormatMessage::Edited(action) => {
                editor.content.perform(action);
                Task::none()
            }
            FormatMessage::Save => match editor.preview() {
                Some(format) => self.on_settings(SettingsMessage::Set(
                    Field::PromptFormat,
                    Value::Text(format),
                )),
                None => Task::none(),
            },
            FormatMessage::Preset(index) => {
                let Some(preset) = PRESETS.get(index) else {
                    return Task::none();
                };
                *editor = FormatEditor::new(preset.format);
                self.on_settings(SettingsMessage::SetAll(preset.edits()))
            }
        }
    }
}

pub fn rows<'a>(app: &App, state: &'a SettingsState) -> Vec<Element<'a, Message>> {
    let palette = &app.palette;
    let muted = to_iced(mix(palette.foreground, palette.background, 0.4));
    let danger = to_iced(palette.indexed[1]);
    let editor = text_editor(&state.format.content)
        .on_action(|action| send(FormatMessage::Edited(action)))
        .font(Font::MONOSPACE)
        .size(12)
        .height(Length::Fixed(84.0));
    let typed = state.format.typed();
    let problem = Format::parse(&typed).err();
    let unsaved = state.format.unsaved();
    let save = button(text("Save format").size(13))
        .padding([5, 12])
        .on_press_maybe((unsaved && problem.is_none()).then(|| send(FormatMessage::Save)));
    let mut actions = Row::new().spacing(6).push(save);
    for (index, preset) in PRESETS.iter().enumerate() {
        actions = actions.push(
            button(text(preset.name).size(12))
                .padding([5, 10])
                .style(button::secondary)
                .on_press(send(FormatMessage::Preset(index))),
        );
    }
    let status: Element<'a, Message> = match problem {
        Some(problem) => text(problem.to_string()).size(12).color(danger).into(),
        None => text(
            "Segments: $user $hostname $host $directory $git $trust $status $jobs $duration $time \
             $character, and toolchain versions $dotnet $node $rust $python $go $java $ruby $php $deno $bun. Write [text](style) to colour text, such as [╭─](bright-black). \
             Each line here is a line of the prompt; without $character it gets a line of its own.",
        )
        .size(11)
        .color(muted)
        .into(),
    };
    vec![column![editor, status, actions].spacing(8).into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_write_only_what_differs_from_the_defaults() {
        let classic = PRESETS[0].edits();
        assert!(classic.iter().all(|(_, value)| *value == Value::Remove));
        let framed = PRESETS[1].edits();
        assert!(framed.contains(&(Field::CharacterStatus, Value::Bool(true))));
        assert!(framed.contains(&(Field::StatusSymbol, Value::Text("✗".into()))));
        assert!(framed.contains(&(
            Field::PromptCharacterPrefix,
            Value::Text("ᓚ₍⑅^•⩊•^₎ ".into())
        )));
        let blocks = PRESETS
            .iter()
            .find(|preset| preset.name == "Powerline")
            .expect("a powerline preset")
            .edits();
        assert!(blocks.contains(&(Field::PromptBlocks, Value::Text("powerline".into()))));
        for preset in PRESETS {
            Format::parse(preset.format).unwrap();
            Format::parse(preset.right_format).unwrap();
        }
    }

    #[test]
    fn a_trailing_newline_in_the_config_is_not_an_unsaved_change() {
        let mut editor = FormatEditor::new("$directory\n$character\n");
        assert!(!editor.unsaved());
        editor.refresh("$git");
        assert_eq!(editor.typed(), "$git");
    }

    #[test]
    fn the_editor_follows_the_config_until_something_is_typed() {
        let mut editor = FormatEditor::new("$directory");
        editor.refresh("$git");
        assert_eq!(editor.typed(), "$git");
        editor.content = text_editor::Content::with_text("$user");
        editor.refresh("$time");
        assert_eq!(editor.typed(), "$user", "unsaved typing is kept");
        assert_eq!(editor.preview().as_deref(), Some("$user"));
        editor.content = text_editor::Content::with_text("$gti");
        assert_eq!(editor.preview(), None);
    }
}
