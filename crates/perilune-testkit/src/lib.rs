//! Helpers shared by Perilune's tests.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `text` to `path` as an executable script.
///
/// A child process writes it, so no test thread forking meanwhile can hold it open for
/// writing as it runs, which Linux refuses as "Text file busy" (ETXTBSY).
///
/// # Panics
///
/// When the script cannot be written.
pub fn write_script(path: &Path, text: &str) {
    let mut writer = Command::new("/bin/sh")
        .arg("-c")
        .arg("cat > \"$0\" && chmod 755 \"$0\"")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("start sh to write a script");
    let mut stdin = writer.stdin.take().expect("sh's stdin is piped");
    stdin
        .write_all(text.as_bytes())
        .expect("hand the script to sh");
    drop(stdin);
    let status = writer.wait().expect("wait for sh");
    assert!(
        status.success(),
        "writing {} failed: {status}",
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn a_written_script_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("say hi");
        write_script(&path, "#!/bin/sh\necho \"hi $1\"\n");
        let said = Command::new(&path).arg("there").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "hi there\n");
    }

    #[test]
    #[should_panic(expected = "writing")]
    fn a_script_that_cannot_be_written_fails_the_test() {
        let dir = tempfile::tempdir().unwrap();
        write_script(&dir.path().join("missing/script"), "#!/bin/sh\n");
    }
}
