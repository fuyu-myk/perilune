//! The themes Settings offers: the built-in ones and those the user added.

/// The built-in themes, then the user's own by file name, each once.
pub fn names(themes_dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = perilune_config::BUILTIN_THEMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let mut own: Vec<String> = std::fs::read_dir(themes_dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".toml")?;
            let plain = !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            plain.then(|| id.to_owned())
        })
        .filter(|id| !names.contains(id))
        .collect();
    own.sort();
    names.extend(own);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_own_themes_follow_the_built_in_ones() {
        let dir = tempfile::tempdir().expect("a temp dir");
        for file in [
            "night-owl.toml",
            "tokyo-night.toml",
            "notes.txt",
            "bad name.toml",
        ] {
            std::fs::write(dir.path().join(file), "").expect("a file");
        }
        let found = names(dir.path());
        assert_eq!(found.last().map(String::as_str), Some("night-owl"));
        assert_eq!(
            found.iter().filter(|name| *name == "tokyo-night").count(),
            1
        );
        assert!(
            !found
                .iter()
                .any(|name| name.contains(' ') || name == "notes")
        );
        assert_eq!(
            names(&dir.path().join("missing")).len(),
            perilune_config::BUILTIN_THEMES.len()
        );
    }
}
