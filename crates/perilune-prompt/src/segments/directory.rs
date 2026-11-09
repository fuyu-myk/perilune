use std::path::{Component, Path};

use perilune_config::{DirectorySegment, Roles};
use perilune_safety::text::strip;

use crate::color::StyledText;
use crate::input::PromptInput;

const ELLIPSIS: &str = "…/";

/// A path split into what always shows (`~`, `/`) and the components truncation may cut.
struct View {
    anchor: Option<String>,
    components: Vec<String>,
}

pub(super) fn render(
    input: &PromptInput,
    config: &DirectorySegment,
    roles: &Roles,
    keep_override: Option<usize>,
) -> Vec<StyledText> {
    if input.cwd.as_os_str().is_empty() {
        return Vec::new();
    }
    let view = view(input, config);
    let keep = keep_override.unwrap_or(config.truncate);
    let shown = format!("{}{}", config.symbol, view.display(keep));
    let mut pieces = vec![StyledText::new(shown, roles.path)];
    if input.read_only && !config.read_only_symbol.is_empty() {
        pieces.push(StyledText::new(&config.read_only_symbol, roles.warning));
    }
    pieces
}

/// How many components truncation can choose from.
pub(crate) fn directory_depth(input: &PromptInput, config: &DirectorySegment) -> usize {
    view(input, config).components.len()
}

impl View {
    fn display(&self, keep: usize) -> String {
        if keep > 0 && self.components.len() > keep {
            let tail = &self.components[self.components.len() - keep..];
            return format!("{ELLIPSIS}{}", tail.join("/"));
        }
        let joined = self.components.join("/");
        match self.anchor.as_deref() {
            None => joined,
            Some("/") => format!("/{joined}"),
            Some(anchor) if joined.is_empty() => anchor.to_owned(),
            Some(anchor) => format!("{anchor}/{joined}"),
        }
    }
}

fn view(input: &PromptInput, config: &DirectorySegment) -> View {
    let cwd = input.cwd.as_path();
    if config.repo_relative
        && let Some(root) = &input.repo_root
        && let (Ok(inside), Some(name)) = (cwd.strip_prefix(root), root.file_name())
    {
        let mut components = vec![strip(&name.to_string_lossy())];
        components.extend(names(inside));
        return View {
            anchor: None,
            components,
        };
    }
    if let Some(home) = &input.home
        && !config.home_symbol.is_empty()
        && let Ok(inside) = cwd.strip_prefix(home)
    {
        return View {
            anchor: Some(config.home_symbol.clone()),
            components: names(inside).collect(),
        };
    }
    View {
        anchor: cwd.has_root().then(|| "/".to_owned()),
        components: names(cwd).collect(),
    }
}

fn names(path: &Path) -> impl Iterator<Item = String> + '_ {
    path.components().filter_map(|component| match component {
        Component::Normal(name) => Some(strip(&name.to_string_lossy())),
        Component::ParentDir => Some("..".to_owned()),
        Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn input(cwd: &str) -> PromptInput {
        PromptInput {
            cwd: PathBuf::from(cwd),
            home: Some(PathBuf::from("/Users/me")),
            ..PromptInput::default()
        }
    }

    fn show(input: &PromptInput, config: &DirectorySegment) -> String {
        render(input, config, &Roles::default(), None)
            .into_iter()
            .map(|piece| piece.text)
            .collect()
    }

    #[test]
    fn home_is_replaced_by_the_symbol() {
        let config = DirectorySegment::default();
        assert_eq!(show(&input("/Users/me"), &config), "~");
        assert_eq!(
            show(&input("/Users/me/Coding/perilune"), &config),
            "~/Coding/perilune"
        );
        assert_eq!(show(&input("/Users/meadow"), &config), "/Users/meadow");
        assert_eq!(show(&input("/"), &config), "/");
        assert_eq!(show(&input("/usr/local/bin"), &config), "/usr/local/bin");
    }

    #[test]
    fn long_paths_keep_the_last_components() {
        let config = DirectorySegment::default();
        assert_eq!(show(&input("/Users/me/a/b/c/d"), &config), "~/a/b/c/d");
        assert_eq!(show(&input("/Users/me/a/b/c/d/e"), &config), "…/b/c/d/e");
        assert_eq!(show(&input("/opt/a/b/c/d"), &config), "…/a/b/c/d");
        let whole = DirectorySegment {
            truncate: 0,
            ..DirectorySegment::default()
        };
        assert_eq!(show(&input("/Users/me/a/b/c/d/e"), &whole), "~/a/b/c/d/e");
        let roles = Roles::default();
        let shortened = render(&input("/Users/me/a/b/c"), &config, &roles, Some(1));
        assert_eq!(shortened[0].text, "…/c");
        assert_eq!(directory_depth(&input("/Users/me/a/b/c"), &config), 3);
    }

    #[test]
    fn read_only_directories_are_marked() {
        let config = DirectorySegment::default();
        let locked = PromptInput {
            read_only: true,
            ..input("/System")
        };
        let pieces = render(&locked, &config, &Roles::default(), None);
        assert_eq!(pieces[1], StyledText::new(" ro", Roles::default().warning));
        assert_eq!(show(&locked, &config), "/System ro");
    }

    #[test]
    fn repo_relative_paths_start_at_the_repository() {
        let config = DirectorySegment {
            repo_relative: true,
            ..DirectorySegment::default()
        };
        let inside = PromptInput {
            repo_root: Some(PathBuf::from("/Users/me/Coding/perilune")),
            ..input("/Users/me/Coding/perilune/crates/prompt")
        };
        assert_eq!(show(&inside, &config), "perilune/crates/prompt");
    }

    #[test]
    fn hostile_directory_names_are_stripped() {
        let config = DirectorySegment::default();
        let hostile = input("/tmp/\x1b]0;owned\x07evil\u{200b}dir");
        assert_eq!(show(&hostile, &config), "/tmp/evildir");
    }
}
