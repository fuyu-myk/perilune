use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use perilune_config::{PromptBlocks, PromptConfig, Roles};
use perilune_prompt::{
    ColorMode, NoPlugins, PromptCache, PromptInput, Toolchain, VERSION_TTL, VersionKey, ask,
    detect, render, validate_format,
};

fn touch(path: PathBuf) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
}

/// A program at `dir/name` running `body` as a shell script.
fn program(dir: &Path, name: &str, body: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn the_nearest_project_files_up_to_the_repository_win() {
    let outside = tempfile::tempdir().unwrap();
    let root = outside.path().join("repo");
    let sub = root.join("sub");
    let cwd = sub.join("deeper");
    fs::create_dir_all(&cwd).unwrap();
    touch(outside.path().join("go.mod"));
    touch(root.join("Cargo.toml"));
    touch(root.join("package.json"));
    touch(root.join("App.csproj"));
    touch(sub.join("pyproject.toml"));
    touch(sub.join("rust-toolchain.toml"));
    assert_eq!(
        detect(&cwd, &root),
        [
            (Toolchain::Dotnet, root.clone()),
            (Toolchain::Node, root.clone()),
            (Toolchain::Rust, sub.clone()),
            (Toolchain::Python, sub.clone()),
        ],
        "go.mod above the repository is not its own"
    );
    assert!(
        detect(outside.path(), &root).is_empty(),
        "outside the repository"
    );
}

#[test]
fn java_ruby_php_deno_and_bun_projects_are_found_by_their_files() {
    for (file, tool) in [
        ("pom.xml", Toolchain::Java),
        ("build.gradle.kts", Toolchain::Java),
        ("Gemfile", Toolchain::Ruby),
        ("app.gemspec", Toolchain::Ruby),
        ("composer.json", Toolchain::Php),
        ("deno.json", Toolchain::Deno),
        ("bun.lock", Toolchain::Bun),
    ] {
        let project = tempfile::tempdir().unwrap();
        touch(project.path().join(file));
        let root = project.path();
        assert_eq!(detect(root, root), [(tool, root.to_path_buf())], "{file}");
    }
}

#[test]
fn versions_are_read_from_what_each_tool_prints() {
    let cases = [
        (Toolchain::Dotnet, "8.0.100\n", Some("8.0.100")),
        (Toolchain::Node, "v20.11.0\n", Some("20.11.0")),
        (
            Toolchain::Rust,
            "rustc 1.90.0 (1159e78c4 2025-09-14)\n",
            Some("1.90.0"),
        ),
        (Toolchain::Python, "Python 3.12.1\n", Some("3.12.1")),
        (
            Toolchain::Go,
            "go version go1.22.0 darwin/arm64\n",
            Some("1.22.0"),
        ),
        (
            Toolchain::Java,
            "openjdk 21.0.2 2024-01-16\nOpenJDK Runtime Environment\n",
            Some("21.0.2"),
        ),
        (
            Toolchain::Ruby,
            "ruby 3.3.0 (2023-12-25 revision 5124f9ac75) [arm64-darwin23]\n",
            Some("3.3.0"),
        ),
        (
            Toolchain::Ruby,
            "ruby 2.6.10p210 (2022-04-12 revision 67958)\n",
            Some("2.6.10"),
        ),
        (
            Toolchain::Php,
            "PHP 8.3.1 (cli) (built: Dec 20 2023 12:00:00) (NTS)\n",
            Some("8.3.1"),
        ),
        (
            Toolchain::Deno,
            "deno 2.1.4 (stable, release, aarch64-apple-darwin)\nv8 13.0\n",
            Some("2.1.4"),
        ),
        (Toolchain::Bun, "1.1.38\n", Some("1.1.38")),
        (Toolchain::Node, "\x1b[31mv1.0\n", None),
        (Toolchain::Dotnet, "", None),
        (Toolchain::Dotnet, &"9".repeat(40), None),
        (Toolchain::Rust, "rustc\n", None),
    ];
    for (tool, output, expected) in cases {
        assert_eq!(
            tool.parse(output).as_deref(),
            expected,
            "{tool:?} {output:?}"
        );
    }
}

#[test]
fn a_program_is_asked_in_its_project_from_an_absolute_path_entry() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let bin = dir.path().join("bin");
    let record = dir.path().join("record");
    program(
        &bin,
        "rustc",
        &format!(
            "echo \"$(pwd -P)|$RUSTUP_AUTO_INSTALL\" > '{}'\necho 'rustc 9.9.9 (abc 2025-01-01)'",
            record.display()
        ),
    );
    let path: OsString = format!("relative/bin::{}", bin.display()).into();
    let key = VersionKey::locate(Toolchain::Rust, &project, Some(&path)).expect("found");
    assert_eq!(key.program, bin.join("rustc"));
    assert_eq!(ask(&key, Duration::from_secs(5)).as_deref(), Some("9.9.9"));
    let seen = fs::read_to_string(record).unwrap();
    let real = fs::canonicalize(&project).unwrap();
    assert_eq!(seen.trim(), format!("{}|0", real.display()));

    let relative_only: OsString = "relative/bin:.".into();
    assert_eq!(
        VersionKey::locate(Toolchain::Rust, &project, Some(&relative_only)),
        None
    );
}

#[test]
fn python_falls_back_to_python_and_slow_tools_are_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    program(&bin, "python", "echo 'Python 3.11.4'");
    program(&bin, "go", "sleep 5; echo 'go version go1.0 x'");
    let path: OsString = bin.clone().into();
    let python = VersionKey::locate(Toolchain::Python, dir.path(), Some(&path)).unwrap();
    assert_eq!(python.program, bin.join("python"));
    assert_eq!(
        ask(&python, Duration::from_secs(5)).as_deref(),
        Some("3.11.4")
    );
    let go = VersionKey::locate(Toolchain::Go, dir.path(), Some(&path)).unwrap();
    let started = Instant::now();
    assert_eq!(ask(&go, Duration::from_millis(200)), None);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn versions_are_cached_per_project_and_program_and_go_stale() {
    let dir = tempfile::tempdir().unwrap();
    let cache = PromptCache::new(dir.path().join("prompt"));
    let key = VersionKey {
        tool: Toolchain::Node,
        project: PathBuf::from("/Users/me/site"),
        program: PathBuf::from("/opt/homebrew/bin/node"),
    };
    assert_eq!(cache.load_version(&key), None);
    cache.store_version(&key, "20.11.0").unwrap();
    let cached = cache.load_version(&key).unwrap();
    assert_eq!(cached.version, "20.11.0");
    assert!(!cached.stale(SystemTime::now()));
    assert!(cached.stale(SystemTime::now() + VERSION_TTL + Duration::from_secs(1)));
    let other = VersionKey {
        program: PathBuf::from("/Users/me/.nvm/versions/node/v18/bin/node"),
        ..key.clone()
    };
    assert_eq!(
        cache.load_version(&other),
        None,
        "another node is another entry"
    );
}

fn render_line(format: &str, toolchains: Vec<(Toolchain, String)>, blocks: PromptBlocks) -> String {
    let input = PromptInput {
        cwd: PathBuf::from("/Users/me/site"),
        home: Some(PathBuf::from("/Users/me")),
        pipestatus: vec![0],
        toolchains,
        ..PromptInput::default()
    };
    let config = PromptConfig {
        format: format.into(),
        right_format: String::new(),
        blocks,
        ..PromptConfig::default()
    };
    let roles = Roles::default();
    let rendered = render(
        &input,
        &config,
        &roles,
        None,
        &NoPlugins,
        ColorMode::TrueColor,
    );
    rendered.left.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn versions_show_with_their_symbol_and_hide_when_unknown() {
    validate_format("$dotnet $node $rust $python $go").expect("every toolchain is a segment");
    let line = render_line(
        "$rust $node $go",
        vec![
            (Toolchain::Rust, "1.90.0".into()),
            (Toolchain::Node, String::new()),
        ],
        PromptBlocks::Off,
    );
    assert_eq!(line, "\x1b[31mrust 1.90.0\x1b[0m");
}

#[test]
fn a_toolchain_block_takes_its_color() {
    let line = render_line(
        "$python",
        vec![(Toolchain::Python, "3.12.1".into())],
        PromptBlocks::Powerline,
    );
    assert!(line.contains("\x1b[43mpy 3.12.1"), "{line:?}");
    assert!(line.ends_with("\x1b[33m\u{e0b0}\x1b[0m"), "{line:?}");
}
