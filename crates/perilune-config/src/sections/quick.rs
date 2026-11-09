use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::keys::{Chord, Modifiers};

/// A terminal that drops down from the top of the screen on a global shortcut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct QuickTerminalConfig {
    pub enabled: bool,
    /// Works while another app is in front. Needs ctrl, alt or cmd, unless it is F1 to F12.
    pub hotkey: Chord,
    /// How much of the screen's height it takes, from 0.1 to 1.
    pub height: f32,
}

impl Default for QuickTerminalConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: "ctrl-`".parse().expect("the default chord is valid"),
            height: 0.4,
        }
    }
}

impl QuickTerminalConfig {
    pub fn check(&self) -> Result<(), String> {
        if !(0.1..=1.0).contains(&self.height) {
            return Err(format!(
                "quick_terminal.height must be between 0.1 and 1, got {}",
                self.height
            ));
        }
        let hotkey = &self.hotkey;
        if hotkey.key_code().is_none() {
            return Err(format!(
                "quick_terminal.hotkey: {hotkey} names a character typed with Shift; \
                 name the key instead, for example ctrl-shift-1 rather than ctrl-!"
            ));
        }
        let Modifiers { cmd, ctrl, alt, .. } = hotkey.modifiers;
        if !(cmd || ctrl || alt || hotkey.is_function_key()) {
            return Err(format!(
                "quick_terminal.hotkey: {hotkey} needs ctrl, alt or cmd, or every app would \
                 lose what it types"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_hotkey(hotkey: &str) -> QuickTerminalConfig {
        QuickTerminalConfig {
            hotkey: hotkey.parse().unwrap(),
            ..QuickTerminalConfig::default()
        }
    }

    #[test]
    fn it_starts_off_on_ctrl_backquote_at_two_fifths_of_the_screen() {
        let quick = QuickTerminalConfig::default();
        assert!(!quick.enabled);
        assert_eq!(quick.hotkey.to_string(), "ctrl-`");
        assert_eq!(quick.height, 0.4);
        assert_eq!(quick.check(), Ok(()));
    }

    #[test]
    fn the_hotkey_needs_a_modifier_unless_it_is_a_function_key() {
        assert_eq!(with_hotkey("f12").check(), Ok(()));
        assert_eq!(with_hotkey("cmd-shift-space").check(), Ok(()));
        for bare in ["t", "shift-t"] {
            let err = with_hotkey(bare).check().unwrap_err();
            assert!(err.starts_with("quick_terminal.hotkey: "), "{err}");
            assert!(err.contains("ctrl, alt or cmd"), "{bare}: {err}");
        }
        assert_eq!(with_hotkey("shift-f5").check(), Ok(()));
    }

    #[test]
    fn the_hotkey_needs_a_key_of_its_own_rather_than_a_shifted_character() {
        let shifted = with_hotkey("ctrl-!").check().unwrap_err();
        assert!(shifted.starts_with("quick_terminal.hotkey: "), "{shifted}");
        assert!(shifted.contains("ctrl-!"), "{shifted}");
    }

    #[test]
    fn the_height_is_a_share_of_the_screen() {
        let mut quick = QuickTerminalConfig::default();
        for fine in [0.1, 1.0] {
            quick.height = fine;
            assert_eq!(quick.check(), Ok(()), "{fine}");
        }
        for wrong in [0.05, 1.5] {
            quick.height = wrong;
            let err = quick.check().unwrap_err();
            assert!(err.starts_with("quick_terminal.height "), "{err}");
        }
    }
}
