//! Prompt segments, layout and the hardened git reader.
//!
//! [`render`] is pure and fast: it formats what [`PromptInput`] and the optional
//! [`GitInfo`] already hold. Slow work, a full `git status`, happens elsewhere and reaches
//! the prompt through [`PromptCache`].

mod blocks;
mod cache;
mod color;
mod format;
pub mod git;
mod input;
mod layout;
mod segments;
mod toolchain;

pub use cache::{CacheError, CachedGit, CachedVersion, PromptCache};
pub use color::{ColorMode, StyledText, paint, visible_width};
pub use format::{
    Format, FormatError, FormatItem, PromptConfigError, SegmentKind, validate_config,
    validate_format, validate_time_format,
};
pub use git::{GitError, GitInfo, Head, Repo, find_repo, full_status, read_head};
pub use input::PromptInput;
pub use layout::{RenderedPrompt, StyledPrompt, lay_out, render};
pub use segments::{NoPlugins, SegmentProvider, format_duration, format_time};
pub use toolchain::{Toolchain, VERSION_TTL, VersionKey, ask, detect};
