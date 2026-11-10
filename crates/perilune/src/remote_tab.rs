//! New tabs whose session runs on another machine, reached over ssh.

use std::collections::HashSet;

use iced::window;
use perilune_client::SshSettings;
use perilune_config::{Config, Palette, Rgb};
use perilune_proto::{HostAlias, ProxyRequest, RemoteSpawn, SpawnColors, WinSize};

use crate::app::App;
use crate::pane::{Arrival, Origin, PaneId, RemoteOrigin};

/// What the app remembers about the hosts its remote panes reach.
#[derive(Default)]
pub struct RemoteState {
    /// Hosts already warned that logging out there ends their sessions.
    warned_linger: HashSet<HostAlias>,
}

impl App {
    /// A remote pane connected. A host whose sessions end at logout says so once a run.
    pub fn remote_arrived(&mut self, pane: PaneId, arrival: &Arrival) {
        let Some(host) = self.panes.get(&pane).and_then(|pane| pane.host.clone()) else {
            return;
        };
        if arrival.linger_warning && self.remote.warned_linger.insert(host.clone()) {
            self.notice = Some(linger_notice(&host).into());
        }
    }

    /// A tab with a new session on `host`, in its own shell and home folder.
    pub fn open_remote_tab(&mut self, window: window::Id, host: HostAlias) {
        let size = self
            .estimated_grid(window)
            .unwrap_or(WinSize::cells(80, 24));
        let origin = remote_origin(&self.config, &self.theme.palette, host, size);
        let pane = self.start_pane(Origin::Remote(Box::new(origin)), Some(window));
        if let Some(state) = self.windows.get_mut(&window) {
            state.add_tab(pane);
        }
        self.save_layout();
    }
}

fn linger_notice(host: &HostAlias) -> String {
    format!(
        "Sessions on {host} end when you log out of it everywhere. To keep them, run \
         `loginctl enable-linger` there."
    )
}

/// Nothing about this machine goes in the request: no folder, command or variables.
fn remote_origin(
    config: &Config,
    palette: &Palette,
    host: HostAlias,
    size: WinSize,
) -> RemoteOrigin {
    let rgb = |Rgb(r, g, b): Rgb| [r, g, b];
    let spawn = RemoteSpawn {
        cwd: None,
        name: None,
        typed_command: None,
        size,
        scrollback: u32::try_from(config.session.scrollback).unwrap_or(u32::MAX),
        colors: Some(SpawnColors {
            foreground: rgb(palette.foreground),
            background: rgb(palette.background),
        }),
    };
    RemoteOrigin {
        ssh: SshSettings::new(&config.remote, &host),
        host,
        request: ProxyRequest::Spawn(spawn),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use perilune_config::Theme;

    use super::*;

    #[test]
    fn a_remote_tab_asks_its_host_for_a_shell_in_the_theme_s_colors() {
        let config = Config::parse(
            "[remote]\nssh = \"/opt/homebrew/bin/ssh\"\n[session]\nscrollback = 5000\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let theme = Theme::builtin(perilune_config::BUILTIN_THEMES[0]).unwrap();
        let host: HostAlias = "me@devbox".parse().unwrap();
        let origin = remote_origin(
            &config,
            &theme.palette,
            host.clone(),
            WinSize::cells(90, 30),
        );
        assert_eq!(origin.host, host);
        assert_eq!(origin.ssh.program(), Path::new("/opt/homebrew/bin/ssh"));
        let ProxyRequest::Spawn(spawn) = origin.request else {
            panic!("a new tab starts a session");
        };
        assert_eq!(
            (spawn.cwd, spawn.name, spawn.typed_command),
            (None, None, None)
        );
        assert_eq!(spawn.size, WinSize::cells(90, 30));
        assert_eq!(spawn.scrollback, 5000);
        let Rgb(r, g, b) = theme.palette.foreground;
        assert_eq!(
            spawn.colors.map(|colors| colors.foreground),
            Some([r, g, b])
        );
    }
}
