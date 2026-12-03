use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Modifiers {
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A key chord such as `cmd-shift-d` or `ctrl-r`. Modifiers come first, the key last.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    pub modifiers: Modifiers,
    pub key: String,
}

const NAMED_KEYS: &[&str] = &[
    "enter",
    "tab",
    "space",
    "backspace",
    "delete",
    "escape",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
    "plus",
    "minus",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a key chord; write modifiers then a key, for example cmd-shift-d or ctrl-r")]
pub struct InvalidChord(pub String);

impl FromStr for Chord {
    type Err = InvalidChord;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidChord(text.to_owned());
        let lower = text.trim().to_ascii_lowercase();
        let (prefix, key) = match lower.strip_suffix("--") {
            Some(prefix) => (prefix.strip_suffix('-').unwrap_or(prefix), "minus"),
            None => lower.rsplit_once('-').unwrap_or(("", lower.as_str())),
        };
        let mut modifiers = Modifiers::default();
        for word in prefix.split('-').filter(|word| !word.is_empty()) {
            let flag = match word {
                "cmd" | "super" | "command" => &mut modifiers.cmd,
                "ctrl" | "control" => &mut modifiers.ctrl,
                "alt" | "opt" | "option" => &mut modifiers.alt,
                "shift" => &mut modifiers.shift,
                _ => return Err(invalid()),
            };
            if *flag {
                return Err(invalid());
            }
            *flag = true;
        }
        let single = key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_graphic());
        if !(single || NAMED_KEYS.contains(&key)) {
            return Err(invalid());
        }
        Ok(Chord {
            modifiers,
            key: key.to_owned(),
        })
    }
}

impl Chord {
    /// The physical key this chord's key sits on, by its W3C `KeyboardEvent.code` name,
    /// for global shortcuts, which see keys rather than the characters they type.
    /// Characters typed with Shift, such as `+` or `!`, have none.
    pub fn key_code(&self) -> Option<&'static str> {
        let mut chars = self.key.chars();
        if let (Some(single), None) = (chars.next(), chars.next()) {
            return character_code(single);
        }
        Some(match self.key.as_str() {
            "enter" => "Enter",
            "tab" => "Tab",
            "space" => "Space",
            "backspace" => "Backspace",
            "delete" => "Delete",
            "escape" => "Escape",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "insert" => "Insert",
            "minus" => "Minus",
            "f1" => "F1",
            "f2" => "F2",
            "f3" => "F3",
            "f4" => "F4",
            "f5" => "F5",
            "f6" => "F6",
            "f7" => "F7",
            "f8" => "F8",
            "f9" => "F9",
            "f10" => "F10",
            "f11" => "F11",
            "f12" => "F12",
            _ => return None,
        })
    }

    /// F1 to F12, which global shortcuts may use without a modifier.
    pub fn is_function_key(&self) -> bool {
        self.key
            .strip_prefix('f')
            .and_then(|number| number.parse::<u8>().ok())
            .is_some_and(|number| (1..=12).contains(&number))
    }
}

/// Keys as a US layout prints them, which global shortcuts name by position.
fn character_code(key: char) -> Option<&'static str> {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    Some(match key {
        'a'..='z' => LETTERS[usize::from(key as u8 - b'a')],
        '0'..='9' => DIGITS[usize::from(key as u8 - b'0')],
        '`' => "Backquote",
        '=' => "Equal",
        '[' => "BracketLeft",
        ']' => "BracketRight",
        '\\' => "Backslash",
        ';' => "Semicolon",
        '\'' => "Quote",
        ',' => "Comma",
        '.' => "Period",
        '/' => "Slash",
        _ => return None,
    })
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Modifiers {
            cmd,
            ctrl,
            alt,
            shift,
        } = self.modifiers;
        for (on, name) in [
            (cmd, "cmd-"),
            (ctrl, "ctrl-"),
            (alt, "alt-"),
            (shift, "shift-"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

impl Serialize for Chord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Chord {
    fn schema_name() -> Cow<'static, str> {
        "Chord".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "description": "Modifiers then a key, such as cmd-shift-d" })
    }
}

macro_rules! actions {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant,)*
        }

        impl $name {
            pub const ALL: &[$name] = &[$($name::$variant),*];

            pub fn id(self) -> &'static str {
                match self { $($name::$variant => $text,)* }
            }
        }
    };
}

actions!(
    /// Things the app can do from a shortcut or the command palette.
    AppAction {
        NewTab = "new-tab",
        NewRemoteTab = "new-remote-tab",
        NewWindow = "new-window",
        SplitRight = "split-right",
        SplitDown = "split-down",
        ClosePane = "close-pane",
        CloseTab = "close-tab",
        EndSession = "end-session",
        FocusLeft = "focus-left",
        FocusRight = "focus-right",
        FocusUp = "focus-up",
        FocusDown = "focus-down",
        NextTab = "next-tab",
        PreviousTab = "previous-tab",
        Tab1 = "tab-1",
        Tab2 = "tab-2",
        Tab3 = "tab-3",
        Tab4 = "tab-4",
        Tab5 = "tab-5",
        Tab6 = "tab-6",
        Tab7 = "tab-7",
        Tab8 = "tab-8",
        Tab9 = "tab-9",
        ZoomPane = "zoom-pane",
        BroadcastInput = "broadcast-input",
        CopyMode = "copy-mode",
        ResizeLeft = "resize-left",
        ResizeRight = "resize-right",
        ResizeUp = "resize-up",
        ResizeDown = "resize-down",
        MovePaneToTab = "move-pane-to-tab",
        MovePaneToWindow = "move-pane-to-window",
        RenameTab = "rename-tab",
        AddTabToNewGroup = "add-tab-to-new-group",
        RemoveTabFromGroup = "remove-tab-from-group",
        Palette = "palette",
        Sessions = "sessions",
        WatchSession = "watch-session",
        Agents = "agents",
        AgentsSidebar = "agents-sidebar",
        FilesSidebar = "files-sidebar",
        History = "history",
        Hints = "hints",
        Settings = "settings",
        CheckForUpdates = "check-for-updates",
        ViewRelease = "view-release",
        InstallUpdate = "install-update",
        Copy = "copy",
        Paste = "paste",
        CopyLastOutput = "copy-last-output",
        Find = "find",
        ClearScrollback = "clear-scrollback",
        PreviousPrompt = "previous-prompt",
        NextPrompt = "next-prompt",
        SelectPreviousBlock = "select-previous-block",
        SelectNextBlock = "select-next-block",
        FoldBlock = "fold-block",
        UnfoldAllBlocks = "unfold-all-blocks",
        FontBigger = "font-bigger",
        FontSmaller = "font-smaller",
        FontReset = "font-reset",
        ReloadConfig = "reload-config",
        Quit = "quit",
        Unbound = "none",
    }
);

actions!(
    /// Widgets the shell plugin binds inside the line editor.
    ShellAction {
        History = "history",
        Files = "files",
        Directories = "directories",
        Unbound = "none",
    }
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct KeysConfig {
    /// Tab takes the shell's grey suggestion when one is showing, and completes otherwise.
    pub tab_accepts_suggestion: bool,
    /// App shortcuts, merged over the defaults. Bind a chord to "none" to remove it.
    pub app: BTreeMap<Chord, AppAction>,
    /// Shell widgets, merged over the defaults.
    pub shell: BTreeMap<Chord, ShellAction>,
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            tab_accepts_suggestion: true,
            app: BTreeMap::new(),
            shell: BTreeMap::new(),
        }
    }
}

impl KeysConfig {
    pub fn app_bindings(&self) -> BTreeMap<Chord, AppAction> {
        merged(default_app_bindings(), &self.app, AppAction::Unbound)
    }

    pub fn shell_bindings(&self) -> BTreeMap<Chord, ShellAction> {
        merged(default_shell_bindings(), &self.shell, ShellAction::Unbound)
    }
}

fn merged<A: Copy + PartialEq>(
    mut defaults: BTreeMap<Chord, A>,
    overrides: &BTreeMap<Chord, A>,
    unbound: A,
) -> BTreeMap<Chord, A> {
    for (chord, action) in overrides {
        if *action == unbound {
            defaults.remove(chord);
        } else {
            defaults.insert(chord.clone(), *action);
        }
    }
    defaults
}

fn bindings<A: Copy>(pairs: &[(&str, A)]) -> BTreeMap<Chord, A> {
    pairs
        .iter()
        .map(|(chord, action)| (chord.parse().expect("default chords are valid"), *action))
        .collect()
}

pub fn default_app_bindings() -> BTreeMap<Chord, AppAction> {
    use AppAction::*;
    bindings(&[
        ("cmd-t", NewTab),
        ("cmd-n", NewWindow),
        ("cmd-d", SplitRight),
        ("cmd-shift-d", SplitDown),
        ("cmd-w", ClosePane),
        ("cmd-shift-w", CloseTab),
        ("cmd-alt-left", FocusLeft),
        ("cmd-alt-right", FocusRight),
        ("cmd-alt-up", FocusUp),
        ("cmd-alt-down", FocusDown),
        ("cmd-shift-]", NextTab),
        ("cmd-shift-[", PreviousTab),
        ("cmd-1", Tab1),
        ("cmd-2", Tab2),
        ("cmd-3", Tab3),
        ("cmd-4", Tab4),
        ("cmd-5", Tab5),
        ("cmd-6", Tab6),
        ("cmd-7", Tab7),
        ("cmd-8", Tab8),
        ("cmd-9", Tab9),
        ("cmd-shift-enter", ZoomPane),
        ("cmd-shift-i", BroadcastInput),
        ("cmd-shift-x", CopyMode),
        ("cmd-ctrl-left", ResizeLeft),
        ("cmd-ctrl-right", ResizeRight),
        ("cmd-ctrl-up", ResizeUp),
        ("cmd-ctrl-down", ResizeDown),
        ("cmd-shift-t", MovePaneToTab),
        ("cmd-shift-n", MovePaneToWindow),
        ("cmd-shift-p", Palette),
        ("cmd-shift-s", Sessions),
        ("cmd-shift-a", Agents),
        ("cmd-b", AgentsSidebar),
        ("cmd-shift-f", FilesSidebar),
        ("cmd-shift-h", History),
        ("cmd-shift-e", Hints),
        ("cmd-,", Settings),
        ("cmd-c", Copy),
        ("cmd-v", Paste),
        ("cmd-shift-c", CopyLastOutput),
        ("cmd-f", Find),
        ("cmd-k", ClearScrollback),
        ("cmd-up", PreviousPrompt),
        ("cmd-down", NextPrompt),
        ("cmd-shift-up", SelectPreviousBlock),
        ("cmd-shift-down", SelectNextBlock),
        ("cmd-=", FontBigger),
        ("cmd-plus", FontBigger),
        ("cmd-minus", FontSmaller),
        ("cmd-0", FontReset),
        ("cmd-shift-r", ReloadConfig),
        ("cmd-q", Quit),
    ])
}

pub fn default_shell_bindings() -> BTreeMap<Chord, ShellAction> {
    use ShellAction::*;
    bindings(&[
        ("ctrl-r", History),
        ("ctrl-t", Files),
        ("alt-c", Directories),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_normalize_modifier_order_and_aliases() {
        let chord: Chord = "Shift-CMD-d".parse().unwrap();
        assert_eq!(chord.to_string(), "cmd-shift-d");
        assert_eq!("opt-c".parse::<Chord>().unwrap().to_string(), "alt-c");
        assert_eq!("cmd--".parse::<Chord>().unwrap().key, "minus");
    }

    #[test]
    fn invalid_chords_are_rejected() {
        for bad in ["", "cmd-", "hyper-x", "cmd-cmd-x", "ctrl-weird", "ctrl-;rm"] {
            assert!(bad.parse::<Chord>().is_err(), "{bad}");
        }
    }

    #[test]
    fn user_bindings_override_and_unbind_defaults() {
        let mut keys = KeysConfig::default();
        keys.app
            .insert("cmd-t".parse().unwrap(), AppAction::Unbound);
        keys.app
            .insert("cmd-e".parse().unwrap(), AppAction::SplitRight);
        let merged = keys.app_bindings();
        assert!(!merged.contains_key(&"cmd-t".parse().unwrap()));
        assert_eq!(merged[&"cmd-e".parse().unwrap()], AppAction::SplitRight);
        assert_eq!(merged[&"cmd-d".parse().unwrap()], AppAction::SplitRight);
    }

    #[test]
    fn chords_name_the_physical_key_global_shortcuts_need() {
        let code = |text: &str| text.parse::<Chord>().unwrap().key_code();
        assert_eq!(code("ctrl-`"), Some("Backquote"));
        assert_eq!(code("cmd-shift-t"), Some("KeyT"));
        assert_eq!(code("alt-7"), Some("Digit7"));
        assert_eq!(code("cmd--"), Some("Minus"));
        assert_eq!(code("ctrl-]"), Some("BracketRight"));
        assert_eq!(code("ctrl-space"), Some("Space"));
        assert_eq!(code("f12"), Some("F12"));
        assert_eq!(code("cmd-pagedown"), Some("PageDown"));
        for typed_with_shift in ["ctrl-!", "cmd-plus", "alt-~"] {
            assert_eq!(code(typed_with_shift), None, "{typed_with_shift}");
        }
    }

    #[test]
    fn broadcast_input_is_bound_by_default() {
        let defaults = default_app_bindings();
        let action = defaults[&"cmd-shift-i".parse().unwrap()];
        assert_eq!(action, AppAction::BroadcastInput);
        assert_eq!(action.id(), "broadcast-input");
    }

    #[test]
    fn copy_mode_is_bound_by_default() {
        let defaults = default_app_bindings();
        let action = defaults[&"cmd-shift-x".parse().unwrap()];
        assert_eq!(action, AppAction::CopyMode);
        assert_eq!(action.id(), "copy-mode");
    }

    #[test]
    fn tab_naming_and_grouping_actions_have_no_default_chord() {
        let defaults = default_app_bindings();
        for (action, id) in [
            (AppAction::RenameTab, "rename-tab"),
            (AppAction::AddTabToNewGroup, "add-tab-to-new-group"),
            (AppAction::RemoveTabFromGroup, "remove-tab-from-group"),
        ] {
            assert_eq!(action.id(), id);
            assert!(!defaults.values().any(|bound| *bound == action), "{id}");
        }
    }

    #[test]
    fn blocks_are_selected_with_cmd_shift_arrows_and_folded_from_the_palette() {
        let defaults = default_app_bindings();
        for (chord, action, id) in [
            (
                "cmd-shift-up",
                AppAction::SelectPreviousBlock,
                "select-previous-block",
            ),
            (
                "cmd-shift-down",
                AppAction::SelectNextBlock,
                "select-next-block",
            ),
        ] {
            assert_eq!(defaults[&chord.parse().unwrap()], action);
            assert_eq!(action.id(), id);
        }
        assert_eq!(
            defaults[&"cmd-up".parse().unwrap()],
            AppAction::PreviousPrompt
        );
        assert_eq!(
            defaults[&"cmd-down".parse().unwrap()],
            AppAction::NextPrompt
        );
        for (action, id) in [
            (AppAction::FoldBlock, "fold-block"),
            (AppAction::UnfoldAllBlocks, "unfold-all-blocks"),
        ] {
            assert_eq!(action.id(), id);
            assert!(!defaults.values().any(|bound| *bound == action), "{id}");
        }
    }

    #[test]
    fn a_remote_tab_opens_from_the_palette_without_a_default_chord() {
        let action = AppAction::NewRemoteTab;
        assert_eq!(action.id(), "new-remote-tab");
        assert!(
            !default_app_bindings()
                .values()
                .any(|bound| *bound == action)
        );
    }

    #[test]
    fn watching_a_session_opens_from_the_palette_without_a_default_chord() {
        let action = AppAction::WatchSession;
        assert_eq!(action.id(), "watch-session");
        assert!(
            !default_app_bindings()
                .values()
                .any(|bound| *bound == action)
        );
    }

    #[test]
    fn action_ids_are_unique() {
        let mut ids: Vec<_> = AppAction::ALL.iter().map(|action| action.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), AppAction::ALL.len());
    }
}
