use std::os::unix::fs::PermissionsExt;

use super::*;

const NOW: u64 = 1_700_000_000;

fn entry(dir: &Path, rank: f64, last_access: u64) -> Entry {
    Entry {
        dir: dir.to_path_buf(),
        rank,
        last_access,
    }
}

fn store(entries: Vec<Entry>) -> Frecency {
    Frecency {
        file: PathBuf::from("/nonexistent/frecency"),
        entries,
    }
}

#[test]
fn visits_raise_the_rank() {
    let mut frecency = store(Vec::new());
    frecency.add_at(Path::new("/a"), NOW).unwrap();
    frecency.add_at(Path::new("/b"), NOW).unwrap();
    frecency.add_at(Path::new("/b"), NOW + 5).unwrap();
    assert_eq!(frecency.entries[1], entry(Path::new("/b"), 2.0, NOW + 5));
    assert_eq!(
        frecency.ranked_at(NOW + 10),
        [PathBuf::from("/b"), PathBuf::from("/a")]
    );
}

#[test]
fn recent_visits_weigh_more() {
    let dir = Path::new("/x");
    let score = |age: u64| entry(dir, 2.0, NOW - age).score(NOW);
    assert_eq!(score(0), 8.0);
    assert_eq!(score(HOUR - 1), 8.0);
    assert_eq!(score(HOUR), 4.0);
    assert_eq!(score(DAY), 1.0);
    assert_eq!(score(WEEK), 0.5);
    let frecency = store(vec![
        entry(Path::new("/often"), 3.0, NOW - 2 * DAY),
        entry(Path::new("/lately"), 1.0, NOW),
    ]);
    assert_eq!(frecency.ranked_at(NOW)[0], PathBuf::from("/lately"));
}

#[test]
fn ranks_age_once_the_total_is_too_high() {
    let mut frecency = store(vec![
        entry(Path::new("/big"), 9_999.0, NOW),
        entry(Path::new("/small"), 1.05, NOW),
        entry(Path::new("/kept"), 1.5, NOW),
    ]);
    frecency.add_at(Path::new("/big"), NOW).unwrap();
    let ranks: Vec<(&Path, f64)> = frecency
        .entries
        .iter()
        .map(|entry| (entry.dir.as_path(), entry.rank))
        .collect();
    assert_eq!(ranks.len(), 2);
    assert_eq!(ranks[0].0, Path::new("/big"));
    assert!((ranks[0].1 - 9_000.0).abs() < 1e-9);
    assert_eq!(ranks[1].0, Path::new("/kept"));
    assert!((ranks[1].1 - 1.35).abs() < 1e-9);
}

#[test]
fn relative_directories_are_made_absolute_and_newlines_refused() {
    let mut frecency = store(Vec::new());
    frecency.add_at(Path::new("some/dir"), NOW).unwrap();
    assert!(frecency.entries[0].dir.is_absolute());
    assert!(matches!(
        frecency.add_at(Path::new("/bad\nname"), NOW),
        Err(FrecencyError::Unrecordable { .. })
    ));
}

#[test]
fn removed_directories_are_forgotten() {
    let mut frecency = store(vec![entry(Path::new("/a"), 1.0, NOW)]);
    assert!(frecency.remove(Path::new("/a")).unwrap());
    assert!(!frecency.remove(Path::new("/a")).unwrap());
    assert!(frecency.ranked_at(NOW).is_empty());
}

fn query_tree() -> (tempfile::TempDir, Frecency) {
    let root = tempfile::tempdir().unwrap();
    let path = |relative: &str| root.path().join(relative);
    ["projects/perilune/crates", "notes/Peri-old"]
        .iter()
        .for_each(|dir| fs::create_dir_all(path(dir)).unwrap());
    let frecency = store(vec![
        entry(&path("projects/perilune"), 5.0, NOW),
        entry(&path("projects/perilune/crates"), 9.0, NOW),
        entry(&path("notes/Peri-old"), 2.0, NOW),
        entry(&path("projects/periscope"), 50.0, NOW),
    ]);
    (root, frecency)
}

#[test]
fn query_matches_keywords_in_order_ending_in_the_last_component() {
    let (root, frecency) = query_tree();
    let found = |keywords: &[&str]| {
        frecency
            .query_at(keywords, NOW)
            .map(|dir| dir.strip_prefix(root.path()).unwrap().to_path_buf())
    };
    assert_eq!(found(&["peri"]), Some("projects/perilune".into()));
    assert_eq!(found(&["proj", "lune"]), Some("projects/perilune".into()));
    assert_eq!(found(&["lune", "proj"]), None);
    assert_eq!(found(&["PERI", "OLD"]), Some("notes/Peri-old".into()));
    assert_eq!(
        found(&["lune", "cr"]),
        Some("projects/perilune/crates".into())
    );
    assert_eq!(found(&[]), Some("projects/perilune/crates".into()));
    assert_eq!(found(&["nothing"]), None);
}

#[test]
fn query_skips_directories_that_are_gone() {
    let (root, frecency) = query_tree();
    let best = frecency.query_at(&["scope"], NOW);
    assert_eq!(best, None);
    assert_eq!(
        frecency.ranked_at(NOW)[0],
        root.path().join("projects/periscope")
    );
}

#[test]
fn saves_privately_and_loads_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("frecency");
    let mut frecency = Frecency::load(&file).unwrap();
    assert!(frecency.entries.is_empty());
    frecency.add_at(Path::new("/tmp/tab\there"), NOW).unwrap();
    frecency
        .add_at(Path::new(OsStr::from_bytes(b"/raw/\xff")), NOW)
        .unwrap();
    frecency.save().unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(Frecency::load(&file).unwrap().entries, frecency.entries);
    frecency.add_at(Path::new("/third"), NOW).unwrap();
    frecency.save().unwrap();
    assert_eq!(Frecency::load(&file).unwrap().entries.len(), 3);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn corrupt_files_name_the_bad_line() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("frecency");
    fs::write(&file, "1\t5\t/ok\nnot an entry\n").unwrap();
    assert!(matches!(
        Frecency::load(&file),
        Err(FrecencyError::Corrupt { line: 2, .. })
    ));
    fs::write(&file, "-1\t5\t/negative\n").unwrap();
    assert!(matches!(
        Frecency::load(&file),
        Err(FrecencyError::Corrupt { line: 1, .. })
    ));
    fs::write(&file, "1\t5\trelative\n").unwrap();
    assert!(matches!(
        Frecency::load(&file),
        Err(FrecencyError::Corrupt { line: 1, .. })
    ));
}

#[test]
fn unreadable_files_are_io_errors() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        Frecency::load(dir.path()),
        Err(FrecencyError::Io { .. })
    ));
}
