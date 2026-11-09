//! A coding agent's conversation, read from what its harness writes: prompts, replies,
//! thinking, and tool calls with their results. Each harness has its own format; the
//! items read from them are the same.

mod place;
mod text;
mod time;
mod transcript;

pub(crate) use place::{Found, is_plain_file, modified_unix, pick, read_capped, same_dir};
pub(crate) use text::{cap, clip, first_line, is_plain_id, non_empty, str_of, text_of};
pub(crate) use time::unix_of;
pub(crate) use transcript::Record;
pub use transcript::{Format, Item, Output, ToolCall, Transcript};
