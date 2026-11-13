//! Remote sessions over a real ssh to a real sshd, which runs the far side on this machine
//! with a home and runtime directory of its own. Skipped where there is no sshd to use.

mod sshd;
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use perilune_client::{ClientError, Connection, RemoteError};
use perilune_proto::{OwnerToken, ProxyHello, ProxyRequest, SessionId};
use rustix::process::{Signal, kill_process};
use sshd::Server;
use support::{spawn, wait_for_prompt};

const WAIT: Duration = Duration::from_secs(15);

#[test]
fn a_remote_session_runs_over_real_ssh() {
    let Some(server) = Server::new("a_remote_session_runs_over_real_ssh") else {
        return;
    };
    let (mut terminal, id) = server.attach("devbox", ProxyRequest::Spawn(spawn()));
    assert!(server.paths().socket_path(id.as_str()).exists());
    wait_for_prompt(&mut terminal);
    terminal.type_line("printf '%s-%s\\n' far side");
    terminal.wait_for("far-side");
}

#[test]
fn a_closed_pane_leaves_the_session_and_no_proxy_behind() {
    let Some(server) = Server::new("a_closed_pane_leaves_the_session_and_no_proxy_behind") else {
        return;
    };
    let (mut first, id) = server.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);
    first.type_line("printf '%s-%s\\n' still here");
    first.wait_for("still-here");
    assert_eq!(server.proxies(), 1);
    first.detach();
    server.wait_until_proxies(0);

    let (mut second, again) = server.attach("devbox", ProxyRequest::Attach { id, or_spawn: None });
    assert_eq!(again, id);
    second.wait_for("still-here");
}

#[test]
fn a_killed_ssh_leaves_the_session_to_attach_again() {
    let Some(server) = Server::new("a_killed_ssh_leaves_the_session_to_attach_again") else {
        return;
    };
    let (mut first, id) = server.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);
    first.type_line("printf '%s-%s\\n' still here");
    first.wait_for("still-here");
    assert_eq!(server.proxies(), 1);
    kill_process(server.ssh_pid(), Signal::KILL).unwrap();
    server.wait_until_proxies(0);
    wait_until_detached(&server, id);

    let (mut second, again) = server.attach("devbox", ProxyRequest::Attach { id, or_spawn: None });
    assert_eq!(again, id);
    second.wait_for("still-here");
    drop(first);
}

#[test]
fn a_pane_coming_back_takes_over_its_own_stalled_link() {
    let Some(server) = Server::new("a_pane_coming_back_takes_over_its_own_stalled_link") else {
        return;
    };
    let (mut first, id) = server.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);
    first.detach();
    let owner = OwnerToken::random().unwrap();
    let mut pane = server
        .attach_as(id, owner, true)
        .expect("the pane attaches");
    pane.type_line("printf '%s-%s\\n' typed here");
    pane.wait_for("typed-here");

    // The link stalls, as when the network goes: the far side's proxy lives on, attached,
    // hearing nothing.
    let stalled = server.ssh_pid();
    kill_process(stalled, Signal::STOP).unwrap();
    server.wait_until_proxies(1);
    assert_eq!(server.proxies(), 1);
    let mut back = server
        .attach_as(id, owner, false)
        .expect("its own stalled link is taken over");
    // fish waits 10 seconds for answers to what it asked the stalled link.
    let typed = Instant::now();
    back.type_line("printf '%s-%s\\n' came back");
    back.wait_for("came-back");
    assert!(
        typed.elapsed() < Duration::from_secs(5),
        "typing waited {:?}",
        typed.elapsed()
    );
    // Only the link that came back has a proxy now.
    server.wait_until_proxies(1);
    kill_process(stalled, Signal::KILL).unwrap();
    pane.lose();
}

#[test]
fn a_flood_of_output_comes_through_real_ssh() {
    let Some(server) = Server::new("a_flood_of_output_comes_through_real_ssh") else {
        return;
    };
    let (mut terminal, _) = server.attach("devbox", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut terminal);
    terminal.type_line("seq 1 200000; printf '%s-%s\\n' flood over");
    terminal.wait_for("flood-over");
}

#[test]
fn a_session_nobody_attached_is_ended_however_its_link_goes() {
    let Some(server) = Server::new("a_session_nobody_attached_is_ended_however_its_link_goes")
    else {
        return;
    };
    let (connection, _) = server
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    drop(connection);
    wait_until_ended(&server, id);

    // The app is killed, so ssh goes without closing anything first.
    let (connection, _) = server
        .connect("devbox", ProxyRequest::Spawn(spawn()))
        .unwrap();
    let id = connection.info().id;
    kill_process(server.ssh_pid(), Signal::KILL).unwrap();
    wait_until_ended(&server, id);
    drop(connection);
}

#[test]
fn a_key_the_host_refuses_is_an_auth_error() {
    let Some(server) = Server::new("a_key_the_host_refuses_is_an_auth_error") else {
        return;
    };
    let err = remote_error(server.connect("stranger", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::Auth { .. }), "{err:?}");
}

#[test]
fn a_host_key_never_seen_is_a_host_key_error() {
    let Some(server) = Server::new("a_host_key_never_seen_is_a_host_key_error") else {
        return;
    };
    let err = remote_error(server.connect("unknown", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::HostKey { .. }), "{err:?}");
}

#[test]
fn a_host_without_peri_names_its_system() {
    let Some(server) = Server::new("a_host_without_peri_names_its_system") else {
        return;
    };
    let usual = ["/opt/homebrew/bin/peri", "/usr/local/bin/peri"];
    if usual.iter().any(|path| Path::new(path).exists()) {
        eprintln!("skipping: peri is installed where the far side looks for it");
        return;
    }
    let err = remote_error(server.connect("bare", ProxyRequest::Spawn(spawn())));
    assert!(matches!(err, RemoteError::NotInstalled { .. }), "{err:?}");
    let system = format!("({} {})", uname("-s"), uname("-m"));
    assert!(err.to_string().contains(&system), "{err}");
}

#[test]
fn a_master_that_refuses_another_session_is_gone_around() {
    let Some(mut server) = Server::new("a_master_that_refuses_another_session_is_gone_around")
    else {
        return;
    };
    server.start_master();
    let (mut first, _) = server.attach("shared", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut first);

    // OpenSSH connects on its own once the master refuses; an ssh that fails instead says
    // why, and the pane then goes without the master.
    let settings = match server.connect("shared", ProxyRequest::Spawn(spawn())) {
        Ok(_) => server.settings("shared"),
        Err(ClientError::Remote(err)) if err.shared_connection_refused() => {
            server.settings("shared").alone()
        }
        Err(err) => panic!("{err:?}"),
    };
    let (mut second, _) = server.attach_with(&settings, "shared", ProxyRequest::Spawn(spawn()));
    wait_for_prompt(&mut second);
}

fn wait_until_detached(server: &Server, id: SessionId) {
    let deadline = Instant::now() + WAIT;
    loop {
        let connection = Connection::open(&server.paths(), id).expect("the session outlives ssh");
        if !connection.info().attached {
            return;
        }
        assert!(Instant::now() < deadline, "the host never saw ssh go");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_until_ended(server: &Server, id: SessionId) {
    let deadline = Instant::now() + WAIT;
    while Connection::open(&server.paths(), id).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the unseen session is still running; sshd said: {}",
            server.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn remote_error(result: perilune_client::Result<(Connection, ProxyHello)>) -> RemoteError {
    match result {
        Err(ClientError::Remote(err)) => err,
        Err(other) => panic!("not a remote error: {other:?}"),
        Ok(_) => panic!("connected"),
    }
}

fn uname(flag: &str) -> String {
    let out = std::process::Command::new("uname")
        .arg(flag)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
