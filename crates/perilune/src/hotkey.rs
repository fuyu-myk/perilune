//! The quick terminal's global shortcut, which works while another app is in front.

use anyhow::Context;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use perilune_config::Chord;

use crate::events::{self, AppEvent};

/// Registers a system-wide shortcut, at most one at a time.
pub struct GlobalShortcut {
    manager: GlobalHotKeyManager,
    set: Option<(Chord, HotKey)>,
}

impl GlobalShortcut {
    /// Starts listening for global shortcuts, which arrive as [`AppEvent::Shortcut`]. Call
    /// it on the main thread.
    pub fn new() -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        anyhow::ensure!(
            std::env::var_os("DISPLAY").is_some(),
            "global shortcuts need X11, and DISPLAY is not set"
        );
        let manager = GlobalHotKeyManager::new()?;
        GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                events::send(AppEvent::Shortcut(event.id));
            }
        }));
        Ok(Self { manager, set: None })
    }

    /// Sets the shortcut to `chord`, or with `None` clears it.
    pub fn set(&mut self, chord: Option<&Chord>) -> anyhow::Result<()> {
        if self.set.as_ref().map(|(set, _)| set) == chord {
            return Ok(());
        }
        if let Some((_, hotkey)) = &self.set {
            self.manager.unregister(*hotkey)?;
            self.set = None;
        }
        let Some(chord) = chord else {
            return Ok(());
        };
        let hotkey = hotkey_for(chord).with_context(|| format!("{chord} has no key of its own"))?;
        self.manager
            .register(hotkey)
            .with_context(|| format!("{chord} may belong to another app"))?;
        self.set = Some((chord.clone(), hotkey));
        Ok(())
    }

    pub fn is_set(&self) -> bool {
        self.set.is_some()
    }

    /// Whether a shortcut event came from the shortcut set now.
    pub fn fired(&self, id: u32) -> bool {
        self.set
            .as_ref()
            .is_some_and(|(_, hotkey)| hotkey.id() == id)
    }
}

/// The shortcut as the system sees it: modifiers and a physical key.
pub fn hotkey_for(chord: &Chord) -> Option<HotKey> {
    let code: Code = chord.key_code()?.parse().ok()?;
    let held = chord.modifiers;
    let modifiers = [
        (held.cmd, Modifiers::META),
        (held.ctrl, Modifiers::CONTROL),
        (held.alt, Modifiers::ALT),
        (held.shift, Modifiers::SHIFT),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(Modifiers::empty(), |all, (_, flag)| all | flag);
    Some(HotKey::new(Some(modifiers), code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        text.parse().unwrap()
    }

    #[test]
    fn chords_become_modifiers_and_a_physical_key() {
        assert_eq!(
            hotkey_for(&chord("ctrl-`")),
            Some(HotKey::new(Some(Modifiers::CONTROL), Code::Backquote))
        );
        assert_eq!(
            hotkey_for(&chord("cmd-alt-shift-t")),
            Some(HotKey::new(
                Some(Modifiers::META | Modifiers::ALT | Modifiers::SHIFT),
                Code::KeyT
            ))
        );
        assert_eq!(
            hotkey_for(&chord("f12")),
            Some(HotKey::new(None, Code::F12))
        );
        assert_eq!(hotkey_for(&chord("ctrl-!")), None);
    }

    #[test]
    fn every_key_the_config_accepts_is_a_key_the_system_knows() {
        let keys = "abcdefghijklmnopqrstuvwxyz0123456789`=[]\\;',./"
            .chars()
            .map(String::from)
            .chain(
                [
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
                    "minus",
                ]
                .map(String::from),
            )
            .chain((1..=12).map(|number| format!("f{number}")));
        for key in keys {
            let chord = chord(&format!("ctrl-{key}"));
            assert!(chord.key_code().is_some(), "{key} has no code");
            assert!(
                hotkey_for(&chord).is_some(),
                "{key} is unknown to the system"
            );
        }
    }
}
