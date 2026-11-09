use std::path::Path;
use std::time::{Duration, SystemTime};

use super::*;

const CWD: &str = "/Users/alex/code/demo";

/// A session file in `day`, last written `at` seconds after the epoch.
fn session(home: &Path, day: &str, id: &str, meta: &str, at: u64) -> PathBuf {
    let dir = home.join("sessions").join(day);
    std::fs::create_dir_all(&dir).expect("a day dir");
    let path = dir.join(format!("rollout-2026-11-09T06-03-09-{id}.jsonl"));
    let first = format!(
        r#"{{"timestamp":"2026-11-09T06:03:14.902Z","type":"session_meta","payload":{{"id":"{id}","cwd":"{CWD}",{meta}"base_instructions":{{"text":"You are Codex."}}}}}}"#
    );
    std::fs::write(&path, format!("{first}\n")).expect("a session");
    File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at)))
        .expect("a time");
    path
}

#[test]
fn a_running_agent_is_in_its_folders_session_written_last_since_it_started() {
    let home = tempfile::tempdir().expect("a temp dir");
    let home = home.path();
    session(home, "2026/11/08", "019a-old", r#""source":"cli","#, 1_000);
    let current = session(home, "2026/11/09", "019a-new", r#""source":"cli","#, 5_000);
    session(
        home,
        "2026/11/09",
        "019a-sub",
        r#""source":{"subagent":"review"},"#,
        6_000,
    );
    session(
        home,
        "2026/11/09",
        "019a-kid",
        r#""source":"cli","parent_thread_id":"019a-new","#,
        6_000,
    );
    assert_eq!(
        session_of(home, CWD, 4_000, None),
        Some(("019a-new".into(), current))
    );
    assert_eq!(session_of(home, "/elsewhere", 4_000, None), None);
    assert_eq!(session_of(home, CWD, 7_000, None), None, "no prompt yet");
}

#[test]
fn a_resumed_session_in_an_older_folder_is_found_by_its_last_write() {
    let home = tempfile::tempdir().expect("a temp dir");
    let resumed = session(home.path(), "2026/10/01", "019a-resumed", "", 5_000);
    assert_eq!(
        session_of(home.path(), CWD, 4_000, None),
        Some(("019a-resumed".into(), resumed))
    );
}

#[test]
fn an_ended_agent_is_in_the_session_written_last_while_it_ran() {
    let home = tempfile::tempdir().expect("a temp dir");
    session(home.path(), "2026/11/09", "019a-first", "", 1_500);
    session(home.path(), "2026/11/09", "019a-later", "", 9_000);
    let found = ended_in(home.path(), CWD, 1_000, 2_000);
    assert_eq!(found.map(|(id, _)| id), Some("019a-first".into()));
}

#[test]
fn only_plain_ids_resume() {
    assert_eq!(
        resume_command("019a6b2e-4c1d-7f3a-9b2e-5d8c1a2f3e4b").as_deref(),
        Some("codex resume 019a6b2e-4c1d-7f3a-9b2e-5d8c1a2f3e4b")
    );
    assert_eq!(resume_command("$(reboot)"), None);
}
