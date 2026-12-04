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

/// An owner over a bare socket, whose link goes as soon as it is dropped. One with no
/// `role` is from before viewers, and answers queries as keys.
fn raw_owner(sandbox: &Sandbox, id: SessionId, role: Option<AttachRole>) -> UnixStream {
    let mut stream = UnixStream::connect(sandbox.paths.socket_path(id.as_str())).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write_frame(&mut stream, &ClientMessage::hello()).unwrap();
    read_frame::<_, HostMessage>(&mut stream).unwrap();
    let attach = ClientMessage::Attach(AttachRequest {
        size: WinSize::cells(80, 24),
        env: Vec::new(),
        replay_scrollback: false,
        role,
    });
    write_frame(&mut stream, &attach).unwrap();
    stream
}

/// Waits on `owner` for what the program asks, after a viewer that reads what it prints.
fn query_seen_by(sandbox: &Sandbox, id: SessionId, owner: &mut UnixStream) -> Client {
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    sandbox.type_in(id, b"go\n");
    loop {
        match read_frame::<_, HostMessage>(owner) {
            Ok(Some(message)) if is_query(&message) => return viewer,
            Ok(Some(_)) => {}
            other => panic!("never saw the query: {other:?}"),
        }
    }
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
    let mut dropped = raw_owner(&sandbox, id, Some(AttachRole::Owner));
    let viewer = query_seen_by(&sandbox, id, &mut dropped);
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

#[test]
fn keys_from_an_owner_that_replies_answer_nothing() {
    let mut sandbox = Sandbox::new();
    let owner = OwnerToken::random().unwrap();
    let (id, first) = asked(&mut sandbox, owner);
    first.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    first.read_until("round1=");
    sandbox.type_in(id, b"go\n");
    first.wait_for("the second query", |message| {
        is_query(&message).then_some(())
    });
    // What it tells the program unasked, such as that the theme turned light, has escapes.
    first.send(&ClientMessage::Input(b"\x1b[?997;2n".to_vec()));
    heard(&first);
    let back = sandbox.owner_as(id, owner, false).unwrap();
    assert_eq!(replies_in(&back, 2), "1");
}

#[test]
fn an_owner_from_before_replies_answers_as_keys() {
    let mut sandbox = Sandbox::new();
    let id = counting(&mut sandbox);
    let mut old = raw_owner(&sandbox, id, None);
    let viewer = query_seen_by(&sandbox, id, &mut old);
    write_frame(&mut old, &ClientMessage::Input(b"\x1b[?1;2c".to_vec())).unwrap();
    drop(old);
    assert_eq!(replies_in(&viewer, 1), "1");
}

/// Asks light or dark, then for the attributes, and prints how many light or dark answers
/// came back within a second and whether the host's attributes did.
const ASKS_LIGHT_OR_DARK: &str = r#"stty -icanon -echo; IFS= read -r line
printf '\033[?996n\033[c'; seen=''
while IFS= read -r -t 1 -n 1 ch; do seen="$seen$ch"; done
printf 'schemes=%s;' "$(printf %s "$seen" | grep -o 997 | wc -l | tr -d ' ')"
case $seen in *62\;*) printf 'attributes=yes;\n' ;; *) printf 'attributes=no;\n' ;; esac
sleep 30"#;

#[test]
fn light_or_dark_is_answered_by_the_host_only_with_no_owner() {
    let mut sandbox = Sandbox::new();
    let alone = running(&mut sandbox, ASKS_LIGHT_OR_DARK);
    sandbox.type_in(alone, b"go\n");
    let viewer = sandbox.viewer(alone, "peri view");
    viewer.read_until("schemes=1;attributes=yes;");

    // The owner answers it as keys, so the host keeps no answer of its own for it.
    let id = running(&mut sandbox, ASKS_LIGHT_OR_DARK);
    let mut dropped = raw_owner(&sandbox, id, Some(AttachRole::Owner));
    let viewer = query_seen_by(&sandbox, id, &mut dropped);
    drop(dropped);
    viewer.read_until("schemes=0;attributes=yes;");
}

#[test]
fn light_or_dark_answered_as_keys_leaves_the_other_answers_kept() {
    let mut sandbox = Sandbox::new();
    let id = running(&mut sandbox, ASKS_LIGHT_OR_DARK);
    let mut owner = raw_owner(&sandbox, id, Some(AttachRole::Owner));
    let viewer = query_seen_by(&sandbox, id, &mut owner);
    write_frame(&mut owner, &ClientMessage::Input(b"\x1b[?997;1n".to_vec())).unwrap();
    drop(owner);
    viewer.read_until("schemes=1;attributes=yes;");
}

#[test]
fn light_or_dark_is_answered_once_while_a_viewer_has_control() {
    let mut sandbox = Sandbox::new();
    let id = running(&mut sandbox, ASKS_LIGHT_OR_DARK);
    let viewer = sandbox.viewer(id, "peri view");
    let owner = sandbox.owner(id);
    let viewer_id = only_viewer(&owner.viewers(|viewers| viewers.count() == 1));
    owner.send(&ClientMessage::GrantControl(viewer_id));
    heard(&owner);
    viewer.send(&ClientMessage::Input(b"go\n".to_vec()));
    owner.wait_for("the query", |message| is_query(&message).then_some(()));
    // Its keys wait while the viewer types, so the host answers in its place.
    owner.send(&ClientMessage::Input(b"\x1b[?997;1n".to_vec()));
    owner.send(&ClientMessage::Reply(b"\x1b[?1;2c".to_vec()));
    viewer.read_until("schemes=1;attributes=no;");
}

/// Asks for the clipboard after `go`, then prints what came back, escapes left out.
const READS_CLIPBOARD: &str = r#"stty -icanon -echo; IFS= read -r line; printf '\033]52;c;?\033\\'; seen=''
while IFS= read -r -t 1 -n 1 ch; do seen="$seen$ch"; done
printf 'got=%s;\n' "$(printf %s "$seen" | tr -d '\033')"
sleep 30"#;

const READS_PALETTE: &str = r#"stty -icanon -echo; IFS= read -r line; printf '\033]4;1;?\007'; seen=''
while IFS= read -r -t 1 -n 1 ch; do seen="$seen$ch"; done
printf 'got=%s;\n' "$(printf %s "$seen" | tr -d '\033\007')"
sleep 30"#;

#[test]
fn a_palette_query_with_no_owner_is_answered_from_the_palette_the_session_started_with() {
    let mut sandbox = Sandbox::new();
    let mut palette = ["#000000"; 16];
    palette[1] = "#cc2211";
    let command = ["/bin/bash", "--norc", "--noprofile", "-c", READS_PALETTE];
    let id = sandbox.spawn_with(&command, |options| {
        options.palette = Some(palette.join(","));
    });
    let viewer = sandbox.viewer(id, "peri view");
    sandbox.type_in(id, b"go\n");
    viewer.read_until("got=]4;1;rgb:cccc/2222/1111;");
}

fn asks_clipboard(message: &HostMessage) -> bool {
    matches!(message, HostMessage::Output(bytes) if bytes.windows(6).any(|window| window == b"52;c;?"))
}

#[test]
fn a_clipboard_read_with_no_owner_is_answered_empty_by_the_host() {
    let mut sandbox = Sandbox::new();
    let id = running(&mut sandbox, READS_CLIPBOARD);
    let viewer = sandbox.viewer(id, "peri view");
    sandbox.type_in(id, b"go\n");
    viewer.read_until("got=]52;c;\\;");
}

#[test]
fn a_clipboard_read_gets_the_owners_reply_alone() {
    let mut sandbox = Sandbox::new();
    let id = running(&mut sandbox, READS_CLIPBOARD);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    sandbox.type_in(id, b"go\n");
    owner.wait_for("the read", |message| asks_clipboard(&message).then_some(()));
    owner.send(&ClientMessage::Reply(b"\x1b]52;c;aGk=\x1b\\".to_vec()));
    heard(&owner);
    drop(owner);
    viewer.read_until("got=]52;c;aGk=\\;");
}

#[test]
fn a_clipboard_read_its_owner_never_answered_is_answered_empty_once_it_goes() {
    let mut sandbox = Sandbox::new();
    let id = running(&mut sandbox, READS_CLIPBOARD);
    let mut owner = raw_owner(&sandbox, id, Some(AttachRole::Owner));
    let viewer = sandbox.viewer(id, "peri view");
    viewer.wait_for("the snapshot", |message| {
        matches!(message, HostMessage::SnapshotDone).then_some(())
    });
    sandbox.type_in(id, b"go\n");
    loop {
        match read_frame::<_, HostMessage>(&mut owner) {
            Ok(Some(message)) if asks_clipboard(&message) => break,
            Ok(Some(_)) => {}
            other => panic!("never saw the read: {other:?}"),
        }
    }
    drop(owner);
    viewer.read_until("got=]52;c;\\;");
}
