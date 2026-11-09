use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use super::*;

const CWD: &str = "/Users/alex/code/demo";

/// A Gemini home with `demo` registered for `CWD`.
fn home_with_project() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("a temp dir");
    let project = home.path().join("tmp/demo");
    std::fs::create_dir_all(project.join("chats")).expect("a chats dir");
    std::fs::write(project.join(".project_root"), CWD).expect("a marker");
    std::fs::write(
        home.path().join("projects.json"),
        format!(r#"{{"projects":{{"{CWD}":"demo"}}}}"#),
    )
    .expect("a registry");
    home
}

fn chat(home: &Path, name: &str, id: &str, kind: &str, updates: &[&str]) {
    let mut text = format!(
        r#"{{"sessionId":"{id}","projectHash":"x","startTime":"{}","lastUpdated":"{}","kind":"{kind}"}}"#,
        updates[0], updates[0]
    );
    text.push('\n');
    for update in updates {
        text.push_str(&format!(r#"{{"$set":{{"lastUpdated":"{update}"}}}}"#));
        text.push('\n');
    }
    // A summary written later by another process carries no update time.
    text.push_str(r#"{"$set":{"summary":"Count files"}}"#);
    text.push('\n');
    let path = home.join("tmp/demo/chats").join(name);
    std::fs::write(&path, text).expect("a chat");
    // As on disk, the file was last written when it was last updated.
    let last = unix(updates.last().expect("an update"));
    std::fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(last)))
        .expect("a time");
}

fn unix(iso: &str) -> u64 {
    unix_of(iso).expect("a timestamp")
}

#[test]
fn a_registered_project_and_one_found_by_its_marker_both_resolve() {
    let home = home_with_project();
    assert_eq!(
        project_dir(home.path(), CWD),
        Some(home.path().join("tmp/demo"))
    );
    assert_eq!(
        project_dir(home.path(), &format!("{CWD}/")),
        Some(home.path().join("tmp/demo"))
    );
    std::fs::remove_file(home.path().join("projects.json")).expect("removed");
    assert_eq!(
        project_dir(home.path(), CWD),
        Some(home.path().join("tmp/demo")),
        "by marker"
    );
    assert_eq!(project_dir(home.path(), "/elsewhere"), None);
}

#[test]
fn a_registry_naming_another_folder_is_not_trusted() {
    let home = home_with_project();
    std::fs::write(
        home.path().join("projects.json"),
        format!(r#"{{"projects":{{"{CWD}":"../../etc"}}}}"#),
    )
    .expect("a registry");
    assert_eq!(
        project_dir(home.path(), CWD),
        Some(home.path().join("tmp/demo"))
    );
}

#[test]
fn a_running_agent_is_in_the_chat_updated_last_since_it_started() {
    let home = home_with_project();
    chat(
        home.path(),
        "session-2026-11-09T10-00-aaaa.jsonl",
        "aaaa",
        "main",
        &["2026-11-09T10:00:00Z", "2026-11-09T10:20:00Z"],
    );
    chat(
        home.path(),
        "session-2026-11-09T14-05-bbbb.jsonl",
        "bbbb",
        "main",
        &["2026-11-09T14:05:11Z", "2026-11-09T14:06:00Z"],
    );
    chat(
        home.path(),
        "session-2026-11-09T14-07-cccc.jsonl",
        "cccc",
        "subagent",
        &["2026-11-09T14:07:00Z"],
    );
    let found = session_of(home.path(), CWD, unix("2026-11-09T14:05:10Z"), None);
    let path = home
        .path()
        .join("tmp/demo/chats/session-2026-11-09T14-05-bbbb.jsonl");
    assert_eq!(found, Some(("bbbb".into(), path)));
    assert_eq!(
        session_of(home.path(), CWD, unix("2026-11-09T15:00:00Z"), None),
        None,
        "nothing since"
    );
}

#[test]
fn a_resumed_chat_is_found_by_its_last_update() {
    let home = home_with_project();
    chat(
        home.path(),
        "session-2026-11-01T09-00-aaaa.jsonl",
        "aaaa",
        "main",
        &["2026-11-01T09:00:00Z", "2026-11-09T14:06:00Z"],
    );
    let found = session_of(home.path(), CWD, unix("2026-11-09T14:05:00Z"), None);
    assert_eq!(found.map(|(id, _)| id), Some("aaaa".into()));
}

#[test]
fn an_ended_agent_is_in_the_chat_updated_last_while_it_ran() {
    let home = home_with_project();
    chat(
        home.path(),
        "session-2026-11-09T10-00-aaaa.jsonl",
        "aaaa",
        "main",
        &["2026-11-09T10:00:00Z", "2026-11-09T10:30:00Z"],
    );
    chat(
        home.path(),
        "session-2026-11-09T12-00-bbbb.jsonl",
        "bbbb",
        "main",
        &["2026-11-09T12:00:00Z"],
    );
    let found = ended_in(
        home.path(),
        CWD,
        unix("2026-11-09T09:59:00Z"),
        unix("2026-11-09T10:31:00Z"),
    );
    assert_eq!(found.map(|(id, _)| id), Some("aaaa".into()));
}

#[test]
fn only_plain_ids_resume() {
    assert_eq!(
        resume_command("3f2b9c1e-7a4d-4e8b-9c2a-5d6e7f8a9b0c").as_deref(),
        Some("gemini --resume 3f2b9c1e-7a4d-4e8b-9c2a-5d6e7f8a9b0c")
    );
    assert_eq!(resume_command("x; rm -rf ~"), None);
}
