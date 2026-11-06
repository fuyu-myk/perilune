//! The reference plugin in `plugins/project-info`, installed from its own manifest and run
//! with the default limits.

mod support;

use std::fs;
use std::path::Path;

use perilune_config::PluginsConfig;
use perilune_plugin::{MANIFEST_FILE, PluginHost, SegmentRequest, Styled, inspect, install};
use support::Sandbox;

fn project_info() -> Option<(Sandbox, PluginHost)> {
    let wasm = support::project_info()?;
    let sandbox = Sandbox::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/project-info");
    let dir = sandbox.root.path().join("project-info");
    fs::create_dir(&dir).unwrap();
    fs::copy(source.join(MANIFEST_FILE), dir.join(MANIFEST_FILE)).unwrap();
    fs::copy(&wasm, dir.join("project_info.wasm")).unwrap();
    let plan = inspect(&dir, &sandbox.paths).unwrap();
    assert!(
        plan.capability_summary()
            .contains("whatever directory you are in")
    );
    install(&plan, &sandbox.paths).unwrap();
    let (host, warnings) = sandbox.load(&PluginsConfig::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    Some((sandbox, host))
}

fn segment(sandbox: &Sandbox, host: &PluginHost) -> Option<Vec<Styled>> {
    let request = SegmentRequest {
        cwd: sandbox.work(),
        status: None,
        duration: None,
    };
    host.segment("project-info", "project", &request).unwrap()
}

fn styled(text: &str, style: &str) -> Styled {
    Styled {
        text: text.to_owned(),
        style: Some(style.to_owned()),
    }
}

#[test]
fn shows_the_cargo_package() {
    let Some((sandbox, host)) = project_info() else {
        return;
    };
    assert_eq!(
        host.segments(),
        vec![("project-info".to_owned(), "project".to_owned())]
    );
    fs::write(
        sandbox.work().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"1.2.3\"\n",
    )
    .unwrap();
    assert_eq!(
        segment(&sandbox, &host),
        Some(vec![styled("demo", "accent"), styled(" v1.2.3", "muted")])
    );
    let described = host
        .run_command("project-info", "describe", &[], &sandbox.work())
        .unwrap();
    assert_eq!(described.stdout, "demo 1.2.3 (from Cargo.toml)\n");
}

#[test]
fn falls_back_to_package_json() {
    let Some((sandbox, host)) = project_info() else {
        return;
    };
    fs::write(
        sandbox.work().join("package.json"),
        r#"{ "name": "web-app", "version": "0.4.0" }"#,
    )
    .unwrap();
    assert_eq!(
        segment(&sandbox, &host),
        Some(vec![
            styled("web-app", "accent"),
            styled(" v0.4.0", "muted")
        ])
    );
}

#[test]
fn shows_nothing_outside_a_project() {
    let Some((sandbox, host)) = project_info() else {
        return;
    };
    assert_eq!(segment(&sandbox, &host), None);
    let described = host
        .run_command("project-info", "describe", &[], &sandbox.work())
        .unwrap();
    assert_eq!(described.status, 1);
    assert!(described.stderr.contains("no Cargo.toml package"));
}
