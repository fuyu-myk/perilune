//! Terminal queries a program asks get one answer, even when the owner they went to goes
//! before answering, as a link that stalls or drops does.

use std::os::unix::net::UnixStream;

use perilune_proto::{
    AttachRequest, AttachRole, ClientMessage, HostMessage, OwnerToken, SessionId, WinSize,
    read_frame, write_frame,
};

mod watching;

use watching::*;

fn counting(sandbox: &mut Sandbox) -> SessionId {
    running(sandbox, COUNTS_REPLIES)
}

fn running(sandbox: &mut Sandbox, script: &str) -> SessionId {
    sandbox.spawn(&["/bin/bash", "--norc", "--noprofile", "-c", script])
}

fn is_query(message: &HostMessage) -> bool {
    matches!(message, HostMessage::Output(bytes) if bytes.windows(3).any(|window| window == b"\x1b[c"))
}

/// Starts the session that counts replies, and an owner that sees its first query.
fn asked(sandbox: &mut Sandbox, owner: OwnerToken) -> (SessionId, Client) {
    let id = counting(sandbox);
    (id, asked_in(sandbox, id, owner))
}

fn asked_in(sandbox: &Sandbox, id: SessionId, owner: OwnerToken) -> Client {
    let first = sandbox.owner_as(id, owner, true).unwrap();
    sandbox.type_in(id, b"go\n");
    first.wait_for("the query", |message| is_query(&message).then_some(()));
    first
}

/// The host takes a connection's messages in order, so once this is answered it has had
/// all `client` sent before.
fn heard(client: &Client) {
    client.send(&ClientMessage::QueryViewers);
    client.viewers(|_| true);
}

/// An owner over a bare socket, whose link goes as soon as it is dropped.
fn raw_owner(sandbox: &Sandbox, id: SessionId) -> UnixStream {
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    read_frame::<_, HostMessage>(&mut stream).unwrap();
    let attach = ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role: Some(AttachRole::Owner),
    });
    write_frame(&mut stream, &attach).unwrap();
    stream
}

#[test]
fn a_query_its_owner_never_answered_is_answered_once_the_owner_comes_back() {
    let mut sandbox = Sandbox::new();
    let owner = OwnerToken::random().unwrap();
    let (id, stalled) = asked(&mut sandbox, owner);
    let back = sandbox.owner_as(id, owner, false).unwrap();
    assert_eq!(replies_in(&back, 1), "1");
    drop(stalled);
}

#[test]
fn a_query_its_owner_never_answered_is_answered_once_its_link_drops() {
    let mut sandbox = Sandbox::new();
    let id = counting(&mut sandbox);
    let mut dropped = raw_owner(&sandbox, id);
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    sandbox.type_in(id, b"go\n");
    loop {
        match read_frame::<_, HostMessage>(&mut dropped) {
            Ok(Some(message)) if is_query(&message) => break,
            Ok(Some(_)) => {}
            other => panic!("never saw the query: {other:?}"),
        }
    }
    drop(dropped);
    assert_eq!(replies_in(&viewer, 1), "1");
}

#[test]
fn a_query_its_owner_answered_is_not_answered_again_when_another_takes_over() {
    let mut sandbox = Sandbox::new();
    let owner = OwnerToken::random().unwrap();
    let (id, first) = asked(&mut sandbox, owner);
    first.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    heard(&first);
    let back = sandbox.owner_as(id, owner, false).unwrap();
    assert_eq!(replies_in(&back, 1), "1");
}

#[test]
fn typing_is_not_taken_for_an_answer() {
    let mut sandbox = Sandbox::new();
    let owner = OwnerToken::random().unwrap();
    let (id, first) = asked(&mut sandbox, owner);
    first.send(&ClientMessage::Input(b"x".to_vec()));
    heard(&first);
    let back = sandbox.owner_as(id, owner, false).unwrap();
    assert_eq!(replies_in(&back, 1), "1");
}

#[test]
fn one_reply_answers_one_of_two_queries() {
    let mut sandbox = Sandbox::new();
    let owner = OwnerToken::random().unwrap();
    let twice = COUNTS_REPLIES.replace(r"printf '\033[c'", r"printf '\033[c\033[c'");
    assert_ne!(twice, COUNTS_REPLIES);
    let id = running(&mut sandbox, &twice);
    let first = asked_in(&sandbox, id, owner);
    first.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    heard(&first);
    let back = sandbox.owner_as(id, owner, false).unwrap();
    assert_eq!(replies_in(&back, 1), "2");
}
