//! The hosts named in `~/.ssh/config`, for picking one to open a tab on. Only names are
//! read, never any setting: ssh itself resolves everything else when it runs.
//!
//! `Host` patterns with `*`, `?` or `!` name no single host, so they are left out, as are
//! `Match` blocks other than `Match all`, whose conditions only ssh can weigh. `Include` is
//! followed as ssh does: `~` expands, relative paths are under `~/.ssh`, and only the last
//! component may hold a glob, to a depth of 16. Each file is read once at most, each
//! `Include` followed once, and only so many files and folder entries looked at, so no
//! config, however it includes itself, costs more than a moment. Only ordinary files are
//! opened, never a device or pipe put in a config's place.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use perilune_proto::HostAlias;

/// ssh's own limit on nested includes.
const MAX_DEPTH: usize = 16;
/// A config file larger than this is not ssh's.
const MAX_FILE: u64 = 1024 * 1024;
const MAX_FILES: usize = 64;
const MAX_HOSTS: usize = 1000;
/// Folder entries looked at for every glob together.
const MAX_SCANNED: usize = 4096;
/// `Include` words followed in all, found or not.
const MAX_INCLUDES: usize = 256;

/// The hosts `~/.ssh/config` names, in the order it names them, each once.
pub fn ssh_hosts(home: &Path) -> Vec<HostAlias> {
    let mut reader = Reader {
        home,
        read: HashSet::new(),
        followed: HashSet::new(),
        scanned: 0,
        known: HashSet::new(),
        hosts: Vec::new(),
    };
    reader.read(&home.join(".ssh/config"), 0);
    reader.hosts
}

struct Reader<'a> {
    home: &'a Path,
    /// Every file read, each only once, which also ends any cycle.
    read: HashSet<PathBuf>,
    /// Every `Include` followed, each only once, however often it is written.
    followed: HashSet<PathBuf>,
    /// Folder entries looked at for globs so far.
    scanned: usize,
    known: HashSet<HostAlias>,
    hosts: Vec<HostAlias>,
}

impl Reader<'_> {
    /// Whether no more is to be read.
    fn full(&self) -> bool {
        self.read.len() >= MAX_FILES
            || self.hosts.len() >= MAX_HOSTS
            || self.scanned >= MAX_SCANNED
            || self.followed.len() >= MAX_INCLUDES
    }

    fn read(&mut self, path: &Path, depth: usize) {
        if depth > MAX_DEPTH || self.full() {
            return;
        }
        let Ok(real) = path.canonicalize() else {
            return;
        };
        if !self.read.insert(real.clone()) {
            return;
        }
        if let Some(text) = contents(&real) {
            self.lines(&text, depth);
        }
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
                // `Match all` only ends the block before it.
                "match" => {
                    let all = matches!(words.as_slice(), [all] if all.eq_ignore_ascii_case("all"));
                    in_match = !all;
                }
                "include" if !in_match => {
                    for word in words {
                        if self.full() {
                            return;
                        }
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
        if pattern.contains(['*', '?', '!']) || self.hosts.len() >= MAX_HOSTS {
            return;
        }
        if let Ok(host) = pattern.parse::<HostAlias>()
            && self.known.insert(host.clone())
        {
            self.hosts.push(host);
        }
    }

    /// The files an `Include` names, in sorted order as ssh reads them; none for one
    /// already followed.
    fn included(&mut self, word: &str) -> Vec<PathBuf> {
        let path = match word.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if Path::new(word).is_absolute() => PathBuf::from(word),
            None => self.home.join(".ssh").join(word),
        };
        if !self.followed.insert(path.clone()) {
            return Vec::new();
        }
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
        let mut found = Vec::new();
        for entry in entries.take(MAX_SCANNED.saturating_sub(self.scanned)) {
            self.scanned += 1;
            if let Ok(entry) = entry
                && glob(&name, &entry.file_name().to_string_lossy())
            {
                found.push(entry.path());
                if found.len() >= MAX_FILES {
                    break;
                }
            }
        }
        found.sort();
        found
    }
}

/// A file's text, if it is an ordinary file no larger than any config. Anything else is
/// never opened, as opening a device can act on it. It is opened without waiting all the
/// same, should a pipe take the file's place meanwhile, and a byte that is not UTF-8 costs
/// only that byte.
fn contents(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(i32::try_from(flags.bits()).ok()?)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    let fits = u64::try_from(bytes.len()).is_ok_and(|len| len <= MAX_FILE);
    fits.then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// A line's keyword and its words, which follow whitespace or `=`. Blank lines and
/// comments have none.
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

/// The words of a line, with double or single quotes grouping words that hold spaces, and
/// an unquoted `#` starting a word ending the line, as in OpenSSH since 8.7.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, '#') if !started => break,
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => {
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
    fn comments_single_quotes_match_all_and_stray_bytes_are_read_as_ssh_reads_them() {
        let home = Home::new();
        home.write("extra", "Host after-all\n");
        let mut text = b"Host prod # the main box\nHost 'single'\n# caf\xe9\n".to_vec();
        text.extend_from_slice(b"Match host x\nInclude ~/nowhere\nMatch all\nInclude ~/extra\n");
        std::fs::write(home.path().join(".ssh/config"), text).unwrap();
        assert_eq!(home.hosts(), ["prod", "single", "after-all"]);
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
    fn a_config_including_itself_many_ways_is_read_once_per_file() {
        let home = Home::new();
        home.write(".ssh/config", "Include conf.d/*\n");
        for file in 0..12 {
            home.write(
                &format!(".ssh/conf.d/{file:02}"),
                &format!("Host h{file}\nInclude conf.d/*\n"),
            );
        }
        let started = std::time::Instant::now();
        assert_eq!(home.hosts().len(), 12);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_pipe_in_a_file_s_place_is_passed_over() {
        let home = Home::new();
        home.write(".ssh/config", "Host before\nInclude pipe\nHost after\n");
        let pipe = home.path().join(".ssh/pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(home.hosts(), ["before", "after"]);
    }

    #[test]
    fn an_include_written_over_and_over_is_followed_once() {
        let home = Home::new();
        home.write(".ssh/config", &"Include big/*.conf\n".repeat(5000));
        for file in 0..50 {
            home.write(
                &format!(".ssh/big/{file:02}.conf"),
                &format!("Host h{file}\n"),
            );
        }
        let started = std::time::Instant::now();
        assert_eq!(home.hosts().len(), 50);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn globs_look_at_only_so_many_folder_entries_in_all() {
        let home = Home::new();
        for file in 0..20 {
            home.write(&format!(".ssh/many/{file:02}"), "Host x\n");
        }
        let mut reader = Reader {
            home: home.path(),
            read: HashSet::new(),
            followed: HashSet::new(),
            scanned: MAX_SCANNED - 5,
            known: HashSet::new(),
            hosts: Vec::new(),
        };
        assert_eq!(reader.included("many/*").len(), 5);
        assert!(reader.full());
        assert!(reader.included("many/*").is_empty(), "followed already");
    }

    #[test]
    fn includes_of_files_that_are_not_there_count_too() {
        let home = Home::new();
        let missing: String = (0..2000).map(|n| format!("Include gone{n}\n")).collect();
        home.write(".ssh/config", &format!("{missing}Host after\n"));
        let mut reader = Reader {
            home: home.path(),
            read: HashSet::new(),
            followed: HashSet::new(),
            scanned: 0,
            known: HashSet::new(),
            hosts: Vec::new(),
        };
        reader.read(&home.path().join(".ssh/config"), 0);
        assert_eq!(reader.followed.len(), MAX_INCLUDES);
        assert!(reader.hosts.is_empty(), "nothing more is read");
    }

    #[test]
    fn only_ordinary_files_are_opened() {
        assert_eq!(contents(Path::new("/dev/null")), None);
        let home = Home::new();
        home.write(".ssh/config", "Include /dev/*\nHost after\n");
        assert_eq!(home.hosts(), ["after"]);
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
