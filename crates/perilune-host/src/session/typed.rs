//! A command typed into the shell once, when its first prompt appears, so stopping it
//! leaves a shell with the command in its history.

use std::time::Duration;

use perilune_term::Marker;

/// How long a shell gets to show its first prompt before the command is typed anyway:
/// briefly for shells nothing marks, longer for those Perilune's integration marks.
pub fn prompt_wait(marked: bool) -> Duration {
    Duration::from_secs(if marked { 10 } else { 2 })
}

#[derive(Debug, Default)]
pub struct TypedCommand(Option<String>);

impl TypedCommand {
    pub fn new(command: Option<String>) -> Self {
        Self(command)
    }

    pub fn is_pending(&self) -> bool {
        self.0.is_some()
    }

    /// The keys to type, once the shell starts its first prompt.
    pub fn on_marker(&mut self, marker: Option<&Marker>) -> Option<Vec<u8>> {
        if matches!(marker, Some(Marker::PromptStart | Marker::InputStart)) {
            self.take()
        } else {
            None
        }
    }

    /// The keys to type when no prompt came within [`prompt_wait`].
    pub fn on_timeout(&mut self) -> Option<Vec<u8>> {
        self.take()
    }

    fn take(&mut self) -> Option<Vec<u8>> {
        self.0
            .take()
            .map(|command| format!("{command}\r").into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_typed_once_at_the_first_prompt() {
        let mut typed = TypedCommand::new(Some("npm run dev".into()));
        assert!(typed.is_pending());
        assert_eq!(typed.on_marker(None), None);
        let directory = Marker::WorkingDirectory {
            host: String::new(),
            path: "/".into(),
        };
        assert_eq!(typed.on_marker(Some(&directory)), None);
        assert_eq!(
            typed.on_marker(Some(&Marker::PromptStart)),
            Some(b"npm run dev\r".to_vec())
        );
        assert!(!typed.is_pending());
        assert_eq!(typed.on_marker(Some(&Marker::PromptStart)), None);
        assert_eq!(typed.on_timeout(), None, "and not again on the timer");
    }

    #[test]
    fn shells_perilune_marks_get_longer_to_reach_their_prompt() {
        assert_eq!(prompt_wait(false), Duration::from_secs(2));
        assert_eq!(prompt_wait(true), Duration::from_secs(10));
    }

    #[test]
    fn a_shell_without_markers_gets_it_when_the_wait_ends() {
        let mut typed = TypedCommand::new(Some("htop".into()));
        assert_eq!(typed.on_timeout(), Some(b"htop\r".to_vec()));
        assert_eq!(typed.on_marker(Some(&Marker::InputStart)), None);
        assert!(!TypedCommand::new(None).is_pending());
    }
}
