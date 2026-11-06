//! Installed package counts, read from each manager's own directories without running it.

use std::fs;
use std::path::Path;

pub(super) fn macos(root: &Path) -> Vec<(&'static str, usize)> {
    let both = |relative: &str| {
        count_dirs(&root.join("opt/homebrew").join(relative))
            + count_dirs(&root.join("usr/local").join(relative))
    };
    vec![
        ("brew", both("Cellar")),
        ("brew-cask", both("Caskroom")),
        (
            "macports",
            count_dirs(&root.join("opt/local/var/macports/software")),
        ),
    ]
}

pub(super) fn linux(root: &Path) -> Vec<(&'static str, usize)> {
    vec![
        (
            "dpkg",
            count_files_ending(&root.join("var/lib/dpkg/info"), ".list"),
        ),
        ("pacman", count_dirs(&root.join("var/lib/pacman/local"))),
        ("flatpak", count_dirs(&root.join("var/lib/flatpak/app"))),
        (
            "brew",
            count_dirs(&root.join("home/linuxbrew/.linuxbrew/Cellar")),
        ),
    ]
}

/// Visible subdirectories; a directory that cannot be read counts as empty.
fn count_dirs(dir: &Path) -> usize {
    visible_entries(dir)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .count()
}

fn count_files_ending(dir: &Path, suffix: &str) -> usize {
    visible_entries(dir)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(suffix))
        .count()
}

fn visible_entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(root: &Path, parent: &str, names: &[&str]) {
        for name in names {
            fs::create_dir_all(root.join(parent).join(name)).unwrap();
        }
    }

    #[test]
    fn homebrew_counts_both_prefixes_and_macports_its_registry() {
        let root = tempfile::tempdir().unwrap();
        dirs(
            root.path(),
            "opt/homebrew/Cellar",
            &["fish", "git", ".keepme"],
        );
        dirs(root.path(), "usr/local/Cellar", &["wget"]);
        dirs(root.path(), "opt/homebrew/Caskroom", &["firefox"]);
        dirs(root.path(), "opt/local/var/macports/software", &["gmake"]);
        fs::write(root.path().join("opt/homebrew/Cellar/stray-file"), "").unwrap();
        assert_eq!(
            macos(root.path()),
            [("brew", 3), ("brew-cask", 1), ("macports", 1)]
        );
    }

    #[test]
    fn linux_managers_are_counted_from_their_databases() {
        let root = tempfile::tempdir().unwrap();
        let info = root.path().join("var/lib/dpkg/info");
        fs::create_dir_all(&info).unwrap();
        for name in ["bash.list", "bash.md5sums", "coreutils.list"] {
            fs::write(info.join(name), "").unwrap();
        }
        dirs(root.path(), "var/lib/pacman/local", &["glibc-2.40-1"]);
        fs::write(
            root.path().join("var/lib/pacman/local/ALPM_DB_VERSION"),
            "9",
        )
        .unwrap();
        assert_eq!(
            linux(root.path()),
            [("dpkg", 2), ("pacman", 1), ("flatpak", 0), ("brew", 0)]
        );
    }

    #[test]
    fn missing_directories_count_nothing() {
        let root = tempfile::tempdir().unwrap();
        assert!(macos(root.path()).iter().all(|(_, count)| *count == 0));
    }
}
