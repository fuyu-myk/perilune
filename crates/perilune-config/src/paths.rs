use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("HOME is not set, so Perilune cannot locate its directories")]
    NoHome,
    #[error(
        "{path} must be a directory owned by you with mode 0700 ({reason}); fix it with: chmod 700 {path}"
    )]
    Insecure { path: String, reason: String },
    #[error("{path}: {source}")]
    Io { path: String, source: io::Error },
    #[error(
        "session sockets in {dir} would be {length} bytes long, over the {max}-byte limit for socket paths; set PERILUNE_RUNTIME_DIR to a shorter directory"
    )]
    SocketPathTooLong {
        dir: String,
        length: usize,
        max: usize,
    },
}

/// The longest path a Unix socket can be bound at.
const SOCKET_PATH_MAX: usize = if cfg!(target_os = "macos") { 103 } else { 107 };
/// A session id is eight characters.
const SAMPLE_SESSION_ID: &str = "xxxxxxxx";

/// Where Perilune keeps its files. Each location can be overridden for tests and sandboxes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub run_dir: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self, PathError> {
        Self::from_lookup(|key| {
            env::var_os(key)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<PathBuf>) -> Result<Self, PathError> {
        let home = lookup("HOME").ok_or(PathError::NoHome)?;
        let config_dir = lookup("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("perilune");
        let config_file =
            lookup("PERILUNE_CONFIG").unwrap_or_else(|| config_dir.join("config.toml"));
        let platform = PlatformDirs::new(&home, &lookup);
        Ok(Self {
            config_dir,
            config_file,
            data_dir: lookup("PERILUNE_DATA_DIR").unwrap_or(platform.data),
            cache_dir: lookup("PERILUNE_CACHE_DIR").unwrap_or(platform.cache),
            run_dir: lookup("PERILUNE_RUNTIME_DIR").unwrap_or(platform.run),
        })
    }

    /// Overrides that make a child process resolve exactly these locations.
    pub fn env_overrides(&self) -> [(&'static str, &Path); 4] {
        [
            ("PERILUNE_CONFIG", &self.config_file),
            ("PERILUNE_DATA_DIR", &self.data_dir),
            ("PERILUNE_CACHE_DIR", &self.cache_dir),
            ("PERILUNE_RUNTIME_DIR", &self.run_dir),
        ]
    }

    pub fn socket_path(&self, id: &str) -> PathBuf {
        self.run_dir.join(format!("{id}.sock"))
    }

    pub fn env_path(&self, id: &str) -> PathBuf {
        self.run_dir.join(format!("{id}.env"))
    }

    pub fn host_log_path(&self, id: &str) -> PathBuf {
        self.run_dir.join(format!("{id}.log"))
    }

    /// What the agent in a session is doing, while one runs there.
    pub fn agent_status_path(&self, id: &str) -> PathBuf {
        self.run_dir.join(format!("{id}.agent"))
    }

    /// Agents that have finished, one JSON object per line.
    pub fn agent_history_path(&self) -> PathBuf {
        self.data_dir.join("agents.jsonl")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    /// Named layouts, one TOML file each.
    pub fn layouts_dir(&self) -> PathBuf {
        self.config_dir.join("layouts")
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.data_dir.join("plugins")
    }

    pub fn layout_file(&self) -> PathBuf {
        self.data_dir.join("layout.json")
    }

    pub fn history_db(&self) -> PathBuf {
        self.data_dir.join("history.sqlite")
    }

    pub fn trust_file(&self) -> PathBuf {
        self.data_dir.join("trust.toml")
    }

    pub fn shell_integration_dir(&self) -> PathBuf {
        self.data_dir.join("shell")
    }

    /// Where the app leaves a folder for a shell to change into, by the shell's process id.
    pub fn cd_requests_dir(&self) -> PathBuf {
        self.run_dir.join("cd")
    }

    /// The sessions directory, created or verified as private before use.
    pub fn private_run_dir(&self) -> Result<&Path, PathError> {
        self.check_socket_length()?;
        ensure_private_dir(&self.run_dir)?;
        Ok(&self.run_dir)
    }

    /// Whether session sockets fit the length the OS allows for a socket path.
    pub fn check_socket_length(&self) -> Result<(), PathError> {
        let length = self
            .socket_path(SAMPLE_SESSION_ID)
            .as_os_str()
            .as_encoded_bytes()
            .len();
        if length > SOCKET_PATH_MAX {
            return Err(PathError::SocketPathTooLong {
                dir: self.run_dir.display().to_string(),
                length,
                max: SOCKET_PATH_MAX,
            });
        }
        Ok(())
    }

    pub fn private_data_dir(&self) -> Result<&Path, PathError> {
        ensure_private_dir(&self.data_dir)?;
        Ok(&self.data_dir)
    }

    pub fn private_cache_dir(&self) -> Result<&Path, PathError> {
        ensure_private_dir(&self.cache_dir)?;
        Ok(&self.cache_dir)
    }
}

struct PlatformDirs {
    data: PathBuf,
    cache: PathBuf,
    run: PathBuf,
}

impl PlatformDirs {
    #[cfg(target_os = "macos")]
    fn new(home: &Path, _lookup: &impl Fn(&str) -> Option<PathBuf>) -> Self {
        let support = home.join("Library/Application Support/Perilune");
        Self {
            run: support.join("run"),
            data: support,
            cache: home.join("Library/Caches/Perilune"),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn new(home: &Path, lookup: &impl Fn(&str) -> Option<PathBuf>) -> Self {
        let cache = lookup("XDG_CACHE_HOME")
            .unwrap_or_else(|| home.join(".cache"))
            .join("perilune");
        let run = lookup("XDG_RUNTIME_DIR")
            .map(|dir| dir.join("perilune"))
            .unwrap_or_else(|| cache.join("run"));
        Self {
            data: lookup("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join("perilune"),
            cache,
            run,
        }
    }
}

/// Creates `dir` (and any missing parents) with mode 0700, then refuses to continue unless
/// it is a real directory owned by the current user that nobody else can enter.
pub fn ensure_private_dir(dir: &Path) -> Result<(), PathError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|source| PathError::Io {
            path: dir.display().to_string(),
            source,
        })?;
    verify_private(dir, true)
}

/// Verifies that a file holding private state is owned by us and not writable by others.
pub fn verify_private_file(file: &Path) -> Result<(), PathError> {
    verify_private(file, false)
}

fn verify_private(path: &Path, directory: bool) -> Result<(), PathError> {
    let insecure = |reason: &str| PathError::Insecure {
        path: path.display().to_string(),
        reason: reason.to_owned(),
    };
    let meta = fs::symlink_metadata(path).map_err(|source| PathError::Io {
        path: path.display().to_string(),
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(insecure("it is a symlink"));
    }
    if directory != meta.is_dir() {
        return Err(insecure(if directory {
            "it is not a directory"
        } else {
            "it is a directory"
        }));
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(insecure("it is owned by another user"));
    }
    let mode = meta.permissions().mode() & 0o777;
    let allowed = if directory {
        mode == 0o700
    } else {
        mode & 0o077 == 0
    };
    if !allowed {
        return Err(insecure(&format!("its mode is {mode:o}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup_with(home: &Path) -> impl Fn(&str) -> Option<PathBuf> + '_ {
        move |key| (key == "HOME").then(|| home.to_path_buf())
    }

    #[test]
    fn a_runtime_dir_too_long_for_a_socket_is_refused_before_it_is_made() {
        let long = Path::new("/nonexistent").join("x".repeat(100));
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(PathBuf::from("/home/u")),
            "PERILUNE_RUNTIME_DIR" => Some(long.clone()),
            _ => None,
        })
        .unwrap();
        let err = paths.private_run_dir().unwrap_err();
        assert!(matches!(err, PathError::SocketPathTooLong { .. }), "{err}");
        assert!(err.to_string().contains("PERILUNE_RUNTIME_DIR"), "{err}");
        let short = Paths::from_lookup(lookup_with(Path::new("/home/u"))).unwrap();
        assert!(short.check_socket_length().is_ok());
    }

    #[test]
    fn config_lives_under_dot_config_by_default() {
        let paths = Paths::from_lookup(lookup_with(Path::new("/home/u"))).unwrap();
        assert_eq!(
            paths.config_file,
            Path::new("/home/u/.config/perilune/config.toml")
        );
    }

    #[test]
    fn overrides_win() {
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some("/home/u".into()),
            "PERILUNE_CONFIG" => Some("/tmp/c.toml".into()),
            "PERILUNE_RUNTIME_DIR" => Some("/tmp/run".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(paths.config_file, Path::new("/tmp/c.toml"));
        assert_eq!(
            paths.socket_path("abcdefgh"),
            Path::new("/tmp/run/abcdefgh.sock")
        );
    }

    #[test]
    fn missing_home_is_an_error() {
        assert!(matches!(
            Paths::from_lookup(|_| None),
            Err(PathError::NoHome)
        ));
    }

    #[test]
    fn private_dir_is_created_with_0700() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/b/run");
        ensure_private_dir(&dir).unwrap();
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn missing_parents_are_private_too() {
        let root = tempfile::tempdir().unwrap();
        ensure_private_dir(&root.path().join("data/shell")).unwrap();
        let mode = fs::metadata(root.path().join("data"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        ensure_private_dir(&root.path().join("data")).unwrap();
    }

    #[test]
    fn loose_dir_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("run");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            ensure_private_dir(&dir),
            Err(PathError::Insecure { .. })
        ));
    }

    #[test]
    fn symlinked_dir_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        ensure_private_dir(&real).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(matches!(
            ensure_private_dir(&link),
            Err(PathError::Insecure { .. })
        ));
    }

    #[test]
    fn group_writable_file_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("trust.toml");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o620)).unwrap();
        assert!(matches!(
            verify_private_file(&file),
            Err(PathError::Insecure { .. })
        ));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        verify_private_file(&file).unwrap();
    }
}
