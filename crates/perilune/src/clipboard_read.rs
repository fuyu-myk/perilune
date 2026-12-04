//! Programs reading the clipboard with OSC 52. A pane asks once, as for writes, unless the
//! config allows or denies reads outright. A read not allowed is answered at once as an
//! empty clipboard, so the program never waits on an answer that is not coming.

use std::sync::Arc;

use iced::Task;
use perilune_config::ClipboardAccess;

use crate::app::{App, Message};
use crate::overlay::Overlay;
use crate::pane::{ClipboardPermission, PaneId};

/// Makes the program's answer from the clipboard's text.
pub type ClipboardAnswer = Arc<dyn Fn(&str) -> String + Send + Sync>;

#[derive(Debug, PartialEq, Eq)]
enum Read {
    Allowed,
    Refused,
    Ask,
}

fn decide(policy: ClipboardAccess, permission: ClipboardPermission) -> Read {
    match (policy, permission) {
        (ClipboardAccess::Allow, _) | (ClipboardAccess::Ask, ClipboardPermission::Allowed) => {
            Read::Allowed
        }
        (ClipboardAccess::Deny, _) | (ClipboardAccess::Ask, ClipboardPermission::Denied) => {
            Read::Refused
        }
        (ClipboardAccess::Ask, ClipboardPermission::Ask) => Read::Ask,
    }
}

impl App {
    pub(crate) fn on_clipboard_read(
        &mut self,
        pane: PaneId,
        answer: ClipboardAnswer,
    ) -> Task<Message> {
        let Some(state) = self.panes.get(&pane) else {
            return Task::none();
        };
        match decide(self.config.clipboard.osc52_read, state.clipboard_read) {
            Read::Allowed => read_into(pane, answer),
            Read::Refused => {
                state.answer(answer("").into_bytes());
                Task::none()
            }
            Read::Ask => {
                let window = self
                    .visible_window_of(pane)
                    .filter(|window| !self.overlays.contains_key(window));
                match window {
                    Some(window) => {
                        self.overlays
                            .insert(window, Overlay::ClipboardRead { pane, answer });
                    }
                    // With nowhere to ask, this read is refused; the next one asks again.
                    None => state.answer(answer("").into_bytes()),
                }
                Task::none()
            }
        }
    }

    /// The prompt was answered Allow, which lasts for the pane.
    pub(crate) fn allow_clipboard_read(
        &mut self,
        pane: PaneId,
        answer: ClipboardAnswer,
    ) -> Task<Message> {
        let Some(state) = self.panes.get_mut(&pane) else {
            return Task::none();
        };
        state.clipboard_read = ClipboardPermission::Allowed;
        read_into(pane, answer)
    }

    /// The prompt was answered Deny, which lasts for the pane.
    pub(crate) fn refuse_clipboard_read(&mut self, pane: PaneId, answer: ClipboardAnswer) {
        if let Some(state) = self.panes.get_mut(&pane) {
            state.clipboard_read = ClipboardPermission::Denied;
            state.answer(answer("").into_bytes());
        }
    }

    pub(crate) fn on_clipboard_answer(&self, pane: PaneId, text: String) -> Task<Message> {
        if let Some(pane) = self.panes.get(&pane) {
            pane.answer(text.into_bytes());
        }
        Task::none()
    }
}

/// Reads the clipboard, then answers the pane's program with it.
fn read_into(pane: PaneId, answer: ClipboardAnswer) -> Task<Message> {
    iced::clipboard::read()
        .map(move |text| Message::ClipboardAnswer(pane, answer(&text.unwrap_or_default())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_asks_once_unless_the_config_decides() {
        use ClipboardAccess as Policy;
        use ClipboardPermission as Pane;
        assert_eq!(decide(Policy::Ask, Pane::Ask), Read::Ask);
        assert_eq!(decide(Policy::Ask, Pane::Allowed), Read::Allowed);
        assert_eq!(decide(Policy::Ask, Pane::Denied), Read::Refused);
        assert_eq!(decide(Policy::Allow, Pane::Denied), Read::Allowed);
        assert_eq!(decide(Policy::Deny, Pane::Allowed), Read::Refused);
    }
}
