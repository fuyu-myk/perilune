//! Secure Keyboard Entry follows the setting and whether Perilune is in front, so other
//! apps are never left unable to read their own keys.

use crate::app::App;

impl App {
    /// Holds Secure Keyboard Entry on while the setting asks for it and one of Perilune's
    /// windows, the quick terminal or Settings among them, has the keyboard.
    pub fn sync_secure_input(&mut self) {
        let in_front = self.windows.values().any(|state| state.focused)
            || self
                .settings
                .as_ref()
                .is_some_and(|settings| settings.focused);
        let wanted = wants_secure_input(self.config.app.secure_keyboard_entry, in_front);
        if let Err(err) = self.secure_input.set(wanted) {
            eprintln!("perilune: {err}");
        }
    }
}

fn wants_secure_input(setting: bool, in_front: bool) -> bool {
    setting && in_front
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_on_only_while_asked_for_and_in_front() {
        assert!(wants_secure_input(true, true));
        assert!(
            !wants_secure_input(true, false),
            "other apps keep their keys"
        );
        assert!(!wants_secure_input(false, true));
    }
}
