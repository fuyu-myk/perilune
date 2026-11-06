//! System tools run by absolute path with a deadline, so a hung probe cannot stall a shell.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_OUTPUT_BYTES: u64 = 1024 * 1024;
const REAP_GRACE: Duration = Duration::from_millis(100);

pub(super) struct Ran {
    pub success: bool,
    pub stdout: String,
}

/// Stdout of a command that exited successfully before `timeout`.
pub(super) fn output(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    run(program, args, timeout).and_then(|ran| ran.success.then_some(ran.stdout))
}

/// Runs `program` in the C locale, keeping at most 1 MiB of its output. `None` when it
/// could not start or did not finish in time.
pub(super) fn run(program: &str, args: &[&str], timeout: Duration) -> Option<Ran> {
    let deadline = Instant::now() + timeout;
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    let reader = thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout
            .take(MAX_OUTPUT_BYTES)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        // The receiver is gone once the deadline passed; nothing is waiting for this.
        sender.send(read).ok();
    });
    if reader.is_err() {
        stop(&mut child);
        return None;
    }
    let bytes = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .and_then(Result::ok);
    let Some(bytes) = bytes else {
        stop(&mut child);
        return None;
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(1)),
            _ => {
                stop(&mut child);
                return None;
            }
        }
    };
    Some(Ran {
        success: status.success(),
        stdout: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// Kills the child and reaps it if it dies promptly. One stuck in the kernel is left
/// behind rather than hanging the shell; the system reaps it once this process exits.
fn stop(child: &mut Child) {
    // Killing fails only when the child already exited, which the wait below handles.
    child.kill().ok();
    let deadline = Instant::now() + REAP_GRACE;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => thread::sleep(Duration::from_millis(1)),
            Ok(Some(_)) | Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_captured_from_successful_commands() {
        let ran = run("/bin/echo", &["hello"], Duration::from_secs(5)).unwrap();
        assert!(ran.success);
        assert_eq!(ran.stdout, "hello\n");
        assert_eq!(
            output("/bin/echo", &["hi"], Duration::from_secs(5)).as_deref(),
            Some("hi\n")
        );
    }

    #[test]
    fn failures_keep_their_output_but_not_through_output() {
        let ran = run(
            "/bin/sh",
            &["-c", "echo partial; exit 3"],
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(!ran.success);
        assert_eq!(ran.stdout, "partial\n");
        assert_eq!(
            output("/bin/sh", &["-c", "exit 1"], Duration::from_secs(5)),
            None
        );
    }

    #[test]
    fn slow_commands_are_stopped_at_the_deadline() {
        let started = Instant::now();
        assert!(run("/bin/sleep", &["5"], Duration::from_millis(100)).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn missing_programs_are_none() {
        assert!(run("/nonexistent/tool", &[], Duration::from_secs(1)).is_none());
    }

    #[test]
    fn commands_run_in_the_c_locale() {
        let ran = run("/bin/sh", &["-c", "echo $LC_ALL"], Duration::from_secs(5)).unwrap();
        assert_eq!(ran.stdout, "C\n");
    }
}
