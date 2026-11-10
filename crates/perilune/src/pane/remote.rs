//! Panes whose session runs on another machine, reached over ssh.

use perilune_client::{ClientError, Connection, SshSettings};
use perilune_proto::{AttachRequest, ClientMessage, HostAlias, ProxyRequest};

use super::Pane;
use super::reader::{Attached, Reader};

/// What a remote's proxy said about its machine when a pane connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    pub hostname: String,
    /// Logging out of the host everywhere would end its sessions.
    pub linger_warning: bool,
}

/// A host, how to reach it, and what to ask the proxy there.
pub struct RemoteOrigin {
    pub host: HostAlias,
    pub ssh: SshSettings,
    pub request: ProxyRequest,
}

impl Reader {
    /// Everything after the proxy's answer, the mark key included, goes over the one link.
    pub(super) fn connect_remote(
        &self,
        origin: RemoteOrigin,
        replay_scrollback: bool,
    ) -> Result<Attached, ClientError> {
        let (mut connection, hello) =
            Connection::remote(&origin.ssh, &origin.host, origin.request)?;
        let info = connection.info().clone();
        // The remote session's own key, trusted for this pane alone. Without one, commands
        // still run but none can be copied or run again.
        let key = connection.mark_key().unwrap_or_else(|err| {
            eprintln!("perilune: no mark key from {}: {err}", origin.host);
            None
        });
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .trust(key);
        // The remote's variables stand in for this machine's, which stay here.
        let (sender, receiver) = connection.attach(AttachRequest {
            size: self.current_size(),
            env: hello.env,
            replay_scrollback,
        })?;
        Ok(Attached {
            info,
            sender,
            receiver,
            arrival: Some(Arrival {
                hostname: hello.hostname,
                linger_warning: hello.linger_warning,
            }),
        })
    }
}

impl Pane {
    /// Ends a remote session over the pane's own link, the only way to reach it.
    pub fn end_remote(&self) {
        if let (Some(host), Some(sender)) = (&self.host, &self.sender)
            && let Err(err) = sender.send(&ClientMessage::Kill)
        {
            eprintln!("perilune: could not end the session on {host}: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use perilune_config::{Paths, RemoteConfig, Theme};
    use perilune_proto::{SessionId, SessionInfo, WinSize};
    use perilune_term::alacritty_terminal::term::Config as TermConfig;

    use super::*;
    use crate::colors::RenderPalette;
    use crate::pane::{Origin, Pane, PaneState, StartOptions};

    #[test]
    fn a_remote_pane_names_no_session_on_this_machine() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.path().into())).unwrap();
        let host: HostAlias = "devbox".parse().unwrap();
        let config = RemoteConfig {
            ssh: home.path().join("no-ssh-here"),
            ..RemoteConfig::default()
        };
        let id: SessionId = "abcdefgh".parse().unwrap();
        let origin = RemoteOrigin {
            ssh: SshSettings::new(&config, &host),
            host,
            request: ProxyRequest::Attach { id },
        };
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let options = StartOptions {
            paths: &paths,
            size: WinSize::cells(80, 24),
            term_config: TermConfig::default(),
            palette: Arc::new(RwLock::new(RenderPalette::from_theme(&theme))),
            replay_scrollback: false,
            triggers: crate::triggers::SharedRules::new(&[]),
        };
        let mut pane = Pane::start(1, Origin::Remote(Box::new(origin)), options);
        pane.info = Some(SessionInfo {
            id,
            name: None,
            host_pid: 1,
            shell_pid: 1,
            cwd: Some("/home/me".into()),
            title: None,
            created_unix: 0,
            attached: true,
            foreground: None,
        });
        pane.state = PaneState::Running;
        assert!(pane.is_remote());
        assert_eq!(pane.session_id(), None);
        assert!(!pane.shows(id));
        assert_eq!(pane.remote.as_deref(), Some("devbox"));
    }
}
