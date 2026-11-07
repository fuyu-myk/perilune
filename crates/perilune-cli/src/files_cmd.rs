//! `peri files take-cd`: hands a shell the folder the files sidebar asked it to change
//! into. The app leaves the folder in a private file named by the shell's process id and
//! presses a key the shell plugin binds; the plugin runs this, then `cd`s to what it prints.

use std::io::Read as _;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use perilune_config::{Paths, ensure_private_dir};

/// A request older than this was left by a key that never reached the prompt in time.
const MAX_AGE: Duration = Duration::from_secs(5);
/// How far ahead of the clock a request may seem, for a clock that stepped back a little.
const MAX_SKEW: Duration = Duration::from_secs(1);
const MAX_REQUEST: u64 = 4096;

#[derive(Debug, clap::Subcommand)]
pub enum FilesCommand {
    /// Print and remove the folder the sidebar asked this shell to change into.
    TakeCd { pid: u32 },
}

pub fn run(paths: &Paths, command: FilesCommand) -> Result<ExitCode> {
    let FilesCommand::TakeCd { pid } = command;
    let dir = take_cd(paths, pid, SystemTime::now())?;
    println!("{}", dir.display());
    Ok(ExitCode::SUCCESS)
}

fn take_cd(paths: &Paths, pid: u32, now: SystemTime) -> Result<PathBuf> {
    let requests = paths.cd_requests_dir();
    ensure_private_dir(&requests).context("checking the request folder")?;
    let file = requests.join(pid.to_string());
    let read = read_request(&file, now);
    // Taken once, whether or not it holds up.
    match std::fs::remove_file(&file) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            return Err(err).context("removing the request");
        }
        _ => {}
    }
    let text = read?;
    let dir = PathBuf::from(&text);
    if !dir.is_absolute() || text.chars().any(char::is_control) || !dir.is_dir() {
        bail!("the request does not name a folder");
    }
    Ok(dir)
}

/// Opens the request without following a link and checks what was opened.
fn read_request(file: &Path, now: SystemTime) -> Result<String> {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(file)
        .context("no folder was asked for")?;
    let meta = opened.metadata().context("reading the request")?;
    if !meta.file_type().is_file() || meta.uid() != rustix::process::getuid().as_raw() {
        bail!("the request is not a file of yours");
    }
    let written = meta.modified().context("reading the request's time")?;
    let fresh = match now.duration_since(written) {
        Ok(age) => age <= MAX_AGE,
        Err(ahead) => ahead.duration() <= MAX_SKEW,
    };
    if !fresh {
        bail!("the request is stale");
    }
    let mut text = String::new();
    opened
        .take(MAX_REQUEST)
        .read_to_string(&mut text)
        .context("reading the request")?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(root: &Path) -> Paths {
        let base = root.to_path_buf();
        Paths::from_lookup(|key| match key {
            "HOME" => Some(base.clone()),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .expect("paths")
    }

    fn ask(paths: &Paths, pid: u32, text: &str) {
        let requests = paths.cd_requests_dir();
        ensure_private_dir(&requests).expect("request folder");
        std::fs::write(requests.join(pid.to_string()), text).expect("request");
    }

    #[test]
    fn a_fresh_request_is_handed_over_once() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = sandbox(root.path());
        let target = root.path().join("some folder");
        std::fs::create_dir(&target).expect("folder");
        ask(&paths, 7, target.to_str().expect("utf-8"));
        assert_eq!(
            take_cd(&paths, 7, SystemTime::now()).expect("taken"),
            target
        );
        assert!(take_cd(&paths, 7, SystemTime::now()).is_err(), "only once");
    }

    #[test]
    fn stale_or_odd_requests_are_refused_and_removed() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = sandbox(root.path());
        let later = SystemTime::now() + Duration::from_secs(60);
        ask(&paths, 8, root.path().to_str().expect("utf-8"));
        assert!(
            take_cd(&paths, 8, later)
                .unwrap_err()
                .to_string()
                .contains("stale")
        );
        let earlier = SystemTime::now() - Duration::from_secs(60);
        ask(&paths, 8, root.path().to_str().expect("utf-8"));
        let ahead = take_cd(&paths, 8, earlier).unwrap_err().to_string();
        assert!(
            ahead.contains("stale"),
            "a request from the future: {ahead}"
        );
        let elsewhere = root.path().join("elsewhere");
        std::fs::write(&elsewhere, root.path().to_str().expect("utf-8")).expect("file");
        std::os::unix::fs::symlink(&elsewhere, paths.cd_requests_dir().join("10")).expect("link");
        assert!(
            take_cd(&paths, 10, SystemTime::now()).is_err(),
            "links are not followed"
        );
        for odd in ["relative/path", "/no/such/folder", "/tmp\n/x"] {
            ask(&paths, 9, odd);
            assert!(take_cd(&paths, 9, SystemTime::now()).is_err(), "{odd:?}");
            assert!(!paths.cd_requests_dir().join("9").exists());
        }
    }
}
