use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::error::{PluginError, Result};

/// Creates `path` with mode 0600, refusing to replace anything already there.
pub(crate) fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(PluginError::io(path))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(PluginError::io(path))
}

/// Replaces `path` with mode 0600 through a temporary file, so readers never see a partial file.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    remove_file_if_exists(&tmp)?;
    write_new(&tmp, contents)?;
    fs::rename(&tmp, path).map_err(PluginError::io(path))
}

pub(crate) fn remove_file_if_exists(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(PluginError::io(path)(err)),
    }
}

pub(crate) fn remove_dir_if_exists(path: &Path) -> Result<bool> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(PluginError::io(path)(err)),
    }
}

/// Whether anything is at `path`, counting a dangling symlink as something.
pub(crate) fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(PluginError::io(path)(err)),
    }
}

/// The BLAKE3 hash of a component, in hex.
pub(crate) fn component_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Whether `bytes` start like a WebAssembly component rather than a core module.
pub(crate) fn looks_like_component(bytes: &[u8]) -> bool {
    const MAGIC: &[u8] = b"\0asm";
    const COMPONENT_LAYER: [u8; 2] = [0x01, 0x00];
    bytes.len() >= 8 && bytes.starts_with(MAGIC) && bytes[6..8] == COMPONENT_LAYER
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn atomic_writes_are_private_and_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.toml");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn components_are_told_apart_from_modules() {
        assert!(looks_like_component(b"\0asm\x0d\x00\x01\x00rest"));
        assert!(!looks_like_component(b"\0asm\x01\x00\x00\x00rest"));
        assert!(!looks_like_component(b"#!/bin/sh"));
    }
}
