use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use perilune_config::AgentsConfig;

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// A script agent, as node or python ones are; copies of system binaries are refused
/// by macOS, so the agent cannot be a renamed binary.
#[test]
fn an_agent_running_outside_perilune_is_listed_with_its_directory() {
    let python = Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .status();
    if !python.is_ok_and(|status| status.success()) {
        eprintln!("skipped: no python3 to run the stand-in agent");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let agent = work.join("fakeagent");
    std::fs::write(
        &agent,
        "#!/usr/bin/env python3\nimport time\ntime.sleep(30)\n",
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let running = Killed(Command::new(&agent).current_dir(&work).spawn().unwrap());

    let config = AgentsConfig {
        programs: vec!["fakeagent".into()],
        ..AgentsConfig::default()
    };
    // Python can take a while to start on a busy machine, and until it has, the process
    // is not yet the agent.
    let deadline = Instant::now() + Duration::from_secs(20);
    let listed = loop {
        let found = perilune_client::elsewhere(&config);
        if let Some(listed) = found
            .iter()
            .find(|agent| agent.pid == running.0.id() as i32)
        {
            break listed.clone();
        }
        assert!(Instant::now() < deadline, "never listed: {found:?}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(listed.program, "fakeagent");
    let cwd = listed.cwd.as_deref().map(|cwd| cwd.canonicalize().unwrap());
    assert_eq!(cwd, Some(work));
    assert!(listed.app.is_some(), "{listed:?}");
}
