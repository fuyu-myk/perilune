//! How long each fast prompt segment takes, with what it reads from disk, against its
//! budget of 5 ms. Run with `cargo bench -p perilune-prompt`.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use perilune_bench::Report;
use perilune_config::{PromptConfig, Roles};
use perilune_prompt::{
    ColorMode, GitInfo, Head, NoPlugins, PromptCache, PromptInput, Toolchain, VersionKey, detect,
    find_repo, read_head, render,
};

const SAMPLES: usize = 31;
const CALLS_PER_SAMPLE: u32 = 50;
/// Small enough that no noise could reach it; the design target is also the limit.
const BUDGET: Duration = Duration::from_millis(5);

/// Segments that only format what the input already holds.
const PURE: [&str; 10] = [
    "directory",
    "trust",
    "status",
    "duration",
    "time",
    "jobs",
    "user",
    "hostname",
    "host",
    "character",
];

struct Project {
    _root: tempfile::TempDir,
    cwd: std::path::PathBuf,
    cache: PromptCache,
}

/// A repository on a branch with cached status, a Rust project and a cached rustc version,
/// entered a few folders down.
fn project() -> Project {
    let root = tempfile::tempdir().expect("a temporary folder");
    let repo = root.path().join("perilune");
    let cwd = repo.join("crates/app/src");
    std::fs::create_dir_all(&cwd).expect("project folders");
    std::fs::create_dir_all(repo.join(".git/refs/heads")).expect("a git folder");
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    std::fs::write(
        repo.join(".git/refs/heads/main"),
        format!("{}\n", "a".repeat(40)),
    )
    .expect("a branch");
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").expect("a manifest");

    let cache = PromptCache::new(root.path().join("cache"));
    let status = GitInfo {
        staged: 2,
        modified: 3,
        untracked: 1,
        ahead: 1,
        complete: true,
        ..GitInfo::head_only(Head::Branch("main".into()))
    };
    cache.store(&repo, &status).expect("cached git status");
    let key = rust_key(&cwd, &repo).expect("rustc is on PATH while cargo runs benches");
    cache
        .store_version(&key, "1.96.1")
        .expect("a cached rustc version");
    Project {
        _root: root,
        cwd,
        cache,
    }
}

fn rust_key(cwd: &Path, repo_root: &Path) -> Option<VersionKey> {
    let (tool, project) = detect(cwd, repo_root)
        .into_iter()
        .find(|(tool, _)| *tool == Toolchain::Rust)?;
    VersionKey::locate(tool, &project, std::env::var_os("PATH").as_deref())
}

fn input(project: &Project) -> PromptInput {
    let cwd: OsString = project.cwd.clone().into();
    PromptInput {
        status: 1,
        pipestatus: vec![0, 1],
        duration_ms: Some(3_200),
        jobs: 1,
        is_ssh: true,
        trust_warning: true,
        repo_root: find_repo(&project.cwd).map(|repo| repo.root),
        ..PromptInput::gather(|key| match key {
            "PWD" => Some(cwd.clone()),
            _ => std::env::var_os(key),
        })
    }
}

fn only(segment: &str) -> PromptConfig {
    PromptConfig {
        format: format!("${segment}"),
        right_format: String::new(),
        ..PromptConfig::default()
    }
}

/// The time one call takes, averaged over a batch, for each sample.
fn per_call(mut work: impl FnMut()) -> Vec<Duration> {
    (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            (0..CALLS_PER_SAMPLE).for_each(|_| work());
            started.elapsed() / CALLS_PER_SAMPLE
        })
        .collect()
}

fn draw(input: &PromptInput, config: &PromptConfig, git: Option<&GitInfo>) -> String {
    render(
        input,
        config,
        &Roles::default(),
        git,
        &NoPlugins,
        ColorMode::TrueColor,
    )
    .left
}

/// The branch from HEAD and the status `peri prompt --refresh` cached for it.
fn git(project: &Project, input: &PromptInput, config: &PromptConfig) -> String {
    let repo = find_repo(&project.cwd).expect("the project is a repository");
    let head = read_head(&repo.git_dir).expect("a readable HEAD");
    let info = project
        .cache
        .load(&repo.root)
        .expect("cached status")
        .for_head(head);
    draw(input, config, Some(&info))
}

/// The project's toolchain and the version last asked of it.
fn rust(project: &Project, input: &PromptInput, config: &PromptConfig) -> String {
    let repo = find_repo(&project.cwd).expect("the project is a repository");
    let key = rust_key(&project.cwd, &repo.root).expect("a Rust project");
    let version = project.cache.load_version(&key).expect("a cached version");
    let input = PromptInput {
        toolchains: vec![(Toolchain::Rust, version.version)],
        ..input.clone()
    };
    draw(&input, config, None)
}

fn main() -> ExitCode {
    if !perilune_bench::benching() {
        return ExitCode::SUCCESS;
    }
    let project = project();
    let input = input(&project);
    let mut report = Report::new("Fast prompt segments, each with its own reads");

    let cwd: OsString = project.cwd.clone().into();
    let samples = per_call(|| {
        PromptInput::gather(|key| match key {
            "PWD" => Some(cwd.clone()),
            _ => std::env::var_os(key),
        });
    });
    report.time("shared input", &samples, BUDGET, BUDGET);

    let config = only("git");
    assert!(git(&project, &input, &config).contains("main"));
    let samples = per_call(|| {
        git(&project, &input, &config);
    });
    report.time("$git", &samples, BUDGET, BUDGET);

    let config = only("rust");
    assert!(rust(&project, &input, &config).contains("1.96.1"));
    let samples = per_call(|| {
        rust(&project, &input, &config);
    });
    report.time("$rust", &samples, BUDGET, BUDGET);

    for segment in PURE {
        let config = only(segment);
        let samples = per_call(|| {
            draw(&input, &config, None);
        });
        report.time(&format!("${segment}"), &samples, BUDGET, BUDGET);
    }
    report.note(
        "Shared input is the directory, user, host and clock every prompt reads once. \
         Toolchain segments share one path, timed for Rust.",
    );
    report.finish()
}
