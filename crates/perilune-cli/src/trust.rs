//! Trust decisions shared by the prompt and other helpers.

use std::path::Path;

use perilune_config::{Config, Paths};
use perilune_prompt::Repo;

/// Full git status runs only in repositories the user trusts and owns.
pub fn repo_trusted(_paths: &Paths, config: &Config, repo: &Repo) -> bool {
    repo.owned_by_us && under_trusted_root(&repo.root, &config.trust.trusted_roots)
}

pub fn untrusted_local_config(_paths: &Paths, _cwd: &Path) -> bool {
    false
}

fn under_trusted_root(path: &Path, roots: &[std::path::PathBuf]) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    roots
        .iter()
        .filter_map(|root| expand_home(root).canonicalize().ok())
        .any(|root| path.starts_with(root))
}

fn expand_home(path: &Path) -> std::path::PathBuf {
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => Path::new(&home).join(rest),
        _ => path.to_path_buf(),
    }
}
