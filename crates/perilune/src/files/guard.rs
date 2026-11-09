//! Keeps the sidebar's riskier actions deliberate. The trash leaves alone the folders
//! the system and other people live in and asks harder outside your home folder, and
//! opening something that runs as a program is asked first.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// What `open` runs or installs rather than shows: apps, installers, Automator
/// workflows, Java archives, and scripts Terminal runs.
const PROGRAM_EXTENSIONS: &[&str] = &[
    "app", "pkg", "mpkg", "workflow", "jar", "command", "tool", "terminal",
];

/// What moving paths to the trash needs first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashCheck {
    /// The path, as shown, that the sidebar never trashes.
    Refused(PathBuf),
    Ask {
        outside_home: bool,
    },
}

/// Blocking: resolves each path's folder, so a link cannot hide where it really is.
pub fn check_trash(paths: &[PathBuf], home: Option<&Path>) -> TrashCheck {
    // The home folder as given and as it really is, since shown paths may use either.
    let homes: Vec<PathBuf> = home
        .into_iter()
        .flat_map(|home| [Some(home.to_path_buf()), std::fs::canonicalize(home).ok()])
        .flatten()
        .collect();
    let mut outside_home = false;
    for path in paths {
        let real = real_path(path);
        if refused(path, &homes) || refused(&real, &homes) {
            return TrashCheck::Refused(path.clone());
        }
        outside_home |= !homes
            .iter()
            .any(|home| real.starts_with(home) && real != *home);
    }
    TrashCheck::Ask { outside_home }
}

/// Where trashing `path` acts: its folder resolved and its own name kept, since a link
/// is trashed itself rather than what it leads to. As shown when the folder is gone.
fn real_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

/// The root and the folders right under it, a home folder and those above it, and the
/// home folders beside it.
fn refused(path: &Path, homes: &[PathBuf]) -> bool {
    let Some(parent) = path.parent() else {
        return true;
    };
    parent.parent().is_none()
        || homes
            .iter()
            .any(|home| home.starts_with(path) || home.parent() == Some(parent))
}

/// Blocking: the paths `open` would run or install rather than show.
pub fn programs(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().filter(|path| runs(path)).cloned().collect()
}

fn runs(path: &Path) -> bool {
    let named = path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        PROGRAM_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    });
    // Following links, as `open` does; an executable file opens in Terminal and runs.
    named
        || std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    fn ask(outside_home: bool) -> TrashCheck {
        TrashCheck::Ask { outside_home }
    }

    #[test]
    fn system_folders_homes_and_those_above_are_refused() {
        let home = Path::new("/Users/me");
        for path in [
            "/",
            "/Applications",
            "/Users",
            "/Users/me",
            "/Users/other",
            "/etc",
        ] {
            assert_eq!(
                check_trash(&[PathBuf::from(path)], Some(home)),
                TrashCheck::Refused(PathBuf::from(path)),
                "{path}"
            );
        }
        for path in ["/opt/homebrew", "/Volumes/Drive/work", "/Users/me/project"] {
            assert!(
                matches!(
                    check_trash(&[PathBuf::from(path)], Some(home)),
                    TrashCheck::Ask { .. }
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn outside_the_home_folder_asks_harder() {
        let root = tempfile::tempdir().expect("temp dir");
        let home = root.path().join("home");
        let away = root.path().join("away");
        fs::create_dir_all(&home).expect("home");
        fs::create_dir_all(&away).expect("away");
        let mine = home.join("notes.txt");
        let theirs = away.join("notes.txt");
        assert_eq!(
            check_trash(std::slice::from_ref(&mine), Some(&home)),
            ask(false)
        );
        assert_eq!(
            check_trash(std::slice::from_ref(&theirs), Some(&home)),
            ask(true)
        );
        assert_eq!(check_trash(&[mine, theirs], Some(&home)), ask(true));
        assert_eq!(
            check_trash(&[home.join("gone.txt")], None),
            ask(true),
            "with no home folder everything is outside it"
        );
    }

    #[test]
    fn a_linked_folder_is_judged_by_where_it_leads() {
        let root = tempfile::tempdir().expect("temp dir");
        let home = root.path().join("home");
        let away = root.path().join("away");
        fs::create_dir_all(&home).expect("home");
        fs::create_dir_all(&away).expect("away");
        symlink("/", home.join("disk")).expect("link to /");
        symlink(&away, home.join("elsewhere")).expect("link away");
        let system = home.join("disk/Applications");
        assert_eq!(
            check_trash(std::slice::from_ref(&system), Some(&home)),
            TrashCheck::Refused(system)
        );
        assert_eq!(
            check_trash(&[home.join("elsewhere/notes.txt")], Some(&home)),
            ask(true)
        );
        assert_eq!(
            check_trash(&[home.join("disk")], Some(&home)),
            ask(false),
            "a link is trashed itself, not what it leads to"
        );
    }

    #[test]
    fn apps_installers_scripts_and_executables_run_when_opened() {
        let root = tempfile::tempdir().expect("temp dir");
        let at = |name: &str| root.path().join(name);
        fs::create_dir_all(at("Tool.app")).expect("app");
        fs::write(at("setup.command"), "").expect("script");
        fs::write(at("Installer.PKG"), "").expect("installer");
        fs::write(at("build"), "").expect("binary");
        fs::set_permissions(at("build"), fs::Permissions::from_mode(0o755)).expect("mode");
        fs::write(at("notes.txt"), "").expect("notes");
        fs::create_dir_all(at("folder")).expect("folder");
        fs::set_permissions(at("folder"), fs::Permissions::from_mode(0o755)).expect("mode");
        let all: Vec<PathBuf> = [
            "Tool.app",
            "setup.command",
            "Installer.PKG",
            "build",
            "notes.txt",
            "folder",
        ]
        .map(at)
        .into();
        assert_eq!(
            programs(&all),
            ["Tool.app", "setup.command", "Installer.PKG", "build"].map(at)
        );
    }
}
