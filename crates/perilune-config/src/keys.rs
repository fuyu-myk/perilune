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
        ResizeLeft = "resize-left",
        ResizeRight = "resize-right",
        ResizeUp = "resize-up",
        ResizeDown = "resize-down",
        MovePaneToTab = "move-pane-to-tab",
        MovePaneToWindow = "move-pane-to-window",
        Palette = "palette",
        Sessions = "sessions",
        Agents = "agents",
        AgentsSidebar = "agents-sidebar",
        FilesSidebar = "files-sidebar",
        History = "history",
        Hints = "hints",
        Settings = "settings",
        Copy = "copy",
        Paste = "paste",
        CopyLastOutput = "copy-last-output",
        Find = "find",
        ClearScrollback = "clear-scrollback",
        PreviousPrompt = "previous-prompt",
        NextPrompt = "next-prompt",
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
    fn action_ids_are_unique() {
        let mut ids: Vec<_> = AppAction::ALL.iter().map(|action| action.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), AppAction::ALL.len());
    }
}
