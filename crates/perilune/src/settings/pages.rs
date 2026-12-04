//! Pages made only of plain rows.

use iced::widget::{button, row, text};
use iced::{Element, Fill};

use super::{Controls, Field, SettingsMessage, Value};
use crate::app::Message;
use crate::updates::Updates;

pub fn appearance<'a>(controls: &Controls<'a>) -> Vec<Element<'a, Message>> {
    vec![
        controls.section(
            "Theme",
            vec![
                controls.choice("Follows", Field::ThemeMode, &["system", "dark", "light"]),
                controls.choice_of("Dark theme", Field::ThemeDark, controls.themes()),
                controls.choice_of("Light theme", Field::ThemeLight, controls.themes()),
            ],
        ),
        controls.section(
            "Text",
            vec![
                controls.entry(
                    "Font family (Return to apply)",
                    Field::FontFamily,
                    "Menlo",
                    200.0,
                ),
                controls.number("Font size", Field::FontSize, 8.0..=32.0, 0.5),
                controls.number("Line height", Field::LineHeight, 0.9..=2.0, 0.05),
                controls.switch("Ligatures", Field::Ligatures),
            ],
        ),
        controls.section(
            "Cursor",
            vec![
                controls.choice("Shape", Field::CursorShape, &["block", "beam", "underline"]),
                controls.switch("Blinking", Field::CursorBlink),
            ],
        ),
    ]
}

pub fn window<'a>(controls: &Controls<'a>) -> Vec<Element<'a, Message>> {
    let glass = matches!(controls.value(Field::Glass), Value::Bool(true));
    let mut background = vec![
        controls.switch("Glass background", Field::Glass),
        controls.number("Background opacity", Field::Opacity, 0.1..=1.0, 0.05),
    ];
    if glass {
        background.push(controls.number(
            "Glass transparency",
            Field::GlassTransparency,
            0.0..=1.0,
            0.05,
        ));
    }
    background.push(controls.note(if glass {
        "Opacity sets how much of the theme colour covers the glass, and transparency how clear the glass itself is."
    } else {
        "Glass blurs whatever is behind the window."
    }));
    vec![
        controls.section("Background", background),
        controls.section(
            "Layout",
            vec![
                controls.choice("Tab bar", Field::TabBar, &["top", "bottom", "auto"]),
                controls.number("Padding", Field::Padding, 0.0..=32.0, 1.0),
            ],
        ),
        quick_terminal(controls),
    ]
}

fn quick_terminal<'a>(controls: &Controls<'a>) -> Element<'a, Message> {
    let mut rows = vec![controls.switch("Drop down on a global shortcut", Field::QuickTerminal)];
    if matches!(controls.value(Field::QuickTerminal), Value::Bool(true)) {
        rows.push(controls.entry(
            "Shortcut (Return to apply)",
            Field::QuickTerminalHotkey,
            "ctrl-`",
            160.0,
        ));
        rows.push(controls.number(
            "Height, share of the screen",
            Field::QuickTerminalHeight,
            0.1..=1.0,
            0.05,
        ));
    }
    rows.push(controls.note(
        "A terminal opens at the top of the screen over any app, and goes away on the same shortcut or when you click elsewhere. Its session keeps running in between.",
    ));
    controls.section("Quick terminal", rows)
}

pub fn shell<'a>(controls: &Controls<'a>, updates: &Updates) -> Vec<Element<'a, Message>> {
    vec![
        controls.section(
            "Sessions",
            vec![
                controls.choice("Closing a pane", Field::Close, &["detach", "end"]),
                controls.choice("New tabs start in", Field::StartIn, &["home", "current"]),
                controls.switch("Notify when long commands finish", Field::Notifications),
            ],
        ),
        controls.section(
            "Keyboard and mouse",
            vec![
                controls.choice(
                    "Option key acts as Alt",
                    Field::OptionAsAlt,
                    &["none", "left", "right", "both"],
                ),
                controls.switch("Copy on select", Field::CopyOnSelect),
                controls.switch("Secure Keyboard Entry", Field::SecureKeyboardEntry),
                controls.switch("Tab accepts suggestions", Field::TabSuggestion),
            ],
        ),
        controls.section(
            "History",
            vec![
                controls.switch("Save history", Field::HistoryEnabled),
                controls.switch("Keep secrets out of history", Field::HistorySecrets),
            ],
        ),
        controls.section(
            "Agents",
            vec![controls.number(
                "Subagents shown, minutes since active",
                Field::SubagentMinutes,
                0.0..=1440.0,
                5.0,
            )],
        ),
        controls.section(
            "Updates",
            vec![
                controls.switch("Check for updates once a day", Field::CheckForUpdates),
                check_now(updates),
            ],
        ),
    ]
}

/// The version running or the last answer, beside a button that checks at once, and one
/// that installs a newer version found.
fn check_now<'a>(updates: &Updates) -> Element<'a, Message> {
    let checking = updates.checking();
    let check = button(text(if checking { "Checking…" } else { "Check Now" }).size(13))
        .padding([5, 12])
        .style(button::secondary)
        .on_press_maybe((!checking).then_some(Message::Settings(SettingsMessage::CheckNow)));
    let install = updates.can_install().then(|| {
        button(text("Update").size(13))
            .padding([5, 12])
            .on_press(Message::Settings(SettingsMessage::InstallUpdate))
    });
    row![text(updates.status()).size(13).width(Fill), check]
        .push(install)
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

pub fn safety<'a>(controls: &Controls<'a>) -> Vec<Element<'a, Message>> {
    vec![
        controls.section(
            "Commands",
            vec![
                controls.switch("Preview destructive commands", Field::SafetyEnabled),
                controls.switch("Offer the trash for rm", Field::SafetyTrash),
            ],
        ),
        controls.section(
            "Pasting and the clipboard",
            vec![
                controls.switch("Confirm multi-line pastes", Field::PasteMultiline),
                controls.choice(
                    "Programs writing the clipboard",
                    Field::Osc52,
                    &["ask", "allow", "deny"],
                ),
                controls.choice(
                    "Programs reading the clipboard",
                    Field::Osc52Read,
                    &["ask", "allow", "deny"],
                ),
            ],
        ),
    ]
}
