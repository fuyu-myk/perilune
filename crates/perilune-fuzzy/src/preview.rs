use std::fs::{self, File};
use std::io::{self, Read};
use std::iter;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use perilune_safety::text::strip;
use unicode_width::UnicodeWidthStr;

use crate::item::Preview;

const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 100;
const TAB_WIDTH: usize = 4;
const UNAVAILABLE: &str = "preview unavailable";

/// The lines to show for `preview`, bounded in how much it reads and free of escape sequences.
pub(crate) fn load(preview: &Preview) -> Vec<String> {
    match preview {
        Preview::None => Vec::new(),
        Preview::Text(text) => text_lines(&text[..char_floor(text, MAX_PREVIEW_BYTES)]),
        Preview::File(path) => read_file(path).unwrap_or_else(|err| unreadable(path, &err)),
        Preview::Directory(path) => {
            read_directory(path).unwrap_or_else(|err| unreadable(path, &err))
        }
    }
}

fn unreadable(path: &Path, err: &io::Error) -> Vec<String> {
    vec![clean_line(&format!(
        "cannot read {}: {err}",
        path.display()
    ))]
}

fn read_file(path: &Path) -> io::Result<Vec<String>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Ok(vec!["not a regular file".to_owned()]);
    }
    let mut head = Vec::new();
    File::open(path)?
        .take(MAX_PREVIEW_BYTES as u64)
        .read_to_end(&mut head)?;
    if head.iter().take(BINARY_SNIFF_BYTES).any(|&byte| byte == 0) {
        return Ok(vec![format!("binary file, {} bytes", metadata.len())]);
    }
    Ok(text_lines(&String::from_utf8_lossy(&head)))
}

fn read_directory(path: &Path) -> io::Result<Vec<String>> {
    let mut names = fs::read_dir(path)?
        .take(MAX_DIRECTORY_ENTRIES + 1)
        .map(|entry| {
            let entry = entry?;
            let mut name = clean_line(&entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                name.push('/');
            }
            Ok(name)
        })
        .collect::<io::Result<Vec<_>>>()?;
    let truncated = names.len() > MAX_DIRECTORY_ENTRIES;
    names.truncate(MAX_DIRECTORY_ENTRIES);
    names.sort();
    if truncated {
        names.push("…".to_owned());
    }
    Ok(names)
}

fn char_floor(text: &str, max: usize) -> usize {
    (0..=max.min(text.len()))
        .rev()
        .find(|&index| text.is_char_boundary(index))
        .unwrap_or(0)
}

fn text_lines(text: &str) -> Vec<String> {
    text.lines().map(clean_line).collect()
}

/// Expands tabs to spaces and strips everything that would not render as itself.
fn clean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for (index, piece) in line.split('\t').enumerate() {
        if index > 0 {
            let pad = TAB_WIDTH - out.width() % TAB_WIDTH;
            out.extend(iter::repeat_n(' ', pad));
        }
        out.push_str(&strip(piece));
    }
    out
}

/// Loads previews on a worker thread so a slow disk never delays typing; stale requests are
/// skipped in favour of the latest one.
pub(crate) struct Previewer {
    requests: Sender<Preview>,
    results: Receiver<(Preview, Vec<String>)>,
    wanted: Option<Preview>,
    failed: bool,
}

impl Previewer {
    pub fn spawn() -> io::Result<Self> {
        let (requests, pending) = mpsc::channel::<Preview>();
        let (finished, results) = mpsc::channel();
        thread::Builder::new()
            .name("perilune-preview".to_owned())
            .spawn(move || serve(&pending, &finished))?;
        Ok(Self {
            requests,
            results,
            wanted: None,
            failed: false,
        })
    }

    /// Asks for `preview`; true when it differs from the last request, so the pane is stale.
    pub fn request(&mut self, preview: &Preview) -> bool {
        if self.wanted.as_ref() == Some(preview) {
            return false;
        }
        self.wanted = Some(preview.clone());
        if *preview != Preview::None && self.requests.send(preview.clone()).is_err() {
            self.failed = true;
        }
        true
    }

    /// The finished preview for the latest request, if it has arrived.
    pub fn poll(&mut self) -> Option<Vec<String>> {
        if std::mem::take(&mut self.failed) {
            return Some(vec![UNAVAILABLE.to_owned()]);
        }
        let wanted = self.wanted.as_ref()?;
        self.results
            .try_iter()
            .filter(|(preview, _)| preview == wanted)
            .last()
            .map(|(_, lines)| lines)
    }
}

fn serve(pending: &Receiver<Preview>, finished: &Sender<(Preview, Vec<String>)>) {
    while let Ok(first) = pending.recv() {
        let latest = pending.try_iter().last().unwrap_or(first);
        let lines = load(&latest);
        if finished.send((latest, lines)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn files_are_read_up_to_the_limit_with_sequences_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let long = "x".repeat(MAX_PREVIEW_BYTES * 2);
        fs::write(
            &path,
            format!("\x1b[31mred\x1b[0m\ta\x1b]0;title\x07\n{long}"),
        )
        .unwrap();
        let lines = load(&Preview::File(path));
        assert_eq!(lines[0], "red a");
        assert_eq!(lines.len(), 2);
        assert!(lines[1].len() < MAX_PREVIEW_BYTES);
    }

    #[test]
    fn binary_files_are_summarised() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob");
        let mut bytes = vec![b'a'; 100];
        bytes[50] = 0;
        bytes.extend(vec![b'b'; 900]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(load(&Preview::File(path)), ["binary file, 1000 bytes"]);
    }

    #[test]
    fn nul_after_the_sniffed_prefix_is_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("late");
        let mut bytes = vec![b'a'; BINARY_SNIFF_BYTES];
        bytes.push(0);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(load(&Preview::File(path)).len(), 1);
    }

    #[test]
    fn missing_and_special_files_explain_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let missing = load(&Preview::File(dir.path().join("gone")));
        assert!(missing[0].starts_with("cannot read "), "{missing:?}");
        assert_eq!(
            load(&Preview::File(dir.path().to_path_buf())),
            ["not a regular file"]
        );
    }

    #[test]
    fn directories_list_at_most_the_first_entries() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("a\x1b[2Jb"), "").unwrap();
        assert_eq!(load(&Preview::Directory(dir.path().into())), ["ab", "sub/"]);
        (0..MAX_DIRECTORY_ENTRIES + 5).for_each(|n| {
            fs::write(dir.path().join(format!("f{n:03}")), "").unwrap();
        });
        let lines = load(&Preview::Directory(dir.path().into()));
        assert_eq!(lines.len(), MAX_DIRECTORY_ENTRIES + 1);
        assert_eq!(lines.last().unwrap(), "…");
    }

    #[test]
    fn text_is_split_into_clean_lines() {
        let text = Preview::Text("echo hi\n\tsecond\x1b[1m\r\n".to_owned());
        assert_eq!(load(&text), ["echo hi", "    second"]);
        let huge = Preview::Text("é".repeat(MAX_PREVIEW_BYTES));
        assert!(load(&huge)[0].len() <= MAX_PREVIEW_BYTES);
    }

    #[test]
    fn previewer_delivers_only_the_latest_request() {
        let mut previewer = Previewer::spawn().unwrap();
        assert!(previewer.request(&Preview::Text("old".to_owned())));
        assert!(previewer.request(&Preview::Text("new".to_owned())));
        assert!(!previewer.request(&Preview::Text("new".to_owned())));
        let deadline = Instant::now() + Duration::from_secs(5);
        let lines = loop {
            if let Some(lines) = previewer.poll() {
                break lines;
            }
            assert!(Instant::now() < deadline, "preview never arrived");
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(lines, ["new"]);
    }
}
