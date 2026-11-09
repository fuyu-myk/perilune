//! A conversation read from its transcript, as the things a person would want to see:
//! prompts, replies, thinking, and tool calls with their results. The file only grows, so
//! it is followed from where the last read stopped; a long one is read from near its end.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::gemini::{Change, Chat};

/// How much of the end of a transcript is read when it is first opened.
const TAIL_BYTES: u64 = 8 << 20;
/// How much is read per refresh, so a burst of output cannot stall the caller; enough for
/// the whole tail at once.
const MAX_READ: u64 = 2 * TAIL_BYTES;
/// Items kept; older ones are dropped from the front.
const MAX_ITEMS: usize = 2000;

/// Which harness wrote a transcript, and so how its lines read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Claude Code. A subagent's own transcript is all `sidechain`; the main one's side
    /// chain records belong to its subagents and are skipped.
    Claude { sidechain: bool },
    /// The Codex CLI.
    Codex,
    /// Gemini CLI, whose lines can change or remove earlier messages.
    Gemini,
}

/// What one line of a transcript adds.
pub(crate) enum Record {
    Items(Vec<Item>),
    /// A tool call's result, with what the harness adds once it returns: the patch an
    /// edit made, empty when there is none, and the subagent a call started.
    Result {
        id: String,
        output: Output,
        diff: Vec<String>,
        agent: Option<String>,
    },
}

/// One thing that happened in a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// What the person typed, or a command they ran.
    Prompt(String),
    Reply(String),
    Thinking(String),
    Tool(ToolCall),
    /// Something the harness noted, such as an interruption.
    Note(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// One line saying what it does: the command, the file, the pattern.
    pub summary: String,
    /// The rest of what it was asked, such as a whole command or a subagent's prompt.
    pub input: String,
    /// A diff of the change, with `+`, `-`, ` ` and `@@` lines.
    pub diff: Vec<String>,
    /// `None` while it runs.
    pub output: Option<Output>,
    /// The subagent it started, for Agent and Task calls.
    pub agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub text: String,
    pub failed: bool,
}

/// A transcript being followed.
#[derive(Debug)]
pub struct Transcript {
    path: PathBuf,
    format: Format,
    file: Option<(u64, u64)>,
    offset: u64,
    partial: Vec<u8>,
    items: Vec<Item>,
    calls: HashMap<String, usize>,
    /// The messages so far, for a format whose lines edit earlier ones.
    chat: Option<Chat>,
    /// Items dropped from the front, so indexes stay meaningful across refreshes.
    dropped: usize,
    /// Whether the start of the transcript was skipped.
    pub cut: bool,
    /// Bumped whenever the items change.
    pub version: u64,
    /// Bumped when the file was replaced or shrank and was read again from the start, so
    /// item indexes from before mean nothing.
    pub generation: u64,
}

impl Transcript {
    pub fn new(path: PathBuf, format: Format) -> Self {
        Self {
            path,
            format,
            file: None,
            offset: 0,
            partial: Vec::new(),
            items: Vec::new(),
            calls: HashMap::new(),
            chat: (format == Format::Gemini).then(Chat::default),
            dropped: 0,
            cut: false,
            version: 0,
            generation: 0,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// How many items were dropped from the front since it was opened.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Reads what was added since the last call. Returns whether anything changed. A file
    /// that was replaced or shrank is read again from the start.
    pub fn refresh(&mut self) -> io::Result<bool> {
        let mut file = File::open(&self.path)?;
        let meta = file.metadata()?;
        let identity = file_identity(&meta);
        if self.file != Some(identity) || meta.len() < self.offset {
            self.restart(identity, meta.len());
        }
        if meta.len() == self.offset {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        let wanted = (meta.len() - self.offset).min(MAX_READ);
        file.take(wanted).read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        let before = self.version;
        self.feed(&bytes);
        Ok(self.version != before)
    }

    fn restart(&mut self, identity: (u64, u64), len: u64) {
        let fresh = self.file.is_none();
        let (version, generation) = (self.version + 1, self.generation + u64::from(!fresh));
        *self = Self::new(std::mem::take(&mut self.path), self.format);
        self.version = version;
        self.generation = generation;
        self.file = Some(identity);
        if len > TAIL_BYTES {
            self.offset = len - TAIL_BYTES;
            self.cut = true;
            // The first line read is likely cut short; it is dropped at the first newline.
            self.partial = b"\0".to_vec();
        }
    }

    /// Takes in raw transcript bytes; the last line waits until its newline arrives.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.partial.extend_from_slice(bytes);
        let Some(end) = self.partial.iter().rposition(|byte| *byte == b'\n') else {
            return;
        };
        let complete: Vec<u8> = self.partial.drain(..=end).collect();
        let mut change = Change::Unchanged;
        for line in complete.split(|byte| *byte == b'\n') {
            if line.first() == Some(&0) {
                continue;
            }
            if let Some(chat) = &mut self.chat {
                change = match (change, chat.apply(line)) {
                    (Change::Restructured, _) | (_, Change::Restructured) => Change::Restructured,
                    (Change::Updated, _) | (_, Change::Updated) => Change::Updated,
                    _ => Change::Unchanged,
                };
                continue;
            }
            for record in self.records(line) {
                self.take(record);
            }
        }
        self.rebuild(change);
        self.trim();
    }

    /// Items read again from the messages, when a line changed them.
    fn rebuild(&mut self, change: Change) {
        let Some(chat) = &self.chat else {
            return;
        };
        if change == Change::Unchanged {
            return;
        }
        self.items = chat.items();
        self.dropped = 0;
        self.version += 1;
        if change == Change::Restructured {
            self.generation += 1;
        }
    }

    fn records(&self, line: &[u8]) -> Vec<Record> {
        match self.format {
            Format::Claude { sidechain } => crate::claude::parse(line, sidechain),
            Format::Codex => crate::codex::parse(line),
            Format::Gemini => Vec::new(),
        }
    }

    fn take(&mut self, record: Record) {
        match record {
            Record::Items(items) => {
                for item in items {
                    if let Item::Tool(call) = &item {
                        self.calls
                            .insert(call.id.clone(), self.dropped + self.items.len());
                    }
                    self.items.push(item);
                }
            }
            Record::Result {
                id,
                output,
                diff,
                agent,
            } => {
                let Some(call) = self
                    .calls
                    .get(&id)
                    .and_then(|index| index.checked_sub(self.dropped))
                    .and_then(|index| self.items.get_mut(index))
                else {
                    return;
                };
                if let Item::Tool(call) = call {
                    call.output = Some(output);
                    if !diff.is_empty() {
                        call.diff = diff;
                    }
                    if agent.is_some() {
                        call.agent = agent;
                    }
                }
            }
        }
        self.version += 1;
    }

    fn trim(&mut self) {
        let over = self.items.len().saturating_sub(MAX_ITEMS);
        if over == 0 {
            return;
        }
        self.items.drain(..over);
        self.dropped += over;
        let dropped = self.dropped;
        self.calls.retain(|_, index| *index >= dropped);
    }
}

#[cfg(unix)]
fn file_identity(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(test)]
mod tests;
