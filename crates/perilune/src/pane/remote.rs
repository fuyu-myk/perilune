//! Panes whose session runs on another machine, reached over ssh.

use std::sync::atomic::Ordering;

use perilune_client::{ClientError, SshSettings};
use perilune_proto::{
    AttachRequest, ClientMessage, HostAlias, OwnerToken, ProxyRequest, SessionName,
};

use super::Pane;
use super::reader::{Attached, Reader};
use super::reconnect::Way;

/// What a remote's proxy said about its machine when a pane connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    pub hostname: String,
    /// The names the session's machine went by, which its shell may still report.
    pub local_names: Vec<String>,
    /// Logging out of the host everywhere would end its sessions.
    pub linger_warning: bool,
}

/// Where a remote pane's session runs: the host as it was reached, and the name the
/// machine gives itself once its proxy has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub host: HostAlias,
    pub hostname: Option<String>,
    /// The names the session's host says its machine went by, the shell's among them.
    pub local_names: Vec<String>,
    /// The machine the shell last said it is on, reporting its folder.
    pub reported: Option<String>,
    /// The token the pane attaches its session with, kept for the next launch.
    pub owner: Option<OwnerToken>,
    /// The session name a layout asked the host for, known before the host answers.
    pub asked: Option<SessionName>,
}

impl Machine {
    /// Whether the shell last said it is on the session's own machine, by the name its
    /// proxy gave or one its host says the machine went by, so Run Again types to that
    /// shell and not one it reached with ssh.
    pub fn shell_at_home(&self) -> bool {
        let (Some(name), Some(reported)) = (&self.hostname, &self.reported) else {
            return false;
        };
        !reported.is_empty()
            && std::iter::once(name)
                .chain(&self.local_names)
                .any(|name| perilune_pty::is_named(reported, name))
    }
}

/// A host, how to reach it, what to ask the proxy there, and the token the pane attaches
/// its session with.
pub struct RemoteOrigin {
    pub host: HostAlias,
    pub ssh: SshSettings,
    pub request: ProxyRequest,
    pub owner: Option<OwnerToken>,
    /// Whether the session's host has seen `owner` before, as for a pane restored with
    /// the token it saved.
    pub known_owner: bool,
}

impl Reader {
    /// Attaches the pane's session along `way`, as its owner when its host knows owners.
    pub(super) fn connect_remote(
        &self,
        way: &mut Way,
        replay_scrollback: bool,
    ) -> Result<Attached, ClientError> {
        match self.try_remote(way, replay_scrollback) {
            Err(ClientError::PredatesOwners) => {
                way.without_owners();
                self.try_remote(way, replay_scrollback)
            }
            tried => tried,
        }
    }

    /// Everything after the proxy's answer, the mark key included, goes over the one link.
    fn try_remote(&self, way: &mut Way, replay_scrollback: bool) -> Result<Attached, ClientError> {
        let (mut connection, hello) = way.reach()?;
        let info = connection.info().clone();
        // The remote session's own key, which its proxy asked for apart from the link, and
        // trusted for this pane alone: its commands can be copied, and run again while its
        // shell is on the host itself.
        let key = connection.mark_key()?;
        let local_names = connection.local_names()?;
        self.marks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .trust(key);
        // A pane closed meanwhile takes nothing over: attaching would take the session from
        // whoever has it, and the proxy ends a session it started that nobody attached.
        if self.released.load(Ordering::Acquire) {
            return Err(ClientError::Closed);
        }
        // The remote's variables stand in for this machine's, which stay here.
        let request = AttachRequest {
            size: self.current_size(),
            env: hello.env,
            replay_scrollback,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) = way.attach(connection, request)?;
        Ok(Attached {
            info,
            sender,
            receiver,
            reattach: None,
            arrival: Some(Arrival {
                hostname: hello.hostname,
                local_names,
                linger_warning: hello.linger_warning,
            }),
        })
    }
}

/// Whether a request to show a session counts. One from a pane on another machine must
/// carry its session's key, as a file shown there could name any session on that host.
pub(super) fn opens_session(remote_pane: bool, vouched: bool) -> bool {
    !remote_pane || vouched
}

/// The host `peri ssh` asked for, if the request counts: it must carry the pane's own key,
/// come from a pane on this machine, as one on another may not make this machine connect
/// anywhere, and name a host as ssh may be given one.
pub(super) fn asked_host(remote_pane: bool, vouched: bool, host: &str) -> Option<HostAlias> {
    if remote_pane || !vouched {
        return None;
    }
    host.parse().ok()
}

impl Pane {
    /// Ends a remote session over the pane's own link, the only way to reach it.
    pub fn end_remote(&self) {
        if let (Some(host), Some(sender)) = (self.host(), &self.sender)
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
    fn a_remote_pane_shows_a_session_only_with_its_key() {
        assert!(opens_session(false, false), "a pane here, as before");
        assert!(opens_session(true, true));
        assert!(!opens_session(true, false));
    }

    #[test]
    fn only_a_keyed_request_from_a_pane_here_naming_a_plain_host_counts() {
        let devbox: HostAlias = "devbox".parse().unwrap();
        assert_eq!(asked_host(false, true, "devbox"), Some(devbox));
        assert_eq!(asked_host(false, false, "devbox"), None, "a wrong key");
        assert_eq!(asked_host(true, true, "devbox"), None, "a remote pane");
        for hostile in ["-oProxyCommand=sh", "a;b", "$(id)", ""] {
            assert_eq!(asked_host(false, true, hostile), None, "{hostile:?}");
        }
    }

    fn remote_pane(home: &std::path::Path, request: ProxyRequest) -> Pane {
        let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.into())).unwrap();
        let host: HostAlias = "devbox".parse().unwrap();
        let config = RemoteConfig {
            ssh: home.join("no-ssh-here"),
            ..RemoteConfig::default()
        };
        let origin = RemoteOrigin {
            ssh: SshSettings::new(&config, &host),
            host,
            request,
            owner: None,
            known_owner: false,
        };
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let options = StartOptions {
            paths: &paths,
            size: WinSize::cells(80, 24),
            term_config: TermConfig::default(),
            palette: Arc::new(RwLock::new(RenderPalette::from_theme(&theme))),
            replay_scrollback: false,
            triggers: crate::triggers::SharedRules::new(&[]),
            login_path: crate::login_path::LoginPath::inherited(),
        };
        Pane::start(1, Origin::Remote(Box::new(origin)), options)
    }

    fn info(id: SessionId) -> SessionInfo {
        SessionInfo {
            id,
            name: None,
            host_pid: 1,
            shell_pid: 1,
            cwd: Some("/home/me".into()),
            title: None,
            created_unix: 0,
            attached: true,
            foreground: None,
        }
    }

    #[test]
    fn a_remote_pane_names_its_session_only_with_its_host() {
        let home = tempfile::tempdir().unwrap();
        let id: SessionId = "abcdefgh".parse().unwrap();
        let request = ProxyRequest::Attach { id, or_spawn: None };
        let mut pane = remote_pane(home.path(), request);
        let devbox: HostAlias = "devbox".parse().unwrap();
        let other: HostAlias = "other".parse().unwrap();
        assert!(pane.shows(Some(&devbox), id), "while it attaches");
        assert_eq!(pane.saved_session(), Some(id), "while it attaches");

        pane.info = Some(info(id));
        pane.state = PaneState::Running;
        assert!(pane.is_remote());
        assert_eq!(pane.host(), Some(&devbox));
        assert_eq!(pane.session_id(), None, "no session on this machine");
        assert_eq!(pane.session_on(Some(&devbox)), Some(id));
        assert_eq!(pane.saved_session(), Some(id));
        assert!(pane.shows(Some(&devbox), id));
        assert!(!pane.shows(None, id));
        assert!(!pane.shows(Some(&other), id));
        assert_eq!(pane.remote.as_deref(), Some("devbox"));
    }

    #[test]
    fn a_remote_pane_s_title_leads_with_its_host() {
        let home = tempfile::tempdir().unwrap();
        let mut pane = remote_pane(home.path(), ProxyRequest::Spawn(spawn()));
        assert_eq!(pane.label(), "devbox · shell");
        pane.title = Some("vim notes.md".into());
        assert_eq!(pane.label(), "devbox · vim notes.md");
        assert_eq!(pane.saved_session(), None);
        let machine = pane.machine.as_ref().unwrap();
        assert_eq!(
            (machine.host.as_str(), machine.hostname.as_deref()),
            ("devbox", None)
        );
    }

    #[test]
    fn run_again_counts_the_shell_at_home_only_by_the_name_its_proxy_gave() {
        let machine = |hostname: Option<&str>, reported: Option<&str>| Machine {
            host: "devbox".parse().unwrap(),
            hostname: hostname.map(Into::into),
            local_names: Vec::new(),
            reported: reported.map(Into::into),
            owner: None,
            asked: None,
        };
        assert!(machine(Some("devbox.lan"), Some("devbox.lan")).shell_at_home());
        assert!(machine(Some("devbox.lan"), Some("DEVBOX")).shell_at_home());
        for (hostname, reported) in [
            (Some("devbox.lan"), Some("inner")),
            (Some("devbox.lan"), Some("")),
            (Some("devbox.lan"), None),
            (None, Some("devbox")),
        ] {
            let away = machine(hostname, reported);
            assert!(!away.shell_at_home(), "{hostname:?} {reported:?}");
        }
    }

    #[test]
    fn a_shell_going_by_a_name_its_machine_had_is_at_home() {
        let machine = |reported: &str| Machine {
            host: "devbox".parse().unwrap(),
            hostname: Some("devbox-new.lan".into()),
            local_names: vec!["devbox-old.lan".into(), "devbox-new.lan".into()],
            reported: Some(reported.into()),
            owner: None,
            asked: None,
        };
        for home in ["devbox-old.lan", "DEVBOX-OLD", "devbox-new"] {
            assert!(machine(home).shell_at_home(), "{home}");
        }
        for away in ["inner", "", "localhost", "devbox"] {
            assert!(!machine(away).shell_at_home(), "{away}");
        }
    }

    fn spawn() -> perilune_proto::RemoteSpawn {
        perilune_proto::RemoteSpawn {
            cwd: None,
            name: None,
            typed_command: None,
            size: WinSize::cells(80, 24),
            scrollback: 100,
            colors: None,
        }
    }
}
