//! Configuration and file locations shared by every Perilune binary.

mod paths;

pub use paths::{PathError, Paths, ensure_private_dir, verify_private_file};
