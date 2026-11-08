//! The toolchains a project uses, found by its files, and their versions, asked of each
//! tool. A project can steer which program answers, through a `rust-toolchain.toml` path
//! or a version manager's shim, so asking happens only in trusted repositories, in the
//! background.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use perilune_config::{PromptConfig, ToolchainSegment};

use crate::git::{find_program, run_with_timeout};

/// How long a cached version is shown before the tool is asked again.
pub const VERSION_TTL: Duration = Duration::from_secs(120);
const MAX_VERSION_LEN: usize = 32;
/// Folders are scanned this far for project files, so a huge one stays quick.
const MAX_SCANNED: usize = 4096;

/// Stops tools fetching or installing what a project names, and quiets first-run banners.
const QUIET: &[(&str, &str)] = &[
    ("RUSTUP_AUTO_INSTALL", "0"),
    ("GOTOOLCHAIN", "local"),
    ("DOTNET_NOLOGO", "1"),
    ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
    ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1"),
    ("DENO_NO_UPDATE_CHECK", "1"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Toolchain {
    Dotnet,
    Node,
    Rust,
    Python,
    Go,
    Java,
    Ruby,
    Php,
    Deno,
    Bun,
}

impl Toolchain {
    pub const ALL: [Toolchain; 10] = [
        Toolchain::Dotnet,
        Toolchain::Node,
        Toolchain::Rust,
        Toolchain::Python,
        Toolchain::Go,
        Toolchain::Java,
        Toolchain::Ruby,
        Toolchain::Php,
        Toolchain::Deno,
        Toolchain::Bun,
    ];

    /// Its settings in `[prompt.<name>]`.
    pub fn settings(self, config: &PromptConfig) -> &ToolchainSegment {
        match self {
            Toolchain::Dotnet => &config.dotnet,
            Toolchain::Node => &config.node,
            Toolchain::Rust => &config.rust,
            Toolchain::Python => &config.python,
            Toolchain::Go => &config.go,
            Toolchain::Java => &config.java,
            Toolchain::Ruby => &config.ruby,
            Toolchain::Php => &config.php,
            Toolchain::Deno => &config.deno,
            Toolchain::Bun => &config.bun,
        }
    }

    /// Its name in formats and config.toml.
    pub fn name(self) -> &'static str {
        match self {
            Toolchain::Dotnet => "dotnet",
            Toolchain::Node => "node",
            Toolchain::Rust => "rust",
            Toolchain::Python => "python",
            Toolchain::Go => "go",
            Toolchain::Java => "java",
            Toolchain::Ruby => "ruby",
            Toolchain::Php => "php",
            Toolchain::Deno => "deno",
            Toolchain::Bun => "bun",
        }
    }

    /// Whether a file of this name marks a project that uses the toolchain.
    fn marks(self, file: &str) -> bool {
        match self {
            Toolchain::Dotnet => {
                matches!(file, "global.json" | "Directory.Build.props")
                    || [".csproj", ".fsproj", ".vbproj", ".sln", ".slnx"]
                        .iter()
                        .any(|extension| file.ends_with(extension))
            }
            Toolchain::Node => matches!(file, "package.json" | ".nvmrc" | ".node-version"),
            Toolchain::Rust => {
                matches!(
                    file,
                    "Cargo.toml" | "rust-toolchain" | "rust-toolchain.toml"
                )
            }
            Toolchain::Python => matches!(
                file,
                "pyproject.toml"
                    | "setup.py"
                    | "setup.cfg"
                    | "requirements.txt"
                    | "Pipfile"
                    | ".python-version"
            ),
            Toolchain::Go => matches!(file, "go.mod" | "go.work"),
            Toolchain::Java => matches!(
                file,
                "pom.xml" | "build.gradle" | "build.gradle.kts" | ".java-version"
            ),
            Toolchain::Ruby => {
                matches!(file, "Gemfile" | ".ruby-version") || file.ends_with(".gemspec")
            }
            Toolchain::Php => matches!(file, "composer.json" | ".php-version"),
            Toolchain::Deno => matches!(file, "deno.json" | "deno.jsonc" | "deno.lock"),
            Toolchain::Bun => matches!(file, "bun.lock" | "bun.lockb" | "bunfig.toml"),
        }
    }

    /// The programs to try, in order, and what to ask them.
    fn asks(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Toolchain::Dotnet => (&["dotnet"], &["--version"]),
            Toolchain::Node => (&["node"], &["--version"]),
            Toolchain::Rust => (&["rustc"], &["--version"]),
            Toolchain::Python => (&["python3", "python"], &["--version"]),
            Toolchain::Go => (&["go"], &["version"]),
            Toolchain::Java => (&["java"], &["--version"]),
            Toolchain::Ruby => (&["ruby"], &["--version"]),
            Toolchain::Php => (&["php"], &["--version"]),
            Toolchain::Deno => (&["deno"], &["--version"]),
            Toolchain::Bun => (&["bun"], &["--version"]),
        }
    }

    /// macOS answers `java` with a stub that offers to install a JDK when none is, so it
    /// is asked only when one is.
    fn can_ask(self, program: &Path) -> bool {
        let stub = cfg!(target_os = "macos")
            && self == Toolchain::Java
            && program == Path::new("/usr/bin/java");
        !stub || jdk_installed()
    }

    /// The version in what the tool printed, if it looks like one.
    pub fn parse(self, output: &str) -> Option<String> {
        let mut words = output.split_whitespace();
        let raw = match self {
            Toolchain::Dotnet => words.next(),
            Toolchain::Node => words
                .next()
                .map(|word| word.strip_prefix('v').unwrap_or(word)),
            Toolchain::Rust
            | Toolchain::Python
            | Toolchain::Java
            | Toolchain::Php
            | Toolchain::Deno => words.nth(1),
            // Older rubies add a patch level, as in 2.6.10p210.
            Toolchain::Ruby => words
                .nth(1)
                .map(|word| word.split_once('p').map_or(word, |(version, _)| version)),
            Toolchain::Bun => words.next(),
            Toolchain::Go => words
                .nth(2)
                .map(|word| word.strip_prefix("go").unwrap_or(word)),
        }?;
        let plain = !raw.is_empty()
            && raw.len() <= MAX_VERSION_LEN
            && raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'));
        plain.then(|| raw.to_owned())
    }
}

fn jdk_installed() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::var_os("JAVA_HOME").is_some_and(|java| !java.is_empty())
        || [
            Some(PathBuf::from("/Library/Java/JavaVirtualMachines")),
            home.map(|home| home.join("Library/Java/JavaVirtualMachines")),
        ]
        .into_iter()
        .flatten()
        .any(|dir| std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()))
}

/// The nearest folder from `cwd` up to `root` holding each toolchain's files, in
/// [`Toolchain::ALL`] order. Nothing above `root` counts.
pub fn detect(cwd: &Path, root: &Path) -> Vec<(Toolchain, PathBuf)> {
    let mut found: Vec<(Toolchain, PathBuf)> = Vec::new();
    for dir in cwd.ancestors().take_while(|dir| dir.starts_with(root)) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let names: Vec<String> = entries
            .take(MAX_SCANNED)
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        for tool in Toolchain::ALL {
            let known = found.iter().any(|(seen, _)| *seen == tool);
            if !known && names.iter().any(|name| tool.marks(name)) {
                found.push((tool, dir.to_path_buf()));
            }
        }
    }
    found.sort_by_key(|(tool, _)| *tool);
    found
}

/// What a version is asked of: a toolchain's program, run in its project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionKey {
    pub tool: Toolchain,
    pub project: PathBuf,
    pub program: PathBuf,
}

impl VersionKey {
    /// The program `path` gives for `tool`, from its absolute entries only.
    pub fn locate(tool: Toolchain, project: &Path, path: Option<&OsStr>) -> Option<Self> {
        let (names, _) = tool.asks();
        let program = names.iter().find_map(|name| find_program(path, name))?;
        if !tool.can_ask(&program) {
            return None;
        }
        Some(Self {
            tool,
            project: project.to_path_buf(),
            program,
        })
    }

    /// Names the cache entry: another project or another program is another version.
    pub(crate) fn id(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.tool.name(),
            self.project.to_string_lossy(),
            self.program.to_string_lossy()
        )
    }
}

/// Asks the program for its version, stopping it after `timeout`. Blocking; `None` when
/// it fails, takes too long or prints nothing that looks like a version.
pub fn ask(key: &VersionKey, timeout: Duration) -> Option<String> {
    let (_, args) = key.tool.asks();
    let mut command = Command::new(&key.program);
    command
        .args(args)
        .current_dir(&key.project)
        .envs(QUIET.iter().copied());
    let output = run_with_timeout(command, timeout).ok()?;
    key.tool.parse(&String::from_utf8_lossy(&output))
}
