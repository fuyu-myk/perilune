//! Whether logging out of this machine everywhere would end its sessions. systemd's logind
//! removes a user's runtime directory at their last logout unless they linger, and the
//! sessions' sockets live there when `XDG_RUNTIME_DIR` is set.

use std::path::Path;

use perilune_config::Paths;

const LINGER_DIR: &str = "/var/lib/systemd/linger";

/// True on Linux when the sessions' sockets sit in a runtime directory that the last
/// logout removes.
pub fn sessions_end_at_logout(paths: &Paths) -> bool {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok();
    cfg!(target_os = "linux")
        && removed_at_logout(
            &paths.run_dir,
            runtime.as_deref().map(Path::new),
            user.as_deref(),
            Path::new(LINGER_DIR),
        )
}

/// Without systemd's linger directory, or a user to look for in it, nothing says the
/// runtime directory goes.
fn removed_at_logout(
    run_dir: &Path,
    runtime: Option<&Path>,
    user: Option<&str>,
    linger: &Path,
) -> bool {
    let (Some(runtime), Some(user)) = (runtime, user) else {
        return false;
    };
    run_dir.starts_with(runtime)
        && linger.is_dir()
        && !user.contains('/')
        && !linger.join(user).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_under_the_runtime_directory_end_at_logout_unless_the_user_lingers() {
        let dir = tempfile::tempdir().unwrap();
        let linger = dir.path().join("linger");
        std::fs::create_dir_all(&linger).unwrap();
        let runtime = Path::new("/run/user/1000");
        let run_dir = runtime.join("perilune");
        assert!(removed_at_logout(
            &run_dir,
            Some(runtime),
            Some("me"),
            &linger
        ));

        std::fs::write(linger.join("me"), "").unwrap();
        assert!(!removed_at_logout(
            &run_dir,
            Some(runtime),
            Some("me"),
            &linger
        ));
    }

    #[test]
    fn elsewhere_or_without_systemd_nothing_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let linger = dir.path().join("linger");
        std::fs::create_dir_all(&linger).unwrap();
        let runtime = Path::new("/run/user/1000");
        let cache = Path::new("/home/me/.cache/perilune/run");
        assert!(!removed_at_logout(
            cache,
            Some(runtime),
            Some("me"),
            &linger
        ));
        assert!(!removed_at_logout(cache, None, Some("me"), &linger));
        let run_dir = runtime.join("perilune");
        assert!(!removed_at_logout(&run_dir, Some(runtime), None, &linger));
        let missing = dir.path().join("no-systemd");
        assert!(!removed_at_logout(
            &run_dir,
            Some(runtime),
            Some("me"),
            &missing
        ));
    }
}
