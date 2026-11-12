//! The session's shell replaced by `exec`, as the pty's reader tells of it from the
//! kernel on macOS, after all the shell wrote before, which nothing printed can fake.

use perilune_proto::{HostMessage, MarkKey};

use super::Session;

impl Session {
    /// The shell ran `exec`. The command that ran it never ends of its own accord, as no
    /// plugin is left to say so, so it ends here unrecorded, and the session stays keyed.
    /// Clients are sent an end for it, keyed as the plugin's would be, then a prompt's
    /// start, as output, which every app and viewer already reads, an older one too: the
    /// block closes there, and what follows is not taken for its output.
    pub(super) async fn on_shell_replaced(&mut self) {
        if self.running.take().is_none() {
            return;
        }
        let end = closing(self.mark_key.as_ref().filter(|_| self.keyed_mode));
        self.send_viewers(|| HostMessage::Output(end.clone()));
        self.send_attached(HostMessage::Output(end)).await;
    }
}

/// A command's end and a prompt's start: keyed in a session the plugin keys, so it ends
/// the command the plugin named, and plain in one it does not, where a key would turn the
/// app's marks keyed for good.
fn closing(key: Option<&MarkKey>) -> Vec<u8> {
    let key = key.map(|key| format!(";perilune_key={}", key.as_str()));
    format!("\x1b]133;D{}\x07\x1b]133;A\x07", key.unwrap_or_default()).into_bytes()
}

#[cfg(test)]
mod tests {
    use perilune_proto::MarkKey;

    use super::closing;

    #[test]
    fn the_end_is_keyed_only_where_the_session_is() {
        let key = MarkKey::random().expect("a key");
        let keyed = String::from_utf8(closing(Some(&key))).expect("text");
        assert_eq!(
            keyed,
            format!("\x1b]133;D;perilune_key={}\x07\x1b]133;A\x07", key.as_str())
        );
        assert_eq!(closing(None), b"\x1b]133;D\x07\x1b]133;A\x07");
    }
}
