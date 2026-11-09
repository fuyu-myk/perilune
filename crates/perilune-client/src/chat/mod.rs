//! A coding agent's conversation, read from what its harness writes: prompts, replies,
//! thinking, and tool calls with their results. Each harness has its own format; the
//! items read from them are the same.

mod text;
mod transcript;

pub(crate) use text::{cap, clip, first_line, non_empty, str_of, text_of};
pub(crate) use transcript::Record;
pub use transcript::{Format, Item, Output, ToolCall, Transcript};
