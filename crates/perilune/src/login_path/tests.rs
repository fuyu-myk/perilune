use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};

use super::*;

const NONCE: &str = "0123456789abcdef";

fn printed(path: &str) -> Vec<u8> {
    format!("{START}_{NONCE}{path}\n{END}_{NONCE}").into_bytes()
}

#[test]
fn path_is_read_between_the_markers_whatever_surrounds_them() {
    let mut output = b"Last login: today\n\x1b]0;title\x07no newline".to_vec();
    output.extend(printed("/a/bin:/b/bin"));
    output.extend(b"\nlogout\n");
    assert_eq!(parse(&output, NONCE).unwrap(), "/a/bin:/b/bin");
}

#[test]
fn output_without_both_markers_has_no_path() {
    let start_only = format!("{START}_{NONCE}/a/bin\n");
    let end_only = format!("/a/bin\n{END}_{NONCE}");
    for output in [start_only.as_bytes(), end_only.as_bytes(), b"junk"] {
        assert!(matches!(
            parse(output, NONCE),
            Err(LoginPathError::MissingMarker)
        ));
    }
    let other_nonce = printed("/a/bin");
    assert!(matches!(
        parse(&other_nonce, "ffffffffffffffff"),
        Err(LoginPathError::MissingMarker)
    ));
}

#[test]
fn oversized_output_is_refused() {
    let mut output = vec![b'x'; MAX_OUTPUT];
    output.extend(printed("/a/bin"));
    assert!(matches!(
        parse(&output, NONCE),
        Err(LoginPathError::TooLarge)
    ));
}

#[test]
fn an_empty_path_is_refused() {
    assert!(matches!(
        parse(&printed(""), NONCE),
        Err(LoginPathError::Empty)
    ));
}

#[test]
fn merging_keeps_the_login_path_first_then_new_inherited_entries() {
    let merged = merge(
        OsStr::new("/opt/homebrew/bin:/usr/bin:/bin"),
        Some(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin")),
    );
    assert_eq!(merged, "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin");
}

#[test]
fn merging_drops_duplicates_and_empty_entries() {
    let merged = merge(
        OsStr::new(":/a/bin::/b/bin:/a/bin:"),
        Some(OsStr::new("/b/bin::/c/bin:/c/bin")),
    );
    assert_eq!(merged, "/a/bin:/b/bin:/c/bin");
    assert_eq!(merge(OsStr::new("/a/bin"), None), "/a/bin");
}

#[test]
fn the_shell_is_the_last_field_of_a_passwd_entry() {
    let macos = b"me:********:501:20::0:0:Me:/Users/me:/bin/zsh\n";
    let linux = b"me:x:1000:1000:Me:/home/me:/usr/bin/fish\n";
    assert_eq!(shell_of_entry(macos), Some(PathBuf::from("/bin/zsh")));
    assert_eq!(shell_of_entry(linux), Some(PathBuf::from("/usr/bin/fish")));
    assert_eq!(shell_of_entry(b"me:x:1000:1000:Me:/home/me:\n"), None);
    assert_eq!(shell_of_entry(b""), None);
}

/// A stand-in for the login shell, so no real rc file is read. A child process writes it,
/// so no test thread forking meanwhile holds it open for writing as it runs (ETXTBSY).
fn fake_shell(dir: &Path, body: &str) -> PathBuf {
    let shell = dir.join("shell");
    let mut writer = Command::new("/bin/sh")
        .arg("-c")
        .arg("cat > \"$0\" && chmod 755 \"$0\"")
        .arg(&shell)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = writer.stdin.take().unwrap();
    stdin
        .write_all(format!("#!/bin/sh\n{body}").as_bytes())
        .unwrap();
    drop(stdin);
    assert!(writer.wait().unwrap().success());
    shell
}

#[test]
fn a_login_shell_reports_its_path_through_its_noise() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        dir.path(),
        r#"[ "$1 $2 $3" = "-l -i -c" ] || exit 2
[ -t 0 ] && exit 3
echo "Last login: today"
printf 'no newline'
PATH=/login/bin:/usr/bin /bin/sh -c "$4"
echo "logout"
"#,
    );
    assert_eq!(
        resolve(&shell, Duration::from_secs(5)).unwrap(),
        "/login/bin:/usr/bin"
    );
}

#[test]
fn a_shell_that_ignores_the_command_has_no_path() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), "echo 'exec tmux failed'\n");
    assert!(matches!(
        resolve(&shell, Duration::from_secs(5)),
        Err(LoginPathError::MissingMarker)
    ));
}

/// `/bin/sh -c` stands in for the shell here: a script written just now can take macOS
/// longer than the timeout to start.
#[test]
fn a_shell_that_hangs_is_stopped_with_everything_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let pids = dir.path().join("pids");
    let mut shell = Command::new("/bin/sh");
    shell
        .arg("-c")
        .arg("sleep 30 & echo \"$$ $!\" > \"$0\"; exec sleep 30")
        .arg(&pids);
    let started = Instant::now();
    assert!(matches!(
        capture(shell, Duration::from_secs(1), b"never printed"),
        Err(LoginPathError::Timeout(_))
    ));
    assert!(started.elapsed() < Duration::from_secs(4));

    let pids: Vec<Pid> = fs::read_to_string(&pids)
        .unwrap()
        .split_whitespace()
        .map(|pid| Pid::from_raw(pid.parse().unwrap()).unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    // Killed processes are reaped shortly after, by this process or their new parent.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pids.iter().all(|&pid| stopped(pid)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    for pid in pids {
        assert!(stopped(pid), "{pid:?} outlived the timeout");
    }
}

/// Gone, or a zombie that a container's init may never reap.
fn stopped(pid: Pid) -> bool {
    test_kill_process(pid) == Err(Errno::SRCH) || zombie(pid)
}

#[cfg(target_os = "linux")]
fn zombie(pid: Pid) -> bool {
    fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_pid())).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z'))
    })
}

#[cfg(not(target_os = "linux"))]
fn zombie(_pid: Pid) -> bool {
    false
}

#[test]
fn waiting_sessions_get_the_path_once_it_is_resolved() {
    let pending = LoginPath::new(Instant::now() + Duration::from_millis(20));
    assert_eq!(pending.wait(), None);

    let resolving = LoginPath::new(Instant::now() + Duration::from_secs(5));
    let publisher = resolving.clone();
    let finisher = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        publisher.finish(Some("/login/bin".into()));
    });
    let started = Instant::now();
    assert_eq!(resolving.wait(), Some("/login/bin".into()));
    assert!(started.elapsed() < Duration::from_secs(4));
    finisher.join().unwrap();

    let failed = LoginPath::new(Instant::now() + Duration::from_secs(5));
    failed.finish(None);
    assert_eq!(failed.wait(), None);
}

#[test]
fn sessions_opened_after_the_deadline_do_not_wait() {
    let late = LoginPath::new(Instant::now());
    let started = Instant::now();
    assert_eq!(late.wait(), None);
    assert!(started.elapsed() < Duration::from_millis(500));
}
