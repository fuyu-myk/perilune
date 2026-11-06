//! Plugins that spin, block, burn fuel, hoard memory or crash are stopped, disabled and
//! reported, and the host keeps serving every other plugin.

mod support;

use std::process::Command;
use std::time::{Duration, Instant};

use perilune_config::{Millis, PluginsConfig};
use perilune_plugin::{PluginError, PluginHost};
use support::Sandbox;

/// The escape fixture installed twice: `culprit` misbehaves, `bystander` must keep working.
fn pair(capabilities: &str, config: &PluginsConfig) -> Option<(Sandbox, PluginHost)> {
    let wasm = support::escapee()?;
    let sandbox = Sandbox::new();
    sandbox.install("culprit", &wasm, capabilities);
    sandbox.install("bystander", &wasm, "");
    let (host, warnings) = sandbox.load(config);
    assert!(warnings.is_empty(), "{warnings:?}");
    Some((sandbox, host))
}

fn quick() -> PluginsConfig {
    PluginsConfig {
        fuel: u64::MAX,
        timeout: Millis(200),
        ..PluginsConfig::default()
    }
}

/// Runs `command` in the culprit, expecting it to be stopped within `budget`.
fn stopped_reason(
    sandbox: &Sandbox,
    host: &PluginHost,
    command: &[&str],
    budget: Duration,
) -> String {
    let (name, args) = command.split_first().unwrap();
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let started = Instant::now();
    let result = host.run_command("culprit", name, &args, &sandbox.work());
    let elapsed = started.elapsed();
    assert!(elapsed < budget, "{command:?} ran for {elapsed:?}");
    match result {
        Err(PluginError::Stopped { plugin, reason }) => {
            assert_eq!(plugin, "culprit");
            reason
        }
        other => panic!("{command:?} was not stopped: {other:?}"),
    }
}

fn assert_disabled_and_host_usable(sandbox: &Sandbox, host: &PluginHost, reason: &str) {
    assert!(matches!(
        host.run_command("culprit", "wasi-env", &[], &sandbox.work()),
        Err(PluginError::Disabled { .. })
    ));
    assert_eq!(
        host.disabled(),
        vec![("culprit".to_owned(), reason.to_owned())]
    );
    let healthy = host
        .run_command("bystander", "wasi-env", &[], &sandbox.work())
        .unwrap();
    assert_eq!(healthy.stdout, "0 0");
}

#[test]
fn an_endless_loop_is_stopped_by_the_timeout() {
    let Some((sandbox, host)) = pair("", &quick()) else {
        return;
    };
    let reason = stopped_reason(&sandbox, &host, &["spin"], Duration::from_secs(2));
    assert!(
        reason.starts_with("ran longer than its time limit of 200 ms"),
        "{reason}"
    );
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn sleeping_forever_in_the_host_is_abandoned() {
    let Some((sandbox, host)) = pair("", &quick()) else {
        return;
    };
    let reason = stopped_reason(&sandbox, &host, &["sleep"], Duration::from_secs(2));
    assert!(reason.contains("blocked waiting on the host"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn opening_a_fifo_that_never_gets_a_writer_is_abandoned() {
    let Some((sandbox, host)) = pair("read = [\"cwd\"]", &quick()) else {
        return;
    };
    let fifo = sandbox.work().join("Cargo.toml");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let path = fifo.to_str().unwrap();
    let reason = stopped_reason(&sandbox, &host, &["read", path], Duration::from_secs(2));
    assert!(reason.contains("time limit"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn a_program_outliving_the_deadline_stops_the_plugin() {
    let Some((sandbox, host)) = pair("exec = [\"sleep\"]", &quick()) else {
        return;
    };
    let command = ["exec", "sleep", "10"];
    let reason = stopped_reason(&sandbox, &host, &command, Duration::from_secs(2));
    assert!(reason.contains("ran a program that outlasted"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn an_endless_loop_runs_out_of_fuel() {
    let config = PluginsConfig {
        fuel: 20_000_000,
        timeout: Millis(60_000),
        ..PluginsConfig::default()
    };
    let Some((sandbox, host)) = pair("", &config) else {
        return;
    };
    let reason = stopped_reason(&sandbox, &host, &["spin"], Duration::from_secs(10));
    assert!(reason.contains("fuel"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn unbounded_allocation_hits_the_memory_cap() {
    let config = PluginsConfig {
        memory_mb: 16,
        timeout: Millis(10_000),
        ..PluginsConfig::default()
    };
    let Some((sandbox, host)) = pair("", &config) else {
        return;
    };
    let reason = stopped_reason(&sandbox, &host, &["alloc"], Duration::from_secs(5));
    assert!(reason.contains("16 MiB"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn a_panicking_plugin_is_disabled() {
    let Some((sandbox, host)) = pair("", &PluginsConfig::default()) else {
        return;
    };
    let reason = stopped_reason(&sandbox, &host, &["panic"], Duration::from_secs(2));
    assert!(reason.starts_with("crashed"), "{reason}");
    assert_disabled_and_host_usable(&sandbox, &host, &reason);
}

#[test]
fn a_plugin_too_big_for_its_memory_cap_does_not_load() {
    let config = PluginsConfig {
        memory_mb: 0,
        ..PluginsConfig::default()
    };
    let Some(wasm) = support::escapee() else {
        return;
    };
    let sandbox = Sandbox::new();
    sandbox.install("culprit", &wasm, "");
    let (host, warnings) = sandbox.load(&config);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("memory"), "{}", warnings[0]);
    assert!(host.commands().is_empty());
}
