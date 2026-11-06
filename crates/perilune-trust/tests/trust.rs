use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use perilune_config::{PathError, Paths, TrustConfig};
use perilune_trust::{
    Decision, Error, LOCAL_CONFIG_NAME, LocalConfig, MAX_LOCAL_CONFIG_BYTES, RecordKind,
    TrustStatus, TrustStore,
};
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    paths: Paths,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.clone();
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(home.clone()),
            "PERILUNE_DATA_DIR" => Some(home.join("data")),
            _ => None,
        })
        .unwrap();
        Self {
            _tmp: tmp,
            root,
            paths,
        }
    }

    fn dir(&self, relative: &str) -> PathBuf {
        let dir = self.root.join(relative);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn project(&self, relative: &str, config: &str) -> PathBuf {
        let dir = self.dir(relative);
        fs::write(dir.join(LOCAL_CONFIG_NAME), config).unwrap();
        dir
    }

    fn repo(&self, relative: &str) -> PathBuf {
        let dir = self.dir(relative);
        fs::create_dir_all(dir.join(".git")).unwrap();
        dir
    }

    fn store(&self) -> TrustStore {
        TrustStore::load(&self.paths).unwrap()
    }
}

fn roots(paths: &[&Path]) -> TrustConfig {
    TrustConfig {
        trusted_roots: paths.iter().map(|path| path.to_path_buf()).collect(),
    }
}

#[test]
fn a_missing_trust_file_trusts_nothing() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nA = \"1\"\n");
    let store = fixture.store();
    assert!(store.list().is_empty());
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Untrusted(project.join(LOCAL_CONFIG_NAME))
    );
    assert_eq!(LocalConfig::load_trusted(&store, &project).unwrap(), None);
    let plain = fixture.dir("plain");
    assert_eq!(store.status(&plain).unwrap(), TrustStatus::NoLocalConfig);
}

#[test]
fn allowed_config_is_trusted_from_subdirectories_and_after_reload() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nRUST_LOG = \"info\"\n");
    let nested = fixture.dir("p/src/bin");
    let mut store = fixture.store();
    let written = store.allow(&project.join(LOCAL_CONFIG_NAME)).unwrap();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].kind, RecordKind::Directory);
    assert_eq!(written[0].path, project);
    assert_eq!(written[0].decision, Decision::Allow);
    store.save().unwrap();

    let trust_file = fixture.paths.trust_file();
    assert_eq!(
        fs::metadata(&trust_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let store = fixture.store();
    let config_path = project.join(LOCAL_CONFIG_NAME);
    assert_eq!(
        store.status(&nested).unwrap(),
        TrustStatus::Trusted(config_path.clone())
    );
    let (path, config) = LocalConfig::load_trusted(&store, &nested).unwrap().unwrap();
    assert_eq!(path, config_path);
    assert_eq!(config.env["RUST_LOG"], "info");
}

#[test]
fn an_edited_config_needs_approval_again_and_shows_a_diff() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nRUST_LOG = \"info\"\nA = \"1\"\n");
    let mut store = fixture.store();
    store.allow(&project).unwrap();
    let config_path = project.join(LOCAL_CONFIG_NAME);
    fs::write(&config_path, "[env]\nRUST_LOG = \"debug\"\nA = \"1\"\n").unwrap();

    let TrustStatus::Changed { path, diff } = store.status(&project).unwrap() else {
        panic!("expected a change");
    };
    assert_eq!(path, config_path);
    assert!(diff.starts_with("--- approved\n+++ current\n"), "{diff}");
    assert!(diff.contains("\n-RUST_LOG = \"info\"\n"), "{diff}");
    assert!(diff.contains("\n+RUST_LOG = \"debug\"\n"), "{diff}");
    assert!(diff.contains("\n A = \"1\"\n"), "{diff}");
    assert_eq!(LocalConfig::load_trusted(&store, &project).unwrap(), None);

    store.allow(&project).unwrap();
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Trusted(config_path)
    );
}

#[test]
fn diffs_reveal_hidden_characters() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "a = 1\n");
    let mut store = fixture.store();
    store.allow(&project).unwrap();
    fs::write(
        project.join(LOCAL_CONFIG_NAME),
        "a = 1\n# \x1b]0;owned\x07\n",
    )
    .unwrap();
    let TrustStatus::Changed { diff, .. } = store.status(&project).unwrap() else {
        panic!("expected a change");
    };
    assert!(!diff.contains('\x1b'), "{diff:?}");
    assert!(diff.contains("+# ␛]0;owned␇"), "{diff}");
}

#[test]
fn denied_config_stays_denied_whatever_it_contains() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nA = \"1\"\n");
    let mut store = fixture.store();
    store.deny(&project).unwrap();
    let config_path = project.join(LOCAL_CONFIG_NAME);
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Denied(config_path.clone())
    );
    fs::write(&config_path, "[env]\nA = \"2\"\n").unwrap();
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Denied(config_path)
    );
    assert_eq!(LocalConfig::load_trusted(&store, &project).unwrap(), None);
}

#[test]
fn revoke_forgets_decisions_even_for_deleted_directories() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "");
    let repo = fixture.repo("r");
    fs::write(repo.join(LOCAL_CONFIG_NAME), "").unwrap();
    let mut store = fixture.store();
    store.allow(&project).unwrap();
    store.allow(&repo).unwrap();
    assert_eq!(store.list().len(), 3);

    assert_eq!(store.revoke(&project).unwrap(), 1);
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Untrusted(project.join(LOCAL_CONFIG_NAME))
    );
    fs::remove_dir_all(&repo).unwrap();
    assert_eq!(store.revoke(&repo).unwrap(), 2);
    assert!(store.list().is_empty());
    assert_eq!(store.revoke(&repo).unwrap(), 0);
}

#[test]
fn decisions_never_reach_a_parent_or_sibling_directory() {
    let fixture = Fixture::new();
    let code = fixture.project("code", "[env]\nA = \"1\"\n");
    let repo = fixture.repo("code/repo");
    let sibling = fixture.repo("code/sibling");
    let mut store = fixture.store();
    store.deny(&code).unwrap();

    let written = store.allow(&repo).unwrap();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].kind, RecordKind::Repository);
    assert_eq!(
        store.status(&repo).unwrap(),
        TrustStatus::Denied(code.join(LOCAL_CONFIG_NAME))
    );
    assert_eq!(LocalConfig::load_trusted(&store, &repo).unwrap(), None);

    store.deny(&repo).unwrap();
    assert!(store.repo_trusted(&sibling, &roots(&[&code])));
    assert!(matches!(
        store.allow(&fixture.dir("code/plain")),
        Err(Error::NothingToTrust { .. })
    ));
}

#[test]
fn reviewed_approval_refuses_a_config_swapped_after_review() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nA = \"1\"\n");
    let config_path = project.join(LOCAL_CONFIG_NAME);
    let mut store = fixture.store();
    let shown = perilune_trust::read_local_config(&config_path).unwrap();
    fs::write(&config_path, "[env]\nA = \"2\"\n").unwrap();
    assert!(matches!(
        store.allow_reviewed(&project, &shown),
        Err(Error::ChangedSinceReview { path }) if path == config_path
    ));
    assert!(store.list().is_empty());

    let shown = perilune_trust::read_local_config(&config_path).unwrap();
    store.allow_reviewed(&project, &shown).unwrap();
    assert_eq!(
        store.status(&project).unwrap(),
        TrustStatus::Trusted(config_path)
    );
}

#[test]
fn loose_trust_file_is_refused() {
    let fixture = Fixture::new();
    fixture.store().save().unwrap();
    let trust_file = fixture.paths.trust_file();
    for mode in [0o644, 0o620, 0o606] {
        fs::set_permissions(&trust_file, fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            matches!(
                TrustStore::load(&fixture.paths),
                Err(Error::Path(PathError::Insecure { .. }))
            ),
            "{mode:o}"
        );
    }
}

#[test]
fn malformed_or_newer_trust_files_are_refused() {
    let fixture = Fixture::new();
    fixture.store().save().unwrap();
    let trust_file = fixture.paths.trust_file();
    fs::write(&trust_file, "version = 1\n[[records]]\nkind = \"plugin\"\n").unwrap();
    assert!(matches!(
        TrustStore::load(&fixture.paths),
        Err(Error::InvalidStore { .. })
    ));
    fs::write(&trust_file, "version = 9\n").unwrap();
    assert!(matches!(
        TrustStore::load(&fixture.paths),
        Err(Error::NewerStore { version: 9, .. })
    ));
}

#[test]
fn oversized_config_cannot_be_approved() {
    let fixture = Fixture::new();
    let project = fixture.project("p", &"#".repeat(MAX_LOCAL_CONFIG_BYTES + 1));
    assert!(matches!(
        fixture.store().allow(&project),
        Err(Error::LocalConfigTooLarge { .. })
    ));
}

#[test]
fn approval_never_overrides_name_validation() {
    let fixture = Fixture::new();
    let project = fixture.project("p", "[env]\nDYLD_INSERT_LIBRARIES = \"/tmp/x.dylib\"\n");
    let mut store = fixture.store();
    store.allow(&project).unwrap();
    assert!(matches!(
        LocalConfig::load_trusted(&store, &project),
        Err(Error::ForbiddenEnvName { .. })
    ));
}

#[test]
fn allowing_a_repository_root_records_the_repository() {
    let fixture = Fixture::new();
    let repo = fixture.repo("code/r");
    let mut store = fixture.store();
    let none = TrustConfig::default();
    assert!(!store.repo_trusted(&repo, &none));

    let allowed_kinds = |store: &mut TrustStore| -> Vec<RecordKind> {
        let written = store.allow(&repo).unwrap();
        written.iter().map(|record| record.kind).collect()
    };
    assert_eq!(allowed_kinds(&mut store), [RecordKind::Repository]);
    fs::write(repo.join(LOCAL_CONFIG_NAME), "").unwrap();
    assert_eq!(
        allowed_kinds(&mut store),
        [RecordKind::Directory, RecordKind::Repository]
    );
    assert_eq!(store.list().len(), 2);
    assert!(store.repo_trusted(&repo, &none));
    store.save().unwrap();
    assert!(fixture.store().repo_trusted(&repo, &none));

    store.deny(&repo).unwrap();
    assert!(!store.repo_trusted(&repo, &none));
}

#[test]
fn trusted_roots_compare_whole_path_components() {
    let fixture = Fixture::new();
    let trusted = fixture.dir("home/a");
    let inside = fixture.repo("home/a/repo");
    let sibling = fixture.repo("home/ab/repo");
    let store = fixture.store();
    let config = roots(&[&trusted]);
    assert!(store.repo_trusted(&inside, &config));
    assert!(store.repo_trusted(&trusted, &config));
    assert!(!store.repo_trusted(&sibling, &config));

    fixture.dir("home/b");
    let spelled_loosely = fixture.root.join("home/./b/../a/");
    assert!(store.repo_trusted(&inside, &roots(&[&spelled_loosely])));
    assert!(!store.repo_trusted(&inside, &roots(&[Path::new("home/a")])));
}

#[test]
fn symlinks_cannot_smuggle_a_repository_into_a_trusted_root() {
    let fixture = Fixture::new();
    let trusted = fixture.dir("trusted");
    let outside = fixture.repo("elsewhere/repo");
    let link = trusted.join("repo");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let store = fixture.store();
    assert!(!store.repo_trusted(&link, &roots(&[&trusted])));
}

#[test]
fn explicit_denial_beats_trusted_roots() {
    let fixture = Fixture::new();
    let trusted = fixture.dir("trusted");
    let repo = fixture.repo("trusted/repo");
    let mut store = fixture.store();
    store.deny(&repo).unwrap();
    assert!(!store.repo_trusted(&repo, &roots(&[&trusted])));
}

#[test]
fn repositories_owned_by_someone_else_are_never_trusted() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let fixture = Fixture::new();
    let store = fixture.store();
    assert!(!store.repo_trusted(Path::new("/"), &roots(&[Path::new("/")])));
}
