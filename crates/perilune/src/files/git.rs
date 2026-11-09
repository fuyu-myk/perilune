//! Git badges for the files sidebar. Only repositories you own and trust are asked,
//! with the prompt's locked-down `git status`; a folder shows its most pressing change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use perilune_config::{Paths, TrustConfig};
use perilune_prompt::git::{FileChange, file_changes};

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitView {
    /// The repository's top folder.
    pub top: PathBuf,
    files: HashMap<PathBuf, FileChange>,
    /// Untracked folders git reports whole; everything inside is untracked too.
    untracked: Vec<PathBuf>,
    folders: HashMap<PathBuf, FileChange>,
}

impl GitView {
    pub fn new(top: PathBuf, changes: Vec<(PathBuf, FileChange)>) -> Self {
        let mut view = Self {
            top,
            ..Self::default()
        };
        for (relative, change) in changes {
            let whole_folder = relative.as_os_str().to_string_lossy().ends_with('/');
            let path = view.top.join(&relative);
            if whole_folder {
                view.untracked.push(path.clone());
            } else {
                view.files.insert(path.clone(), change);
            }
            let start = if whole_folder {
                Some(path.as_path())
            } else {
                path.parent()
            };
            for folder in start.into_iter().flat_map(Path::ancestors) {
                if !folder.starts_with(&view.top) || folder == view.top {
                    break;
                }
                let strongest = view.folders.entry(folder.to_path_buf()).or_insert(change);
                *strongest = (*strongest).max(change);
            }
        }
        view
    }

    pub fn file(&self, path: &Path) -> Option<FileChange> {
        self.files
            .get(path)
            .copied()
            .or_else(|| self.inside_untracked(path))
    }

    pub fn folder(&self, path: &Path) -> Option<FileChange> {
        self.folders
            .get(path)
            .copied()
            .or_else(|| self.inside_untracked(path))
    }

    fn inside_untracked(&self, path: &Path) -> Option<FileChange> {
        self.untracked
            .iter()
            .any(|folder| path.starts_with(folder))
            .then_some(FileChange::Untracked)
    }
}

/// The badges for the repository around `root`, or `None` outside one, in one you do
/// not own or have not trusted, or when git fails. Blocking; run it off the main thread.
pub fn status(paths: &Paths, trust: &TrustConfig, root: &Path) -> Option<GitView> {
    let repo = perilune_prompt::find_repo(root)?;
    let trusted = repo.owned_by_us
        && perilune_trust::TrustStore::load(paths)
            .is_ok_and(|store| store.repo_trusted(&repo.root, trust));
    if !trusted {
        return None;
    }
    match file_changes(&repo, TIMEOUT) {
        Ok(changes) => Some(GitView::new(repo.root, changes)),
        Err(err) => {
            eprintln!("perilune: no git badges for {}: {err}", repo.root.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_show_their_strongest_change_and_untracked_folders_cover_their_contents() {
        let top = PathBuf::from("/repo");
        let view = GitView::new(
            top.clone(),
            vec![
                (PathBuf::from("src/a/new.rs"), FileChange::Added),
                (PathBuf::from("src/b.rs"), FileChange::Modified),
                (PathBuf::from("docs/"), FileChange::Untracked),
            ],
        );
        assert_eq!(view.file(&top.join("src/b.rs")), Some(FileChange::Modified));
        assert_eq!(view.folder(&top.join("src")), Some(FileChange::Modified));
        assert_eq!(view.folder(&top.join("src/a")), Some(FileChange::Added));
        assert_eq!(view.folder(&top.join("docs")), Some(FileChange::Untracked));
        assert_eq!(
            view.file(&top.join("docs/plan.md")),
            Some(FileChange::Untracked)
        );
        assert_eq!(view.file(&top.join("README.md")), None);
        assert_eq!(view.folder(&top), None, "the top is never a row");
    }
}
