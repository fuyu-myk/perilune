//! What `peri log` shows and where it stands: the commits read so far with their graph,
//! which are expanded to their files, the selection, and the change open beside it.

use std::collections::HashMap;

use super::diff::Side;
use super::git::{ChangedFile, Commit, Git};
use super::graph::{Graph, Row};

/// Commits read at a time; more are read as the selection nears the end.
pub const PAGE: usize = 300;
/// How near the end the selection gets before the next page is read.
const READ_AHEAD: usize = 40;

/// A line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Commit(usize),
    /// The hash, author and date under an expanded commit.
    About(usize),
    File(usize, usize),
    /// A commit whose files could not be read.
    Failed(usize),
}

impl Item {
    pub fn commit(self) -> usize {
        match self {
            Item::Commit(at) | Item::About(at) | Item::File(at, _) | Item::Failed(at) => at,
        }
    }
}

/// A file's change, open over the list.
#[derive(Debug, Clone)]
pub struct Open {
    pub commit: usize,
    pub file: usize,
    pub sides: Vec<Side>,
    pub scroll: usize,
    /// Lines in all, as last drawn.
    pub total: usize,
    pub height: usize,
}

pub struct Log {
    pub repo: Git,
    pub name: String,
    pub commits: Vec<Commit>,
    pub rows: Vec<Row>,
    graph: Graph,
    /// Every commit has been read.
    pub complete: bool,
    /// Files of the commits expanded, or why they could not be read.
    pub expanded: HashMap<String, Result<Vec<ChangedFile>, String>>,
    pub items: Vec<Item>,
    pub selected: usize,
    /// The first item in view, as last drawn.
    pub offset: usize,
    pub open: Option<Open>,
    pub status: String,
}

impl Log {
    pub fn new(repo: Git, name: String) -> Self {
        Self {
            repo,
            name,
            commits: Vec::new(),
            rows: Vec::new(),
            graph: Graph::new(),
            complete: false,
            expanded: HashMap::new(),
            items: Vec::new(),
            selected: 0,
            offset: 0,
            open: None,
            status: String::new(),
        }
    }

    /// Reads the next page of history, laying it out after what is there.
    pub fn read_more(&mut self) -> anyhow::Result<()> {
        if self.complete {
            return Ok(());
        }
        let page = self.repo.log(self.commits.len(), PAGE)?;
        self.complete = page.len() < PAGE;
        for commit in page {
            self.rows
                .push(self.graph.push(&commit.hash, &commit.parents));
            self.commits.push(commit);
        }
        self.relist();
        Ok(())
    }

    /// Reads the history again from the top, after the repository changed, keeping the
    /// same commit selected when it is still there.
    pub fn reload(&mut self) -> anyhow::Result<()> {
        let chosen = self.selected_commit().map(|commit| commit.hash.clone());
        let read = self.commits.len().max(PAGE);
        let commits = self.repo.log(0, read)?;
        self.complete = commits.len() < read;
        self.graph = Graph::new();
        self.rows = commits
            .iter()
            .map(|commit| self.graph.push(&commit.hash, &commit.parents))
            .collect();
        self.commits = commits;
        self.expanded
            .retain(|hash, _| self.commits.iter().any(|commit| &commit.hash == hash));
        self.relist();
        if let Some(at) = chosen.and_then(|hash| {
            self.items
                .iter()
                .position(|item| matches!(item, Item::Commit(at) if self.commits[*at].hash == hash))
        }) {
            self.selected = at;
        }
        self.select(self.selected);
        Ok(())
    }

    fn relist(&mut self) {
        let mut items = Vec::with_capacity(self.commits.len());
        for (at, commit) in self.commits.iter().enumerate() {
            items.push(Item::Commit(at));
            match self.expanded.get(&commit.hash) {
                Some(Ok(files)) => {
                    items.push(Item::About(at));
                    items.extend((0..files.len()).map(|file| Item::File(at, file)));
                }
                Some(Err(_)) => items.push(Item::Failed(at)),
                None => {}
            }
        }
        self.items = items;
    }

    pub fn item(&self) -> Option<Item> {
        self.items.get(self.selected).copied()
    }

    pub fn selected_commit(&self) -> Option<&Commit> {
        self.item().and_then(|item| self.commits.get(item.commit()))
    }

    pub fn file(&self, commit: usize, file: usize) -> Option<&ChangedFile> {
        let hash = &self.commits.get(commit)?.hash;
        self.expanded.get(hash)?.as_ref().ok()?.get(file)
    }

    pub fn select(&mut self, at: usize) {
        self.selected = at.min(self.items.len().saturating_sub(1));
    }

    pub fn move_by(&mut self, by: isize) {
        self.select(self.selected.saturating_add_signed(by));
    }

    /// Whether the selection is near enough the end to read more.
    pub fn wants_more(&self) -> bool {
        !self.complete && self.selected + READ_AHEAD >= self.items.len()
    }

    /// Shows a commit's files, reading them the first time, or folds them away.
    pub fn toggle(&mut self, commit: usize) {
        let Some(hash) = self.commits.get(commit).map(|commit| commit.hash.clone()) else {
            return;
        };
        if self.expanded.remove(&hash).is_none() {
            let files = self
                .repo
                .files(&self.commits[commit])
                .map_err(|err| format!("{err:#}"));
            self.expanded.insert(hash, files);
        }
        self.relist();
        if let Some(at) = self
            .items
            .iter()
            .position(|item| *item == Item::Commit(commit))
        {
            self.selected = at;
        }
    }

    pub fn is_expanded(&self, commit: usize) -> bool {
        self.commits
            .get(commit)
            .is_some_and(|commit| self.expanded.contains_key(&commit.hash))
    }

    /// Opens a file's change side by side.
    pub fn open_file(&mut self, commit: usize, file: usize) {
        let (Some(found), Some(changed)) = (self.commits.get(commit), self.file(commit, file))
        else {
            return;
        };
        match self.repo.diff(found, changed) {
            Ok(diff) => {
                self.open = Some(Open {
                    commit,
                    file,
                    sides: super::diff::sides(&diff),
                    scroll: 0,
                    total: 0,
                    height: 0,
                });
            }
            Err(err) => self.status = format!("Could not read the change: {err:#}"),
        }
    }
}

impl Open {
    pub fn scroll_by(&mut self, lines: isize) {
        let end = self.total.saturating_sub(self.height);
        self.scroll = self.scroll.saturating_add_signed(lines).min(end);
    }

    pub fn page(&self) -> isize {
        isize::try_from(self.height.saturating_sub(2).max(1)).unwrap_or(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::fixtures::merged;

    fn log(repo: &tempfile::TempDir) -> Log {
        let mut log = Log::new(Git::new(repo.path()), "repo".into());
        log.read_more().expect("history");
        log
    }

    #[test]
    fn a_commit_expands_to_its_files_and_folds_back() {
        let repo = merged();
        let mut log = log(&repo);
        assert!(log.complete);
        assert_eq!(log.items.len(), 4);
        let change = log
            .commits
            .iter()
            .position(|commit| commit.subject == "Change a")
            .expect("the topic commit");
        log.toggle(change);
        assert_eq!(log.items.len(), 6, "its details and its one file");
        assert_eq!(log.item(), Some(Item::Commit(change)));
        log.move_by(2);
        assert_eq!(log.item(), Some(Item::File(change, 0)));
        log.open_file(change, 0);
        let open = log.open.as_ref().expect("the change open");
        assert!(open.sides.len() > 2, "{:?}", open.sides);
        log.toggle(change);
        assert_eq!(log.items.len(), 4);
    }

    #[test]
    fn reading_again_keeps_the_same_commit_selected() {
        let repo = merged();
        let mut log = log(&repo);
        log.select(2);
        let chosen = log.selected_commit().map(|commit| commit.hash.clone());
        crate::log::fixtures::git(
            repo.path(),
            &["commit", "-q", "--allow-empty", "-m", "Later"],
        );
        log.reload().expect("history again");
        assert_eq!(log.commits.len(), 5);
        assert_eq!(
            log.selected_commit().map(|commit| commit.hash.clone()),
            chosen
        );
    }
}
