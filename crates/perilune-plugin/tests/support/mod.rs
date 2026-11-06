//! Throwaway Perilune directories, and test plugins built from source for wasm32-wasip2.
//!
//! Components are built once per test binary into `target/tmp/plugin-fixtures`, so cargo's
//! own caching makes later runs cheap. When the target is not installed, or
//! `PERILUNE_SKIP_WASM_TESTS` is set, the helpers return `None` and the calling test skips.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use perilune_config::{Paths, PluginsConfig};
use perilune_plugin::{LoadWarning, MANIFEST_FILE, PluginHost, inspect, install};

const TARGET: &str = "wasm32-wasip2";

pub struct Sandbox {
    pub root: tempfile::TempDir,
    pub paths: Paths,
}

impl Sandbox {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().to_path_buf();
        fs::create_dir(base.join("home")).unwrap();
        fs::create_dir(base.join("work")).unwrap();
        let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("plugin-cache");
        let paths = Paths::from_lookup(|key| match key {
            "HOME" => Some(base.join("home")),
            "PERILUNE_DATA_DIR" => Some(base.join("data")),
            "PERILUNE_CACHE_DIR" => Some(cache.clone()),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .unwrap();
        Self { root, paths }
    }

    /// A directory plugins are called from.
    pub fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    /// Writes a plugin directory for `component` with the given `[capabilities]` body.
    pub fn plugin_dir(&self, name: &str, component: &[u8], capabilities: &str) -> PathBuf {
        let dir = self.root.path().join("src").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin.wasm"), component).unwrap();
        fs::write(
            dir.join(MANIFEST_FILE),
            format!(
                "name = \"{name}\"\nversion = \"1.0.0\"\ncomponent = \"plugin.wasm\"\n\n[capabilities]\n{capabilities}\n"
            ),
        )
        .unwrap();
        dir
    }

    pub fn install(&self, name: &str, component: &Path, capabilities: &str) {
        let bytes = fs::read(component).unwrap();
        let dir = self.plugin_dir(name, &bytes, capabilities);
        install(&inspect(&dir, &self.paths).unwrap(), &self.paths).unwrap();
    }

    pub fn load(&self, config: &PluginsConfig) -> (PluginHost, Vec<LoadWarning>) {
        PluginHost::load(&self.paths, config).unwrap()
    }
}

/// The plugin under `tests/fixtures/escapee`, which tries every escape the sandbox must stop.
pub fn escapee() -> Option<PathBuf> {
    component(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/escapee"))
}

/// The reference plugin in `plugins/project-info`.
pub fn project_info() -> Option<PathBuf> {
    component(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/project-info"))
}

fn component(crate_dir: &Path) -> Option<PathBuf> {
    static BUILT: Mutex<BTreeMap<PathBuf, Option<PathBuf>>> = Mutex::new(BTreeMap::new());
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    built
        .entry(crate_dir.to_path_buf())
        .or_insert_with(|| build(crate_dir))
        .clone()
}

fn build(crate_dir: &Path) -> Option<PathBuf> {
    if env::var_os("PERILUNE_SKIP_WASM_TESTS").is_some() {
        eprintln!("skipping: PERILUNE_SKIP_WASM_TESTS is set, so test plugins are not built");
        return None;
    }
    if !target_installed() {
        eprintln!(
            "skipping: the {TARGET} target is not installed; run `rustup target add {TARGET}` to test plugins"
        );
        return None;
    }
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("plugin-fixtures");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["build", "--release", "--quiet", "--target", TARGET])
        .arg("--manifest-path")
        .arg(crate_dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output()
        .expect("cargo can be started");
    assert!(
        output.status.success(),
        "building {} for {TARGET} failed (set PERILUNE_SKIP_WASM_TESTS=1 to skip plugin tests):\n{}",
        crate_dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let lib_name = package_name(crate_dir).replace('-', "_");
    let wasm = target_dir
        .join(TARGET)
        .join("release")
        .join(format!("{lib_name}.wasm"));
    assert!(wasm.is_file(), "{} was not built", wasm.display());
    Some(wasm)
}

fn target_installed() -> bool {
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let Ok(output) = Command::new(rustc).args(["--print", "sysroot"]).output() else {
        return false;
    };
    let sysroot = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Path::new(&sysroot)
        .join("lib/rustlib")
        .join(TARGET)
        .is_dir()
}

fn package_name(crate_dir: &Path) -> String {
    let manifest = fs::read_to_string(crate_dir.join("Cargo.toml")).unwrap();
    let manifest: toml::Table = manifest.parse().unwrap();
    manifest["package"]["name"].as_str().unwrap().to_owned()
}
