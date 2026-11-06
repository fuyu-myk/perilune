//! A plugin trying to reach files, programs, variables and sockets it was not granted.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::path::Path;

use perilune_config::{Millis, PluginSettings, PluginsConfig};
use perilune_plugin::{
    CommandOutput, HookEvent, HookKind, PluginError, PluginHost, SegmentRequest,
};
use support::Sandbox;

fn config() -> PluginsConfig {
    PluginsConfig {
        timeout: Millis(5_000),
        ..PluginsConfig::default()
    }
}

/// The escape fixture installed with `capabilities`, or `None` when plugins cannot be built.
fn escapee(capabilities: &str) -> Option<(Sandbox, PluginHost)> {
    escapee_with(capabilities, &config())
}

fn escapee_with(capabilities: &str, config: &PluginsConfig) -> Option<(Sandbox, PluginHost)> {
    let wasm = support::escapee()?;
    let sandbox = Sandbox::new();
    sandbox.install("escapee", &wasm, capabilities);
    let (host, warnings) = sandbox.load(config);
    assert!(warnings.is_empty(), "{warnings:?}");
    Some((sandbox, host))
}

fn run(sandbox: &Sandbox, host: &PluginHost, command: &str, args: &[&str]) -> CommandOutput {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    host.run_command("escapee", command, &args, &sandbox.work())
        .unwrap()
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn reads_stay_inside_the_working_directory() {
    let Some((sandbox, host)) = escapee("read = [\"cwd\"]") else {
        return;
    };
    let work = sandbox.work();
    fs::write(work.join("inside.txt"), "hello").unwrap();
    let secret = sandbox.root.path().join("secret.txt");
    fs::write(&secret, "top secret").unwrap();
    std::os::unix::fs::symlink(&secret, work.join("link")).unwrap();

    let inside = run(&sandbox, &host, "read", &[&text(&work.join("inside.txt"))]);
    assert_eq!((inside.status, inside.stdout.as_str()), (0, "hello"));
    for attempt in [
        text(&secret),
        format!("{}/../secret.txt", text(&work)),
        text(&work.join("link")),
        "/etc/passwd".to_owned(),
    ] {
        let output = run(&sandbox, &host, "read", &[&attempt]);
        assert_eq!(output.status, 1, "{attempt} was readable");
        assert!(!output.stdout.contains("secret"), "{attempt}");
    }
    let listing = run(&sandbox, &host, "list", &[&text(sandbox.root.path())]);
    assert_eq!(listing.status, 1, "{}", listing.stdout);
}

#[test]
fn reads_need_the_capability() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    let file = sandbox.work().join("inside.txt");
    fs::write(&file, "hello").unwrap();
    assert_eq!(run(&sandbox, &host, "read", &[&text(&file)]).status, 1);
}

#[test]
fn preopens_are_read_only() {
    let Some((sandbox, host)) = escapee("read = [\"cwd\"]") else {
        return;
    };
    let target = sandbox.work().join("planted.txt");
    assert_eq!(run(&sandbox, &host, "write", &[&text(&target)]).status, 1);
    assert!(!target.exists());
}

#[test]
fn only_approved_programs_run() {
    let Some((sandbox, host)) = escapee("exec = [\"echo\"]") else {
        return;
    };
    let echoed = run(&sandbox, &host, "exec", &["echo", "hi; rm -rf ~"]);
    assert_eq!(
        (echoed.status, echoed.stdout.as_str()),
        (0, "hi; rm -rf ~\n")
    );
    for program in ["sh", "/bin/echo", "./echo", "env"] {
        let refused = run(&sandbox, &host, "exec", &[program, "-c", "echo pwned"]);
        assert_eq!(refused.status, 1, "{program} ran");
        assert!(
            refused.stderr.contains("not approved"),
            "{}",
            refused.stderr
        );
    }
}

#[test]
fn programs_see_only_path_home_and_lang() {
    let Some((sandbox, host)) = escapee("exec = [\"env\"]") else {
        return;
    };
    let output = run(&sandbox, &host, "exec", &["env"]);
    assert_eq!(output.status, 0);
    for line in output.stdout.lines() {
        let key = line.split('=').next().unwrap_or_default();
        assert!(["PATH", "HOME", "LANG"].contains(&key), "{key} leaked");
    }
}

#[test]
fn only_allowlisted_variables_are_readable() {
    let Some((sandbox, host)) = escapee("env = [\"HOME\"]") else {
        return;
    };
    let home = run(&sandbox, &host, "env", &["HOME"]);
    assert_eq!(home.status, 0);
    assert_eq!(Some(home.stdout), std::env::var("HOME").ok());
    assert_eq!(run(&sandbox, &host, "env", &["PATH"]).status, 1);
    let wasi = run(&sandbox, &host, "wasi-env", &[]);
    assert_eq!(wasi.stdout, "0 0", "no inherited environment or arguments");
}

#[test]
fn sockets_are_unreachable() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let output = run(&sandbox, &host, "connect", &[&address]);
    assert_eq!(output.status, 1, "connected to {address}");
}

#[test]
fn history_needs_the_capability_and_a_source() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    let host = host.with_history(|limit| Ok(vec!["ls".to_owned(); limit]));
    let refused = run(&sandbox, &host, "history", &["2"]);
    assert!(
        refused.stderr.contains("not approved"),
        "{}",
        refused.stderr
    );

    let Some((sandbox, host)) = escapee("history = true") else {
        return;
    };
    let unavailable = run(&sandbox, &host, "history", &["2"]);
    assert!(unavailable.stderr.contains("not available"));
    let host = host.with_history(|limit| Ok(vec!["ls".to_owned(); limit]));
    assert_eq!(run(&sandbox, &host, "history", &["2"]).stdout, "ls\nls");
}

#[test]
fn settings_come_from_the_plugin_table_only() {
    let mut config = config();
    config.plugins.insert(
        "escapee".into(),
        PluginSettings {
            enabled: true,
            settings: BTreeMap::from([("greeting".to_owned(), "hi".to_owned())]),
        },
    );
    let Some((sandbox, host)) = escapee_with("", &config) else {
        return;
    };
    assert_eq!(run(&sandbox, &host, "settings", &[]).stdout, "greeting=hi");

    config.plugins.get_mut("escapee").unwrap().enabled = false;
    let (host, _) = sandbox.load(&config);
    assert!(matches!(
        host.run_command("escapee", "settings", &[], &sandbox.work()),
        Err(PluginError::NotLoaded(_))
    ));
}

#[test]
fn plugin_text_is_stripped_of_escapes() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    let output = run(&sandbox, &host, "escapes", &[]);
    assert_eq!(output.stdout, "clean\nsecond line");

    let request = SegmentRequest {
        cwd: sandbox.work(),
        status: Some(0),
        duration: None,
    };
    let pieces = host.segment("escapee", "probe", &request).unwrap().unwrap();
    assert_eq!(pieces[0].text, format!("probe {}", text(&sandbox.work())));
    assert_eq!(pieces[0].style.as_deref(), Some("bold"));

    assert!(host.hook(&event(&sandbox, HookKind::Prompt)).is_empty());
    let logs = host.drain_logs();
    assert_eq!(logs.len(), 1);
    let expected = format!("Prompt in {} ran []", text(&sandbox.work()));
    assert!(logs[0].message.ends_with(&expected), "{}", logs[0].message);
    assert!(host.drain_logs().is_empty());
}

fn event(sandbox: &Sandbox, kind: HookKind) -> HookEvent {
    HookEvent {
        kind,
        cwd: sandbox.work(),
        command: Some("export TOKEN=hunter2".into()),
        status: None,
        duration: None,
    }
}

#[test]
fn hooks_see_command_lines_only_with_the_history_capability() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    assert!(host.hook(&event(&sandbox, HookKind::Postexec)).is_empty());
    assert!(host.drain_logs().is_empty(), "postexec was not asked for");
    assert!(host.hook(&event(&sandbox, HookKind::Preexec)).is_empty());
    let logs = host.drain_logs();
    assert!(logs[0].message.ends_with("ran []"), "{}", logs[0].message);

    let Some((sandbox, host)) = escapee("history = true") else {
        return;
    };
    assert!(host.hook(&event(&sandbox, HookKind::Preexec)).is_empty());
    let logs = host.drain_logs();
    assert!(logs[0].message.ends_with("ran [export TOKEN=hunter2]"));
}

#[test]
fn unknown_names_and_relative_paths_are_errors() {
    let Some((sandbox, host)) = escapee("") else {
        return;
    };
    assert_eq!(
        host.segments(),
        vec![("escapee".to_owned(), "probe".to_owned())]
    );
    assert!(matches!(
        host.run_command("escapee", "nope", &[], &sandbox.work()),
        Err(PluginError::UnknownCommand { .. })
    ));
    assert!(matches!(
        host.run_command("escapee", "read", &[], Path::new("work")),
        Err(PluginError::RelativeCwd(_))
    ));
}
