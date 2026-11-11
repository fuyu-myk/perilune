//! The hosts named in `~/.ssh/config`, for picking one to open a tab on. Only names are
//! read, never any setting: ssh itself resolves everything else when it runs.
//!
//! `Host` patterns with `*`, `?` or `!` name no single host, so they are left out, as are
//! `Match` blocks, whose conditions only ssh can weigh. `Include` is followed as ssh does:
//! `~` expands, relative paths are under `~/.ssh`, and only the last component may hold a
//! glob, to a depth of 16 and never into a file already being read.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use perilune_proto::HostAlias;

/// ssh's own limit on nested includes.
const MAX_DEPTH: usize = 16;
/// A config file larger than this is not ssh's.
const MAX_FILE: u64 = 1024 * 1024;

/// The hosts `~/.ssh/config` names, in the order it names them, each once.
pub fn ssh_hosts(home: &Path) -> Vec<HostAlias> {
    let mut reader = Reader {
        home,
        reading: HashSet::new(),
        hosts: Vec::new(),
    };
    reader.read(&home.join(".ssh/config"), 0);
    reader.hosts
}

struct Reader<'a> {
    home: &'a Path,
    /// Files being read, so an include of one of them is a cycle.
    reading: HashSet<PathBuf>,
    hosts: Vec<HostAlias>,
}

impl Reader<'_> {
    fn read(&mut self, path: &Path, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let Ok(real) = path.canonicalize() else {
            return;
        };
        let small = real
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE);
        if !small || !self.reading.insert(real.clone()) {
            return;
        }
        if let Ok(text) = std::fs::read_to_string(&real) {
            self.lines(&text, depth);
        }
        self.reading.remove(&real);
    }

    fn lines(&mut self, text: &str, depth: usize) {
        let mut in_match = false;
        for line in text.lines() {
            let Some((keyword, words)) = directive(line) else {
                continue;
            };
            match keyword.to_ascii_lowercase().as_str() {
                "host" => {
                    in_match = false;
                    for word in words {
                        self.add(&word);
                    }
                }
                "match" => in_match = true,
                "include" if !in_match => {
                    for word in words {
                        for file in self.included(&word) {
                            self.read(&file, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn add(&mut self, pattern: &str) {
        if pattern.contains(['*', '?', '!']) {
            return;
        }
        if let Ok(host) = pattern.parse::<HostAlias>()
            && !self.hosts.contains(&host)
        {
            self.hosts.push(host);
        }
    }

    /// The files an `Include` names, in sorted order as ssh reads them.
    fn included(&self, word: &str) -> Vec<PathBuf> {
        let path = match word.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if Path::new(word).is_absolute() => PathBuf::from(word),
            None => self.home.join(".ssh").join(word),
        };
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Vec::new();
        };
        let name = name.to_string_lossy();
        if !name.contains(['*', '?']) {
            return vec![path];
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut found: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| glob(&name, &entry.file_name().to_string_lossy()))
            .map(|entry| entry.path())
            .collect();
        found.sort();
        found
    }
}

/// A line's keyword and its words, which follow whitespace or `=`, with double quotes
/// grouping words that hold spaces. Blank lines and comments have none.
fn directive(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword.to_owned(), words(rest)))
}

fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// Whether `name` fits `pattern`, with `*` and `?` as glob(3) has them, a leading dot
/// matching only a leading dot.
fn glob(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    p = at + 1;
                    n = from + 1;
                    star = Some((at, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(tempfile::TempDir);

    impl Home {
        fn new() -> Self {
            let home = Self(tempfile::tempdir().unwrap());
            std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
            home
        }

        fn path(&self) -> &Path {
            self.0.path()
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn hosts(&self) -> Vec<String> {
            ssh_hosts(self.path())
                .iter()
                .map(ToString::to_string)
                .collect()
        }
    }

    #[test]
    fn named_hosts_are_listed_once_and_patterns_left_out() {
        let home = Home::new();
        home.write(
            ".ssh/config",
            "# work\n\
             Host devbox build-01 me@db\n  HostName 10.0.0.7\n\
             host *.internal web? !bastion staging\n\
             HOST=devbox\n\
             Host \"quoted\" \"two words\"\n\
             Host -oProxyCommand=sh a;b\n",
        );
        assert_eq!(
            home.hosts(),
            ["devbox", "build-01", "me@db", "staging", "quoted"]
        );
    }

    #[test]
    fn match_blocks_are_skipped_and_end_at_the_next_host() {
        let home = Home::new();
        home.write("other", "Host hidden\n");
        home.write(
            ".ssh/config",
            "Match host foo exec \"true\"\n  Include ~/other\n  User me\n\
             Host after\n",
        );
        assert_eq!(home.hosts(), ["after"]);
    }

    #[test]
    fn includes_expand_home_resolve_under_ssh_and_glob_the_last_part() {
        let home = Home::new();
        home.write(
            ".ssh/config",
            "Include config.d/*.conf ~/extra /nowhere/at/all\nHost top\n",
        );
        home.write(".ssh/config.d/b.conf", "Host second\n");
        home.write(".ssh/config.d/a.conf", "Host first\n");
        home.write(".ssh/config.d/.hidden.conf", "Host hidden\n");
        home.write(".ssh/config.d/c.txt", "Host other\n");
        home.write("extra", "Host = extra\n");
        assert_eq!(home.hosts(), ["first", "second", "extra", "top"]);
    }

    #[test]
    fn include_cycles_and_deep_chains_end() {
        let home = Home::new();
        home.write(".ssh/config", "Host one\nInclude loop\n");
        home.write(".ssh/loop", "Host two\nInclude config\nInclude loop\n");
        assert_eq!(home.hosts(), ["one", "two"]);

        let deep = Home::new();
        deep.write(".ssh/config", "Include d0\n");
        for level in 0..20 {
            deep.write(
                &format!(".ssh/d{level}"),
                &format!("Host h{level}\nInclude d{}\n", level + 1),
            );
        }
        let hosts = deep.hosts();
        assert_eq!(hosts.len(), MAX_DEPTH);
        assert_eq!(hosts.last().map(String::as_str), Some("h15"));
    }

    #[test]
    fn no_config_lists_nothing() {
        let home = tempfile::tempdir().unwrap();
        assert!(ssh_hosts(home.path()).is_empty());
    }

    #[test]
    fn globs_match_as_glob_does() {
        assert!(glob("*.conf", "a.conf"));
        assert!(!glob("*.conf", ".a.conf"));
        assert!(glob(".*", ".a"));
        assert!(glob("a?c*", "abcdef"));
        assert!(!glob("a?c", "ac"));
        assert!(glob("*", "x"));
        assert!(glob("*b*b", "abab"));
    }
}
