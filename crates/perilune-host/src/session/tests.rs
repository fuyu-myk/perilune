//! A session driven directly, without a socket or clients.

use std::cell::Cell;
use std::sync::mpsc as std_mpsc;

use perilune_config::Paths;
use perilune_proto::{SessionId, WinSize};
use perilune_pty::ShellCommand;
use tokio::sync::mpsc;

use super::{Session, pty_size};
use crate::HostConfig;
use crate::local_names::LocalNames;

thread_local! {
    /// What the machine is called now, as the session reads it.
    static NAME_NOW: Cell<&'static str> = const { Cell::new("cafe-12.example.net") };
}

fn name_now() -> String {
    NAME_NOW.get().into()
}

fn config(paths: Paths, cwd: &std::path::Path, local_names: LocalNames) -> HostConfig {
    HostConfig {
        id: SessionId::random(),
        name: None,
        size: WinSize::cells(80, 24),
        cwd: cwd.into(),
        scrollback: 100,
        login: false,
        colors: super::QueryColors {
            foreground: [0xd8; 3],
            background: [0x14; 3],
            ansi: perilune_config::Theme::default_dark().palette.ansi(),
        },
        command: vec!["/bin/sh".into()],
        typed_command: None,
        paths,
        notifications: (false, 0),
        detached_timeout: None,
        agents: perilune_config::AgentsConfig::default(),
        ephemeral: false,
        mark_key: None,
        local_names,
    }
}

fn osc7(host: &str, path: &str) -> Vec<u8> {
    format!("\x1b]7;file://{host}{path}\x07").into_bytes()
}

#[tokio::test]
async fn the_shell_s_folder_is_kept_after_the_network_renames_the_machine() {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.path().into())).unwrap();
    let names = LocalNames::record_with(name_now);
    NAME_NOW.set("library-7.example.org");
    let config = config(paths, home.path(), names);
    let command = ShellCommand::new("/bin/sh", home.path())
        .arg("-c")
        .arg("sleep 30");
    let mut spawned = perilune_pty::spawn(&command, pty_size(config.size)).unwrap();
    let (input, _typed) = std_mpsc::channel();
    let (events, _inbox) = mpsc::channel(8);
    let mut session = Session::new(config, spawned.pty, input, spawned.child.id(), events);

    session
        .on_output(osc7("cafe-12.example.net", "/srv/started"))
        .await;
    let started = session.cwd.clone();
    session.on_output(osc7("library-7", "/srv/now")).await;
    let now = session.cwd.clone();
    session.on_output(osc7("devbox", "/home/me")).await;
    let elsewhere = session.cwd.clone();
    // A shell started under the name the machine had in between keeps it too.
    NAME_NOW.set("station-3.example.com");
    session
        .on_output(osc7("library-7.example.org", "/srv/between"))
        .await;
    let between = session.cwd.clone();
    spawned.child.kill().unwrap();
    spawned.child.wait().unwrap();

    assert_eq!(started.as_deref(), Some("/srv/started"), "the shell's name");
    assert_eq!(now.as_deref(), Some("/srv/now"), "the machine's name now");
    assert_eq!(elsewhere.as_deref(), Some("/srv/now"), "another machine's");
    assert_eq!(between.as_deref(), Some("/srv/between"), "a name since");
    assert_eq!(
        session.local_names.list(),
        [
            "cafe-12.example.net",
            "library-7.example.org",
            "station-3.example.com"
        ]
    );
}
