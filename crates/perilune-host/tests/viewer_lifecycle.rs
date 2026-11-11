//! How viewers come and go: timeouts, slow viewers, handover races, limits and returns.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use perilune_client::{SpawnOptions, spawn_host};
use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, MAX_VIEWERS, WinSize, read_frame,
    write_frame,
};

mod watching;

use watching::*;

/// Attaches a viewer over a bare socket, which reads only when the test says so.
fn raw_viewer(sandbox: &Sandbox, id: perilune_proto::SessionId) -> UnixStream {
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    read_frame::<_, HostMessage>(&mut stream).unwrap();
    let watch = ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(AttachRole::Viewer {
            label: "slow".into(),
            token: rand_token(),
        }),
    });
    write_frame(&mut stream, &watch).unwrap();
    stream
}

const FLOOD: &[u8] = b"head -c 3000000 /dev/zero | tr '\\0' x; echo; echo flood-$((1+1))-done\n";

/// A screen as a viewer keeps one, answering nothing.
#[derive(Clone)]
struct Quiet;

impl perilune_term::alacritty_terminal::event::EventListener for Quiet {
    fn send_event(&self, _: perilune_term::alacritty_terminal::event::Event) {}
}

#[test]
fn a_watched_session_outlives_its_detached_timeout_until_the_last_viewer_leaves() {
    let mut sandbox = Sandbox::new();
    sandbox.configure("detached_timeout = \"1s\"");
    let id = sandbox.spawn(&["/bin/sh"]);
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    std::thread::sleep(Duration::from_millis(2500));
    assert!(sandbox.alive(id), "ended while watched");
    viewer.sender.detach().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sandbox.alive(id) {
        assert!(Instant::now() < deadline, "never ended once nobody watched");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_query_in_flight_when_control_is_granted_is_answered_once() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/bash", "--norc", "--noprofile", "-c", COUNTS_REPLIES]);
    std::thread::sleep(Duration::from_millis(300));
    let viewer = sandbox.viewer(id, "peri view");
    let owner = sandbox.owner(id);
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    sandbox.type_in(id, b"go\n");
    owner.wait_for("the query", |message| match message {
        HostMessage::Output(bytes) if bytes.windows(3).any(|window| window == b"\x1b[c") => {
            Some(())
        }
        _ => None,
    });
    owner.send(&ClientMessage::GrantControl(viewer_id));
    owner.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    assert_eq!(replies_in(&viewer, 1), "1");
}

#[test]
fn a_viewer_that_stops_reading_catches_up_rather_than_being_dropped() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let mut stream = raw_viewer(&sandbox, id);
    owner.viewers(|viewers| viewers.count() == 1);
    owner.send(&ClientMessage::Input(FLOOD.to_vec()));
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(1200) {
        if let Ok(HostMessage::Viewers(viewers)) =
            owner.messages.recv_timeout(Duration::from_millis(50))
        {
            assert_eq!(viewers.count(), 1, "dropped while it paused");
        }
    }
    let (mut sizes, mut text) = (0, String::new());
    while !(sizes >= 2 && text.contains("flood-2-done")) {
        match read_frame::<_, HostMessage>(&mut stream) {
            Ok(Some(HostMessage::SessionSize(_))) => sizes += 1,
            Ok(Some(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes))) => {
                text.push_str(&String::from_utf8_lossy(&bytes));
                if text.len() > 4096 {
                    text.drain(..text.len() - 4096);
                }
            }
            Ok(Some(_)) => {}
            other => panic!("the viewer never caught up: {other:?}, {sizes} sizes"),
        }
    }
}

#[test]
fn a_viewer_still_behind_after_the_grace_is_dropped() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let _stream = raw_viewer(&sandbox, id);
    owner.viewers(|viewers| viewers.count() == 1);
    owner.send(&ClientMessage::Input(FLOOD.to_vec()));
    let started = Instant::now();
    owner.viewers(|viewers| viewers.count() == 0);
    assert!(
        started.elapsed() > Duration::from_secs(1),
        "dropped without a grace: {:?}",
        started.elapsed()
    );
}

#[test]
fn an_owner_cannot_turn_viewer_on_its_own_connection() {
    let mut sandbox = Sandbox::new();
    let mut options = SpawnOptions::new(WinSize::cells(80, 24));
    options.command = vec!["/bin/sh".into()];
    options.login = false;
    options.ephemeral = true;
    options.cwd = Some(PathBuf::from("/"));
    options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
    let id = spawn_host(&sandbox.paths, &options).unwrap();
    sandbox.spawned.push(id);
    let owner = sandbox.owner(id);
    owner.send(&ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(AttachRole::Viewer {
            label: "x".into(),
            token: 1,
        }),
    }));
    owner.wait_for("the refusal", |message| match message {
        HostMessage::Error(_) => Some(()),
        _ => None,
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert!(sandbox.alive(id), "the ephemeral session ended");
    owner.send(&ClientMessage::Input(b"echo still=$((6*7))\n".to_vec()));
    owner.read_until("still=42");
}

#[test]
fn a_session_takes_a_limited_number_of_viewers() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let viewers: Vec<Client> = (0..MAX_VIEWERS)
        .map(|_| sandbox.viewer(id, "peri view"))
        .collect();
    owner.viewers(|watching| watching.count() == MAX_VIEWERS);
    let extra = sandbox.viewer(id, "peri view");
    let reason = extra.wait_for("the refusal", |message| match message {
        HostMessage::Error(reason) => Some(reason),
        HostMessage::SessionSize(_) => panic!("one viewer too many was let in"),
        _ => None,
    });
    assert!(reason.contains(&MAX_VIEWERS.to_string()), "{reason}");
    drop(viewers);
}

#[test]
fn viewers_carry_their_token_and_one_sent_away_cannot_come_back() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let first = sandbox.viewer_with(id, "peri view", 77);
    let joined = owner.viewers(|viewers| viewers.count() == 1);
    assert_eq!(joined.list[0].token, 77);
    owner.send(&ClientMessage::DisconnectViewer(joined.list[0].id));
    first.wait_for("being dismissed", |message| {
        matches!(message, HostMessage::Dismissed).then_some(())
    });
    owner.viewers(|viewers| viewers.count() == 0);

    let again = sandbox.viewer_with(id, "peri view", 77);
    again.wait_for("the refusal", |message| match message {
        HostMessage::Error(_) => Some(()),
        HostMessage::SessionSize(_) => panic!("a dismissed viewer came back"),
        _ => None,
    });
    let other = sandbox.viewer_with(id, "peri view", 78);
    other.wait_for("the owner's size", |message| match message {
        HostMessage::SessionSize(_) => Some(()),
        _ => None,
    });
}

#[test]
fn a_viewer_that_falls_behind_leaves_the_full_screen_program_it_missed_the_end_of() {
    use perilune_term::alacritty_terminal::term::{Config, TermMode};
    use perilune_term::{Screen, TermSize};

    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let mut stream = raw_viewer(&sandbox, id);
    owner.viewers(|viewers| viewers.count() == 1);
    let program = b"printf '\\033[?1049h\\033[?1000h\\033[?1h'; head -c 3000000 /dev/zero | tr '\\0' x; printf '\\033[?1h\\033[?1000l\\033[?1l\\033[?1049l'; echo back-$((1+1))\n";
    owner.send(&ClientMessage::Input(program.to_vec()));
    std::thread::sleep(Duration::from_millis(1200));
    let mut screen = Screen::new(TermSize::new(80, 24), Config::default(), Quiet);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !screen
        .visible_lines()
        .iter()
        .any(|line| line.contains("back-2"))
    {
        assert!(Instant::now() < deadline, "the viewer never caught up");
        match read_frame::<_, HostMessage>(&mut stream) {
            Ok(Some(HostMessage::Output(bytes) | HostMessage::Snapshot(bytes))) => {
                screen.feed(&bytes, |_, _, _| {});
            }
            Ok(Some(_)) => {}
            other => panic!("the viewer was let go: {other:?}"),
        }
    }
    let mode = *screen.term().mode();
    assert!(!mode.contains(TermMode::ALT_SCREEN), "{mode:?}");
    assert!(!mode.contains(TermMode::MOUSE_REPORT_CLICK), "{mode:?}");
}

#[test]
fn a_viewer_sent_away_while_behind_still_hears_it() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let mut stream = raw_viewer(&sandbox, id);
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    owner.send(&ClientMessage::Input(FLOOD.to_vec()));
    std::thread::sleep(Duration::from_millis(400));
    owner.send(&ClientMessage::DisconnectViewer(viewer_id));
    owner.viewers(|viewers| viewers.count() == 0);
    loop {
        match read_frame::<_, HostMessage>(&mut stream) {
            Ok(Some(HostMessage::Dismissed)) => break,
            Ok(Some(_)) => {}
            other => panic!("never told it was sent away: {other:?}"),
        }
    }
}

#[test]
fn a_viewer_refused_on_rejoining_stops_counting_as_one() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox.owner(id);
    let staying = sandbox.viewer_with(id, "peri view", 5);
    let leaving = sandbox.viewer_with(id, "peri view", 9);
    let both = owner.viewers(|viewers| viewers.count() == 2);
    let sent_away = both
        .list
        .iter()
        .find(|viewer| viewer.token == 9)
        .unwrap()
        .id;
    owner.send(&ClientMessage::DisconnectViewer(sent_away));
    owner.viewers(|viewers| viewers.count() == 1);
    staying.send(&ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(AttachRole::Viewer {
            label: "peri view".into(),
            token: 9,
        }),
    }));
    staying.wait_for("the refusal", |message| match message {
        HostMessage::Error(_) => Some(()),
        _ => None,
    });
    owner.viewers(|viewers| viewers.count() == 0);
    drop(leaving);
}

#[test]
fn a_viewer_never_becomes_the_sessions_owner() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    // Nobody has owned it yet, so a pane's first try is let in.
    let owner = perilune_proto::OwnerToken::random().unwrap();
    let first = sandbox.owner_as(id, owner, false).unwrap();
    first.viewers(|viewers| viewers.count() == 1);

    // A viewer's attach shows a token but names no owner, and is not turned down.
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    read_frame::<_, HostMessage>(&mut stream).unwrap();
    let watch = ClientMessage::AttachAs {
        owner: perilune_proto::OwnerToken::random().unwrap(),
        take: false,
        request: AttachRequest {
            size: WinSize::cells(80, 24),
            env: Vec::new(),
            replay_scrollback: false,
            role: Some(AttachRole::Viewer {
                label: "peri view".into(),
                token: rand_token(),
            }),
        },
    };
    write_frame(&mut stream, &watch).unwrap();
    assert!(matches!(
        read_frame::<_, HostMessage>(&mut stream),
        Ok(Some(HostMessage::SessionSize(_)))
    ));
    first.viewers(|viewers| viewers.count() == 2);
    // The pane coming back is still the one that owns it.
    drop(first);
    std::thread::sleep(Duration::from_millis(300));
    assert!(sandbox.owner_as(id, owner, false).is_ok());
}

#[test]
fn an_owner_turned_down_leaves_the_owner_and_viewers_as_they_were() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/sh"]);
    let owner = sandbox
        .owner_as(id, perilune_proto::OwnerToken::random().unwrap(), false)
        .unwrap();
    let viewer = sandbox.viewer(id, "peri view");
    owner.viewers(|viewers| viewers.count() == 1);
    let other = sandbox.owner_as(id, perilune_proto::OwnerToken::random().unwrap(), false);
    assert!(
        matches!(other, Err(perilune_client::ClientError::Taken)),
        "{:?}",
        other.err()
    );
    owner.send(&ClientMessage::Input(b"echo kept=$((6*7))\n".to_vec()));
    let (_, news) = owner.read_until("kept=42");
    assert!(
        !news
            .iter()
            .any(|message| matches!(message, HostMessage::AttachedElsewhere)),
        "{news:?}"
    );
    viewer.read_until("kept=42");
}
