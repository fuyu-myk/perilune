//! Installing, approving, upgrading and removing plugins. These use placeholder component
//! bytes, since nothing here runs a plugin.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use perilune_config::PluginsConfig;
use perilune_plugin::{
    APPROVALS_FILE, PluginError, PluginHost, ReadPath, inspect, install, list, remove,
};
use support::Sandbox;

const COMPONENT: &[u8] = b"\0asm\x0d\x00\x01\x00placeholder";

fn mode(path: &std::path::Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn install_records_a_private_approval() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "read = [\"cwd\"]");
    let plan = inspect(&dir, &sandbox.paths).unwrap();
    assert!(plan.needs_approval());
    assert!(plan.previous().is_none());
    assert_eq!(plan.hash(), blake3::hash(COMPONENT).to_hex().as_str());
    let summary = plan.capability_summary();
    assert!(summary.starts_with("demo 1.0.0"), "{summary}");
    assert!(
        summary.contains("read files in whatever directory"),
        "{summary}"
    );

    install(&plan, &sandbox.paths).unwrap();
    let plugins_dir = sandbox.paths.plugins_dir();
    assert_eq!(mode(&plugins_dir), 0o700);
    assert_eq!(mode(&plugins_dir.join(APPROVALS_FILE)), 0o600);
    assert_eq!(mode(&plugins_dir.join("demo/plugin.wasm")), 0o600);
    let (plugins, warnings) = list(&sandbox.paths).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(plugins.len(), 1);
    assert!(plugins[0].approved && plugins[0].hash_matches);
    assert!(
        plugins[0]
            .manifest
            .capabilities
            .read
            .contains(&ReadPath::Cwd)
    );
}

#[test]
fn a_changed_component_is_not_loaded() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let installed = sandbox.paths.plugins_dir().join("demo/plugin.wasm");
    fs::write(&installed, b"\0asm\x0d\x00\x01\x00swapped").unwrap();

    let (plugins, _) = list(&sandbox.paths).unwrap();
    assert!(!plugins[0].hash_matches);
    let (host, warnings) = sandbox.load(&PluginsConfig::default());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]
            .message
            .contains("changed since it was approved")
    );
    assert!(host.segments().is_empty());
    assert!(matches!(
        host.run_command("demo", "x", &[], &sandbox.work()),
        Err(PluginError::NotLoaded(_))
    ));
}

#[test]
fn widening_the_manifest_after_install_is_not_honoured() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "read = [\"cwd\"]");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let manifest = sandbox
        .paths
        .plugins_dir()
        .join("demo/perilune-plugin.toml");
    let widened = fs::read_to_string(&manifest).unwrap() + "exec = [\"sh\"]\n";
    fs::write(&manifest, widened).unwrap();

    let (plugins, _) = list(&sandbox.paths).unwrap();
    assert!(!plugins[0].approved);
    assert!(plugins[0].hash_matches);
    let (_, warnings) = sandbox.load(&PluginsConfig::default());
    assert!(warnings[0].message.contains("not approved"), "{warnings:?}");
}

#[test]
fn upgrades_need_approval_only_for_new_capabilities() {
    let sandbox = Sandbox::new();
    let first = sandbox.plugin_dir("demo", COMPONENT, "read = [\"cwd\"]\nexec = [\"git\"]");
    install(&inspect(&first, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();

    let wider = sandbox.plugin_dir(
        "demo",
        COMPONENT,
        "read = [\"cwd\"]\nexec = [\"git\", \"node\"]",
    );
    let plan = inspect(&wider, &sandbox.paths).unwrap();
    assert!(plan.needs_approval());
    assert!(plan.diff().added.exec.contains("node"));
    assert!(plan.diff().removed.is_empty());
    let summary = plan.capability_summary();
    assert!(summary.contains("+ run node"), "{summary}");
    assert!(!summary.contains("run git"), "{summary}");

    let same = sandbox.plugin_dir(
        "demo",
        b"\0asm\x0d\x00\x01\x00v2",
        "read = [\"cwd\"]\nexec = [\"git\"]",
    );
    let plan = inspect(&same, &sandbox.paths).unwrap();
    assert!(!plan.needs_approval());
    assert!(plan.capability_summary().contains("same capabilities"));
    install(&plan, &sandbox.paths).unwrap();
    let (plugins, _) = list(&sandbox.paths).unwrap();
    assert!(plugins[0].hash_matches, "the upgrade's hash was recorded");

    let narrower = sandbox.plugin_dir("demo", COMPONENT, "read = [\"cwd\"]");
    let plan = inspect(&narrower, &sandbox.paths).unwrap();
    assert!(!plan.needs_approval());
    assert!(plan.capability_summary().contains("- run git"));
}

#[test]
fn network_plugins_cannot_be_installed() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "network = [\"api.example.com\"]");
    let err = inspect(&dir, &sandbox.paths).unwrap_err();
    assert!(matches!(err, PluginError::Manifest { .. }), "{err:?}");
    assert!(
        err.to_string().contains("cannot use the network yet"),
        "{err}"
    );
}

#[test]
fn core_modules_and_junk_are_refused() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", b"\0asm\x01\x00\x00\x00", "");
    assert!(matches!(
        inspect(&dir, &sandbox.paths),
        Err(PluginError::NotAComponent { .. })
    ));
}

#[test]
fn approvals_writable_by_others_are_refused() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let approvals = sandbox.paths.plugins_dir().join(APPROVALS_FILE);
    fs::set_permissions(&approvals, fs::Permissions::from_mode(0o646)).unwrap();
    assert!(matches!(list(&sandbox.paths), Err(PluginError::Paths(_))));
    assert!(matches!(
        PluginHost::load(&sandbox.paths, &PluginsConfig::default()),
        Err(PluginError::Paths(_))
    ));
    assert!(matches!(
        inspect(&dir, &sandbox.paths),
        Err(PluginError::Paths(_))
    ));
}

#[test]
fn a_shared_plugins_directory_is_refused() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let plugins_dir = sandbox.paths.plugins_dir();
    fs::set_permissions(&plugins_dir, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(list(&sandbox.paths), Err(PluginError::Paths(_))));
}

#[test]
fn plugins_copied_in_by_hand_are_not_loaded() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let sneaky = sandbox.paths.plugins_dir().join("sneaky");
    fs::create_dir(&sneaky).unwrap();
    fs::write(sneaky.join("plugin.wasm"), COMPONENT).unwrap();
    fs::write(
        sneaky.join("perilune-plugin.toml"),
        "name = \"sneaky\"\nversion = \"1\"\ncomponent = \"plugin.wasm\"\n",
    )
    .unwrap();
    let (plugins, _) = list(&sandbox.paths).unwrap();
    let sneaky = plugins
        .iter()
        .find(|p| p.manifest.name == "sneaky")
        .unwrap();
    assert!(!sneaky.approved && !sneaky.hash_matches);
    let (_, warnings) = sandbox.load(&PluginsConfig::default());
    let warned = warnings
        .iter()
        .find(|warning| warning.plugin.as_deref() == Some("sneaky"))
        .unwrap();
    assert!(warned.message.contains("is not approved"), "{warned}");
}

#[test]
fn the_hook_markers_folder_is_not_a_plugin() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let markers = sandbox.paths.plugins_dir().join("hooks");
    fs::create_dir(&markers).unwrap();
    fs::write(markers.join("command-start"), "").unwrap();
    let (plugins, warnings) = list(&sandbox.paths).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(plugins.len(), 1);
    assert!(matches!(
        remove("hooks", &sandbox.paths),
        Err(PluginError::NotInstalled(_))
    ));
    assert!(markers.join("command-start").exists());
}

#[test]
fn approved_junk_fails_to_load_with_a_warning() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    let (host, warnings) = sandbox.load(&PluginsConfig::default());
    assert!(
        warnings[0].message.contains("not a valid component"),
        "{warnings:?}"
    );
    assert!(host.commands().is_empty());
}

#[test]
fn remove_revokes_the_approval_and_deletes_files() {
    let sandbox = Sandbox::new();
    let dir = sandbox.plugin_dir("demo", COMPONENT, "");
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    install(&inspect(&dir, &sandbox.paths).unwrap(), &sandbox.paths).unwrap();
    remove("demo", &sandbox.paths).unwrap();
    assert!(!sandbox.paths.plugins_dir().join("demo").exists());
    assert!(list(&sandbox.paths).unwrap().0.is_empty());
    let approvals = fs::read_to_string(sandbox.paths.plugins_dir().join(APPROVALS_FILE)).unwrap();
    assert!(!approvals.contains("demo"), "{approvals}");
    assert!(matches!(
        remove("demo", &sandbox.paths),
        Err(PluginError::NotInstalled(_))
    ));
    assert!(matches!(
        remove("../data", &sandbox.paths),
        Err(PluginError::NotInstalled(_))
    ));
}

#[test]
fn nothing_installed_means_nothing_loads() {
    let sandbox = Sandbox::new();
    let (host, warnings) = sandbox.load(&PluginsConfig::default());
    assert!(warnings.is_empty());
    assert!(host.segments().is_empty());
    assert!(
        !sandbox.paths.plugins_dir().exists(),
        "loading creates nothing"
    );
}
