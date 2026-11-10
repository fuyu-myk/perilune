//! New tabs whose session runs on another machine, reached over ssh.

use iced::window;
use perilune_client::SshSettings;
use perilune_config::{Config, Palette, Rgb};
use perilune_proto::{HostAlias, ProxyRequest, RemoteSpawn, SpawnColors, WinSize};

use crate::app::App;
use crate::pane::{Origin, RemoteOrigin};

impl App {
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
