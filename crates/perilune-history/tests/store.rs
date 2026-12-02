use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;

use perilune_config::{HistoryConfig, PathError, Paths};
use perilune_history::{Error, HistoryStore, NewEntry, RecordOutcome, SecretKind, SkipReason};
use tempfile::TempDir;

struct Fixture {
    _root: TempDir,
    paths: Paths,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_path_buf();
    let paths = Paths::from_lookup(|key| match key {
        "HOME" => Some(home.clone()),
        "PERILUNE_DATA_DIR" => Some(home.join("data")),
        _ => None,
    })
    .unwrap();
    Fixture { _root: root, paths }
}

fn entry(command: &str, started_at: i64) -> NewEntry {
    NewEntry {
        command: command.into(),
        cwd: PathBuf::from("/work"),
        started_at,
        duration_ms: 10,
        exit_code: Some(0),
        session: None,
        host: "devbox".into(),
    }
}

fn record(store: &HistoryStore, entry: NewEntry) {
    assert_eq!(
        store.record(&entry, &HistoryConfig::default()).unwrap(),
        RecordOutcome::Saved
    );
}

fn commands(entries: &[perilune_history::Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.command.as_str()).collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn database_and_its_journal_are_private() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("ls", 1));
    let db = fixture.paths.history_db();
    assert_eq!(mode(&db), 0o600);
    assert_eq!(mode(&db.with_extension("sqlite-wal")), 0o600);
    assert_eq!(mode(&fixture.paths.data_dir), 0o700);
}

#[test]
fn readable_database_is_refused() {
    let fixture = fixture();
    fixture.paths.private_data_dir().unwrap();
    let db = fixture.paths.history_db();
    fs::write(&db, "").unwrap();
    fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        HistoryStore::open(&db),
        Err(Error::Path(PathError::Insecure { .. }))
    ));
}

#[test]
fn entries_survive_reopening() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    let mut first = entry("cargo test", 5);
    first.exit_code = None;
    first.session = Some("abc".into());
    record(&store, first);
    drop(store);

    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    let saved = store.recent_unique(10).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].command, "cargo test");
    assert_eq!(saved[0].cwd, Path::new("/work"));
    assert_eq!(saved[0].exit_code, None);
    assert_eq!(saved[0].session.as_deref(), Some("abc"));
    assert_eq!(saved[0].host, "devbox");
}

#[test]
fn newer_schema_is_refused() {
    let fixture = fixture();
    drop(HistoryStore::open_in(&fixture.paths).unwrap());
    let db = fixture.paths.history_db();
    rusqlite::Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        HistoryStore::open(&db),
        Err(Error::NewerSchema { found: 99, .. })
    ));
}

#[test]
fn skipped_commands_are_not_stored() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    let config = HistoryConfig::default();
    let leaked = entry(concat!("export GH_TOKEN=", "hunter2"), 1);
    assert_eq!(
        store.record(&leaked, &config).unwrap(),
        RecordOutcome::Skipped(SkipReason::Secret(SecretKind::SecretAssignment))
    );
    assert_eq!(
        store.record(&entry(" quiet", 2), &config).unwrap(),
        RecordOutcome::Skipped(SkipReason::LeadingSpace)
    );
    assert!(store.recent_unique(10).unwrap().is_empty());
}

#[test]
fn oldest_entries_are_pruned_beyond_the_limit() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    let config = HistoryConfig {
        max_entries: 3,
        ..HistoryConfig::default()
    };
    for n in 1..=5 {
        let outcome = store.record(&entry(&format!("echo {n}"), n), &config);
        assert_eq!(outcome.unwrap(), RecordOutcome::Saved);
    }
    assert_eq!(
        commands(&store.recent_unique(10).unwrap()),
        ["echo 5", "echo 4", "echo 3"]
    );
}

#[test]
fn recent_unique_shows_each_command_once_with_its_latest_run() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("make", 1));
    record(&store, entry("git status", 2));
    let mut rerun = entry("make", 3);
    rerun.cwd = PathBuf::from("/other");
    rerun.exit_code = Some(2);
    rerun.duration_ms = 900;
    record(&store, rerun);
    record(&store, entry("ls", 4));

    let recent = store.recent_unique(10).unwrap();
    assert_eq!(commands(&recent), ["ls", "make", "git status"]);
    assert_eq!(recent[1].cwd, Path::new("/other"));
    assert_eq!(recent[1].exit_code, Some(2));
    assert_eq!(recent[1].duration_ms, 900);
    assert_eq!(commands(&store.recent_unique(2).unwrap()), ["ls", "make"]);
}

#[test]
fn recency_follows_start_time_not_insertion_order() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("finished later", 1));
    record(&store, entry("started later", 2));
    record(&store, entry("long build", 0));
    assert_eq!(
        commands(&store.recent_unique(10).unwrap()),
        ["started later", "finished later", "long build"]
    );
}

#[test]
fn search_is_a_case_insensitive_substring_match() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("git Commit -m wip", 1));
    record(&store, entry("cargo build", 2));
    record(&store, entry("echo ÉTÉ", 3));
    record(&store, entry("git commit --amend", 4));
    record(&store, entry("git Commit -m wip", 5));
    assert_eq!(
        commands(&store.search("COMMIT", 10).unwrap()),
        ["git Commit -m wip", "git commit --amend"]
    );
    assert_eq!(commands(&store.search("été", 10).unwrap()), ["echo ÉTÉ"]);
    assert_eq!(
        commands(&store.search("50%", 10).unwrap()),
        Vec::<&str>::new()
    );
    assert_eq!(store.search("git", 1).unwrap().len(), 1);
}

#[test]
fn delete_removes_every_run_of_the_command() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("oops", 1));
    record(&store, entry("ls", 2));
    record(&store, entry("oops", 3));
    let id = store.recent_unique(1).unwrap()[0].id;
    assert_eq!(store.delete(id).unwrap(), 2);
    assert_eq!(commands(&store.recent_unique(10).unwrap()), ["ls"]);
    assert_eq!(store.delete(id).unwrap(), 0);
}

#[test]
fn forget_last_respects_the_session() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    let in_session = |command: &str, at, session: &str| NewEntry {
        session: Some(session.into()),
        ..entry(command, at)
    };
    record(&store, in_session("mine", 1, "a"));
    record(&store, in_session("theirs", 2, "b"));

    let forgotten = store.forget_last(Some("a")).unwrap().unwrap();
    assert_eq!(forgotten.command, "mine");
    assert_eq!(commands(&store.recent_unique(10).unwrap()), ["theirs"]);
    assert_eq!(store.forget_last(Some("a")).unwrap(), None);
    assert_eq!(store.forget_last(None).unwrap().unwrap().command, "theirs");
    assert_eq!(store.forget_last(None).unwrap(), None);
}

#[test]
fn concurrent_writers_wait_for_each_other() {
    let fixture = fixture();
    drop(HistoryStore::open_in(&fixture.paths).unwrap());
    let db = fixture.paths.history_db();
    let writers: Vec<_> = (0..4)
        .map(|writer| {
            let db = db.clone();
            thread::spawn(move || {
                let store = HistoryStore::open(&db).unwrap();
                for n in 0..25 {
                    record(&store, entry(&format!("w{writer} {n}"), n));
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    let store = HistoryStore::open(&db).unwrap();
    assert_eq!(store.recent_unique(1000).unwrap().len(), 100);
}

#[test]
fn shells_opening_a_new_database_at_once_all_record() {
    // A layout's panes can run their first commands together on a fresh install.
    for _ in 0..20 {
        let fixture = fixture();
        fs::create_dir_all(fixture.paths.history_db().parent().unwrap()).unwrap();
        let db = fixture.paths.history_db();
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let writers: Vec<_> = (0..8)
            .map(|writer| {
                let (db, start) = (db.clone(), start.clone());
                thread::spawn(move || {
                    start.wait();
                    let store = HistoryStore::open(&db).unwrap();
                    record(&store, entry(&format!("first {writer}"), writer));
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let store = HistoryStore::open(&db).unwrap();
        assert_eq!(store.recent_unique(100).unwrap().len(), 8);
    }
}

#[test]
fn hidden_characters_are_revealed_for_display() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("echo \x1b[2Jhi", 1));
    let saved = &store.recent_unique(1).unwrap()[0];
    assert_eq!(saved.command, "echo \x1b[2Jhi");
    assert_eq!(saved.display_command(), "echo ␛[2Jhi");
}

#[test]
fn forgotten_commands_leave_no_bytes_on_disk() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("ls", 1));
    record(&store, entry("echo canary-7f3a", 2));
    record(&store, entry("pwd", 3));
    let canary = store.search("canary", 1).unwrap()[0].id;
    store.delete(canary).unwrap();
    record(&store, entry("deploy canary-9b1c", 4));
    store.forget_last(None).unwrap();

    let db = fixture.paths.history_db();
    for file in [db.clone(), db.with_extension("sqlite-wal")] {
        let bytes = fs::read(&file).unwrap_or_default();
        let found = bytes.windows(6).any(|window| window == b"canary");
        assert!(!found, "{} still holds a forgotten command", file.display());
    }
}

#[test]
fn ids_are_never_reused() {
    let fixture = fixture();
    let store = HistoryStore::open_in(&fixture.paths).unwrap();
    record(&store, entry("first", 1));
    let forgotten = store.forget_last(None).unwrap().unwrap();
    record(&store, entry("second", 2));
    let second = &store.recent_unique(1).unwrap()[0];
    assert!(second.id > forgotten.id);
}
